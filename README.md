# input-tip-ng

InputTip 的 Rust 重写版。沿用「读当前输入法状态 → 在光标旁给出提示 → 按窗口规则调度」的核心思路，换掉 AutoHotkey 技术栈，针对四个长期痛点重做：**开机自启不可靠、部分应用读不到中/英、设置界面粗糙、高 DPI 与图标渲染差**。

> 现在已经是日常可用的版本：状态识别、提示牌（文字 / 圆点 / 图片 / 机器人）、跟随、注入式光标、
> 设置窗口、可靠自启都已完成；还没做的列在「当前状态」。路线与验收标准见 [PLAN.md](PLAN.md)。

## 外观预览

下面全部是渲染管线的**原始输出**：没有截图、没有放大、没有二次插值——文字牌与圆点按 192 DPI 出图，
机器人按 96 DIP、125% 缩放出图；排版时只按显示宽度略作缩小，所以连边缘的抗锯齿都是干净的。
为了看清边缘，这几张的尺寸比默认值大（44pt / 64 DIP / 96 DIP，默认 11pt / 10 / 22）。
（机器人本体近黑，图里的浅灰底只是为了在深色主题下也看得见，不是程序画的东西。）

复现：文字牌 / 圆点用 `ITNG_CONFIG=<fixture> input-tip-ng --baseline <目录>`（会按四档 DPI 落 BMP）；
机器人用 `ITNG_PREVIEW_BG=F7F7F8 input-tip-ng --preview CN`，转头那一帧再加 `ITNG_ROBOT_LOOK=0.9,-0.15`。

文字牌（`skin=text`，底色就是各状态的 `bg.<状态>`）：

<img src="docs/images/chip-cn.png" width="88" alt="中文"> <img src="docs/images/chip-en.png" width="88" alt="英文"> <img src="docs/images/chip-caps.png" width="88" alt="大写锁定">

圆点（`skin=dot`，配 `anchor=below` 时贴在光标正下方）与机器人（`skin=robot`，状态只由右下角
那颗小圆点表达；右图是转过头去看指针的一帧）：

<img src="docs/images/demo-dot.png" width="88" alt="圆点"> <img src="docs/images/demo-robot.png" width="88" alt="机器人待机"> <img src="docs/images/demo-robot-look.png" width="88" alt="机器人转头">

机器人的六种内置表情（转头 / 眨眼 / 点头 / 思考，都是同一套软件光栅画的）：

<img src="docs/images/robot-moods.png" width="640" alt="机器人六种表情">

用 `input-tip-ng --preview CN` 可以在屏幕上预览一次，配色、字号、圆角都取自 config.ini；
`--preview CN,EN` 会交替刷新，用来核对中英切换的过渡是否顺；换成 `--preview CAPS` 就是下一张。

## 为什么重写而不是改旧版

旧版 InputTip 是 AutoHotkey v2 项目（60 个 .ahk、约 1.67 万行、随包带 AHK 运行时）。四个痛点的根因都在技术栈：

| 痛点 | 旧版根因 |
| --- | --- |
| 开机自启反复失效 | 三套机制并存（HKLM Run / 计划任务 / 启动文件夹）：HKLM 需管理员、任务靠 %TEMP% 里的 PowerShell 脚本创建、checkStartup 用字符串精确比较判定，任一处变化就误报；配置还写在 exe 旁边，目录一动全失效 |
| 很多应用读不到中/英 | 只走 ImmGetDefaultIMEWnd + WM_IME_CONTROL 一条路：第三方输入法不回消息、TSF-only 应用没有 IMM 上下文、提权窗口受 UIPI 阻断，只能靠启发式猜 |
| 配置粗糙复杂 | 216 个配置键散在 20 多个独立弹窗里，没有搜索、预设、实时预览 |
| 高 DPI / 图标糊 | 预烘焙固定像素 PNG + 关掉 AHK 自动缩放后手动乘比例，150%/200% 下必然糊、必然错位 |

换成 Rust + 官方 windows 绑定后，自启、DPI、渲染、内存占用都能从机制上解决；唯一不能根治的是「跨进程读 TSF 中/英开关」——这是 Windows 公开 API 的限制，新旧版都只能靠多路探测 + 记忆弥补。

## 当前状态

| 阶段 | 状态 | 交付 |
| --- | --- | --- |
| P0 骨架与自启 | 完成 | 单文件 exe、数据目录、单实例、常驻骨架、计划任务自启 + Run 兜底、启动自检自愈、结构化命令行、日志 |
| P1 状态识别与提示 | 完成 | 多路状态探测、五级 caret 定位、四种皮肤、四向落点、弹簧跟随、进程名单、`--probe` / `--preview` |
| P2 设置窗口与规则 | 完成 | 自绘设置窗口（7 页）、原生文本输入、名单可视化编辑、配置热加载 |
| P3 打包签名开源 | 未开始 | — |

已经能用的：

- 单文件 exe，零第三方运行时依赖（仅微软官方 windows crate）
- 数据只写 `%LOCALAPPDATA%\input-tip-ng\`：`config.ini`、`logs\`、释放出来的钩子 DLL
- 开机自启：计划任务（登录触发、普通权限、不弹 UAC）优先，Run 键兜底；每次启动自检，漂移 / 禁用 / 双份登记自动修复
- 提示牌四种形态（文字、圆点、图片、矢量机器人）、四向落点（右 / 下 / 上 / 左）、跟光标或跟鼠标
- 注入式光标：x64 / x86 双份钩子内嵌在 exe 里，覆盖 Chromium / Electron / 腾讯系等自绘光标的程序
- 设置窗口与托盘菜单改完立即生效（热加载配置，不用重启）
- 像素基线：两套 fixture 各 28 帧，改渲染代码前后的逐字节回归网

还没做（按优先级）：

- **状态切换热键** `[switch] hotkey`：旧配置里的 `{LShift}` 只被迁移进 `config.ini`，功能本身尚未实现
- **皮肤包的自主添加**：设置页只能列出现有包、打开目录、重新扫描；新建 / 导入 / 删除明确不做
- **名单手输**：只能在「当前开着窗口的程序」里挑，没在跑的程序仍需手改 `config.ini`
- 提权窗口（UIPI）里的状态读取、打包签名与开源流程（P3）

## 构建

前置：Rust stable（MSVC 目标）+ Visual Studio Build Tools（要装 x86/x64 两套工具链）。

```bash
cargo build --offline      # 本机已缓存依赖时可离线构建
cargo build --release      # 产物体积优先
```

钩子 DLL 要编两份（x64 + i686），`rust-toolchain.toml` 里已经声明了这两个 target，
rustup 会按需安装。国内网络下加一句镜像会快很多：

```bash
RUSTUP_DIST_SERVER=https://rsproxy.cn rustup target add i686-pc-windows-msvc
```

构建脚本把钩子编到 `target\hookbuild\<三元组>\`（独立的 target 目录，避免和外层 cargo
抢 `target/` 的锁）。以前放 `%TEMP%`，但低完整性进程写不进 Medium 的 `%TEMP%`（子构建直接 `拒绝访问`），
失败还被静默当成空 DLL 嵌进 exe —— 现在放在 `target/` 下；子构建失败而旧 DLL 还在时会
沿用它并在构建输出里告警，不再写出一个注入全废的 exe。

产物：target\debug\input-tip-ng.exe / target\release\input-tip-ng.exe。

### 部署：只走 tools/build.ps1

日常构建发布不要手工复制 exe：

```powershell
pwsh -File tools\build.ps1          # 构建 → 停实例 → 备份 → 部署 → 启动
pwsh -File tools\build.ps1 -NoStart # 只构建部署，不启动
```

它依次做：`cargo build --release` → `--exit` 通知旧实例退出（等不到就强杀）→ 备份到 `.backup/`
（只留最近 5 份）→ 直接复制到仓库根并校验哈希 → 复查完整性标签（是 Low 就停下并打印修复命令）→ 启动 `--autostart`。

**手工复制会踩的坑**：仓库被沙箱打过 Low 完整性标签时，复制进去的 exe 会继承成 Low，启动后写不进
%LOCALAPPDATA%（日志、配置、钩子 DLL 全部静默失败，看着「进程起来了」其实什么都没生效）。
12-06 已把整棵树改回 Medium，脚本不再绕路，改为复制后用 `Place-File` 直接查标签；哪天又被污染，
会在部署那一步失败并打印修复命令，而不是部署一个写不进日志的 exe。细节见 [docs/build.md](docs/build.md)。

## 命令行

常驻进程与实例：

```
input-tip-ng                        启动常驻进程
input-tip-ng --autostart            由计划任务 / 注册表启动时使用（等同无参数）
input-tip-ng --exit                 通知正在运行的实例退出
input-tip-ng --settings             打开设置窗口
input-tip-ng --bot <命令>           给运行中的机器人发一条命令，例如 --bot "pose yaw=0.8 ttl=1200"
```

开机自启：

```
input-tip-ng --install-autostart    注册开机自启（首选计划任务，失败回退 Run 键）
input-tip-ng --uninstall-autostart  移除全部自启项
input-tip-ng --check-autostart      检查自启状态并自愈（退出码 0 表示健康）
input-tip-ng --autostart-run        按已注册的任务立刻拉起一次（验证自启真能启动程序）
```

排障与诊断（只读，不改配置、不动常驻进程）：

```
input-tip-ng --probe                前台窗口的进程 / 状态 / caret 探测详情，含注入判定
input-tip-ng --diag                 光标探测全链路
input-tip-ng --uia-dump             摊开 UIA 文本模式的每一项能力
input-tip-ng --uia-pid <pid>        对指定进程做同样的摊开（不要求它在最前）
input-tip-ng --ia2-test <HWND>      IAccessible2 光标探测
input-tip-ng --estimate-test [pid] [n]  摊开「文本 + 字体推算光标」的每一步
input-tip-ng --bitness [pid]        打印进程位宽（不给 pid 就看前台窗口）
input-tip-ng --export-test [pid] [模块] [符号]  在目标进程里解析导出地址（不注入）
input-tip-ng --log-test             自检数据目录能否写入，打印真实错误
input-tip-ng --mem-report           按子系统分段测量本进程内存
input-tip-ng --mem-loop [次数]      连打 N 次光标探测，看内存 / 线程 / 句柄涨在哪一级
input-tip-ng --watch <pid> [秒]     每秒采样另一进程的内存 / GDI / USER / 句柄
```

呈现、皮肤与配置：

```
input-tip-ng --preview [CN|EN|CAPS|US|JP|KR]  在屏幕上预览一次提示牌（可传多个状态交替刷新，如 CN,EN）
input-tip-ng --skins                列出皮肤包与当前选择（放一个目录就是注册一个皮肤）
input-tip-ng --face-test <图片>     检查图片 / GIF 能否解码，打印尺寸与每帧时长
input-tip-ng --layout-dump <页> [宽]  转储设置页的布局数值（校验排版用）
input-tip-ng --gen-icon <输出 ico>  生成 16~256 的多尺寸应用图标
input-tip-ng --migrate <旧配置>     从旧版 InputTip 的 config.ini 迁移文字牌 / 白名单 / 运行参数
input-tip-ng --baseline <目录>      记录各状态 × 四档 DPI 的像素基线（重构的验收网）
input-tip-ng --baseline-check <目录> 重新渲染并与基线逐字节比对（一致退出 0，否则 1）
```

注入链路：

```
input-tip-ng --inject-verdict <exe...>  判定「这个程序为什么不注入」：内置 / 自定 / 排除 / 未列入
input-tip-ng --inject-test <pid>    验证注入式光标读取链路
input-tip-ng --inject-bench <pid> [轮数]  实测单次注入查询耗时
```

`--version` / `--help` 看版本与本帮助；未知参数打印帮助并以退出码 2 结束。

## 像素基线（改渲染代码前先看这一节）

现在有两套，各自对应一份固定配置：

| fixture | 覆盖 | 快照 |
| --- | --- | --- |
| `tools/baseline/config.ini` | 文字牌 + 右缘锚点 | `tools/baseline/golden/` |
| `tools/baseline/config-dot.ini` | 圆点（配色与直径来自皮肤包 `minimal-dot`）+ 下方锚点 | `tools/baseline/golden-dot/` |

每套 28 帧：6 个状态 + 1 张图片探针，各 96/120/144/192 四档 DPI。清单里同时记了尺寸、
落点与像素哈希 —— 「画的东西」和「摆在哪儿」都被钉住了。

```
$env:ITNG_CONFIG = "tools\baseline\config.ini"
.\target\release\input-tip-ng.exe --baseline-check tools\baseline\golden

$env:ITNG_CONFIG = "tools\baseline\config-dot.ini"
.\target\release\input-tip-ng.exe --baseline-check tools\baseline\golden-dot
```

动渲染代码之前先跑一次确认全绿，改完再跑一次。差异会精确报到「哪个状态、哪档 DPI、
是尺寸变了、内容变了、还是位置挪了」。要改的本来就是你该改的东西（比如圆点算法），
就把对应那套重录一遍，并把 `manifest.txt` 的差异一起提交。

两条已知限制：

- **基线是本机的网**：字形栅格化随字体版本变化，换机器请重录（清单里记了 `font`/`size`，
  对不上会先提示）。
- **配置是 fixture，不是你的实际配置**：`ITNG_CONFIG` 指到别处就是为了不受日常调参影响。
  改了 fixture 里影响外观的项（字号、圆角、字色、dot_size…）必须重录基线。

## 注入式光标（默认开启）

Chromium/Electron/Qt 不通过公开 API 暴露文本光标，公开的 UIA/MSAA 在这些程序里拿不到位置。
做法是注入一份小钩子 DLL：宿主往目标窗口发私有消息，钩子在**目标自己的 UI 线程**里取光标
（只读，不改它的任何业务状态），经共享内存回传。

- 钩子是内嵌的，不用手工放 DLL：`build.rs` 把 `input-tip-hook` 编成 `hook64.dll` / `hook32.dll`，
  用 `include_bytes!` 嵌进 exe；运行时按目标位宽释放到
  `%LOCALAPPDATA%\input-tip-ng\bin\input-tip-hook-x64-<哈希>.dll`。文件名带内容哈希，
  所以升级后是新名字，不会被已注入进程锁着的旧文件挡住。
- 取光标的顺序：TSF（Chromium / Electron 唯一给得出真插入点的那条）→ GTI / `GetCaretPos`
  （原生控件）→ 输入法组合窗口（组字期间的近似）。
- `bin` 目录会自己清理：同架构的旧哈希、早期 `input-tip-hook-<16 位十六进制>.dll` 的老命名都会删；
  另一种架构的当前文件不动（可能正被别的进程加载）。
- 释放失败怎么查：`ITNG_DLL_DEBUG=1` 把每一步打到 stderr（内嵌为空、目录写不进去这类静默失败最难查）。
- 开关在配置里（默认开启，不需要就关掉；旧配置里显式写过 `false` 的保持关闭）：

```ini
[inject]
enabled=true     ; 默认 true
exes=            ; 额外要注入的程序（留空就用内置名单）
exes_exclude=    ; 排除，优先级最高
```

- **注意**：未签名的 DLL 注入容易被杀软误报，且需要你信任目标进程。内置名单里的程序
  （Chromium / Electron / 腾讯系等自绘光标的）默认就会注入；不在名单里的不注入。
- 名单语义是「**内置 ∪ exes − exes_exclude**」。内置名单在代码里（`config::BUILTIN_INJECT_EXES`），
  不写进 config.ini —— 原因见 `docs/handoff-2026-12-01.md` 7.2：默认值只补缺失的键，
  所以写进配置的内置名单对新加的项永远不生效（`QQ.exe` 就这样漏过一次）。
  去掉某个内置项要写 `exes_exclude`，从 `exes` 里删是没用的；`exes=*` 表示全部注入。
- 问「这个程序为什么不生效」：`--inject-verdict QQ.exe notepad.exe`，
  会打印判定与依据（内置 / 自定 / 排除 / 未列入 / 开关关闭）。
- 通讯协议：宿主发私有消息 `0x8051`（wParam = 序号），DLL 的窗口子类化回调把
  `{seq, left, top, width, height}` 写进共享内存 `Local\input-tip-ng-caret-<pid>`；
  `width = -1` 表示回调跑到了但目标当前没有光标。
- **x64 与 x86 目标都支持**：注入前用 `IsWow64Process2` 读目标位宽，选对应的那份；某份 DLL 没编出来（比如本机没装 i686 目标）时**直接判死**、
  记一条 warn（每个进程只记一次），光标退回 UIA / 文本推算 / 鼠标——不会崩、
  也不会每拍重试一次注定失败的注入。日志里 `k=5` 就是这个原因。
- 跨位宽的关键不在「多一份 DLL」，而在**远程解析 `LoadLibraryW`**：32 位目标的 kernel32
  是 SysWOW64 下的另一份二进制，导出偏移和我们的 64 位版本毫无关系，原来那套
  「本地基址 + 偏移」的算法会跳到一个错误地址。现在两边都走 `remote_export`：
  读目标自己的 PE 头、按名字查导出表（PE32 / PE32+ 的 DataDirectory 偏移差 16 字节，
  按 Magic 现算）。宿主不再需要把 DLL 载进自己进程。
- 自检：`--bitness [pid]` 看位宽；`--export-test [pid]` 解析导出地址（不给 pid 就拿自己当靶子，
  会同时打印 `GetProcAddress` 的结果供对账）；`--inject-test <pid>` 才是真的注入。
- 32 位靶子不好找时用 `tools/probe32`：一个只开窗等消息的 32 位小程序，
  专门用来验证这条链（`cargo build --release --target i686-pc-windows-msvc`）。

## 跟随模式

提示牌跟随谁由 `[symbol] follow` 决定（按 DPI 缩放）：

| 值 | 行为 |
| --- | --- |
| `caret` | 只跟文本光标；取不到就不显示 |
| `mouse` | 跟随鼠标右下角，偏移由 `mouse_offset_x` / `mouse_offset_y` 控制（默认 12 / 12，按 DPI 缩放） |
| `auto`（默认） | 拿到真实文本光标就跟光标；只有锚点（输入框边缘）或完全取不到时改跟鼠标 |

浏览器与 Electron 应用（Chrome、Edge、Typora、VS Code）默认不打开无障碍树，
UIA 常常只给文本范围不给包围盒；`auto` 在这些程序里会自动退回鼠标跟随，
不会再把牌子钉在输入框右边或窗口左上角。鼠标跟随每拍直接摆位（`present::move_to`，走 `SetWindowPos`），不做插值补间 —— 补间与本拍摆位会互相拉扯，看起来是一帧一拽。

动效是「跟随」的行为，不是皮肤的行为：所有形态都走 `motion::Spring`，只是参数不同 ——
机器人（有身体）带惯性，甩动会落后、停下过冲一点再被拉回；文字牌 / 圆点 / 图片用临界阻尼，
有过渡但不晃。

- **跟光标按位移分档**：≤24px 贴手（≈35ms）、≤120px 换行（≈55ms）、更远按限速飞过去（≈90ms 起）。
- **限速，不限位**：任何跳变都受 `motion::MAX_SPEED`（默认 7000px/s）约束，1200px 约 175ms 走完。
  旧版「落后超过 180px 就把窗口直接摆到目标附近」是位置限幅，屏幕上就是瞬移，已删除。
- **收起后再出现不硬切**：从消失时的位置飞向新光标（1.5s 内、1600px 以内才飞）。
- 刚切窗口的头 500ms 若拿不到光标、指针又没动，先不显示 —— 避免「先出现在鼠标旁、真光标出来再弹过去」。

## 托盘菜单

左右键都弹同一个菜单（旧版左键直接切暂停，容易误触）：

| 菜单项 | 作用 |
| --- | --- |
| 暂停提示 / 恢复提示 | 只停提示牌，常驻进程照常跑（托盘路径不碰运行时状态，避免死锁） |
| 设置… | 打开设置窗口（等同 `--settings`） |
| 打开配置文件 / 打开日志目录 | 资源管理器打开对应位置 |
| 退出 | 结束常驻进程（等同 `--exit`） |

托盘图标用固定 GUID：程序重启或异常退出后由 Shell 替换旧图标，不会堆积点了没反应的死图标。

## 设置窗口

托盘菜单 →「设置…」。窗口 960×640 DIP、全部自绘（含标题栏），布局按这个尺寸算死，改完立即生效
（常驻进程热加载配置，不用重启）。七个页面：

| 页面 | 能调什么 |
| --- | --- |
| 常规 | 显示提示、字体、字重、开机自启（开关下面是**真实**状态：计划任务是否真的装了）、静止多久后收起、空闲轮询间隔、动画节拍 |
| 外观 | 内容来源（文字 / 圆点 / 图片 / 机器人 / 用户皮肤包）、该形态自己的尺寸与颜色、不透明度、过渡动画、切换过渡；「预览提示牌」显示 3 秒真实效果 |
| 状态 | 六种状态各一行：左边文本框直接改该状态显示的字（中文输入法可用），右边一排色块换底色 |
| 跟随 | 跟随方式、落点、间距与微调（0.5 一档）、抖动死区、停留时间、鼠标间距 |
| 规则 | 显示开关、**不显示的程序 / 只在这些程序显示**、注入开关、**不注入的程序 / 额外注入的程序**；名单点「＋」从当前开着的窗口程序里挑，点「×」移除 |
| 皮肤 | 当前皮肤、已扫描到的皮肤包、打开皮肤目录、重新扫描 |
| 关于 | 打开 config.ini、打开日志目录、版本号 |

几点说明：

- **名单是可视化编辑的**：不用记 exe 名，从正在运行的程序里点一下加入；写回的是
  `[rules] show/hide` 与 `[inject] exes/exes_exclude`，与手改 config.ini 等价。
- 「预览」调的是真实的 `--preview`，屏幕上看到的就是最终效果，不是窗口里画个近似图。
- 图片模式多出「图片目录」一行：选一个目录，里面按状态名放 `cn.png` / `en.gif` / `caps.png`…
  就会自动用上（也支持直接写 `image.<状态>` 指定单个文件，那个优先）。
- 色板外的颜色仍可在 config.ini 里写 `0xRRGGBB`；设置页显示的都是**生效值**
  （皮肤包改过的也照实显示）。

**为什么是自绘**：原生控件的 focus 虚线框、黑色边框、默认间距压不住，高 DPI 下尺寸也不跟手。
自绘只依赖 Direct2D / DirectWrite，与提示牌同一套渲染路径。图标用 Lucide（ISC 许可）的路径数据
内嵌绘制，不用 Emoji、不用字体图标。配色只有一套灰阶 + 一个低饱和石墨蓝，定义在
`src/ui/theme.rs`。

## 形态与皮肤

`[symbol] skin` 决定画成什么，四个值对应四个内置渲染器：

| 值 | 形态 | 尺寸参数 |
| --- | --- | --- |
| `text`（默认） | 圆角块 + 文字 | `size`（磅）、`corner` |
| `dot` | 纯色圆点，只留配色 | `dot_size`（DIP） |
| `image` | 用户素材（PNG / GIF / ICO / JPG / WEBP） | `image_size`（长边 DIP） |
| `robot` | 软件光栅的机器人：近黑圆头 + 两只胶囊眼 + 外侧右下方状态圆点（嵌进头一点），会转头、眨眼、点头、思考 | `robot_size`、`robot_body`（本体色，默认 `0x121214`） |

机器人的表情由事件驱动：开始打字点头、停下思考、中英切换眨眼、换应用正眼看、
光标横移时跟着转头。凝视分两种模式：**跟鼠标**时看着移动方向（横纵都算，停下 0.7s 回正）；
**跟光标**时再分两种：
**输入中看插入点**（表示在关注你的输入，不跟着鼠标跑）；**没输入时看鼠标指针**（像在等你点）。
输入期间牌子位置也钉在光标上，探测漏拍不会退回鼠标。

视线幅度：左右接近满幅（眼睛横向视差 0.22D、头部 yaw ±0.95），上下 ±0.65；
眼睛线条会做透视：侧看变窄、上下看时眼皮遮挡变短并整体上/下移，所以「在看哪」一眼能读出来。

高光与遮罩：高光只画在本体内部（按本体 alpha 裁剪），不会在白底（如 Word）上
露出一个超出本体的浅色圆；颜色提高到本体提亮 45%，近黑本体上也看得见。
静止时目标点 1.5px 内的抖动会被弹簧吸收，避免 Word 光标矩形的 1px 抖动带着球上下晃。

Word 的光标会闪烁，`GetGUIThreadInfo` 在「灭」的半拍返回空；此时如果指针正好在动，
旧逻辑会退回鼠标、下一拍再弹回光标。现在指针活动期间保留 **3s** 的桥接窗口，
并且指针移动期间只做一次微秒级的 GTI 快速探测（`caret::quick()`）——光标还在就继续跟，
不会因为缓存里恰好是「灭拍」的 None 而整段退回鼠标。

跟光标时弹簧接近瞬时（ω=160、ζ=1.0，一帧到位），打字不会拖；跟鼠标才保留
甩动手感（ω=20、ζ=0.5）。输入期间强制走完整光标探测，不会因指针细微抖动退化。转头是「假 3D」——眼睛视差 + 头轻微压扁 + 一道跟着移动的高光，
不做真的三维变换。对照组见 `docs/images/robot-moods.png`。

配色：**本体颜色固定**（`robot_body`，默认近黑 `0x121214`），输入法状态只由**头外侧右下方**
那颗小圆点表达（圆点颜色就是各状态的 `bg.<状态>`）。圆点像徽章别在肩上：嵌进头约 12%
圆点直径，不是飘在旁边。
不再用整块底色区分状态 —— 底色作为大面积背景会显脏，做小圆点反而干净。

速度拉伸：移动时沿**实际速度方向**（任意角度，不区分横竖）把身体拉长：长轴最多 +32%、
短轴 −20%，1300px/s 到顶；后面再叠一层低透明度的拖影，读起来像被甩出去。
静止和慢速完全不变形。样例：`docs/images/bot-big.png`（48 DIP）、`bot-idle.png`（22 DIP）、
`bot-stretch-x.png` / `bot-stretch-y.png` / `bot-stretch-diag.png`。

渲染方式：机器人**不走 Direct2D**，而是自己在一个 BGRA 缓冲上做 3×3 覆盖率采样。
原因有两条：D2D 的 DC 渲染目标（GDI 兼容）实测不做抗锯齿；而为 40px 的圆头引入
D2D/DWrite 运行时，首帧要多花 ~31MB 私有提交。改成软件光栅后，只跑机器人皮肤时
**私有提交 30.2MB → 4.3MB**，单次重画 9.6ms → 1.5ms，边缘也更干净。

外部控制（端侧模型 / 其他应用）：常驻进程会开一个命名管道 `\\.\pipe\input-tip-ng-bot`，
一行一条命令；命令行封装：`input-tip-ng.exe --bot "pose yaw=0.8 ttl=1200"`。
协议与字段见 `docs/bot-control.md`。

圆点配合「落在光标正下方」是最不打扰的一套：不挡字、不遮行距，扫一眼就知道现在中还是英。

```ini
[symbol]
skin=dot
dot_size=10
anchor=below        ; right（默认）/ below / above / left
anchor_gap=4        ; 沿锚点方向与光标的距离（可写 0.5 这样的半像素）
anchor_shift=0      ; 另一根轴上的微调（设置页里是 0.5 一档）
anchor_align=center ; below/above 的水平对齐：center / left / right
```

- `anchor=right` 仍用 `offset_x` 决定离光标右缘多远（老配置原样有效，没改行为）。
- `anchor_align=left` 让图标的左缘贴住插入点（caret 左缘），而不是按「字符格」居中。
  实测把圆点放在光标下方时，按格居中会偏 5~7px，而且这个偏移随字号变 ——
  想一劳永逸就选 `left`，再用 `anchor_shift` 做半像素级的微调。
- 图片素材自带 alpha，不铺底盘、不圆角——形状由素材决定。GIF 按文件里的 `Delay` 逐帧循环。
- 某个状态没配图片就退回文字牌，只想换一两个状态也行。

### 皮肤包（放一个目录就是注册一个皮肤）

数据目录下新建 `skins/<id>/`，里面放一个 `skin.ini`（可选素材），然后把 `<id>` 写进
`[symbol] skin`。不需要 DLL、不需要改代码。

```
%LOCALAPPDATA%\input-tip-ng\skins\minimal-dot\
    skin.ini
    cn.png  en.gif  …（仅 image 渲染器需要）
```

```ini
[skin]
name = 极简圆点      ; 给人看的名字
renderer = dot       ; text / dot / image，省略则沿用 [symbol] skin 的解析结果

[symbol]
dot_size = 12
bg.CN = 0x22C1A3
bg.EN = 0x87CEFA
```

**优先级：用户显式写在 config.ini 里的键 > 皮肤包 > 默认值。** 这样皮肤包能带着自己的观感走，
你在 config.ini 里改一项又能压过它。判断「显式」靠的是文件里真的出现过这个键，
不是拿值和默认值比。

- `input-tip-ng --skins` 列出所有皮肤包与当前选择；名字写错时日志里会有一条 warn
  （不会静默变成别的样子）。
- 用自定义包时，设置页「内容来源」的三段都不会高亮 —— 那是「当前不是内置形态」的提示；
  想看具体是哪个包就 `--skins`。
- 设置页里的尺寸/开关显示的是**生效值**（皮肤包改过的也照实显示），拖一下才会写成你的显式配置。
- 仓库里的 `tools/baseline/skins/minimal-dot/` 是个可直接抄的例子。

内容与呈现是分开的：`skin`（`chip` / `dot` / `image` / `robot`）只负责产出「一帧像素」，
`present` 负责窗口、淡入淡出与贴图，`placement` 负责落点。加一种新形态就是加一个
`skin::render` 分支——窗口那套不用动。

## 出现、收起与切换

- 出现：从 0 淡入 130ms；收起：淡出 110ms。`[symbol] animate=false` 可以整套关掉
  （直接换内容、直接收起，不做任何过渡）。
- 状态切换（中↔英等）：新旧两帧**交叉淡化** `[symbol] switch_ms`（默认 90ms）。
  整块牌子的不透明度全程不变，所以不会出现「旧图标先消失、新图标再从零渐显」那种闪一下。
  设成 `0` 就是立即切换，不做任何过渡。
- 只在**外观真的变了**的时候才重新渲染：状态抖动（Chromium 系程序的转换码会几十毫秒地跳）
  不重播动画。只是光标/指针挪了位置时走 `present::move_to`：复用已有像素，`SetWindowPos` 挪窗口，
  不重新排版。位置更新和重画是两条路 —— 只重画不挪位置，牌子就会钉在原地。
- 鼠标跟随有一道**抖动死区** `[symbol] jitter_px`（默认 2 像素），但它**只在指针静止时生效**：
  指针一移动就直接跟真实位置。动的时候还留着 2px 死区，落点会「攒够 2px 才跳一次」，
  慢速拖动看起来是一顿一顿的抖动。设成 `0` 则静止时也完全跟手。
- 配置改了不用重启：常驻进程每 400ms 比对一次 `config.ini` 的**内容**（不看 mtime —— 写回同样内容不算变化，
  免得热加载被自己的写盘反复触发），变了就重载主题、文字、规则、轮询间隔。设置窗口里拖滑块能立刻在屏幕上看到效果。

## 性能与帧率

跟随动画的刷新率是被三处分别卡住的，现在都处理掉了：

| 环节 | 之前 | 现在 |
| --- | --- | --- |
| 每拍开销 | 每拍都要问 UIA/IA2 找光标，实测平均 ~11ms（Chromium 上单次能到 30ms） | 指针在动时跳过跨进程探测、复用上次结果；IME 状态也直接沿用缓存（换前台窗口才重探）→ ~0.2ms |
| 节拍来源 | `SetTimer` + `WM_TIMER`，被系统 tick 卡在 15.6ms（约 64Hz） | 消息循环用 `MsgWaitForMultipleObjectsEx` 的超时当节拍器，动画期间 `timeBeginPeriod(1)` |
| 每帧贴图 | 每次建 DIB + 逐像素乘 alpha + `UpdateLayeredWindow` | 只是挪位置时改走 `SetWindowPos`，DWM 直接搬已有表面 |

实测（165Hz 屏，持续快速拖动）：位置更新从 **约 13 次/秒** 提升到 **约 130 次/秒**。
空闲时回落到 `[app] poll_interval_ms`（默认 20ms）；动画停下后再跑 400ms 冷却才降速，
避免节拍在拖动过程中来回切。

- `[app] anim_interval_ms`（默认 6）：动画期间的节拍，调大省电、调小更跟手。

2026-12-10 复测（`perf-*.log` 口径）：高速档实测**最短节拍 6.1ms**；跨进程探测 1.8ms（最大 12ms）、
IME 0.2ms、挪窗口 0.7ms、重画 1.4ms。飞行速度按位移分档：1200px ≈175ms、900px ≈130ms、120px ≈55ms。
每 10 秒一行，「节拍 最短」回答跟随跑没跑满，「最长」回答掉帧有多狠，另附探测 / IME / 挪窗 / 重画四段耗时。
- `caret` 模式的逐拍光标跟踪不受影响：指针停住 150ms 后立刻恢复每拍探测（打字场景照旧）。

## 数据与日志

- 配置：%LOCALAPPDATA%\input-tip-ng\config.ini（UTF-8，INI，可直接手改）
- 日志：%LOCALAPPDATA%\input-tip-ng\logs\{scope}-YYYY-MM-DD.log，按子系统分文件（见下），单文件超 2MB 滚动

| scope | 内容 |
| --- | --- |
| `app` | 常驻进程主流程（单实例、退出、看门狗告警） |
| `autostart` | 自启安装 / 自检 / 修复的每一步 |
| `config` | 配置读写与旧配置迁移 |
| `paint` | 绘制表面（D2D / DWrite）的创建与释放 |
| `skin` | 皮肤渲染（含机器人、图片 / GIF 解码） |
| `tray` | 托盘图标与菜单 |
| `ui` | 设置窗口（保存失败就写在这里） |

## 开机自启怎么做的

1. **只用一个来源**：计划任务 input-tip-ng，当前用户登录触发、延迟 20 秒（等输入法就绪）、普通权限。创建走 Task Scheduler COM，不经过 schtasks.exe 或 PowerShell —— 旧版把建任务塞进 %TEMP% 的 PS 脚本，杀软、执行策略、任务计划服务任一环节都能让它静默失败。
2. **兜底 Run 键**：计划任务不可用时写 HKCU\...\Run（HKCU 写入永不需要管理员）。两种方式互斥，安装任一种都会清掉另一种，避免双启后被单实例互杀。
3. **启动即自检**：每次启动比对「任务是否启用 / 动作路径是否等于当前 exe / 是否带 --autostart / 是否有登录触发器 / 运行级别是否为普通权限」，任一不符就重建；双份登记收敛到配置指定的方式。修复动作全部落日志。
4. **不受系统「启动应用」开关影响**：那是 StartupApproved 对 Run 键/启动文件夹的开关，计划任务不在其管辖内。
5. **开发构建默认不登记**：exe 在 `target\debug` / `target\release` 下时，自检自愈会跳过登记，
   避免测试时把临时路径写进登录项。要拿开发构建当日常用，把 `[autostart] allow_dev_path` 设成 `true`
   （在设置页点一次开关、或跑一次 `--install-autostart` 会自动写上）。

设置页的「开机自启」开关是**真去登记/清理**的，开关下面那行小字显示实际状态
（已生效 / 未生效：计划任务不存在 / 已关闭）—— 只翻配置不装任务的情况会明确标成橙色「未生效」。

自启不上，按这个顺序查：

```text
input-tip-ng --check-autostart   # 计划任务是否存在、启用、路径/参数/触发器是否匹配
input-tip-ng --autostart-run     # 按任务定义立刻启动一次，验证它真能拉起程序
```

`--autostart-run` 和登录触发走的是同一套 exe 与参数，跑通基本就只剩「登录后有没有到 20 秒」这一层了。

## 托盘点了没反应 / 牌子不跟随

这两个症状一起来，通常是常驻进程的 UI 线程被卡住了。先看日志有没有这一行：

```text
UI 线程 3 秒没有推进，疑似卡死（托盘无响应 / 牌子不跟随通常就是这个）
```

有心跳看门狗盯着，卡住和恢复都会写日志（托盘菜单开着的时候不算，那是正常阻塞）。
确认卡死后结束进程再拉起即可：`input-tip-ng --autostart-run`。

成因是「同一线程里持锁 + 跨进程调用泵消息」：`tick()` 里会调 `Shell_NotifyIcon`、UIA 这类接口，
它们会就地派发消息，如果派发进来的托盘回调再去抢同一把锁，就是同一线程二次加锁 ——
永久卡死且 CPU 为 0。11-25 已修：托盘路径完全不碰运行时状态（暂停状态改用原子量），
其余重入改成 `try_lock`（最坏只跳过一拍并留日志）。

### 排障顺序

1. input-tip-ng --check-autostart 看结构化状态（任务/注册表/健康度一次给全）。
2. 看 %LOCALAPPDATA%\input-tip-ng\logs\autostart-*.log，每条修复都带原因。
3. 仍不启动时，用「任务计划程序」打开 input-tip-ng 任务看「上次运行结果」；常见为杀软拦截 exe 首次运行（把 exe 加入白名单，或临时改用 Run 键方式）。
4. 移动过 exe 位置时：任务仍指向旧路径，此时手工运行一次新位置的 exe，自检会把任务改指新路径。

## 目录结构

```
src/
  main.rs        入口：只声明模块，把控制权交给 cli::start()
  app/           常驻外壳：单实例、隐藏窗口、消息循环、每拍编排
    tick.rs        一拍只负责顺序
    decide.rs      采样与判定（前台窗口、名单、IME 状态、caret、指针、落点）
    commit.rs      提交（重画、挪窗口、淡入淡出、收起、动效推进）
    events.rs      Event 派生与广播（TypingStart / TypingStop / StateChanged / ProcChanged）
    reload.rs      配置热加载
    watchdog.rs    心跳看门狗：UI 线程卡住会写日志
  cli/           命令行：run / diag / preview / skins / inject_cmd / autostart_cmd
  config/        配置：ini 解析、主题类型、皮肤包扫描、注入名单、生效值解析
  caret/         光标探测：gti → ia2 → uia → msaa → anchor 逐级降级（全部只读），另有 estimate 推算
  skin/          皮肤：把内容变成一帧像素（chip / dot / image / robot / robot_draw）
  present/       呈现：置顶分层窗口、淡入淡出、交叉淡化、贴图
  ui/            设置窗口，全部自绘：mod（窗口与消息循环）/ action（命中、写配置、动作分发）
                 chrome（窗框、标题栏、导航）/ picker（选程序浮层）/ theme（唯一色源）
                 gfx（全缓存）/ icons / layout / draw / edit / pages
  autostart.rs   开机自启：计划任务 COM / Run 键 / 自检自愈
  baseline.rs    像素基线：渲染快照与逐字节比对
  bot.rs         外部控制：命名管道 \\.\pipe\input-tip-ng-bot
  d2d.rs         D2D/DWrite 公共件：颜色换算、宽字符、工厂创建（两个绘制栈共用）
  icon.rs        应用图标：多尺寸 ICO 生成与内嵌取用
  ime.rs         输入法状态：IMM 优先、WM_IME_CONTROL 兜底、按进程记忆
  inject.rs      注入式光标：远程加载、共享内存、跨位宽
  log.rs         数据目录与日志
  mem.rs         内存归因（--mem-report）
  migrate.rs     旧版 config.ini 迁移
  motion.rs      落点推进：Snap / Spring
  paint.rs       绘制表面：D2D/DWrite 工厂与按尺寸复用的离屏画布
  placement.rs   落点算术与抖动死区
  process.rs     前台进程识别（exe 名与位宽）
  signal.rs      信号与槽（分发阶段不做跨进程调用）
  state.rs       六种输入状态与固定映射
  token.rs       进程身份诊断（AppContainer / 低完整性）
  tray.rs        托盘图标与右键菜单
hook/            注入钩子 DLL（TSF），build.rs 编成 x64 / x86 两份内嵌进 exe
tools/
  build.ps1      构建 + 部署（唯一发布路径，见 docs/build.md）
  probe-settings.ps1  设置页体检：类光标、响应性、整窗重绘耗时
  measure-*.ps1  跟随手感测量（fast / slow / 常规）
  baseline/      像素基线 fixture、示例皮肤包与 golden 快照
  probe32/       32 位注入探针（验证跨位宽链路）
docs/            见下表
PLAN.md          阶段计划、验收矩阵、技术决策、逐轮记录
```

| 文档 | 内容 |
| --- | --- |
| [constraints.md](docs/constraints.md) | 硬约束，改代码前必读 |
| [build.md](docs/build.md) | 构建部署流程与低完整性标签的坑 |
| [config-migration.md](docs/config-migration.md) | 旧版 config.ini 的映射与语义变更 |
| [bot-control.md](docs/bot-control.md) | 机器人外部控制协议 |
| [refactor-2026-12-04.md](docs/refactor-2026-12-04.md) | 解耦 + 设置页重写的施工图与实测数据 |
| [handoff-2026-12-04.md](docs/handoff-2026-12-04.md) | 最近一轮交接：做了什么、验证到哪、还欠什么 |

更早的 handoff（12-02 / 12-01 / 11-26）记录的是各自当时的现场与踩坑，按日期顺着读。

## 与旧版 InputTip 的关系

- 旧版继续保留在原目录，两版**不要同时开机自启**（旧版会全局替换系统光标，且两者都会弹提示）。
- 新版不读旧版数据目录，迁移是显式的：按 [docs/config-migration.md](docs/config-migration.md) 把在用的配置项映射过来。
- 新版只重做老大实际在用的功能（见 PLAN 的实现范围），不做 1:1 复刻。

## 许可证

本项目以 **AGPL-3.0-only** 发布，许可证正文见 [LICENSE](LICENSE)。

产品行为与配置语义参考自 [abgox/InputTip](https://github.com/abgox/InputTip)（同为 AGPL-3.0）；
设置窗口的线性图标来自 [Lucide](https://lucide.dev)（ISC 许可），许可见 [LICENSE-lucide.txt](LICENSE-lucide.txt)。
