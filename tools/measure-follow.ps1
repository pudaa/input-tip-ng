# 测量提示层跟随质量：启动 → 等窗口 → 逐点跳转测延迟 → 报尺寸
#
# 为什么必须一个脚本跑完：WorkBuddy 的工具会话会回收 Start-Process 拉起的子进程，
# 跨工具调用测量会拿不到窗口（hwnd=0），看起来像「进程崩了」。详见
# docs/handoff-2026-12-02.md §5。
#
# 用法：
#   pwsh -NoProfile -File tools\measure-follow.ps1
#   pwsh -NoProfile -File tools\measure-follow.ps1 -KeepRunning
#
# 判据（100% DPI / robot_size=22）：
#   窗口应恒为 27x27；连续移动时尺寸不能变；跳转后 ≤30ms 跟上算正常，
#   >200ms 说明「指针移动期间沿用了旧光标」那类问题回来了。

param(
    [switch]$KeepRunning,
    [string]$Exe = ""
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\input-tip-ng.exe' }
if (-not (Test-Path $Exe)) { Write-Host "找不到产物：$Exe（先 cargo build --release）" -ForegroundColor Red; exit 1 }

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class TipProbe {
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
    $cb = [TipProbe+EnumProc] {
        param($h, $l)
        $sb = New-Object System.Text.StringBuilder 128
        [TipProbe]::GetClassName($h, $sb, 128) | Out-Null
        if ($sb.ToString() -eq 'InputTipNgSymbolWindow') { $script:found = $h }
        return $true
    }
    [TipProbe]::EnumWindows($cb, [IntPtr]::Zero) | Out-Null
    return $script:found
}

Get-Process input-tip-ng -ErrorAction SilentlyContinue | Stop-Process -Force -Confirm:$false
Start-Sleep -Milliseconds 900

# 启动后最多等 10 秒把窗口等出来：进程起得来但窗口晚一点是正常现象
$hwnd = [IntPtr]::Zero
for ($attempt = 0; $attempt -lt 2 -and $hwnd -eq [IntPtr]::Zero; $attempt++) {
    Start-Process -FilePath $Exe -WorkingDirectory (Split-Path -Parent $Exe) | Out-Null
    for ($i = 0; $i -lt 40; $i++) {
        Start-Sleep -Milliseconds 250
        $hwnd = Find-SymbolWindow
        if ($hwnd -ne [IntPtr]::Zero) { break }
        if (-not (Get-Process input-tip-ng -ErrorAction SilentlyContinue)) { break }
    }
}
if ($hwnd -eq [IntPtr]::Zero) {
    Write-Host '拿不到 InputTipNgSymbolWindow：进程没起来，或单实例互斥体被旧进程占着' -ForegroundColor Red
    Write-Host '查 logs\app-<日期>.log 有没有「常驻进程已就绪」' -ForegroundColor Yellow
    exit 1
}
Write-Host "窗口句柄: $hwnd"

# 先在原地停一下，让它从淡入里出来
[TipProbe]::SetCursorPos(800, 500) | Out-Null
Start-Sleep -Milliseconds 600

$targets = @(@(900, 600), @(300, 300), @(1500, 850), @(700, 400), @(1200, 200), @(400, 800))
$lat = New-Object System.Collections.ArrayList
$sizes = New-Object System.Collections.ArrayList
$stalls = 0

foreach ($p in $targets) {
    [TipProbe]::SetCursorPos($p[0], $p[1]) | Out-Null
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $caught = $null
    for ($k = 0; $k -lt 200; $k++) {
        Start-Sleep -Milliseconds 4
        $r = New-Object TipProbe+RECT
        [TipProbe]::GetWindowRect($hwnd, [ref]$r) | Out-Null
        $c = New-Object TipProbe+POINT
        [TipProbe]::GetCursorPos([ref]$c) | Out-Null
        # 鼠标模式下落点 = 光标右下角偏移（默认 12,12），给 ±4 的容差
        $dx = $r.L - $c.X
        $dy = $r.T - $c.Y
        if ($dx -ge 8 -and $dx -le 16 -and $dy -ge 8 -and $dy -le 16) {
            $caught = $sw.ElapsedMilliseconds
            [void]$sizes.Add("$($r.R - $r.L)x$($r.B - $r.T)")
            break
        }
    }
    if ($null -eq $caught) { $caught = 999; $stalls++ }
    [void]$lat.Add($caught)
}
$sw.Stop()

Write-Host ("跳转后跟上用时(ms): " + ($lat -join ', '))
$sorted = $lat | Sort-Object
Write-Host ("最大 {0}ms，中位 {1}ms，未跟上 {2} 次" -f ($sorted[-1]), $sorted[[int]($sorted.Count / 2)], $stalls)
Write-Host ("窗口尺寸: " + (($sizes | Select-Object -Unique) -join ' / '))

if (-not $KeepRunning) {
    Get-Process input-tip-ng -ErrorAction SilentlyContinue | Stop-Process -Force -Confirm:$false
    Write-Host '已停止（加 -KeepRunning 可留着跑）'
}
