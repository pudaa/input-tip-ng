# 构建与部署：一条命令走完

## 为什么要有这个脚本

今天（2026-11-26）为了绕开「exe 被运行中的进程锁住、覆盖不了」，日志和临时目录里留下了
24 个 `.buildN` 目录，每个都是一整套 cargo target（约 280MB），加起来 6.7GB；
根目录还散落了 16 个 `.bak-*` exe。手工部署还出过一个坑：复制时旧进程没退干净，
`cp` 失败但脚本继续，结果根目录留着一个坏构建，双击就弹「写不进数据目录」。

规矩定死：

1. **只用默认的 `target/`**，不要再给每次构建单独指定 `CARGO_TARGET_DIR`。
2. **部署只走 `tools/build.ps1`**，不要手工 `cp`。
3. **备份集中在 `.backup/`**，脚本自动只留最近 5 个。
4. 构建产物、备份、临时目录都在 `.gitignore` 里，仓库里只留源码。

## 用法

```powershell
# 构建 + 停实例 + 备份 + 部署 + 启动
pwsh -File tools\build.ps1

# 只构建部署，不启动（改完想先手动验证时用）
pwsh -File tools\build.ps1 -NoStart
```

脚本会做这几件事，任何一步失败就停下来说清楚：

1. `cargo build --release`（`build.rs` 会把 `hook` 编成 DLL 内嵌进 exe）
2. `--exit` 通知运行中的实例退出，等不到就强杀（否则 exe 被占用，复制必失败）
3. 把现有 `input-tip-ng.exe` 复制到 `.backup/input-tip-ng-<时间戳>.exe`
4. 直接复制到根目录并**校验哈希**；`Place-File` 顺带把关完整性标签（见下节）
5. 检查新 exe 的完整性标签，发现是 Low 就警告（见下）
6. 启动 `--autostart`

构建完成后还有一道闸：**产物比源码旧就直接失败**。cargo 靠 mtime 判断要不要重编，
编辑器或写入工具如果保留/回填时间戳，`cargo build` 会静默跳过（打印 `Finished in 0.10s`），
于是「部署成功、跑的还是旧代码」。2026-12-10 连踩三次，才把这道检查补上。
看到这条失败时，先把源码时间戳更新（或 `touch` 一下）再重跑。

## 一个必须知道的环境坑：低完整性标签

如果工作目录被打了 `Mandatory Label\Low Mandatory Level`（沙箱工具会这么干），
那么在这个目录里新建的 exe 会继承该标签，**从它启动的进程就是低完整性进程**，
写 `%LOCALAPPDATA%` 直接报「拒绝访问」。表现是双击启动弹窗、右键以管理员身份运行却正常。

12-02 实测的更坏情况：标签不只挂在仓库根，而是挂在 `D:\Codes`（带 `(OI)(CI)(NW)` 继承），
于是 `target/`、`%TEMP%` 里由低完整性会话新建的东西也一律变 Low。低完整性进程拉高标签需要
`SeRelabelPrivilege`（管理员），普通令牌执行 `icacls /setintegritylevel` 会 `拒绝访问`。

**2026-12-06 复测（实测值；别照 12-02 的结论想当然）**：

| 路径 | 实测标签 |
| --- | --- |
| `D:\`、`D:\Codes` | 无（Medium） |
| `D:\Codes\input-tip-ng`（仓库根） | `Low:(OI)(CI)(NW)`，会继承给子目录与文件 |
| `target`、`target\release` | `Low:(I)(OI)(CI)(NW)` |
| `target\release\input-tip-ng.exe` | `Low:(I)(NW)` |
| `.tmp` | 无（Medium）—— 建得比标签早，没继承到 |

也就是说：`D:\Codes` 上的标签已经没了，当时只挂在仓库根；但 `cargo` 产物照样继承成 Low，
而 `.tmp` 与 `%TEMP%` 是 Medium —— Low 进程往后者写就是「拒绝访问」。`NW` 是 no-write-up：
比 Low 更低完整性的主体不能往这里写。

**当天（12-06）就用下面的「修复」把整棵树改回了 Medium**：仓库根、`target`、已有产物、
新复制进去的文件现在全是 `Medium`。于是当年那套「盘根中转 + 同卷 Move」
（`D:\input-tip-ng-stage`）已从 `build.ps1` 删除 —— 它当初存在的唯一理由就是绕开这个标签，
而且是**在仓库外**留一个没人记得来历的目录。

现在脚本不绕路，改成复制后直接检查：目标文件若是 Low，`Place-File` 就在那一步失败并打印修复
命令。宁可停在这里，也不要部署一个写不进日志、看起来却「启动成功」的 exe。

检查：

```powershell
icacls "D:\Codes\input-tip-ng\input-tip-ng.exe" | Select-String "Mandatory"
```

修复（需要**管理员** PowerShell；普通会话执行会 `拒绝访问`）：

```powershell
# 括号必须加引号：PowerShell 会把 (OI) 当成子表达式报「术语 'OI' 不会被识别」，cmd 才不用引号
icacls "D:\Codes\input-tip-ng" /setintegritylevel "(OI)(CI)Medium"

# 上面那条只改目录的默认值，已有的子目录与文件不受影响，递归补一次
icacls "D:\Codes\input-tip-ng" /T /C /setintegritylevel Medium

# 验证：应当再也看不到 "Low"
icacls "D:\Codes\input-tip-ng" | Select-String "Mandatory"
```

改完之后 `cargo build` 的产物直接就是 Medium（12-06 已做过一遍，现在全树都是 Medium）。
如果哪天又冒出来，按上面两条跑一次即可 —— 这次不用改脚本，`Place-File` 会先把你拦住。

## 目录约定

| 路径 | 用途 | 入库 |
|---|---|---|
| `src/` `hook/src/` | 源码 | 是 |
| `target/` | cargo 产物 | 否 |
| `target/hookbuild/` | 钩子 DLL 的独立 target（build.rs 用，避免抢锁） | 否 |
| `.backup/` | 部署前备份的 exe | 否 |
| `.tmp/` | 临时探针脚本、测试页面 | 否 |
| `input-tip-ng.exe` | 部署产物 | 否 |
| `%LOCALAPPDATA%\input-tip-ng\` | 运行数据：config.ini、logs、bin（释放的钩子 DLL） | — |
