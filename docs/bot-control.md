# 机器人外部控制协议

常驻进程启动后会创建一个命名管道：

    \\.\pipe\input-tip-ng-bot

一行一条 UTF-8 命令，key=value 用空格分隔，换行结束。服务端只负责收，
解析与呈现都在机器人皮肤里；文字/圆点皮肤不受影响。

## 命令

### 心情（内置表情）

    mood nod hold=800
    mood=blink
    mood think hold=1600

- 名称：idle / blink / look-left / look-right / look / nod / think
- hold：毫秒，可选；不给就按内置表情自己的时长

### 任意姿势（参数化）

    pose open=0.2 yaw=0.6 pitch=0.4 drop=0.1 squash=0.2 ttl=1500

- open 0..1（眼睛开合）
- yaw -1..1（左右看；正数向右）
- pitch -1..1（抬头/低头）
- drop -0.2..0.3（整体下移，占头直径的比例）
- squash -1..1（竖向压扁）
- ttl 毫秒（默认 1500，最长 60000），到点自动释放回内置表情

也可以省略 pose 直接给字段：open=0.2 yaw=0.6 ttl=800。

### 释放

    clear

## 命令行

    input-tip-ng.exe --bot "pose yaw=0.8 ttl=1200"
    input-tip-ng.exe --bot "mood nod hold=600"
    input-tip-ng.exe --bot clear

退出码：0 已投递；1 连不上/写入失败；2 用法错误。

## 行为约定

- 外部 pose 优先级最高：钉住期间内置表情/眨眼让路，到 ttl 自动恢复；
- 跟随时序不受影响：落点仍由 Motion 决定，表情只改姿态；
- 管道只接受本机连接（PIPE_REJECT_REMOTE_CLIENTS）。
