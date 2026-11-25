# input-tip-ng

InputTip 的 Rust 重写版。沿用「读当前输入法状态 → 在光标旁给出提示 → 按窗口规则调度」的核心思路，换掉 AutoHotkey 技术栈，针对四个长期痛点重做：**开机自启不可靠、部分应用读不到中/英、设置界面粗糙、高 DPI 与图标渲染差**。

> 当前处于 P0（骨架与自启）阶段，尚未包含状态识别与提示功能。路线与验收标准见 [PLAN.md](PLAN.md)。

## 外观预览

文字牌的真实渲染结果（125% 缩放下 35×31 物理像素，下图放大 8 倍便于看清边缘与字形）：

![CN](docs/images/chip-cn.png) ![EN](docs/images/chip-en.png) ![CAPS](docs/images/chip-caps.png)

用 `input-tip-ng --preview CN` 可以在屏幕上预览一次，配色、字号、圆角都取自 config.ini；
`--preview CN,EN` 会交替刷新，用来核对中英切换的过渡是否顺。

## 为什么重写而不是改旧版

旧版 InputTip 是 AutoHotkey v2 项目（60 个 .ahk、约 1.67 万行、随包带 AHK 运行时）。四个痛点的根因都在技术栈：

| 痛点 | 旧版根因 |
| --- | --- |
| 开机自启反复失效 | 三套机制并存（HKLM Run / 计划任务 / 启动文件夹）：HKLM 需管理员、任务靠 %TEMP% 里的 PowerShell 脚本创建、checkStartup 用字符串精确比较判定，任一处变化就误报；配置还写在 exe 旁边，目录一动全失效 |
| 很多应用读不到中/英 | 只走 ImmGetDefaultIMEWnd + WM_IME_CONTROL 一条路：第三方输入法不回消息、TSF-only 应用没有 IMM 上下文、提权窗口受 UIPI 阻断，只能靠启发式猜 |
| 配置粗糙复杂 | 216 个配置键散在 20 多个独立弹窗里，没有搜索、预设、实时预览 |
| 高 DPI / 图标糊 | 预烘焙固定像素 PNG + 关掉 AHK 自动缩放后手动乘比例，150%/200% 下必然糊、必然错位 |

换成 Rust + 官方 windows 绑定后，自启、DPI、渲染、内存占用都能从机制上解决；唯一不能根治的是「跨进程读 TSF 中/英开关」——这是 Windows 公开 API 的限制，新旧版都只能靠多路探测 + 记忆弥补。

## 当前进度（P0）

- [x] 单文件 exe、零第三方运行时依赖（仅微软官方 windows crate）
- [x] 数据目录改为 %LOCALAPPDATA%\input-tip-ng，绝不写 exe 旁边
- [x] 单实例（Local 互斥体），重复启动直接退出且不报错
- [x] 常驻进程骨架：隐藏窗口 + 消息循环 + 5 分钟心跳日志
- [x] **开机自启**：计划任务（当前用户登录触发、普通权限、不弹 UAC）+ Run 键兜底
- [x] 启动自检自愈：路径漂移、任务被外部禁用、残留双份登记都会自动修复并记日志
- [x] 命令行自检：--check-autostart 输出结构化状态，退出码 0 = 健康
- [x] P1（进行中）：状态识别（多路探测 + 按进程缓存）、caret 定位、光标旁文字牌（Direct2D + DirectWrite，逐像素 alpha、按真实 DPI 排版）、进程白名单、`--probe` / `--preview` 排障命令
- [ ] P1 待办：托盘图标与菜单、旧 config.ini 迁移命令、在老大的日常应用里逐个验证位置与命中率
- [ ] P2：托盘、设置窗口、按窗口规则、状态切换热键
- [ ] P3：打包、签名、开源

## 构建

前置：Rust stable（MSVC 目标）+ Visual Studio Build Tools。

```bash
cargo build --offline      # 本机已缓存依赖时可离线构建
cargo build --release      # 产物体积优先
```

产物：target\debug\input-tip-ng.exe / target\release\input-tip-ng.exe。

## 命令行

```
input-tip-ng                       启动常驻进程
input-tip-ng --autostart           由计划任务/注册表启动时使用（等同无参数）
input-tip-ng --install-autostart   注册开机自启（首选计划任务，失败回退 Run 键）
input-tip-ng --uninstall-autostart 移除全部自启项
input-tip-ng --check-autostart     检查自启状态并自愈（退出码 0 表示健康）
input-tip-ng --exit                通知正在运行的实例退出
input-tip-ng --probe               打印前台进程/状态/caret 探测详情（排障用）
input-tip-ng --migrate <旧配置>    从旧版 InputTip 的 config.ini 迁移文字牌/白名单/运行参数
input-tip-ng --preview [CN|EN|CAPS|US|JP|KR]  在屏幕上预览一次文字牌（可传多个状态交替刷新，如 CN,EN）
input-tip-ng --version / --help
```

## 注入式光标（可选，默认关闭）

Chromium/Electron/Qt 不通过公开 API 暴露文本光标，公开的 UIA/MSAA 在这些程序里拿不到位置。
可选方案：把 `input-tip-hook.dll` 注入目标进程，在它的 UI 线程里读 `GetCaretPos`
（只读，不改目标任何状态），经共享内存回传。

- 构建：`cargo build -p input-tip-hook --release`，把 `target/release/input_tip_hook.dll`
  复制成 `input-tip-hook.dll` 放到主程序同目录
- DLL 名不再写死：程序会挑同目录下**修改时间最新**的 `input-tip-hook*.dll` /
  `input_tip_hook*.dll`。已注入的进程会锁住旧 DLL（Windows 不允许覆盖已加载模块），
  升级时请以新文件名并存，例如 `input-tip-hook-v3.dll`
- 开启：配置里

```ini
[inject]
enabled=true
exes=chrome.exe,Code.exe
```

- **注意**：未签名的 DLL 注入容易被杀软误报，且需要你信任目标进程。默认关闭，
  只在明确列出的程序上启用；不列就完全不注入。
- 通讯协议：宿主发私有消息 `0x8051`（wParam = 序号），DLL 的窗口子类化回调把
  `{seq, left, top, width, height}` 写进共享内存 `Local\input-tip-ng-caret`；
  `width = -1` 表示回调跑到了但目标当前没有光标。

## 跟随模式

提示牌跟随谁由 `[symbol] follow` 决定（按 DPI 缩放）：

| 值 | 行为 |
| --- | --- |
| `caret` | 只跟文本光标；取不到就不显示 |
| `mouse` | 跟随鼠标右下角，偏移由 `mouse_offset_x` / `mouse_offset_y` 控制（默认 12 / 12，按 DPI 缩放） |
| `auto`（默认） | 拿到真实文本光标就跟光标；只有锚点（输入框边缘）或完全取不到时改跟鼠标 |

浏览器与 Electron 应用（Chrome、Edge、Typora、VS Code）默认不打开无障碍树，
UIA 常常只给文本范围不给包围盒；`auto` 在这些程序里会自动退回鼠标跟随，
不会再把牌子钉在输入框右边或窗口左上角。鼠标跟随复用同一套 90ms ease-out 补间。

## 设置窗口

托盘菜单 →「设置…」。四个页面，改完立即生效（常驻进程会热加载配置，不用重启）：

| 页面 | 能调什么 |
| --- | --- |
| 常规 | 开机自启（开关下面是真实状态：计划任务是否真的装了）、静止多久后收起、空闲轮询间隔 |
| 外观 | 内容来源（文字 / 图片）、字号或图片边长、圆角、不透明度、切换过渡时长；「预览提示牌」会在屏幕上显示 3 秒真实效果 |
| 状态 | 中文 / 英文 / 大写锁定 / 美式键盘 / 日文 / 韩文 各自的底色，一排预设色块点一下就换；色板外的颜色仍可在 config.ini 里写 `0xRRGGBB` |
| 跟随 | 跟随方式（自动 / 光标 / 鼠标）、光标右缘间距、鼠标右缘/下缘间距、抖动死区、停留时间 |
| 规则 | 注入式读取光标、直接打开 config.ini、直接打开日志目录 |

两点说明：

- 「预览」调的是真实的 `--preview`，屏幕上看到的就是最终效果，不是窗口里画个近似图。
- 图片模式多出「图片目录」一行：选一个目录，里面按状态名放 `cn.png` / `en.gif` / `caps.png`…
  就会自动用上（也支持直接写 `image.<状态>` 指定单个文件，那个优先）。

## 换成图片 / GIF（皮肤）

默认还是文字牌。要用图片或动图，把 `[symbol] skin` 切成 `image`，再给每个状态配资源：

```ini
[symbol]
skin=image
image_size=24          ; 图片长边（DIP），等比缩放
image.CN=C://Users//me//skin//cn.png
image.EN=C://Users//me//skin//en.gif
```

- 解码走系统自带的 WIC，**不引第三方依赖**：PNG / JPG / ICO / GIF 都能吃；PNG 的 alpha 保留，
  圆角与底色由素材自己决定（图片模式不再铺底盘）。
- GIF 逐帧播放，时长取文件里的 `Delay`，循环；`--preview CN` 可以单独看效果。
- 改了图片不用重启：热加载会清解码缓存。同一文件（路径 + 修改时间 + 目标尺寸）只解码一次。
- 某个状态没配图片就自动退回文字牌 —— 只想换一两个状态也行。
- 自检：`input-tip-ng --face-test <路径>` 打印尺寸、帧数、每帧时长。

内容与呈现是分开的：`face::Face`（文字 / 图片）只产出像素，`symbol` 负责淡入淡出、交叉淡化、
定位与跟随。以后要接别的素材类型，加一个 `Face` 变体即可，动画那套不用动。

## 出现、收起与切换

- 出现：从 0 淡入 130ms；收起：淡出 110ms。
- 状态切换（中↔英等）：新旧两帧**交叉淡化** `[symbol] switch_ms`（默认 90ms）。
  整块牌子的不透明度全程不变，所以不会出现「旧图标先消失、新图标再从零渐显」那种闪一下。
  设成 `0` 就是立即切换，不做任何过渡。
- 只在**外观真的变了**的时候才重排：状态抖动（Chromium 系程序的转换码会几十毫秒地跳）、
  或者仅仅光标挪了位置，都只走补间平移，不重播动画。
- 鼠标跟随有一道**抖动死区** `[symbol] jitter_px`（默认 2 像素）：指针偏离「已认下的目标点」
  超过它才更新落点。人手慢速移动时有 ±1px、几十赫兹的细微颤动，直接跟会让牌子一直微微颤；
  加了死区之后实测指针抖 2px、牌子纹丝不动，而真移动仍然是 1~2px 的连续滑行（不会一格一格跳）。
  设成 `0` 就是完全跟手。
- 配置改了不用重启：常驻进程每 400ms 看一次 `config.ini` 的修改时间，改了就地热加载
  （主题、文字、规则、轮询间隔都换）。设置窗口里拖滑块能立刻在屏幕上看到效果。

## 性能与帧率

跟随动画的刷新率是被三处分别卡住的，现在都处理掉了：

| 环节 | 之前 | 现在 |
| --- | --- | --- |
| 每拍开销 | 每拍都要问 UIA/IA2 找光标，实测平均 ~11ms（Chromium 上单次能到 30ms） | 指针在动时跳过跨进程探测、复用上次结果；`ime` 探测加 50ms 短缓存 → ~0.2ms |
| 节拍来源 | `SetTimer` + `WM_TIMER`，被系统 tick 卡在 15.6ms（约 64Hz） | 消息循环用 `MsgWaitForMultipleObjectsEx` 的超时当节拍器，动画期间 `timeBeginPeriod(1)` |
| 每帧贴图 | 每次建 DIB + 逐像素乘 alpha + `UpdateLayeredWindow` | 只是挪位置时改走 `SetWindowPos`，DWM 直接搬已有表面 |

实测（165Hz 屏，持续快速拖动）：位置更新从 **约 13 次/秒** 提升到 **约 130 次/秒**。
空闲时回落到 `[app] poll_interval_ms`（默认 20ms）；动画停下后再跑 400ms 冷却才降速，
避免节拍在拖动过程中来回切。

- `[app] anim_interval_ms`（默认 6）：动画期间的节拍，调大省电、调小更跟手。
- `caret` 模式的逐拍光标跟踪不受影响：指针停住 150ms 后立刻恢复每拍探测（打字场景照旧）。

## 数据与日志

- 配置：%LOCALAPPDATA%\input-tip-ng\config.ini（UTF-8，INI，可直接手改）
- 日志：%LOCALAPPDATA%\input-tip-ng\logs\{app,autostart}-YYYY-MM-DD.log（单文件超 2MB 滚动）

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
5. **开发构建不登记自启**：路径含 `target\debug` / `target\release` 时只自检不写任务，避免测试把临时路径写进登录项。

### 排障顺序

1. input-tip-ng --check-autostart 看结构化状态（任务/注册表/健康度一次给全）。
2. 看 %LOCALAPPDATA%\input-tip-ng\logs\autostart-*.log，每条修复都带原因。
3. 仍不启动时，用「任务计划程序」打开 input-tip-ng 任务看「上次运行结果」；常见为杀软拦截 exe 首次运行（把 exe 加入白名单，或临时改用 Run 键方式）。
4. 移动过 exe 位置时：任务仍指向旧路径，此时手工运行一次新位置的 exe，自检会把任务改指新路径。

## 目录结构

```
src/
  main.rs        入口与命令行分发
  app.rs         常驻进程外壳（单实例 + 隐藏窗口 + 消息循环）
  autostart.rs   开机自启：计划任务 COM / Run 键 / 自检自愈
  config.rs      INI 配置读写
  log.rs         数据目录与日志
docs/
  constraints.md       硬约束（改代码前必读）
  config-migration.md  旧版 config.ini 到新配置的映射
PLAN.md          阶段计划、验收矩阵、技术决策
```

## 与旧版 InputTip 的关系

- 旧版继续保留在原目录，两版**不要同时开机自启**（旧版会全局替换系统光标，且两者都会弹提示）。
- 新版不读旧版数据目录，迁移是显式的：按 [docs/config-migration.md](docs/config-migration.md) 把在用的配置项映射过来。
- 新版只重做老大实际在用的功能（见 PLAN 的实现范围），不做 1:1 复刻。

## 许可证

AGPL-3.0-only。参考自 abgox/InputTip 的产品行为与配置语义。
