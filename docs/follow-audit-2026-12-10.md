# 光标跟随审计与修复（2026-12-10）

本轮针对三个现象做排查与修复：**Word/PPT 里图标硬切**、**切应用/点任务栏后硬切**、
**输入时图标钉在原地偶尔不跟**（含 12-10 新报的「回车发送后图标不回光标」）。

## 0. 三十秒版

- 硬切的根因不是「没做动画」，是**做错了形状**：跟光标那套弹簧被调成 ω=160「一帧到位」，
  外加 `max_lag` 的**位置限幅**（跳太远直接把窗口摆到目标前 180px = 瞬移）。
- 重新上屏（收起后再出现）走的是 `reset(desired)`，弹簧根本不参与 —— 点任务栏回来必然是硬切。
- 注入通道的 `last_good` 窗口原本 1.5s，会把**旧矩形**当本拍结果返回（状态码 101），
  宿主看不出来，于是「文本已经清空、光标跳到行首」时图标还停在原处。

## 1. 一拍是怎么走的（改动前的完整链路）

| 阶段 | 位置 | 说明 |
| --- | --- | --- |
| 节拍 | `app/mod.rs` 消息循环 | 无动画 20ms，`fast_until` 内 6ms（`anim_interval_ms`） |
| ① 前台窗口 | `decide::foreground` | 换窗口清 `last_real`/`probe_cache`/`typing` |
| ② 名单 | `decide::allowed` | 黑/白名单 |
| ③ 指针 | `decide::sample_pointer` | 「刚动过」150ms 窗口 |
| ④ caret | `decide::probe_caret` → `caret::rect()` | gti → inject → uia → estimate → msaa → anchor |
| ⑤ 落点 | `decide::plan_layout` → `placement::place` | 锚点盒子 + 间距/对齐 |
| ⑥ 推进 | `commit::advance_motion` → `Motion::step` | 弹簧 / Snap |
| ⑦ 呈现 | `commit::paint` / `present::show` / `move_to` | 位置只变时 SetWindowPos |

## 2. 根因（逐条对账）

### 2.1 Word/PPT 硬切：跟光标弹簧是「一帧到位」

旧 `Spring` 在跟光标时用 ω=160、ζ=1.0（`docs/handoff-2026-12-02.md` §20：为了治打字滞后从 48 调上去）。
6ms 一拍时 30px 位移 18ms 就走完 90%，肉眼就是硬切。跟鼠标那套仍是 ω=20/ζ=0.5（约 100ms），
所以「浏览器里有动画、Word 里没有」—— 两边根本不是同一套参数。

### 2.2 大跳变瞬移：`max_lag` 是位置限幅

旧代码在落后超过 180px 时把 `pos` 直接摆到「目标前 180px」。跳 1200px 时第一拍就已经走了 **1118px**，
剩下 180px 再慢慢走 —— 视觉上就是硬切一下再滑一点。鼠标模式同样中招，只是跟鼠标时目标每拍只动几像素，
碰不到这个限幅，所以看起来正常。

### 2.3 收起再出现必硬切

`fade_out` 把 `last_show` 置空，淡出结束时 `FRAME` 被清掉；再次上屏时 `advance_motion` 走
`(Some(d), false)` 分支直接 `reset(d)`。切应用、点任务栏回焦点都是这条路。

### 2.4 输入时钉在原地

探测漏拍时 `probe_caret` 会沿用 `last_real`，而条件是 `rt.typing || pointer_near || 时间窗`——
`typing` 为真时**没有上限**（最长到 `idle_limit_ms`=4s）。Word 里 GTI 会周期性灭拍，
12-09 的 caret 日志里 Word 的 `src=hold` 段共 93 段：≤0.3s 23、0.3–0.6s 15、0.6–1.2s 25、
1.2–3s 23、>3s 7。图标就停在上一次光标处，等探测恢复再一次跳过去。

### 2.5 回车发送后不回光标（12-10 新报）

注入 DLL 的 `LAST_GOOD_MS` 原本 **1500ms**：TSF 短暂给不出位置时它把上一次的矩形当本拍结果返回，
状态码 101（沿用）。宿主**看不出来这是陈的**，而且这个「沿用」样本还会刷新 `last_real`，
等于把「沿用的时刻」记成「又看见光标」，宿主的桥接窗口永远不到期。于是文本清空、光标跳到行首，
图标还停在旧位置。

### 2.6 图标飘到屏幕角落（18:00 复现，已修）

caret 日志抓到现场：

```
[17:25:13.271] caret=(2559,1439) 2x8 src=inject proc=Weixin.exe us=49 st=101 rt=4507 k=0
[17:25:14.813] caret=(2559,1439) 2x8 src=hold   proc=Weixin.exe us=-1 st=3   rt=547  k=3
```

- `st=101` = DLL 沿用上次结果；`k=3` = DLL 跑到了、但目标窗口根本没有光标。
- `(2559,1439)` 落在**第二块竖屏**（`2048,0 960x1707`）上，而微信窗口在主屏 —— 这个矩形
  本来就不该被当成光标。
- 宿主把它当真光标：图标飞过去（有了限速之后看起来就是「漂移」），随后 `hold` 把它钉住，
  直到用户打字才有新位置 —— 与「输入文字后图标重新回到光标处」完全吻合。

两条防线（本轮已加）：

1. `caret::plausible()`：矩形必须落在前台窗口范围内（±48px），否则当成「本拍没拿到」。
2. `st=101` 的沿用样本同样降级 —— 既不当移动目标，也不刷新 `last_real`。

## 3. 这一轮改了什么

| 文件 | 改动 | 为什么 |
| --- | --- | --- |
| `src/motion.rs` | 删掉 `max_lag` 位置限幅，改为**速度上限** `MAX_SPEED=4500px/s`（每个 4ms 子步都压一次） | 长跳变必须有连续轨迹，不能靠「摆到附近」假装 |
| `src/motion.rs` | 跟光标改为**按距离分档**：≤24px → ω=110、≤120px → ω=60、更远 → ω=34，ζ 固定 1.0 | 小步贴手、大跳看得见；临界阻尼不过冲 |
| `src/motion.rs` | 新增 `Spring::inertial()` / `Spring::solid()` | 手感参数收进 motion 层 |
| `src/app/commit.rs` | 平面皮肤也走弹簧（`solid`），只有机器人带惯性 | 以前非机器人皮肤是 `Snap`，零过渡 |
| `src/app/commit.rs` | 重新上屏走 `reappear_from`：从收起时的窗口位置起飞，`REAPPEAR_HOLD_MS=1500`、`REAPPEAR_MAX_PX=1600` 兜底 | 切应用/点任务栏回来要「飞过去」而不是切过去 |
| `src/app/commit.rs` | `fade_out` 记录 `last_win`（必须在 `begin_hide` 之前取，淡出跑完 FRAME 就没了） | 起飞点来源 |
| `src/app/mod.rs` | `motion_is_spring` → `motion_inertial`，新增 `last_win` | 运行时状态 |
| `src/app/decide.rs` | 注入「沿用」样本（DLL 状态码 101）不再刷新 `last_real` | 桥接窗口能正常到期 |
| `src/caret/mod.rs` | 新增 `inject_stale()` | 把 101 暴露给判定层 |
| `hook/src/tsf.rs` | `LAST_GOOD_MS` 1500 → **200** | 只桥接真正的「一两拍」，不替用户编造位置 |
| `src/skin/robot.rs` | 删掉 `motion()` | 推进器不再由皮肤生产 |
| `src/caret/mod.rs` | 新增 `plausible()`：光标矩形必须落在前台窗口内（±48px） | 假光标 / 隐藏窗口 / TSF 指着旧文档时，图标不该飞过去 |
| `src/app/decide.rs` | 不可用样本（101 或越界）降级成「没拿到」，限流记一条 `丢弃不可用光标` | 错误位置不能被 hold 钉住 |
| `src/app/decide.rs` | 飞行中（`speed>200`）跳过完整探测、IME 缓存复用上限 250ms | 切应用那 200ms 不再被 UIA / SendMessageTimeout 卡成 20—40ms 一拍 |
| `src/motion.rs` | `MAX_SPEED` 4500 → **7000px/s**、远档 ω 34 → 42、中档 60 → 70 | 12-10 反馈「飞行有点慢」；1200px 约 175ms |
| `src/app/decide.rs` `tick.rs` | 换前景窗口时 `switch_at` + 清跨进程缓存；头 500ms 无光标且指针没动就先不显示 | 修「一进鲸坞图标不在光标侧，敲一下才吸附」 |

### 3.1 现在的手感（6ms 一拍，跟光标）

| 位移 | 到位（90%） |
| --- | --- |
| 8px（同一行打字） | ≈35ms |
| 30px（换行） | ≈65ms |
| 900px（点击定位） | ≈200–260ms（受 `MAX_SPEED` 限制） |

单元测试锁住了这些不变量：`spring_never_teleports`、`spring_respects_max_speed`、
`caret_small_steps_arrive_fast`、`caret_big_jump_is_visible`、`caret_tiers_get_softer_with_distance`。

## 4. 怎么验

1. **硬切是否消失**：Word/PPT 里点不同段落、按回车、切到浏览器再切回来 —— 图标应当「滑过去」。
2. **收起再出现**：点任务栏取消聚焦，再点回输入框 —— 应当从消失处飞向新光标（1.5s 内）。
3. **回车发送**：在鲸坞输入框打字后回车 —— 光标回到行首，图标应在 200ms 量级内跟过去。
4. 逐拍定位用 `ITNG_TRACE=1`（写 `trace-<日期>.log`：probe / held / desired / pos / painted / moved）。

注意：钩子 DLL 换名后（`bin\input-tip-hook-x64-<hash>.dll`），**已经加载旧 DLL 的目标进程仍跑旧代码**，
所以「回车」那条要在重启目标应用（如 DSH-Web）后再验。

## 5. 还欠的（下一轮）

1. **Office 没有可用的第二路光标**（12-10 只读探针实测：`--estimate-test <WINWORD pid> 0` 命中的是功能区
   那个 393×22 的输入框，推算点 `(1147,21)` —— **Word 文档区不是 Edit 元素**，所以「文本+字体推算」
   对文档区无效，GTI 灭拍只能 hold）。原计划：`[inject] exes` 与 `BUILTIN_INJECT_EXES` 都不含 `WINWORD.EXE`/`POWERPNT.EXE`，
   `[caret] estimate=false` 关掉了推算，`anchor` 只认 Edit/TextPattern 且要求小于窗口一半（Word 文档区必然被拒）。
   建议按此顺序试：①把 Office 加进注入名单实测 TSF（日志 `st=` 直接看状态码）；②UIA `TextPattern2` 专用路径。
2. **鲸坞里偏移偏大**：注入给的是 TSF 行盒矩形，跟随偏移按它算；需要拿真实截图逐像素比对锚点盒子（`robot` 的
   `anchor` 是头不是整张画布，51×51 画布里 inset 不为 0）。
3. **hold 语义**：`typing` 时桥接仍无上限（1.5s/3s 窗口之外）。若 Office 那两路都拿不到，建议改成
   「超过 350ms 就不再声称在光标处」并配合淡出，而不是钉在旧位置。

## 6. 验收（2026-12-10 19:40 老大确认）

| 项 | 结论 |
| --- | --- |
| 浏览器 / Electron 跟随 | 已恢复 |
| 切应用的移动 | 已实现，飞行速度后来定为 7000px/s（「合适，不再调」） |
| 鲸坞图标偏移 | 未复现；可疑项是注入沿用旧矩形，已被 `plausible()` + 101 降级拦住。再复现按 §5 第 2 条取截图 + `ITNG_TRACE=1` |
| Word/PPT 灭拍 hold | 仍在：GTI 是唯一可用来源（见 §5 第 1 条的只读探针结论） |

## 6.1 部署与生效（重要）

- 钩子 DLL 按内容哈希换名（`bin\input-tip-hook-x64-<hash>.dll`），但**已经加载旧 DLL 的进程仍跑旧代码**：
  微信、Word、浏览器这类常驻进程要重启一次才吃得上 `LAST_GOOD_MS 1500 → 200`。在那之前，
  宿主侧的 `plausible()` 是唯一防线。
- 鲸坞「偏移偏大」的推测：多半同样是陈旧注入矩形（图标停在上一个插入点）。重启后再复验一次，
  若仍有系统性偏移，再拿截图逐像素比对锚点盒子。
- 帧率：`perf-<日期>.log` 里看 `tick 平均/最大`。切应用落地那 200ms 应当是 6ms 一节拍；
  若仍出现 40ms+ 的单拍，说明还有别的阻塞调用（下一个嫌疑是 `ime::detect`）。
