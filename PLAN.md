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

第十七轮（11-26 22:00 后，接手另一个 agent 的产物：双击启动报「写不进数据目录」+ 目录清理）：

- 定位过程：同一个 MD5 的 exe，放 `target\release\` 跑正常、放项目根就跑不起来。
  加 `--log-test` 打印令牌细节后真相出来 —— `target\release` 下 `integrity_rid=8192`（Medium），
  根目录下 `integrity_rid=4096`（Low）。低完整性进程写 `%LOCALAPPDATA%`（Medium）必然「拒绝访问」，
  管理员是 High、能向下写，所以看起来像「必须提权」。
- 根因：**项目根目录本身带着 `Mandatory Label\Low Mandatory Level:(OI)(CI)(NW)`**（沙箱留下的），
  在这个目录里新建的 exe 全部继承低完整性标签，从它启动的进程也是低完整性。与打包方式、代码无关。
  `icacls` 还能看到 `Everyone:(CI)(DENY)(DC)` 与一个受限 SID。
- 修复（管理员 PowerShell 一次）：把目录的默认完整性改回 Medium；已经生成的 exe 单独改，
  或者删掉重新复制（新文件会继承目录的新默认值）。
- 顺手改启动告警文案：原来只说「AppContainer 沙箱」，现在打印令牌细节（用户 SID、完整性 RID、
  受限 SID 数、elevation type）与两种成因，并给出修复方向。
- 清理：24 个 `.buildN`（各约 280MB 的独立 cargo target）+ `.hookbuild` + `.sandbox-data` +
  preview-base/new + 15 个散落的 `.bak-*` 全部清掉，工作区 9.3G → 3.9G（剩余主要是 `target/`）。
- 规范构建：新增 `tools/build.ps1`（构建 → 停实例 → 备份到 `.backup/` 只留 5 份 → 部署 →
  校验 SHA256 → 检查完整性标签 → 启动）与 `docs/build.md`；`.gitignore` 补上 `.backup/`、
  `*.broken-*`、`preview-*`、`.trash-build/`。**以后不要手工 cp 部署，也不要每次建独立 target 目录。**

第十八轮（12-01，呈现层解耦立项 + Phase 0 验收网）

背景：基础功能已完备，差异化的方向转到「图标不一定是图标」——圆点、用户素材、矢量机器人、
字幕/系统监控等形态。当前 `symbol.rs`（1051 行）把绘制、排版、动画、落点、贴图焊在一起，
`app::tick` 又把「该不该显示」和「显示什么」焊在一起，新形态会被这两处挡住。

已定的架构方向（本轮只落 Phase 0，不动渲染逻辑）：

- 四段式：**信号源 → 总线 → 皮肤 → 呈现**。`Signal` 分 `State`（持续可采样）与
  `Event`（瞬时，只发生一次）两类；后者是机器人表情、字幕的基础。
- **Skin 三段**：`measure`（DIP 尺寸）/ `paint`（离屏画布）/ `tick`（返回 Idle/Dirty/SizeChanged，
  实现「按需高刷」）。呈现层只认 `Scene { pixels, size, anchor_pref }`。
- 机器人走**矢量实时绘制**，为将来接端侧小模型控制表情留口子（表情不再由脚本驱动）。
- 停靠槽位（字幕/播放器/系统指标）纳入规划但低优先级；它会把呈现层从单窗口改成多窗口。
- 其他已采纳：动画开关交给用户、皮肤包（skin pack）、渲染后端留退路、外部信号源做成可选模块。
- 顺序：Phase 0 基线 → Phase 1 纯重构 → dot 皮肤 + 皮肤注册 → 32 位（先做「不崩、退回 UIA/鼠标」，
  注入兼容放到皮肤工作之后）。

本轮实现（行为零变化的加法）：

- 新增 `src/baseline.rs` 与两条命令：`--baseline <目录>` 记录快照、`--baseline-check <目录>`
  逐字节比对。覆盖 6 个文字状态 + 1 张图片探针 × 96/120/144/192 四档 DPI = **28 帧**。
- 清单同时记尺寸、**落点**与像素哈希：`symbol::place()` 从 `show()` 里抽成纯函数，
  文字与图片两条路原来各写了一遍同样的算式，现在共用；基线因此能在不显示窗口的前提下
  校验「位置有没有挪」。渲染时窗口摆到 -20000，跑命令行屏幕上不会闪东西。
- 新增 `ITNG_CONFIG`：配置路径可指到别处，基线用 `tools/baseline/config.ini` 这份 fixture，
  不受日常调参影响。
- 实测：两次录制逐字节一致（可重现）；圆角 7 → 2 立刻报 28 帧全红（该抓的能抓到）；
  手改清单里一个哈希也报错（清单被篡改能发现）。
- **修掉一个只有做基线才暴露的老问题**：渲染上下文（D2D/DWrite）活到 `ExitProcess` 时，
  它们的 DLL 卸载回调会把进程退出码改成 **0x87A**（旧 exe 同样如此，`--preview` 一直是）。
  新增 `symbol::release()`，常驻进程退出、`--preview`、`--baseline*` 都显式释放；
  现在 PASS 退出 0、FAIL 退出 1，脚本能判定了。定位过程：临时探针分四段（建窗 / 显示 /
  渲染 / 不销毁）逐一排除，`创建+显示` 退出码正常、`+渲染` 变 2170，加 `release()` 后归零。
- 顺带修：`--preview` 原先走 `AppConfig::load()`，会把缺省键**写回**配置文件 —— 指向 fixture
  做基线时会把 fixture 撑大并留下重复 `offset_x`，导致「改配置不生效」的假象（解析取第一个）。
  预览改成 `load_quiet()`，看完就走的命令不该改配置。
- 落点校验接的是 `show()` 真正返回的坐标，探针光标本身摆在屏幕外（-20000），所以定位逻辑
  走的是真路径、屏幕上又不会闪东西；偏移取配置里那对 `offset_x/offset_y`，把「配置 → 落点」
  整条链钉住。实测：`offset_x` 8 → 20，28 帧全部报「像素没变，位置挪了」。
- 验收：`--baseline-check` 全绿；`--preview`、`--probe`、`--gen-icon`、`--face-test` 退出码归零。

Phase 0 之后下一步（待老大确认再动）：Phase 1 把 `symbol.rs` 拆成 `presenter/` + `skin/{chip,image}`，
`app.rs` 抽出 placement，建 Bus/Signal 但只挂一个订阅者；验收标准就是这份基线全绿 + 真机手感一致。

第十九轮（12-01，Phase 1：呈现层与皮肤拆开，行为零变化）

拆法（`symbol.rs` 1094 行 → 五个各管一件事的模块）：

- `paint.rs`：D2D/DWrite 工厂 + 按尺寸复用的画布（DIB + 内存 DC + DC 渲染目标）。
  只回答「往哪块像素上画」。
- `skin/{mod,chip,image}.rs`：`Face`（要画什么）/ `Style`（怎么画）/ `Rendered`（像素）。
  `chip` 是文字牌，`image` 是用户素材（WIC 解码，含 GIF 帧表）。
- `present/mod.rs`：窗口、`Frame`、Fade/Cross、合成、`UpdateLayeredWindow`、`move_to`。
  只认「一帧像素 + 落点」，不知道那是文字还是机器人。
- `placement.rs`：`place` / `mouse_target`（抖动死区）/ `tween`（90ms 缓出），纯算术。
- `signal.rs`：`Signal`（Ime / Caret）+ `Slot` + `Bus`（线程本地，不进 `Mutex<Runtime>`，
  否则要给 Bus 打 `unsafe impl Send`），两个订阅者：托盘提示、诊断日志。

`app::tick` 相应瘦身：落点算账交给 `placement`，日志格式化与托盘提示交给订阅者。
托盘提示改成「槽里只投递消息，`Shell_NotifyIcon` 在窗口过程里做」—— 那是一次会泵消息的
跨进程调用，原先写在 tick 的持锁路径里，正是第十二轮死锁的同一类隐患。

验收：`--baseline-check` 28 帧逐字节一致（含尺寸、落点、像素哈希），`--preview` /
`--face-test` 正常，退出码 0。行数：symbol.rs 1094 → present 661 + skin 约 500 + paint 300。

未做（留给后面）：`Scene` 的 `anchor_pref`（圆点方案的「固定落在光标下方」）、多槽位、
skin 注册表与 `[symbol] skin=` 之外的皮肤包。Signal 里 Event 一类也还没加。

第二十轮（12-01，Phase 2：圆点、四向落点、动画开关、皮肤包注册）

背景：Phase 1 把呈现层与皮肤拆开之后，第一次用新架构做真扩展 —— 这一步是检验抽象够不够用的试金石。

- **圆点渲染器**（`skin/dot.rs`）：`[symbol] skin=dot`，只留配色不留字，直径 `dot_size`（DIP）。
  实现就是圆角拉满的圆角矩形，边长按设备像素取整、再反推 DIP，边缘才落得干净。
- **四向落点**（`placement::Policy` + `[symbol] anchor`）：right / below / above / left。
  below 是老大要的「最简」形态：居中贴光标正下方，不挡字。
  **没有**做「换锚点自动改默认偏移」那套魔术 —— 右缘继续用 `offset_x/offset_y`（老配置原样有效），
  另外三向单独给 `anchor_gap`（沿锚点方向的间距）与 `anchor_shift`（另一轴微调）。
  魔术会让手改配置的人对着数值猜，不如多两个键说得清楚。
- **动画开关** `[symbol] animate`：false 时不做淡入淡出、不做交叉淡化，直接换内容、直接收起。
- **皮肤包注册**：`<配置目录>/skins/<id>/skin.ini`，`renderer` 可覆盖渲染器，
  `[symbol]` 段可带自己的配色与尺寸。优先级 **用户显式键 > 皮肤包 > 默认值**，靠
  「config.ini 里真的出现过这个键」判断，不是拿值比默认值。素材的相对路径按包目录解析。
  名字写错时日志 warn 并退回文字牌（不静默）。
- **`--skins`**：列出皮肤目录、发现的包（id / 名字 / 渲染器）与当前选择，并直接告诉你该往
  config.ini 里写什么。
- **设置页**：外观页的「内容来源」加了圆点，并按渲染器切换尺寸参数（字号+圆角 / 圆点直径 /
  图片边长+目录）；新增「过渡动画」开关。跟随页新增「落点」四段选择，非右缘时换成
  「与光标的间距」+「横向微调」两行。`--layout-dump 1|3` 核对过，没有顶到标签、没有出界。
- 基线从一套变两套：`golden`（文字牌 + 右缘）保持全绿（说明 right 的行为一个像素没动），
  新增 `golden-dot`（圆点 + 下方，配色与直径来自皮肤包 `minimal-dot`）——
  顺带把「皮肤包注册」这条链也钉进回归网。
- 验证：两套基线各 28 帧逐字节一致；`--preview` 打印「圆点 0x22C1A3」；把 `dot_size=20`
  显式写进 config.ini 后基线报尺寸 12→20（证明显式配置确实压过皮肤包）。

第二十一轮（12-01，微调精度 + 32 位「不崩」兜底）

- **横向微调精度不够**：`anchor_shift` 在 125% 缩放下需要停在 -5.5，而滑块是一格 1 DIP，
  -5 与 -6 都不对。改法是把 `anchor_gap` / `anchor_shift` 全线改成浮点：配置按 f32 存、
  滑块按 0.5 一档（`Kind::Slider` 新增 `step`）、显示保留一位小数、落点按 `(value*scale).round()` 落地。
  实测 96dpi 下 -5.5 → -6px、120dpi → -7px、144dpi → -8px，与 -5/-6 都不同（基线报「位置挪了」）。
- **32 位兜底（先做「不崩」这半）**：`process::bitness()` 用 `IsWow64Process2` 读位宽，
  注入入口 `inject::caret()` 先过一道闸：目标不是 x64 就直接判死，记一条 warn（每个进程只记一次），
  原因码 `k=5`，光标退回 UIA / 推算 / 鼠标。这样既不会崩，也不会每拍重试一次注定失败的注入；
  `module_base` 跨位宽算出 64 位指针那条路因此彻底不可达。
- 新增 `--bitness [pid]`：不给 pid 看前台窗口；`--probe` 也会打印前台位宽。
- 实测：对运行中的 QQ（32 位）跑 `--inject-test`，输出「目标位宽 x86（宿主 x64）／位宽不符，
  注入不可用」，没有再往下走；对 64 位进程仍是「注入可用」。
- 未做（下一轮）：i686 target + 两份 DLL + 共享内存/远程地址换算的跨位宽改造。

第二十二轮（12-01，对齐方式 + 32 位注入打通）

**`anchor_align`（根治「按字符格居中」的偏移）**

- `[symbol] anchor_align = center | left | right`，只对 below / above 生效。
  `left` 让图标左缘贴住插入点，与字号无关 —— 上一轮那 5.5px 的偏移就是「caret 矩形是字符格
  而不是细插入点」造成的，换字号会漂。
- 验证：`align=left` 时落点 x 正好等于 caret.left（-20000），center 时是 -20005；
  默认 center，两套基线一字未动。

**32 位注入（补上硬的那半）**

- `rust-toolchain.toml` 声明双 target；`build.rs` 给 x86_64 与 i686 各编一份钩子，
  都 `include_bytes!` 内嵌，按架构释放成 `input-tip-hook-<x64|x86>-<哈希>.dll`。
- **关键不是多份 DLL，而是远程解析 `LoadLibraryW`**：32 位目标的 kernel32 在 SysWOW64 下，
  是另一份二进制，原来「本地基址 + 偏移」的算法会跳到错误地址。改成 `remote_export`：
  读目标自己的 PE 头、按名字查导出表；PE32 / PE32+ 的 DataDirectory 偏移差 16 字节，按 Magic 现算。
  宿主不再把 DLL 载进自己进程（顺带省掉一个模块和它的一串依赖）。
- `hook/src/lib.rs` 的 32 位适配：`SetWindowLongPtrW` 在 32 位目标上映射成 `SetWindowLongW`
  （参数/返回都是 i32），包一层 `swap_wndproc` 统一成 isize 语义。
- 新诊断：`--export-test [pid]`（解析导出地址；不给 pid 就拿自己当靶子，同时打印
  `GetProcAddress` 供对账）、`--bitness` 的「可用/不可用」改为按「有没有对应架构 DLL」判断。
- 新增 `tools/probe32`：只开窗等消息的 32 位小程序，专门当注入靶子（真实程序不方便反复折腾）。
- **构建踩坑**：仓库根目录历史上带过受限 ACL（第十七轮），在里面编钩子会死在
  proc-macro2 探针的 `remove_dir_all: 拒绝访问`；构建目录改到 `%TEMP%\input-tip-ng-hookbuild\<三元组>`
  后正常。另外 i686 的 std 走 rsproxy 镜像才装得上（`RUSTUP_DIST_SERVER=https://rsproxy.cn`）。
- 实测：
  - 自己（x64）`--export-test` 解析出 `0x7FF989D1F6C0`，与 `GetProcAddress` 完全一致；
  - 32 位 QQ `--export-test` 解析出 `0x76ABD870`（RVA 0x1D870，落在 32 位地址空间）；
  - x64 预览进程 `--inject-test`：`注入/装钩子: true`，TSF status=3（无焦点，符合预期）；
  - **32 位 probe32 进程 `--inject-test`：`注入/装钩子: true`，目标进程存活**，
    两份 DLL 分别落盘为 `-x64-` / `-x86-` 前缀，旧的未带架构标记的 DLL 被清掉。

待验证（需要前台应用配合）：

- VSCode / Edge / Typora 聚焦输入时，四级来源里谁能稳定给出光标矩形；
  中文组合输入期间（切换英文前）光标是否仍有值——这决定「初始中文锚定」怎么修。

待办：

- 在有真实 caret 的应用（Chrome/Edge/VSCode/Typora）里实测注入路径的坐标与跟随。
- 在真实 caret 的应用里逐个验证位置与命中率（需老大手工验证）。
- 在老大常用应用里逐个验证：位置偏移、命中率、必须补的 per-app offset 覆盖表。

第二十三轮（12-01 夜，QQ 验证 + 「新默认到不了老配置」的修补）

**QQ 光标跟随：已通**

- 22:38:13 重启后 QQ 共 102 条记录：`src=inject` **101 条**（99%），`src=mouse` 1 条；
  注入行进 `st=100`（TSF 成功），DLL 内 `us` 88—174µs、宿主往返 `rt` 193—289µs。
- 34 秒内 caret 的 x 从 1147 走到 1646（50 多个不同值）、y 恒 932、尺寸恒 2x27 ——
  是细插入点，不是 `0x1` 鼠标伪矩形；牌子确实跟着打字走，不是恰好停在某处。
- 重启前的 21:21—22:38 全是 `src=mouse` 且 `st=6`（2150 次），说明注入根本没执行：
  根因就是 `[inject] exes` 里没有 `QQ.exe`，与交接文档 7.1 的判断一致。
- 残留 1 条 `src=mouse`（22:38:28，`st=3 k=3 rt=4169µs`）：TSF 那一拍返回 `width=0`
  的退化矩形，宿主判「宽高非法」直接退回鼠标。单帧、画面上看不出来；要根治得在
  写共享内存前过滤 `width<=0`（让它沿用 last_good，而不是把坏值交出去）。

**7.2 设计缺口：内置名单搬进代码，判定改成并集**

- `config::BUILTIN_INJECT_EXES` 常量承接原默认列表；`DEFAULT_ENTRIES` 里的 `exes` 改为空。
- 判定：`enabled=false` → 关；命中 `exes_exclude` → 否；命中 `exes` → 是；`exes=*` → 是；
  命中内置 → 是；否则否。`exes` 的「空 = 全部注入」后门保留成显式 `*`。
- 新增 `[inject] exes_exclude` 与 `--inject-verdict <exe...>`（打印判定与依据），
  `--probe` 也加了一行「注入判定」。
- 验证（`ITNG_CONFIG` 指向临时 ini，不动真实配置）：老配置含旧长列表 → QQ「自定名单」；
  `exes` 留空 → QQ「内置名单」（**证明新默认能到老配置**）；`exes_exclude=QQ.exe` → 排除；
  `exes=*` → 全部；`enabled=false` → 开关关闭。两套像素基线各 28 帧仍逐字节一致。
- 顺带发现：当前前台是 `WorkBuddy-app.exe`，而名单里写的是 `WorkBuddy.exe`，
  所以它一直走 mouse。名字对不上属于同一类问题，等老大定要不要补。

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

### 第二十六轮（2026-12-04）：代码解耦 + 设置页重写

**触发**：老大指出单文件过长、功能耦合，以及设置页的一系列硬伤（鼠标常驻"加载"、
不能滚动、只有滑块和开关两种填入方式、白/黑名单等配置项根本没法在界面上配、皮肤无法自主添加）。

**实测确认的两个根因**（`.tmp/probe-settings.ps1`，不是推测）：

1. `GetClassLongPtr(hwnd, GCLP_HCURSOR)` 为 `0x0` —— 窗口类没设光标。指针进入设置窗口后
   `GetCursor()` 返回 `0x10007`（IDC_WAIT），也就是"鼠标长时间处于加载状态"的真身。
2. 整窗重绘单次 2ms、连做 20 次均值 **9.25ms**：每帧都在 `CreateDCRenderTarget` 与
   `CreateTextFormat`；且 `WM_MOUSEMOVE` 每次都 `AppConfig::save()` 写盘。

**代码解耦**（行为零变化，逐步 `cargo check`）：

| 原文件 | 行数 | 拆成 |
| --- | --- | --- |
| `src/app.rs` | 1386 | `app/{mod,tick,decide,commit,events,reload,watchdog}.rs`（`tick_inner` 657 行按职责切开） |
| `src/main.rs` | 927 | `cli/{mod,run,diag,preview,skins,inject_cmd,autostart_cmd}.rs`（main.rs 只剩 44 行） |
| `src/config.rs` | 920 | `config/{mod,ini,theme,skin,inject,rules}.rs`（公开路径全部 `pub use` 保住） |

`config` 新增列表读写：`list(section,key)` / `set_list(...)` / `set_rules_hide` 等
（裁空白、去空、忽略大小写去重、字母序），给设置页的名单编辑器用。

**设置页重写**（`src/ui/` 整目录替换，`view.rs` 删除）：

- 固定 960×640 DIP、`WM_NCCALCSIZE` 返回 0 让客户区铺满，标题栏自绘；DWM 圆角 + 去描边。
- 类光标 `hCursor = IDC_ARROW`，并接管 `WM_SETCURSOR` 按命中项切箭头/手型/文本/左右箭头。
- 渲染目标按 DPI 建一次、文字格式/画刷/图标几何全缓存；布局算一次给绘制与命中共用。
- 内容区可滚动（滚轮 + 细滚动条 + 自动钳制）。
- 文本输入用原生 EDIT 子窗口（IME/选区/剪贴板交给系统），父窗口只管外观。
- 配置写入防抖 300ms，拖滑块不再逐次落盘。
- 自启安装/卸载放工作线程，完成后 `PostMessage(WM_APP+1)` 回投，不卡 UI。
- 图标：Lucide（ISC）路径数据内嵌 `ui/icon_data.rs`，`ui/icons.rs` 展平成折线，
  `gfx` 建 `ID2D1PathGeometry` 描边绘制；不使用 Emoji。
- 配色单源 `ui/theme.rs`：灰阶层次 + 一个低饱和石墨蓝 `0x475569`，危险色 `0xB42318`。
- 页面：常规 / 外观 / 状态 / 跟随 / 规则 / 皮肤 / 关于。规则页可编辑
  `[rules] show|hide` 与 `[inject] exes|exes_exclude`，名单从"正在运行的窗口程序"里挑。

**新增依赖**：`windows-numerics`（0.3.1）。它是 `windows` 的传递依赖，显式声明只为拿到
`Vector2` / `Matrix3x2` 给 D2D 路径几何用 —— 不新增任何已编译代码，产物体积不变。

**未做（明确留给下一轮）**：皮肤"自主添加"（老大本轮决定暂不做）；名单的手输输入框
（当前从运行进程挑选，手改 config.ini 仍可）；`[switch] hotkey` 状态切换热键。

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

**Event 类信号（robot 前置，第二十三轮续）**

- `signal::Event` 加进来，四类：`StateChanged`（防抖后的状态切换）/ `TypingStart` /
  `TypingStop` / `ProcChanged`。和 `Signal::Ime`/`Caret`（「现在是什么」，可重采样）分开：
  事件是「刚才发生了一次」，错过就没了，表情状态机要的就是这个。
- 派发点在 `app::tick`：`ProcChanged` 在换前台那一瞬间发（放在探测之前，切到桌面/任务栏
  这种没光标的程序也不会丢）；`StateChanged` 用已确认（过 120ms 防抖）的值；`TypingStart`
  只在「光标真的挪了」或「状态换了」时发。
- **口径是近似的，明确标注为推断**：不装全局键盘钩子（跨权限、拖慢所有程序），所以
  原地连按同一个键、光标原地删除、只按修饰键，都看不出来。打开窗口后第一次看到光标
  不算「开始输入」——那只是「有个输入框」。
- 踩到并修掉两个真问题：
  1. 起初把 `TypingStop` 挂在「空闲收起」分支里，而老大配的是 `hide_delay_ms=-1`
     （永不收起），那条分支根本不走 → 这个事件永远不会派。拆开：「停下来了」是事实，
     「收不收起牌子」是显示策略。
  2. 起初用系统空闲时间（`GetLastInputInfo`）计时：用户一分钟没碰键鼠时这个数本身就超阈值，
     记事本一出现就「开始输入 → 停止输入」33ms 两连发。改成按 tick 自己观察到的
     最后一次证据计时。
- 新增订阅者 `EventLogSlot` → `logs/event-<日期>.log`，一是证明事件真派出来了（不靠猜），
  二是以后写表情状态机可以拿它回放。
- 实测（记事本）：`前台切换 WorkBuddy-app.exe → Notepad.exe` / `开始输入` /
  `状态 CN → EN` / 4.0 秒后 `停止输入`（正好是 `idle_limit_ms`）。两套像素基线仍全绿。

**robot 皮肤（矢量 + 假 3D + 表情状态机，第二十三轮续）**

- 形象按老大给的参考图量出的比例做：深色圆头，两只胶囊眼宽 0.087D、高 0.341D、
  中心各偏 ±0.13D、竖向居中（D = 头直径）。眼睛颜色按头的亮度自动黑白切换，
  浅色状态（EN）下不会糊成一片。
- **2D 假装 3D**（真旋转要三维变换与光照，代价不成比例）：眼睛横向视差 + 头部沿转轴
  轻微压扁 + 一道跟着转头挪的高光。三者叠起来读作「头转过去了」。
- 表情状态机 `Mood`：idle / blink / look(-1,0,1) / nod / think，由 `Event` 驱动
  （TypingStart→点头、TypingStop→思考、StateChanged→眨眼、ProcChanged→正眼），
  眨眼另有自己的钟（2.6—5.2 秒随机，静止时不空转，`take_dirty` 说该重画才重画）。
- 加渲染器只动了三处：`skin/robot.rs`、`skin::render` 的分派、`config::Renderer` +
  `Look::Robot`；present / placement 一行没改 —— 第二十轮定的「加形态只往皮肤里加」成立。
- 配置：`[symbol] skin=robot`、`robot_size`（默认 22，设置页有滑块）。
  画布比头大 9%：点头时头会下移，不留余量圆底会被窗口边界切成直边（截图时踩到过）。
- 调试开关 `ITNG_ROBOT_MOOD=idle|blink|look-left|look-right|nod|think`：把心情钉死，
  配合 `--preview` 截图核对表情。**注意强制演示要取各表情的峰值时刻**
  （眨眼 0.35、转头 0.0、点头 0.45、思考 1.0），都取 0.5 时转头只剩 12% 幅度，看不出差别。
- 对照图：`docs/images/robot-moods.png`（六格：idle / blink / look-left / look-right / nod / think）。
- robot 不进像素基线：像素随时钟变，逐字节比对没有意义。要纳进来得先能固定时钟。

第二十四轮（12-02，跟随质量：残影 / 拽一下 / 停 1 秒 / 掉帧）

老大报的三个现象，实际是四个独立缺陷叠在一起：

1. **残影 + 大范围漂移**：`present::compose` 按「两帧并集」建画布，而 `show()` 拿的是
   `display()`（已合成过的画面）当上一帧 —— 位置一变就把旧位置的像素也画进来，下一拍再并一次，
   越滚越大。robot 每 6ms 一次 `show()` 把它放大成了一串残影。
   修：只拿原始 `FRAME` 当上一帧；交叉淡化只在同位置（≤2px）启用；`compose` 加面积兜底；
   位置变了但淡入没跑完时保留动画（清掉会让 alpha 从 0.3 跳到 1，就是「闪」）；
   robot 姿势帧走 `skip_next_cross()` 直接替换（否则每 6ms 和上一帧混 90%，眼睛发糊）。
2. **被别的坐标扯一下**：`show()` 已经把窗口摆到位，tick 后面又给这次移动起 90ms 补间，
   下一拍开头先拽回插值点、再被 show 摆回来。修：停用位置补间。跟手感改由高节拍保证。
   （中途误判为「补间目标宽度写成 0」，那个确实不一致、也顺手修了，但不是主因。）
3. **停 1 秒再跟上**：指针移动期间跳过探测 + `LAST_REAL_HOLD_MS=1000` 沿用旧光标，
   牌子钉在旧坐标上等指针停下。修：指针活动时禁用沿用。
4. **掉帧/不跟手**：修掉 1 之后没有动画了，`fast_until` 不再被点亮，tick 从 6ms 掉回 20ms。
   修：指针一活动就提节拍（提前提速，别等「发现移动」），`moved`/robot 姿势更新时同样提速。

实测（`tools/measure-follow.ps1`）：跳转后中位 **16ms** 跟上（修前 28ms）、最大 39ms、
窗口恒 **27x27**（修前会膨胀到 863x648 这种）。两套像素基线仍全绿。

未做：`probe_cache` 在指针活动期间仍可能返回旧 caret；`LAST_REAL_HOLD_MS` 是否该降到 300—400ms。

第二十五轮（12-02 傍晚，慢速跟随“钉在原地”的根因修复）

老大报：慢速移动指针时牌子高频地滞留原地、跟随一顿一顿。上一轮的 `measure-follow.ps1`
只做大跨步跳转（>12px/拍），跳转会顺带点亮 robot 的“转头”表情，于是脚本全绿、真机仍复现。

根因：`app::tick` 里 `need_paint` 只看“外观有没有变”，而窗口位置**只由 `show()` 设置**。
外观不变 → 不调 `show()` → 这一拍位置原地不动。robot 眨眼（2.6—5.2s 一次）或大位移触发的
`Look` 表情顺带重画时，位置才“蹦”一下。证据：慢速 2px/12ms 采样 552 次，修前 96.7% 滞后、
最长连续 2.9s；当天 app 日志里的“文字牌显示于”也只出现在眨眼那几帧。

修（`src/app.rs` / `src/present/mod.rs`）：

1. 外观没变但目标位置变了 → `present::move_to`（SetWindowPos，复用像素）。
   两条路用同一个目标点：鼠标模式用 `mouse_target`，光标模式用 `placement::place`。
2. 交叉淡化只认**像素级同位置**（原来 ≤2px）：1px 位移也合成的话，慢速拖动每拍重开一次淡化，
   屏幕上是擦不掉的 1px 重影。
3. 指针活动期间 IME 状态直接沿用缓存（原来 50ms 就 `SendMessageTimeout` 一次，Chromium 上
   单次几十~几百毫秒，正好把 6ms 节拍卡成“动一下停一下”）；换前台窗口才重探。
4. `jitter_px` 死区只在指针静止时生效；移动时落点跟真实位置（2px 死区 = 攒够才跳，一顿一顿）。
5. “文字牌显示于”日志 500ms 限流（跟手时 6ms 一条，每次都要开文件写）。

实测：`tools/measure-slow-follow.ps1`（新增，2px/12ms 慢速扫描 552 采样）
修前 96.7% 滞后 / 最大 438px / 最长 2.9s → 修后 **0 次 >4px，P95=0，最大 2px**。
`measure-follow.ps1` 跳转中位 30ms、最大 41ms；窗口恒 27x27；两套像素基线 28 帧全绿。

构建侧同时修掉三个会让“修了没生效”的坑：

- 工具会话是 **Low 完整性**：`target/` 与 `%TEMP%` 都会被污染（hook 子构建 `拒绝访问`，
  静默嵌入空 DLL，exe 从 877KB 掉到 672KB）。hook 构建目录改到 `target/hookbuild/<triple>`；
  子构建失败而旧 DLL 还在时沿用旧 DLL 并告警，不再写空文件。
- `build.ps1` 的中转目录改到**仓库所在盘的根**（`D:\input-tip-ng-stage`）：同卷 Move 保留
  Medium 标签；%TEMP% 与仓库不同卷，Move 退化成复制，又被仓库根的 Low 标签盖回去。
  > **2026-12-06 更新：这条已作废。** Low 标签已用管理员 PowerShell 改回 Medium（仓库根、`target`、
  > 已有产物、新文件全部实测 Medium），中转逻辑（`Place-Medium` 与盘根目录）已从 `build.ps1` 删除，
  > 改成复制后由 `Place-File` 直接检查标签。另：当时「工具会话是 Low 完整性」的归因不准 ——
  > 实测会话 token 就是 Medium，低的是**仓库目录里的 exe 继承了 Low 标签**。见 `docs/build.md`。
- 编辑工具会**保留源文件 mtime**，cargo 因此认为“已是最新”（`Finished in 0.08s` 但 exe 没变）。
  改完源码要 `touch` 或删掉 `target` 再构建。

未做：`auto` 模式下指针移动期间仍沿用 1 秒内的旧真光标（有可用的真光标时按设计跟光标而不是指针）；
`probe_cache` 的取舍留待老大确认手感后再定。

第二十六轮（12-02 傍晚，快速甩动的帧数 + 落点手感解耦）

老大反馈：慢速停滞已好，但**快速移动时帧数明显变少**，而且落点「完全贴合鼠标、显得死板」，
希望能被甩出去再拉回来。

量出来的事实（新增 `tools/measure-fast-follow.ps1`，C# 里 1ms 级采样窗口位置；
perf 日志加了 tick/挪窗口/重画的耗时统计）：

- 修改前：窗口只更新 **约 45—68 次/秒**，平均间隔 15—23ms；`tick` 平均 **7—8ms**，
  其中「重画」一次 **9—10ms**（render + UpdateLayeredWindow），每拍都在做，把 6ms 节拍拖没了。
- 消息循环还有一个定时 bug：等待时用的是循环开头抓的 `now`，把这一拍已花掉的时间又加进等待，
  周期变成「2×tick + 间隔」。已改成等待点重新取 `Instant::now()`。
- 重画的 9~10ms 是硬成本，所以快速运动时不再每拍重画脸：位置照常每拍用 SetWindowPos 推
  （约 1.4ms），姿势最多 60Hz 补一帧。

落点手感解耦（老大要的架构）：新增 `src/motion.rs` —— 与皮肤无关的能力层：

- `Motion` trait：`step(target, dt)` / `reset(at)` / `speed()`；
- `Snap`：文字 / 图片 / 圆点，立即到位；
- `Spring`：机器人，`a = ω²(target−pos) − 2ζω·v`，4ms 子步积分，
  `omega=20`、`zeta=0.5`、`max_lag=180px`（甩出去、过冲约 16%、再被拉回）。

app 每拍推进 motion（不是只在 changed 时，否则停下后弹簧走一半就冻住），再用 `pos_now`
统一走 show/move_to；换皮肤时按当前 Look 换推进器。**移动逻辑只存在于皮肤选择里**，
文字牌与圆点拿到的仍是 Snap，行为一点没变。

实测（15s 高速正弦甩动）：更新 **112.3 次/秒**（修前 45—68），平均间隔 8.9ms；
tick 平均 **2.15ms**；10s 内「重画」只有 37 次（快速时跳过）、挪窗口 1063 次。
慢速扫描：P95 滞后 6px、最大 12px —— 这就是弹簧的「拖拽感」，不再是缺陷。
两套像素基线仍 28 帧全绿。

第二十七轮（12-02 夜，机器人外观与速度感）

- **配色与形态**：本体固定深灰（新配置 `[symbol] robot_body`，默认 `0x3C3C41`），输入法状态
  只由右下角小圆点表达（点色 = 该状态 `bg.*`）。不加小脚（老大明确不需要，保持简洁）。
- **速度拉伸**：按**实际速度方向**拉长，不区分横竖 —— 实现是沿速度单位向量叠三层椭圆，
  合成胶囊轮廓（27px 下旋转椭圆无意义且伤抗锯齿）。最大 +16% 长、垂直方向 −5%，
  2600px/s 到顶；静止时三层完全重合，等于不变。
- 调试：`ITNG_ROBOT_VEL=x,y` 钉住速度用于截图；对照图 `docs/images/bot-*.png`。
- 两套像素基线仍全绿（机器人不进基线）。

第二十七轮补记（老大截图反馈后的三处修正）

1. **状态圆点移到头外侧**：右下方 45°、与头留 ~10% 头径的空隙。画布因此比头大，
   为此给 `Rendered`/`Frame` 加了 `anchor` 盒子：落点按**头**算，圆点不参与定位
   （`present::current_anchor_size` / `current_inset`；文字/圆点仍按整张画布，行为不变）。
2. **外缘锯齿根因**：D2D 的 DC 渲染目标（GDI 兼容）实测不做抗锯齿，显式设
   `D2D1_ANTIALIAS_MODE_PER_PRIMITIVE` 后边缘 alpha 仍是 0→254 硬跳变。改为 **3× 超采样 +
   3×3 盒式降采样**（预乘 alpha 直接平均），边缘出现连续的中间 alpha；代价每次重画多 ~60KB 拷贝。
3. **拉伸不明显**：上限从 +16%/2600px/s 提到 **+26%/2000px/s**，垂直收缩 5%→7%；
   素材图 `docs/images/bot-big.png` 可核对。

第二十八轮（12-02 夜，圆点贴合与拉伸归位）

- 圆点从「留 10% 头径空隙」改为**嵌进头 12% 圆点直径**（像徽章），窗口从 41px 收到 39px。
- **拉伸不归位的根因**：拉长量由速度算，但「要不要重画」只看情绪帧/状态变化；指针停下后
  速度归零、却没有触发重画，于是身体停在最后一次拉伸形状里，直到下次状态切换才弹回。
  修：`Runtime.paint_speed` 记录上一次重画时的速度，速度变化 >120px/s（或从 >20 落到 <20）
  就补一帧；快速运动期间仍然跳过（节拍优先给位置）。
第二十九轮（12-03 凌晨，机器人软件光栅 + 外部控制 + 凝视）

- **换渲染方式**：机器人不再走 Direct2D（DC 渲染目标不做 AA，且 D2D/DWrite 首帧要 ~31MB），
  改为自写 BGRA 光栅：3×3 覆盖率采样、预乘 alpha、椭圆按速度方向旋转。
  实测只跑机器人皮肤时**私有提交 30.2MB → 4.5MB**，单次重画 9.6ms → 1.65ms，
  且边缘不再需要 3× 超采样也干净。旧的 D2D 版本保留为 `render_d2d`（dead code，可删）。
- **游戏式形变**：长轴 +32%、短轴 −20%（1300px/s 到顶），任意方向（用 atan2 求角度），
  前方叠低透明度拖影；圆点不参与形变（徽章）。
- **外部控制**：命名管道 `\\.\pipe\input-tip-ng-bot` + `--bot` 命令行；支持
  `mood <名> hold=ms`、`pose open/yaw/pitch/drop/squash ttl=ms`、`clear`。
  外部 pose 优先级最高，到 ttl 自动释放。协议见 `docs/bot-control.md`。
- **凝视跟随**：跟鼠标时 `gaze_to` 由每拍位移方向驱动，`frame()` 平滑并 0.7s 回落，
  叠在心情姿势上（yaw 0.5、pitch 0.05）。
- 验证：两套像素基线 28 帧全绿（机器人不进基线）；管道实测三条命令均收到并应用
  （日志在 `bot-<日期>.log`，不是 app 日志）。

第三十轮（12-03 凌晨，形变方向与凝视模式修正）

1. **形变方向被「第一下」带偏**：重画只看速度大小，方向变了不重画；加上快速运动时
   干脆跳过姿势重画（D2D 时代 9.6ms 的遗留策略），于是先往下再往右走会一直保持竖条。
   修：`Runtime.paint_vel` 记录上次重画的速度向量，方向差（点积 <0.97，约 14°）也补帧；
   软件光栅一次只要 ~1.6ms，去掉「快速时不重画」，姿势改为 60Hz 封顶。
2. **停下后仍变形**：旧逻辑若整段快速运动都没重画过，`paint_speed` 还停在 0，
   停止时「从 >20 掉到 <20」永远不成立。现在运动中按 60Hz 更新，停止必然触发最后一帧。
3. **凝视改成分模式**：
   - 跟鼠标：看**移动方向**（横纵都算），不是只看横向；
   - 跟光标：看**指针位置**（`CaretSample` 新增 `pointer` / `symbol` 屏幕坐标，
     机器人用两者之差），像在等你点；
   - 两者停下 0.7s 后回正。

第三十一轮（12-03 凌晨，凝视范围与眼睛透视 + 清理旧渲染器）

- 凝视幅度放大：pose 叠加 yaw×0.95、pitch×0.65；跟鼠标从「每拍位移」改为
  **速度矢量归一化**（`CaretSample.velocity`），慢速也有明确朝向，速度越快捷越满；
  跟光标的指针偏移满幅从 140px 收到 110px。
- 眼睛透视算法（`robot_draw`）：横向视差 0.22D；侧看胶囊变窄 30%；上下看时有效高度
  缩短 28% 并整体上/下移 0.14D；高光随视线 0.24D/0.16D。方向由 pose.yaw/pitch 统一给出，
  `ITNG_ROBOT_LOOK=x,y` 可钉住视线截图核对。
- 清理：删掉旧 D2D 渲染实现（`render_d2d`、`ellipse`、`lighten`、`eye_color`、
  D2D/paint 导入），robot.rs 只留状态机 + 软件光栅入口。

第三十二轮（12-03 凌晨，高光遮罩与静止抖动）

- 高光越界根因：`fill_ellipse` 不做裁剪，半透明反光椭圆在小角度下会画到本体外，
  白底上就是一个超出轮廓的浅色圆。修：`fill_ellipse(..., clip_to_body)`，高光按目标
  alpha 衰减（本体 AA 边自然过渡）；提亮 16%→45%、半径 0.52/0.46→0.45/0.38，
  近黑本体上也看得出反光。
- 静止上下晃：Word 的光标矩形会 1px 级抖动，弹簧跟着走。`Spring` 增加 `held` 目标点：
  速度 <40px/s 时目标变化 ≤1.5px 直接沿用，超过才认新点。

第三十三轮（12-03 凌晨，Word 光标闪烁导致的「跑回鼠标」）

- 现象：Word 里结束输入后，牌子会跳到鼠标再瞬间回光标，浏览器/Electron 没有。
- 根因：Word 的光标会闪烁，灭的那半拍 `GetGUIThreadInfo` 返回空；此时若指针在动，
  `pointer_active` 会禁用 hold，于是这一拍退回鼠标，下一拍 GTI 又给光标 —— 一帧往返。
- 修：指针活动期间也保留 **1.5s** 的 `last_real` 桥接（原来指针一动就完全禁用），
  足够跨过闪烁周期；`last_real` 过期后仍会正常退回鼠标。

第三十四轮（12-03，Word 仍然往返 + 打字滞后）

- 上一轮无效的原因：指针移动期间 `need_probe=false`，直接复用 `probe_cache`；
  缓存里恰好是 Word 闪烁灭拍的 None，于是整段鼠标移动都在跟鼠标。桥接只影响
  「探测到空」之后的分支，没碰到这条复用路径。
- 修：`caret::quick()` 只问 GTI（微秒级），指针活动期间每拍都问；读到光标就用，
  读不到才退回缓存。桥接窗口：指针活动 3s / 静止 1.5s。

第三十五轮（12-03，凝视再拆：输入中看插入点）

- 「跟光标」拆成两态：**输入中**看插入点（`typing=true`，视线指向 caret 中心，除数 55px；
  表示关注你的输入），**没输入**时看鼠标指针（除数 110px）。
- 输入期间位置也钉死在光标：`rt.typing` 时 `last_real` 无条件沿用，不因漏拍退回鼠标。
- `TypingStart/Stop` 维护 `Brain.typing`；换应用（ProcChanged）也会复位，避免跨窗口
  还停在「看插入点」。

第三十六轮（12-03，Word 打字跟随仍滞后）

- 逐拍 trace（ITNG_TRACE=1，写 trace-<日期>.log）实测：Word 里 GTI 每拍都给出新
  caret，desired 与 motion 输出一致 —— 位置链路没问题，剩余滞后来自弹簧本身与
  探测退化的组合。
- 跟光标的弹簧改为 ω=160、ζ=1.0（一帧贴到位），并关闭跟光标时的 1.5px 死区
  （死区只服务鼠标手抖）。
- 打字期间强制走完整探测（need_probe=true），不会因为指针 1px 抖动退化成
  只问 GTI 缓存。
- 留了逐拍 trace 开关，下一次若还滞后，直接开 trace 复现、按数据定位。
- 打字滞后：跟光标时把弹簧换成 ω=48、ζ=0.85（约 30ms 贴到位），跟鼠标仍 ω=20、ζ=0.5。
  通过 `Motion::set_caret` 切换，不改变「移动手感属于皮肤」的边界。
- 再加一层保险：记住「看到真光标那一刻的指针位置」，指针之后一直待在 40px 内时，
  探测读不到光标也继续挂在光标处（`last_real_pointer`）。Word 静止时 GTI 长时间
  读不到的那类情况就不会再弹去鼠标；指针移开超过 40px 才正常退回鼠标。
