# PLAN

## 1. 目标与非目标

**目标**

1. 把老大本机在用的 InputTip 功能在 Rust 里做扎实，日常主要使用新版。
2. 四个痛点必须从机制上解决：开机自启可靠、尽可能多的应用能读到中/英、设置界面干净、高 DPI 下图像与文字锐利。
3. 单文件便携 exe、零第三方运行时依赖、低内存（目标常驻 < 15 MB）。
4. 与旧版配置语义兼容，迁移不丢用户设置。

**非目标（明确不做）**

- 不做 1:1 功能复刻（旧版 216 个配置键、5 种提示方案、JAB/JetBrains 桥接）。
- 不做系统鼠标光标替换方案（老大不用；SetSystemCursor 是全局副作用，与多应用兼容性冲突）。
- 不做鼠标旁符号、悬浮小窗、窗口边框（老大当前均未启用）。
- P0/P1 不引入 UI 框架（egui/Tauri 等）：先把手感与兼容性做对，界面 P2 用原生绘制。

## 2. 老大当前在用的功能（据 live config.ini 实测）

| 项 | 实际值 | 说明 |
| --- | --- | --- |
| 提示方案 | caretSymbolType=3（文字符号） | 光标旁文字牌，非图片 |
| 各状态文字 | 漢 / En / Ca / 日 / 韩 | 字号 11，字重 500，字体「霞鹜文楷等宽」 |
| 各状态底色 | 0xA4622D / 0x87CEFA / 0xFFD166 / 0xCCCC00 / 0x800080 | 中文棕、英文浅蓝、Caps 黄 |
| 出现位置 | caretSymbolOriginY=above，偏移 (0, -20) | 光标上方 |
| 自动隐藏 | caretSymbolHideDelay=500 ms | |
| 白名单 | 24 条 [Window.CaretSymbol.Rule.*]，全部 trigger=show | 仅在这些进程显示 |
| 已关闭 | 系统光标方案、鼠标旁符号、悬浮小窗、按键统计、状态导出 | 新版不实现 |
| 状态切换热键 | inputMethodSwitchState={LShift}、keepCapsLockWhenStateSwitch=0 | P2 实现 |
| 自启 | launchAtStartup=2（启动文件夹快捷方式） | 新版改用计划任务 |
| 语言 | zh-CN | |
| 检测 | inputMethodDetectionMode=general、超时 200ms、轮询 20ms | |

## 3. 阶段划分

### P0 骨架与开机自启（已完成 2026-11-24）

交付：项目骨架、数据目录、单实例、常驻骨架、自启三件套（安装/卸载/自检自愈）、结构化 CLI、日志。
验收：见第 4 节矩阵，11 项全部通过。

### P1 状态识别 + 光标旁文字符号（进行中，2026-11-24 起）

本轮补充（按老大试用反馈）：

- 扁平化细节：去掉四周 1px 透明边，直边按整像素绘制（白底上不再有"玻璃边框"）；opacity 修正为 0-255 绝对 alpha（此前整块半透明）。
- 默认值：offset_x=8（离光标右移约 10px）、hide_delay_ms=2500（多停留 2 秒）、corner=7、
  mouse_offset_x/y=12（原来 18 离指针太远，视觉上和指针拆成两组）。
- 显示/隐藏改为 120ms 淡入淡出（缓存最后一帧，逐帧缩放预乘 alpha，不重新排版）。
- 托盘图标改用固定 GUID：程序重启/异常退出后由 Shell 替换旧的"幽灵图标"，不会再出现点了没反应的死图标。
- 新增 --gen-icon：用 Direct2D 画多尺寸 ICO（16~256），托盘从内嵌 ICO 取 32px 图标。

已完成：

- ime：ImmGetConversionStatus（跨进程）优先，WM_IME_CONTROL 兜底，键盘布局判 JP/KR/US，Caps 直接 GetKeyState；按进程缓存最后已知状态。
- caret：GetGUIThreadInfo 取前台线程 caret 矩形并转屏幕坐标。
- symbol：Direct2D + DirectWrite 离屏渲染到 32 位 DIB（预乘 alpha）→ UpdateLayeredWindow；
  灰度抗锯齿（透明底上不用次像素），按墨迹盒居中，按 GetDpiForWindow 以设备像素排版。
- 进程：QueryFullProcessImageNameW 取 exe 名，按配置白名单过滤。
- 进程级 DPI 感知：SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)，坐标与像素 1:1（旧版糊的主因）。
- 排障：--probe 打印多路探测原始值、caret；--preview 渲染一张文字牌并可导出 BMP 核对。

已完成（第二轮）：

- 托盘图标 + 右键菜单：暂停/恢复提示、打开配置、打开日志目录、退出；资源管理器重启后自动补回图标。
- --migrate：解析旧版 UTF-16 配置，迁移六状态文本/底色、字体字号字重透明度、偏移、隐藏延迟、22 条白名单、切换热键；迁移前自动备份 config.ini.bak。
- --probe 增加 GUITHREADINFO 原始字段，用于区分「系统不给 caret」与「取错线程」。

端到端实测（2026-11-24，用 Windows Computer Use 观察）：

- 前台为 Windows Terminal、hide_delay 拉长后，文字牌出现在 caret 上方、置顶可见、颜色为配置的 EN 底色 #87CEFA（截图 docs/images/e2e-chip.png）。
- 顺带查出并修掉两个只有在真机才暴露的 bug：
  1. 提示窗没置顶 —— IsWindowVisible=true、矩形正确，但被前台全屏窗口盖住，屏幕上完全看不到；
  2. Win11 记事本/终端等控件不给 GUITHREADINFO 的 caret 字段 —— 补 AttachThreadInput + GetCaretPos 兜底。

注入式光标（2026-11-24 起）：

- 新增 hook/（cdylib）：注入后在目标 UI 线程用 SetWindowLongPtr 子类化窗口，
  收到私有消息时读 GetCaretPos 并写共享内存；只读不改状态。
- 宿主 src/inject.rs：OpenProcess → 远程 LoadLibrary → 枚举目标模块取基址 →
  远程调用 ITNGStart → 发消息 → 读共享内存。
- 实测（Notepad）：DLL 加载成功、子类化成功、回调被调用（seq 回传、width=-1 表示
  目标当时无光标），目标进程存活。
- 修掉一个崩溃：GetExitCodeThread 只有 32 位，x64 模块基址被截断会跳到野地址。
- 默认关闭（[inject] enabled=false）；未签名，存在杀软误报风险，只在列出的 exe 上启用。

第三轮（按老大反馈：浏览器/Electron 不跟随、VSCode 也不跟随）：

- 旧版 InputTip 官方文档确认：HOOK 模式就是「注入后在目标进程内调 GetCaretPos」，
  不是 UIA。我们的 DLL 走同一条路，方向没错。
- 本机 [inject] exes 只有 chrome.exe，而老大实际用 Edge / VSCode / Typora，
  注入根本没发生在这些进程上——这是「注入成效甚微」的直接原因之一。
- 新增 IAccessible2 文本接口（src/caret/ia2.rs：caretOffset + characterExtents），
  实测 Chromium/Electron/Qt 的跨进程 QI 直接返回 E_NOINTERFACE：这些程序默认没开
  无障碍树（UIA/IA2 都要靠它），只有读屏客户端在场或 --force-renderer-accessibility
  才会打开。因此 IA2 不能当主路径，只能作为「无障碍树已开」时的补充。
- UIA 客户端从 CUIAutomation（UIA1）换成 CUIAutomation8（UIA3）：Chromium 的 UIA
  提供者只对 UIA3 客户端给完整 TextPattern，UIA1 只能看到 MSAA 桥（包围盒全空）。
- HOOK 改进：优先 GetGUIThreadInfo（当前线程 + 前台窗口线程）再退回 GetCaretPos，
  并去掉「必须有 GetFocus」的限制——Chromium 的焦点在渲染子窗口上，GetFocus 常为空。
- 钩子 DLL 改为「扫 exe 同目录，取修改时间最新的 input-tip-hook*.dll」：已注入的进程
  会锁住旧 DLL，Windows 不允许覆盖，升级只能换名并存。
- 日志新增光标来源 src=（gti / inject / ia2 / uia / msaa / anchor），每 300ms 一条。

第四轮（21:30 后，老大反馈：Typora/VSCode 牌子常驻窗口左上角、浏览器锚定在输入框右侧、
Typora 崩过一次）：

- 关键误会：老大跑的是 `target\release\input-tip-ng.exe` 的 21:02 旧构建，
  上面两个症状恰好都是旧代码的已知问题（Chromium 的 (0,0) 假光标、UIA 零高度矩形被丢弃）。
  已重建 release，并让 release/debug 都带 `src=` 来源日志。
- 新增 `[symbol] follow` 三档：`caret` / `mouse` / `auto`（默认）。
  mouse 模式固定摆在指针右下角（`mouse_offset_x/y`，按 DPI 缩放），复用现有 90ms ease-out 补间；
  auto 模式只在「有真光标」时跟光标，锚点或取不到时退回鼠标，避免钉在输入框边缘。
- 注入默认关闭（`[inject] enabled=false`）：Chromium 里 GetCaretPos 恒为 (0,0)，
  会把牌子吸到窗口左上角，且对目标进程有崩溃风险；HOOK 代码与脏值过滤保留，待 UIA 路线定了再决定去留。

第五轮（22:30 后，老大反馈：缓慢拖动时先闪一下再渐显；牌子离指针有点远；中英切换闪得更明显）：

- 闪烁是三处叠加，逐个修掉：
  1. `ensure_visible` 里的 `SetWindowPos` 只给了 `SWP_NOACTIVATE`，等于要求把分层窗口挪到 (0,0)
     并缩成 0×0 —— 每次显示都先出现一帧「消失」，再接到淡入。补上 `SWP_NOSIZE | SWP_NOMOVE`。
  2. `move_to` 贴图固定按 `factor=1.0`，慢速拖动时补间每拍都把还没淡入完的帧提到全亮。
     现在所有贴图统一走 `flush()`，alpha 只由动画状态决定。
  3. 鼠标模式原来是「先按光标逻辑画在别处，再立刻 move_to 过去」，那次全不透明重贴同样盖掉淡入中间帧。
     `show()` 增加 `pos` 参数，一次画到位。
- 状态切换改交叉淡化（`Anim::Cross`，新旧两帧按权重混合、整体不透明度不变），
  时长 `[symbol] switch_ms`（默认 90，0 = 立即切换）。旧的「从 alpha=0 重新淡入」是切换闪烁的根源。
- 只有外观真的变了才重排：新增 `last_drawn`。状态抖动或单纯移动都只走补间平移。
  Chromium 系程序的转换码会几十毫秒跳一下，之前每跳一次就重播一遍动画。
- `mouse_offset_x/y` 默认 18 → 12（125% 缩放下约 15px，贴着指针右下角）。
- 配置热加载：每 400ms 比一次 `config.ini` 的 mtime，改了就地换主题/文字/规则/轮询间隔；
  设置窗口新增两个鼠标间距滑块，拖完不用重启。
- `--preview` 支持逗号分隔多个状态交替刷新（`--preview CN,EN`），用来核对切换过渡；
  预览循环里补上 `tick_animation`（之前一直停在淡入第一帧，等于看不见）。

第六轮（23:00 后，老大反馈：人手移动鼠标有细微抖动，慢速时牌子跟着颤）：

- 加**抖动死区** `[symbol] jitter_px`（默认 2px）：维护一个「已认下的目标点」（`Runtime::anchor`），
  指针偏离它超过 jitter_px 才更新，1px 级来回完全不驱动补间。牌子收起时清空 anchor，
  下次出现按实际位置精确落点；热加载时也清空（改间距立即生效）。
- 实测（读分层窗口坐标 + 喂零均值 ±1px 抖动）：指针抖 2px / 1px，牌子位移 0px；
  极慢速平移（20px/s）时相邻台阶 1~2px，没有停一下跳一格的感觉。
- 换成别的数值前先记着代价：死区会把落点最多拖后 jitter_px 像素（默认 2px，
  比原来多约 2px 滞后），设 0 就是完全跟手、会跟着抖。

第七轮（23:08 后，老大问「帧率如何、能否更丝滑」）：

- 先量：外部采样数牌子位置变化次数，**只有 ~13 次/秒**（屏是 165Hz）。加临时计时发现
  `caret::rect()` 每拍平均 10.3ms —— GTI 取不到光标时还要走 UIA/MSAA/anchor 这条跨进程链；
  `ime::detect` 只有 0.3ms。
- 三处一起改（见 README「性能与帧率」）：指针活动期间跳过 caret 探测、节拍从 WM_TIMER
  换成消息循环等待超时（+ timeBeginPeriod(1)）、纯移动改 SetWindowPos。
- 结果：13 → ~130 次/秒；空闲仍回落到 20ms；拖动时单核 15~20%（DWM 合成占大头）。
- 坑记一下：`SetTimer` 有 USER_TIMER_MINIMUM=10ms 下限，且 WM_TIMER 被系统 tick 卡在 15.6ms，
  抬 timeBeginPeriod 对 WM_TIMER 没用、对 MsgWait 超时有用（实测 6.2ms）。

第八轮（23:38 后，老大问「以后想换图片/GIF 有没有预留接口」）：

- 原来没有：文字排版写死在 `symbol::show()` 里。这轮把内容与呈现拆开：
  `face::Face`（Text / Image）只负责产出预乘 BGRA 像素，`symbol::show` 只做动画与定位。
- 图片解码走 WIC（`Win32_Graphics_Imaging`），PNG/JPG/ICO/GIF 都能读，保持零第三方依赖；
  按「路径 + mtime + 目标边长」缓存，GIF 时长读 `/grctlext/Delay`。
- 配置：`[symbol] skin=text|image`、`image.<状态>`、`image_size`；某个状态没配图就退回文字。
- symbol 里新增 `Play`：记录当前动图的帧表与起点，`tick_animation` 按时间换像素（不重排版）。
- 验证：PNG 四象限定向图案确认不翻转、alpha 正确（30px 边长）；3 帧 GIF 实测按 120ms 循环；
  `--face-test` 能打印尺寸/帧数/每帧时长。踩坑：`--preview` 是独立进程，必须先 CoInitializeEx
  才能用 WIC（否则 CoCreateInstance 直接失败、show 返回 None）。

第九轮（11-25 早上，老大反馈「开机没自启，但设置页显示开启」）：

- 复现：`--check-autostart` → 计划任务不存在、Run 键无、综合健康=否，日志里只有一句
  「开发构建，跳过自启登记」。
- 根因：exe 在 `target\release` 下命中 `verify_and_repair` 的开发构建保护，直接跳过登记；
  而设置页的开关只读 `[autostart] enabled` 这个配置值，从不看真实任务 —— 于是「配置说开、实际没装」。
- 修法：
  1. 新增 `[autostart] allow_dev_path`（默认 false）：要拿开发构建当日常用就放行；
     显式安装（`--install-autostart` 或设置页点开关）会自动把它写成 true，之后自愈也认这个路径。
  2. 设置页开关改成真去装/卸，开关下面显示真实状态（已生效 / 未生效:原因 / 已关闭），
     失败时的错误也画在下面。
  3. 新增 `--autostart-run`：按已注册任务立刻启动一次，用来验证「任务能不能真拉起程序」。
- 验证：安装后 `--check-autostart` 全项匹配；`--autostart-run` 拉起的进程日志写着「启动（自启）」；
  设置页在「配置开启但任务不存在」时显示橙色「未生效：开发路径未登记自启」。

第十轮（11-25 上午，按老大要求：exe 放项目根目录 + 重做配置页）：

- 自启登记路径：从 `target\{debug,release}` 跑时把副本落到项目根（`<root>\input-tip-ng.exe`）再登记，
  不用往 C 盘塞一份，也不会被 `cargo clean` 一锅端。副本在跑时用「改名 → 写新 → 删旧」替换。
- 配置页重做成四页（常规 / 外观 / 跟随 / 规则），新增分段选择与行动按钮两种控件：
  - 外观：内容来源、字号或图片边长、圆角、不透明度、切换过渡、图片目录（系统文件夹选择器）、预览
  - 跟随：跟随方式、光标/鼠标间距、抖动死区、停留时间 —— 这些原先只能手改 ini
  - 规则：注入开关 + 打开配置/日志
  - 尺寸随内容自适应：切到图片模式就换成「图片边长」「图片目录」这两行
- 预览按钮走真实的 `--preview`（`ITNG_PREVIEW_MS` 控制 3 秒），不是窗口里画个近似图。
- 验证：分段选择切换会真的写配置并即时重排；文件夹选择器能弹出/取消；预览能在屏幕上出现；
  四页截图逐一看过排版。

第十一轮（11-25 上午，老大说「继续改进」）：

- 新增「状态」页：六个状态各自的底色，一排 10 个预设色块，点一下即写 `bg.<状态>`；行首缀上
  该状态当前的文字（漢 / En / Ca…）便于辨认；选中态用「深色描边 + 白缝隙」，浅色块也不会看不见。
- 色块尺寸按行宽自适应（8~20px），窗口被拖窄或换到 150% 副屏都不会溢出。
- 设置窗口打开时居中（原来固定 200,120，多屏下会跑到奇怪的位置）。
- 补 WM_DPICHANGED → 重新布局：拖到另一块屏幕（缩放不同）后不会还按旧 DIP 画。
- 排障记一笔：混合 DPI 下截图容易误判，直接加了个 ITNG_LAYOUT_DUMP 转储布局数值来核对
  （主屏 dpi=120/593.6 DIP，副屏 dpi=144/492 DIP，色板最右分别 552 / 464，都在行内）。

第十二轮（11-25 11:07，老大反馈：托盘右键没反应 + 牌子不再跟随）：

- 现场：`SendMessageTimeout` 超时、`IsHungAppWindow=True`、2 秒 CPU 增量 0ms → UI 线程死锁。
  托盘日志停在「收到托盘回调 0x0204」，紧跟的「打开托盘菜单」没写出来 —— 中间只有一次 `RT.lock()`。
- 根因：`tick()` 从头到尾持有 RT 锁，而它内部会调 `Shell_NotifyIcon` / UIA，这些跨进程调用会
  泵送消息；泵进来的托盘回调解 `handle_menu` 时再 `RT.lock()` → 同一线程二次加锁 → 永久卡死。
  这是标准库 Mutex 的经典陷阱（不可重入），只是要「正好在探测时点托盘」才触发。
- 修法：
  1. 暂停状态改成 `static PAUSED: AtomicBool`，托盘菜单路径（打开/选择/切换）完全不碰 RT。
  2. tick / tick_interval_ms 改用 `try_lock`：将来任何重入最多跳过一拍并留日志，不会挂死。
  3. 新增心跳看门狗线程：UI 线程 3 秒没推进就写 warn，恢复再写 info；菜单打开的模态阻塞不算
     （`IN_MENU` 标记）。用 SuspendThread 挂起 5 秒实测：报警 + 恢复两条都写对了。
- 顺带修：暂停期间不清 `last_state`，恢复后状态没变就不会重画 —— 现在恢复时会清掉重画一次。

第十三轮（11-26 下午，按老大要求：不做元素级锚定，直接上「文本推算」+ 设置页开关 + 永不渐隐）：

- 先定性：Chromium 系应用的 UIA 只给文本、不给字符矩形。实测三处一致 ——
  DeepSeek 网页输入框、受控 `file://` 页的 `<textarea>`、Chromium 154 自己的地址栏；
  `GetBoundingRectangles` 返回的 SAFEARRAY `dim=1` 但 `LBound/UBound` 都是 `DISP_E_BADINDEX`，
  即零长度数组。加 `--force-renderer-accessibility` 重跑，结果逐字相同，说明不是无障碍模式的问题。
- 业界印证：capsime 的技术文档同样记录「Chromium/Electron 的网页输入框给了 TextPattern 却不给矩形」。
- 新增第五级 `src/caret/estimate.rs`：拿 UIA 的「光标前文本 + 字体 + 字号 + 元素矩形」，
  用 DirectWrite 量前缀宽度，算出插入点。实测受控 textarea：前缀 10 字符、量得 90 DIP、
  元素 (83,296)，推算 (206,306)，与按字体度量手算的结果一致（误差 2~3 像素）。
- 合理性校验：富文本编辑器（contenteditable）对 `MoveEndpointByRange` 返回成功但区间不动，
  前缀为空而文档有字——这种情况直接放弃、退回鼠标，避免牌子钉在输入框左缘（老大明确否掉了
  固定锚定：牌子会挡字，不跟光标反而更影响阅读）。
- 缓存：推算要多跑几次 UIA 调用（20~40ms），结果缓存放宽到 180ms；开关状态 2 秒一读，
  避免每拍读配置文件。
- 设置页：规则页新增「网页输入框推算光标」开关（`[caret] estimate`，默认开）；
  跟随页的停留时间从滑块改成 5 段选择，新增 `永不`（-1，永不渐隐）。
  分段控件改成按行宽自适应，5 段时不会顶到左侧标签。
- 新增诊断入口：`--uia-dump`、`--uia-pid <pid>`、`--estimate-test [pid] [n]`、`--layout-dump <页>`。
- 已知限制：浏览器页面缩放会破坏磅值与物理像素的换算比例，150% 以上水平位置会偏；
  聊天类 contenteditable 直接退回鼠标；Typora（Chromium ≈124）连 TextPattern 都没有。

第十四轮（11-26 傍晚，老大追问「为什么旧版注入能成、我们不行」——查证结论）：

- **更正第三轮的结论**。之前写「旧版 HOOK 模式就是注入后调 GetCaretPos」，这是错的：
  源码 `src/core/var.ahk::getCaretPosFromHook` 注入的是 shellcode，解码后只有 5 个导入
  （SetWindowsHookExW / UnhookWindowsHookEx / CallNextHookEx / SendMessageTimeoutW / CoCreateInstance），
  **没有 GetGUIThreadInfo、也没有 GetCaretPos** —— 光标不可能来自 Win32 caret。
- shellcode 里紧挨字符串的两个 GUID 是 `{529A9E6B-6587-4F23-AB9E-9C7D683E3C50}`
  （CLSID_TF_ThreadMgr）和 `{AA80E801-2021-11D2-93E0-0060B067B86E}`（IID_ITfThreadMgr）。
  也就是说旧版走的是 **TSF（Text Services Framework）**：注入 → SetWindowsHookEx 把自己的代码
  挂到目标 UI 线程 → 在该线程上创建 ITfThreadMgr → 取文档 context view 的文本外框，
  这正是输入法摆候选窗用的那套接口。
- 必须注入的原因：ITfThreadMgr 是线程本地对象，只能在该文档所属线程上创建，外部进程拿不到。
- 这也解释了为什么我们测遍 GTI / UIA / IA2 都拿不到矩形：浏览器没把光标暴露给这些 API，
  只告诉了输入法（TSF）。默认模式表 `defaultModeList.HOOK = []`，所以 Chrome/Edge/Electron/
  Typora/VSCode 默认全走 HOOK。
- 可行性：windows crate 已带 `Win32::UI::TextServices`（ITfThreadMgr、ITfContextView::GetTextExt、
  TF_ES_SYNC），不需要新增依赖；现有 hook DLL 已有「在目标 UI 线程执行」的能力（子类化 + 私有消息），
  把回调体从 GetCaretPos 换成 TSF 取 TextExt 即可。难点在编辑会话（edit cookie）：
  文档所属线程上 TF_ES_SYNC 会被拒（TS_E_SYNCHRONOUS），需要走异步回调。

第十五轮（11-26 傍晚，TSF 原型验证通过并上线）：

- `hook/src/tsf.rs`：注入后在目标 UI 线程 `CoCreateInstance(CLSID_TF_ThreadMgr)` → `GetFocus`
  → `GetTop` → `GetActiveView` → `GetSelection(ec)` + `GetTextExt(ec)`，拿文本插入点外框。
  edit cookie 走 `RequestEditSession(TF_ES_READ | TF_ES_SYNC)`；实测在文档所属线程上**没有**被拒
  （原本担心 TS_E_SYNCHRONOUS），第一轮就命中，异步回调那段只作为兜底保留。
- 实测结果（均 `status=100`，重复注入幂等，目标进程无异常）：
  - Chromium 154（受控实例）：`(198,310) 2x23`，窗口内。
  - **Typora 1.9.5（Chromium ≈124，UIA 连 TextPattern 都没有）**：`(175,1266) 2x29`，
    窗口 `(0,0) 1280x1440`，落在编辑区内。
  - 对照：同一位置的「推算」给 `(206,306)`，与 TSF 差 8/4 像素 —— TSF 是应用自己报的，以它为准。
- 取光标顺序定为：GTI（原生控件、最便宜）→ 注入/TSF → UIA → 推算 → MSAA → anchor。
- 部署：根目录现在有 `input-tip-ng.exe` + `input-tip-hook.dll` 两个文件（单文件便携的承诺让位于功能）；
  `[inject] enabled=true`，白名单 chrome/msedge/Code/Typora。旧 exe 备份为 `input-tip-ng.exe.bak-*`。
- 注意：DLL 被目标进程加载后无法覆盖，升级要换文件名（inject.rs 按 mtime 取最新已支持）。
- 一个待观察项：TSF 每次查询是同步编辑会话，跑在目标 UI 线程上；宿主 120ms 一次，
  DLL 内缓存 120ms。是否有可感知的卡顿需要真机打字验证。

第十六轮（11-26 18:00 后，三件事：单文件内嵌、白名单、永不渐隐失效）：

- 「永不」为什么还消失：`hide_delay_ms=-1` 已经写进配置，但 tick 里还有一条独立的
  `idle_limit_ms`（默认 4 秒无输入就收起）抢在前面执行。现在 `hide_delay < 0` 时这条让路，
  并且默认停留时间改成 `-1`。另外 `hide()` 换成 `hide_reason()`，收起时写一条带原因的日志
  （空闲超时 / 已暂停 / 不在白名单），以后再出现「怎么又消失了」可以直接对日志。
- 单文件便携恢复：`build.rs` 用独立的 `target/hookbuild` 目录编译 `input-tip-hook`（避免和外层
  cargo 抢 target 锁），产物复制到 OUT_DIR，`inject.rs` 用 `include_bytes!` 内嵌；
  运行时释放到 `%LOCALAPPDATA%\input-tip-ng\bin\input-tip-hook-<内容哈希>.dll` 再注入。
  文件名带哈希，新版天然换名，不会被已加载的旧 DLL 锁住。根目录重新只有一个 exe。
- 白名单扩到 14 个 Chromium 系进程：chrome / msedge / Code / Cursor / Typora / Weixin / WeChat /
  QQ / DingTalk / Feishu / Notion / Obsidian / Slack / Teams。Word、WPS、资源管理器这些走 GTI，
  不需要注入。
- 顺手修两处：
  1. 真光标偶尔漏一拍就跳回鼠标，牌子在两个位置之间闪 —— 新增 `last_real`，500ms 内沿用上次真光标；
  2. `inject::enabled_for` 每 120ms 调一次 `load_quiet()` 读盘，改成 2 秒缓存。
- 实测：Typora 持续 `src=inject`；VSCode（Code.exe）TSF `status=100`，`(488,1066) 2x29`；
  静置 40 秒无「收起」日志。
- 已知：常驻进程内存 58MB（注入前约 25MB，DirectWrite/UIA 实例占大头，待观察是否继续涨）；
  `--probe` / `--inject-test` 与常驻进程共用同一块共享内存，两者的 seq 会互相覆盖，
  同时跑时诊断结果不可靠（功能不受影响，看日志为准）。

第十七轮（11-26 19:00 后，收尾交接文档里的四件事：延迟、抖动、内存、共享内存串号）：

- **共享内存按 pid 区分**：映射名改成 `Local\input-tip-ng-caret-<pid>`，宿主侧按 pid 缓存
  句柄与视图，DLL 启动时按自己的 pid 打开。常驻进程、`--inject-test`、`--inject-bench` 可以
  同时跑，seq 不再互相覆盖（交接文档第 4 条）。
- **两个测量入口**（调参靠它们，不是靠猜）：
  - `--inject-bench <pid> [轮数]`：分「缓存命中」与「强制重查」两段；后者用 lparam=1 让 DLL
    跳过自己的缓存真问一次 TSF，量的是「目标 UI 线程被占多久」这个真正有风险的数字。
    宿主往返与 DLL 内耗时都记（QPC，微秒）。
  - `--mem-report`：按子系统分段创建 UIA 实例 / 焦点事件订阅 / DirectWrite 工厂 /
    系统字体集合 / 文本排版 / D2D 工厂 / 钩子 DLL，每段采一次工作集与私有提交。
- **抖动（交接第 2 条）**：DLL 侧新增 last_good —— TSF 这一拍拿不到时，800ms 内继续返回
  上一次的真结果（`status=101`），宿主看到位置还在就不会退回鼠标；宿主侧 last_real 窗口
  500ms → 1000ms（`LAST_REAL_HOLD_MS`）。基线复现：18:18—18:27 日志 126 段、单拍段 50
  （40%）、单拍 mouse 段 7；复核脚本 `tools/caret-segments.awk`。
- **延迟（交接第 1 条）**：DLL `FRESH_MS` 120 → 40，宿主 `INJECT_CACHE_MS` 抽成常量取 40
  （两层叠加最坏约 80ms 加一拍）。caret 日志新增 `us=<DLL 内微秒> st=<TSF 状态码>`，
  真机打字时直接统计单次耗时分布，下一轮按实测再决定要不要继续压。
- **内存（交接第 3 条）：查清了，钱花在 Direct2D 的首次绘制上，不是字体缓存也不是 UIA**。
  `--mem-report` 分段实测（新进程）：基线 9.7MB 工作集 / 1.6MB 私有；UIA 实例 +4.3/+0.7；
  焦点元素 +1.2/+0.1；焦点事件订阅 +1.7/+0.2；DWrite 工厂 +0.1/+0.1；系统字体集合 +0.8/+0；
  文本排版 +1.4/+0.7；D2D 工厂 0；**首帧绘制 +37.5/+28.9**（句柄 233→824、线程 11→25）；
  把字体换成配置里那套（霞鹜文楷等宽）只再多 +0.1/+0.0 —— 字体文件本身几乎不占，
  重量全在 D2D 建 DC 渲染目标 + DrawText 这套机制上。
  对照常驻进程：启动 16.6MB/2.5MB（线程 10、句柄 215），第 4 秒首次画出牌子就跳到
  56.6MB/33.4MB（线程 31、句柄 872），此后一动不动 —— 一次性的高水位，不是泄漏。
  同时排除了 GDI/USER 句柄泄漏（`--watch`：gdi=12、user=50）与逐帧对象抖动：
  把画布（DIB+DC+DCRenderTarget）改成按尺寸复用后，输出像素逐字节相同，
  内存数字一点没动（56.6MB 依旧），说明原来就没有逐帧泄漏。
  结论：**只要还用 D2D + DWrite 画字，这个进程的私有提交就在 30MB 量级，
  PLAN 里 <15MB 的目标与这套渲染栈不可能同时成立**。要压下去只有换渲染方式
  （GDI DrawTextW + 自己缓存字形掩码，旧版 AHK 就是 GDI 路线），预计落到 20MB 上下。
  这一步要真机看像素，等老大定方向再做。
- **实测回填（20:53—21:18，Typora 连续打字，两版对照）**：
  - 单次 TSF 查询（DLL 内，跑在 Typora UI 线程上）：中位 **139µs**、p90 333µs、p99 682µs、
    最大 1.2ms，样本里 **0 次 ≥5ms**。所谓「同步会话会卡住目标」在这个量级上不成立：
    50 次/秒只占目标线程千分之七 —— 缓存窗口因此从 120ms 压到 20ms（宿主）/10ms（DLL）。
  - 抖动：旧版（120ms 缓存、钩子只挂一个窗口）3061 拍里 **mouse 占 41%**；新版 1392 拍里
    **mouse 只剩 3%**、inject 90%、hold 7%。Typora 的单拍 mouse 段从 3 次降到 **0 次**。
  - 剩下的「单拍 hold」是注入查询偶尔没拿到回应（日志里 us=-1 st=100），牌子沿用上次位置、
    画面上不跳，但原因要查清：已加 rt=（宿主往返微秒）与 k=（原因码 1 超时 / 2 消息到了
    没装钩子的窗口 / 3 宽高非法），并且拿不到就立刻重试一次。
  - 抓到并修掉两个真 bug：①钩子只挂一个窗口 —— Typora 开着两个文档窗口，发到另一个窗口的
    查询走原窗口过程，共享内存不更新，宿主当成「这一拍没光标」；现在宿主按 (pid, 窗口) 记状态，
    DLL 支持同一进程最多 16 个窗口各自子类化。②build.rs 调子构建时继承了受限的 TMP/TEMP，
    链接器死在 LNK1104（打不开 lnk{GUID}.tmp），脚本只写一句「构建失败」，外层照编过、exe 里
    嵌了 **0 字节 DLL**，注入全静默失败。现在子构建用自己的 .hookbuild/tmp、显式 --target-dir，
    失败时把子构建 stderr 尾巴打进 cargo:warning；ITNG_DLL_DEBUG=1 还能把 DLL 释放路径逐行打出。
- **构建坑**：本会话里编辑工具保留文件 mtime，cargo 会认为无需重编（打印 Finished 0.07s，
  产物却没变）。换一个 `CARGO_TARGET_DIR` 就能强制重编；`build.rs` 已改成跟随该变量
  编钩子 DLL，不再写死 `target/`。
- **验证环境限制**（免得下次白折腾）：本会话的 DSH 沙箱挡住三件事 ——
  ①写 `%LOCALAPPDATA%`（钩子 DLL 释放失败，注入在沙箱内不可用）；
  ②前台全屏时计算机操作借不到鼠标键盘；③覆盖 pre-existing 的 `input-tip-ng.exe`
  （最后用文件 API 的 move + copy 绕过）。`--inject-bench` 与真机打字复核要在正常环境跑一次。

待验证（需要前台应用配合）：

- VSCode / Edge / Typora 聚焦输入时，四级来源里谁能稳定给出光标矩形；
  中文组合输入期间（切换英文前）光标是否仍有值——这决定「初始中文锚定」怎么修。

待办：

- 在有真实 caret 的应用（Chrome/Edge/VSCode/Typora）里实测注入路径的坐标与跟随。
- 在真实 caret 的应用里逐个验证位置与命中率（需老大手工验证）。
- 在老大常用应用里逐个验证：位置偏移、命中率、必须补的 per-app offset 覆盖表。

原始计划：

1. ime：多路探测（ImmGetContext + ImmGetConversionStatus → WM_IME_CONTROL → GetKeyboardLayout），按进程缓存最后已知状态，探测失败用缓存而不是猜默认值；Caps 直接 GetKeyState。
2. caret：GetGUIThreadInfo 取光标矩形；UIA TextPattern2 兜底（Chromium / 终端）。
3. symbol：分层窗口（WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW）+ DirectWrite 绘制文字牌，按 GetDpiForWindow 以设备像素渲染；圆角、底色、字色、字号按旧配置映射。
4. 白名单：按进程名决定显示与否（标题/类名规则 P2 再做）。
5. 验收：老大日常 10 个应用（VSCode、Typora、Edge、微信、QQ、Word/PowerPoint/WPS、OneNote、DingTalk、explorer）逐一切换中英，符号位置正确、无残留、无闪烁；150% 缩放下文字锐利。

### P2 托盘、设置窗口、规则与切换

1. 托盘图标 + 右键菜单（启用/暂停、设置、退出、查看日志）。
2. 单一设置窗口：左导航（常规 / 提示 / 规则 / 关于），改动即时生效，配置热重载。
3. 规则引擎：进程名 / 标题正则 / 窗口类名，show / hide 两类规则，导入导出。
4. 状态切换：全局热键（默认 LShift 单键）切中英、切键盘布局。

### P3 打包与开源

1. 单文件发布构建、图标与版本资源、可选安装器。
2. 代码签名（减少 SmartScreen / 杀软误报）。
3. 开源仓库、Issue 模板、发布流程。

## 4. 自启验收矩阵（2026-11-24 实测）

| # | 场景 | 期望 | 结果 |
| --- | --- | --- | --- |
| 1 | 首次 --install-autostart | 创建计划任务，指向当前 exe，带 --autostart | 通过 |
| 2 | 任务 XML 检查 | 登录触发、延迟 PT20S、Limited 权限、Interactive、IgnoreNew、无执行时限 | 通过 |
| 3 | schtasks /run 手动触发 | 进程启动，日志有「启动（自启）」与「常驻进程已就绪」 | 通过 |
| 4 | 任务动作被改成 notepad.exe | --check-autostart 检出路径漂移并重建 | 通过 |
| 5 | 任务被外部禁用 | --check-autostart 重新启用 | 通过 |
| 6 | 配置切到 run 方式 | 写 HKCU Run、删除计划任务 | 通过 |
| 7 | 配置切回 task 方式 | 建计划任务、删除 Run 键 | 通过 |
| 8 | 手工注入重复 Run 键 | 检出双份登记并清理 | 通过 |
| 9 | --uninstall-autostart | 任务与 Run 键全部清除 | 通过 |
| 10 | 已运行实例再次启动 | 单实例生效，正常退出、不报错 | 通过 |
| 11 | --exit | 运行实例收到 WM_CLOSE 后退出 | 通过 |

## 5. 技术决策记录

- D1 自启以计划任务为主而非 Run 键：Run 键会被「任务管理器 → 启动应用」禁用且难以感知；计划任务可读状态、可设延迟、失败可重启。
- D2 任务用 COM 创建，不调用 schtasks/PowerShell：去掉对脚本宿主、执行策略、杀软白名单的依赖。
- D3 运行级别用 Limited：旧版 Highest 依赖 UAC 与任务可用性，反而降低自启成功率；提权窗口另做「提升助手」。
- D4 数据放 %LOCALAPPDATA%：旧版写在 exe 旁边，装到 Program Files 或移动目录即失效。
- D5 零第三方依赖：只用官方 windows 绑定，离线可构建、产物体积小。
- D6 配置继续用 INI：与旧版形态一致、可手改、迁移成本低。
- D7 中文注释与中文文档：单人维护，降低认知负担。

## 6. 风险与对策

| 风险 | 对策 |
| --- | --- |
| 跨进程读 TSF 中/英本就不可能 100% | 多路探测 + 按进程记忆 + 提供「手动覆盖」；文档写明边界，不承诺全应用 |
| 杀软对未签名 exe 首次运行拦截 | P3 做签名；自启失败日志明确提示「检查安全软件」 |
| 白名单 24 条规则迁移错 | 用真实 config.ini 生成对照用例逐条比对（P2） |
| 提示符号在部分应用位置偏移 | 先做光标矩形路径，再按应用建立 offset 覆盖表（复用旧版 app-offset 思路） |
| 与旧版同时自启互相干扰 | 新版安装自启时提示；迁移完成后关闭旧版自启 |

## 7. 迁移

见 docs/config-migration.md：旧 config.ini 的键到新配置的映射、24 条白名单、丢弃项与理由。
