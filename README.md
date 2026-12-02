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
抢 `target/` 的锁）。以前放 `%TEMP%`，但工具会话是低完整性时子构建会在那里 `拒绝访问`，
失败还被静默当成空 DLL 嵌进 exe —— 现在放在 `target/` 下；子构建失败而旧 DLL 还在时会
沿用它并在构建输出里告警，不再写出一个注入全废的 exe。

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
input-tip-ng --preview [CN|EN|CAPS|US|JP|KR]  在屏幕上预览一次提示牌（可传多个状态交替刷新，如 CN,EN）
input-tip-ng --skins               列出皮肤包与当前选择（放一个目录就是注册一个皮肤）
input-tip-ng --baseline <目录>      记录各状态 × 四档 DPI 的像素基线（重构的验收网）
input-tip-ng --baseline-check <目录> 重新渲染并与基线逐字节比对（一致退出 0，否则 1）
input-tip-ng --version / --help
```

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
- **x64 与 x86 目标都支持**：exe 里内嵌两份钩子 DLL（`hook64.dll` / `hook32.dll`），
  按目标位宽释放到数据目录（`input-tip-hook-x64-<哈希>.dll` / `-x86-`）。注入前用
  `IsWow64Process2` 读目标位宽；某份 DLL 没编出来（比如本机没装 i686 目标）时**直接判死**、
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

落点是「皮肤自己的行为」：文字 / 图片 / 圆点用 `motion::Snap`（立刻到位）；
机器人用 `motion::Spring`（有惯性）—— 快速甩动时它会落后最多 180px，停下后再过冲
一点被拉回，看起来是「被甩出去又拽回来」。参数在 `src/skin/robot.rs::motion()`，
不在通用层里，换皮肤不会牵连别的形态。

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

内容与呈现是分开的：`skin`（`chip` / `dot` / `image`）只负责产出「一帧像素」，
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
- 配置改了不用重启：常驻进程每 400ms 看一次 `config.ini` 的修改时间，改了就地热加载
  （主题、文字、规则、轮询间隔都换）。设置窗口里拖滑块能立刻在屏幕上看到效果。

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
  app.rs         常驻外壳：单实例、消息循环、每拍编排（只决定「显示什么」，不决定「怎么画」）
  paint.rs       绘制表面：D2D/DWrite 工厂与按尺寸复用的离屏画布
  skin/          皮肤：把内容变成一帧像素
    chip.rs        纯色圆角块 + 文字
    dot.rs         纯色圆点（圆角拉满）
    image.rs       用户图片 / GIF（WIC 解码）
  present/       呈现：置顶分层窗口、淡入淡出、交叉淡化、贴图
  placement.rs   落点：光标相对位置、鼠标与抖动死区、90ms 补间
  signal.rs      信号与槽：状态/光标广播给订阅者（托盘提示、诊断日志）
  autostart.rs   开机自启：计划任务 COM / Run 键 / 自检自愈
  baseline.rs    像素基线：渲染快照与逐字节比对
  config.rs      INI 配置读写
  log.rs         数据目录与日志
tools/
  baseline/      像素基线的固定配置、皮肤包示例与 golden 快照
  probe32/       32 位注入探针（只开窗等消息，验证跨位宽注入用）
  build.ps1      标准构建与部署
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
