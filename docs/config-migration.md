# 旧版 config.ini 到新版配置的映射

来源：D:\Program Files\InputTip-main\src\data\config.ini（老大本机在用配置，241 行 / 216 个键）。
迁移原则：**只迁移实际启用的方案**；旧版未启用的功能不映射、不实现。

## 1. 实际迁移的键（`src/migrate.rs` 的实现）

旧文件的键都在 `[Settings]` 节；下表是代码真正搬运的那些，其余键一律不动。

| 旧键 | 新键 | 备注 |
| --- | --- | --- |
| caretSymbolTextContentCN/EN/Caps/JP/KR | `[symbol] text.CN` / `text.EN` / `text.CAPS` / `text.JP` / `text.KR` | 空值跳过 |
| caretSymbolTextBgColor* | `[symbol] bg.CN` … `bg.KR` | 原样搬 `0xRRGGBB` |
| caretSymbolTextFontCN（EN 兜底） | `[symbol] font` | 字体缺失时渲染回退 |
| caretSymbolTextSizeCN（EN 兜底） | `[symbol] size` | 按「磅」解释，渲染时乘 DPI |
| caretSymbolTextWeightCN（EN 兜底） | `[symbol] weight` | DirectWrite Medium = 500 |
| caretSymbolTextTransparentCN（EN 兜底） | `[symbol] opacity` | 旧版 100 = 不透明，直接当百分比 |
| symbolNearCursorOffsetX / Y | `[symbol] offset_x` / `offset_y` | `caretSymbolOriginY=above` 时 Y 统一成负数 |
| caretSymbolHideDelay | `[symbol] hide_delay_ms` | 毫秒，原样搬 |
| `[Window.CaretSymbol.Rule.*]`（trigger=show） | `[rules] show=a.exe,b.exe` | 单键逗号分隔，进程名按大小写去重 |

**不迁移**（旧版有、新版没这功能）：`caretSymbolType`（形态改由 `[symbol] skin` 决定）、
`caretSymbolTextColor*`（新版只有一个 `[symbol] fg`）、`caretSymbolTextCornerPreference` / `EdgeStyle`
（圆角统一走 `[symbol] corner`，边框不做）、`inputMethodDetectionMode` / `inputMethodDetectionTimeout`
（新版多路探测，没有对应开关）、`keepCapsLockWhenStateSwitch`、`runCodeWithAdmin`。

## 2. 白名单怎么落

旧版按「进程 +（可选）标题」逐条建规则，共 24 条，全部 `trigger=show`。新版只按进程名，写成一个逗号
分隔的键 —— 没有按标题的规则引擎，标题条件会被丢掉：

```ini
[rules]
show=Code.exe,Typora.exe,msedge.exe
```

当时实测的那 24 条：bongo-cat.exe, Code.exe, DingTalk.exe, QQ.exe, Typora.exe, Weixin.exe, msedge.exe,
POWERPNT.EXE, GitMind.exe, WINWORD.EXE, Plain Craft Launcher 2.exe, EXCEL.EXE, project-graph.exe,
ONENOTE.EXE, wps.exe（3 条不同标题）, fdm.exe, chrome.exe, explorer.exe, Unity Hub.exe, Animate.exe,
Illustrator.exe, Files.exe。

## 3. 行为与运行参数

| 旧键 | 新键 | 说明 |
| --- | --- | --- |
| language | `[app] language` | |
| pollInterval | `[app] poll_interval_ms` | 新版另有 `[app] anim_interval_ms`（动画节拍） |
| launchAtStartup=2 | `[autostart] enabled=true`、`method=task` | 旧版是启动文件夹快捷方式，新版改计划任务 |
| inputMethodSwitchState={LShift} | `[switch] hotkey` | **只存值，热键功能尚未实现** |

## 4. 明确不迁移（旧版未启用或已决定不做）

| 旧键 | 值 | 理由 |
| --- | --- | --- |
| cursorActive / cursorPath* | 0 / default-* | 系统光标替换方案不做（全局副作用、老大不用） |
| cursorSymbolType | 0 | 鼠标旁符号不做 |
| overlayActive / overlayText* | 0 | 悬浮小窗不做 |
| 窗口边框相关键 | 无 | 未启用 |
| enableKeyStats | 0 | 按键统计不做 |
| exportState | 0 | 状态导出不做 |
| updateCheckInterval / silentUpdate | 1440 / 1 | 更新机制 P3 再定 |
| symbolJABActive | 0 | JAB/JetBrains 桥接不做 |
| iconRunning / iconPaused / trayTipTemplate | 默认值 | 托盘文案 P2 重新设计 |

## 5. 迁移怎么跑

```
input-tip-ng --migrate "D:\Program Files\InputTip-main\src\data\config.ini"
```

1. 先探 BOM：UTF-16LE（旧版默认）与 UTF-8 都支持，无 BOM 按 UTF-8 读。
2. 现有新配置先备份成 `config.ini.bak`，再逐项写入。
3. 旧文件原样不动，不删不改名。
4. 每项搬运结果打到终端并写日志（scope `migrate`），末尾给出新配置路径。

## 6. 新版内部的语义变更（与旧版无关，但会影响手改配置）

### 6.1 `[inject] exes` 从「白名单」改成「追加」（第二十三轮）

| 项 | 旧语义 | 新语义 |
| --- | --- | --- |
| `exes` 留空 | 所有程序都注入 | 只用内置名单（`config::BUILTIN_INJECT_EXES`） |
| `exes` 有值 | 只有列出的注入 | 在内置名单之外**追加**这些 |
| `exes=*` | 无 | 所有程序都注入（原来「空 = 全部」的显式写法） |
| `exes_exclude` | 无 | 新增，命中即不注入，优先级最高 |

判定顺序：`enabled=false` → 关闭；命中 `exes_exclude` → 否；命中 `exes` → 是；
`exes=*` → 是；命中内置名单 → 是；否则否。

为什么要改：内置名单原先作为默认值写在 config.ini 里，而默认值只补「缺失的键」，
所以往默认列表里加一项对已存在的配置永远无效——`QQ.exe` 因此一直没被注入（详见
`handoff-2026-12-01.md` 7.1 / 7.2）。现在加内置项对所有配置立刻生效。

副作用（要记住）：从 config.ini 的 `exes` 里删掉某个内置程序**不会**让它停止注入，
得写进 `exes_exclude`。排障用 `--inject-verdict <exe...>`。