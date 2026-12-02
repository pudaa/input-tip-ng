# 慢速跟随测量：指针每步 2px、20ms 一步，逐步比对窗口与指针
#
# 为什么单独一个脚本：tools/measure-follow.ps1 只做大跨度跳转（>12px/拍），
# 那会顺带点亮 robot 的「转头」表情，掩盖「位置变了但不重画」的缺陷。
# 慢速移动才是老大报告的复现条件。
#
# 用法：
#   pwsh -NoProfile -File tools\measure-slow-follow.ps1
#   pwsh -NoProfile -File tools\measure-slow-follow.ps1 -KeepRunning
#
# 判据（修复后）：err>3px 的采样应接近 0，最长连续滞后 < 60ms。

param(
    [switch]$KeepRunning,
    [string]$Exe = "",
    [int]$StepPx = 2,
    [int]$StepMs = 12,
    # 机器人是弹簧跟随，慢速移动时本来就会拖 6~12px；文字/圆点用默认 4
    [int]$TolPx = 4
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\input-tip-ng.exe' }
if (-not (Test-Path $Exe)) { Write-Host "找不到产物：$Exe" -ForegroundColor Red; exit 1 }

# 固定用 mouse 跟随：auto 在有 caret 的窗口会跟光标，测不出「跟鼠标」这条路
$liveCfg = Join-Path $env:LOCALAPPDATA 'input-tip-ng\config.ini'
$cfgPath = Join-Path $env:TEMP 'itng-slow-follow.ini'
(Get-Content -LiteralPath $liveCfg) -replace '^follow=.*', 'follow=mouse' | Set-Content -LiteralPath $cfgPath -Encoding utf8

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class SlowProbe {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
}
'@

function Find-SymbolWindow {
    $script:found = [IntPtr]::Zero
    $cb = [SlowProbe+EnumProc] {
        param($h, $l)
        $sb = New-Object System.Text.StringBuilder 128
        [SlowProbe]::GetClassName($h, $sb, 128) | Out-Null
        if ($sb.ToString() -eq 'InputTipNgSymbolWindow') { $script:found = $h }
        return $true
    }
    [SlowProbe]::EnumWindows($cb, [IntPtr]::Zero) | Out-Null
    return $script:found
}

Get-Process input-tip-ng -ErrorAction SilentlyContinue | Stop-Process -Force -Confirm:$false
Start-Sleep -Milliseconds 900

$hwnd = [IntPtr]::Zero
$env:ITNG_CONFIG = $cfgPath
try {
    for ($attempt = 0; $attempt -lt 2 -and $hwnd -eq [IntPtr]::Zero; $attempt++) {
        Start-Process -FilePath $Exe -WorkingDirectory (Split-Path -Parent $Exe) | Out-Null
        for ($i = 0; $i -lt 40; $i++) {
            Start-Sleep -Milliseconds 250
            $hwnd = Find-SymbolWindow
            if ($hwnd -ne [IntPtr]::Zero) { break }
            if (-not (Get-Process input-tip-ng -ErrorAction SilentlyContinue)) { break }
        }
    }
} finally {
    Remove-Item Env:ITNG_CONFIG -ErrorAction SilentlyContinue
}
if ($hwnd -eq [IntPtr]::Zero) { Write-Host '拿不到提示窗口（进程没起来？）' -ForegroundColor Red; exit 1 }

# 先落在一个稳定点上，等淡入结束
[SlowProbe]::SetCursorPos(500, 400) | Out-Null
Start-Sleep -Milliseconds 800
$r0 = New-Object SlowProbe+RECT
$c0 = New-Object SlowProbe+POINT
[SlowProbe]::GetWindowRect($hwnd, [ref]$r0) | Out-Null
[SlowProbe]::GetCursorPos([ref]$c0) | Out-Null
$dx0 = $r0.L - $c0.X
$dy0 = $r0.T - $c0.Y
Write-Host ("基准偏移: ({0},{1})，窗口 {2}x{3}" -f $dx0, $dy0, ($r0.R - $r0.L), ($r0.B - $r0.T))

$samples = New-Object System.Collections.ArrayList
$errs = New-Object System.Collections.ArrayList
$sizes = New-Object System.Collections.ArrayList
$run = 0
$maxRun = 0
$maxErr = 0
$bad = 0

function Sample-Point([int]$x, [int]$y) {
    [SlowProbe]::SetCursorPos($x, $y) | Out-Null
    Start-Sleep -Milliseconds $StepMs
    $r = New-Object SlowProbe+RECT
    [SlowProbe]::GetWindowRect($hwnd, [ref]$r) | Out-Null
    $c = New-Object SlowProbe+POINT
    [SlowProbe]::GetCursorPos([ref]$c) | Out-Null
    $err = [Math]::Max([Math]::Abs(($r.L - $c.X) - $dx0), [Math]::Abs(($r.T - $c.Y) - $dy0))
    [void]$errs.Add($err)
    [void]$sizes.Add("$($r.R - $r.L)x$($r.B - $r.T)")
    return $err
}

# 横向 500 -> 1100，再纵向 400 -> 900，全用 2px 小步
$path = @()
for ($x = 500; $x -le 1100; $x += $StepPx) { $path += ,@($x, 400) }
for ($y = 400; $y -le 900; $y += $StepPx) { $path += ,@(1100, $y) }

foreach ($p in $path) {
    $err = Sample-Point $p[0] $p[1]
    if ($err -gt $TolPx) {
        $bad++
        $run++
        if ($run -gt $maxRun) { $maxRun = $run }
    } else {
        $run = 0
    }
    if ($err -gt $maxErr) { $maxErr = $err }
}

$sorted = $errs | Sort-Object
$n = $sorted.Count
$p95 = $sorted[[Math]::Min($n - 1, [int]($n * 0.95))]
Write-Host ("采样 {0} 次：err>{5}px {1} 次（{2:P1}），P95={3}px，最大={4}px" -f $n, $bad, ($bad / $n), $p95, $maxErr, $TolPx)
Write-Host ("最长连续滞后：{0} 拍（约 {1}ms）" -f $maxRun, ($maxRun * $StepMs))
Write-Host ("窗口尺寸集合：" + (($sizes | Select-Object -Unique) -join ' / '))
if ($bad -eq 0) { Write-Host 'PASS：慢速移动全程贴合' -ForegroundColor Green }
else { Write-Host 'FAIL：慢速移动存在滞后' -ForegroundColor Yellow }

if (-not $KeepRunning) {
    Get-Process input-tip-ng -ErrorAction SilentlyContinue | Stop-Process -Force -Confirm:$false
    Write-Host '已停止（加 -KeepRunning 可留着跑）'
}
