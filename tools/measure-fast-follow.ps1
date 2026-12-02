param([string]$Exe = "", [int]$DurationMs = 2500, [string]$Mood = "", [int]$HoldMs = 0)
$ErrorActionPreference='Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $root 'target\release\input-tip-ng.exe' }
$liveCfg = Join-Path $env:LOCALAPPDATA 'input-tip-ng\config.ini'
$cfgPath = Join-Path $env:TEMP 'itng-fast-follow.ini'
(Get-Content -LiteralPath $liveCfg) -replace '^follow=.*','follow=mouse' -replace '^jitter_px=.*','jitter_px=0' | Set-Content -LiteralPath $cfgPath -Encoding utf8

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Diagnostics;
using System.Threading;
using System.Runtime.InteropServices;
public class FastMover {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  public static IntPtr Find() {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h,l) => { var sb=new StringBuilder(128); GetClassName(h,sb,128); if(sb.ToString()=="InputTipNgSymbolWindow") found=h; return true; }, IntPtr.Zero);
    return found;
  }
  public static string Run(IntPtr hwnd, int dx0, int dy0, int durationMs) {
    var sw = Stopwatch.StartNew();
    var gaps = new List<double>(); var lags = new List<double>();
    int lastL = int.MinValue; double lastT = 0; int maxStep = 0; long samples = 0;
    while (sw.ElapsedMilliseconds < durationMs) {
      double t = sw.Elapsed.TotalMilliseconds;
      int px = (int)(1280 + 650 * Math.Sin(t / 170.0));
      int py = (int)(720 + 280 * Math.Sin(t / 110.0));
      SetCursorPos(px, py);
      RECT r; GetWindowRect(hwnd, out r);
      POINT c; GetCursorPos(out c);
      double ddx = (r.L - c.X - dx0), ddy = (r.T - c.Y - dy0);
      lags.Add(Math.Sqrt(ddx*ddx + ddy*ddy));
      samples++;
      if (r.L != lastL) {
        if (lastL != int.MinValue) { gaps.Add(t - lastT); int s=Math.Abs(r.L-lastL); if(s>maxStep) maxStep=s; }
        lastL = r.L; lastT = t;
      }
      Thread.Sleep(0);
    }
    sw.Stop();
    gaps.Sort(); lags.Sort();
    double sum=0; foreach(var g in gaps) sum+=g;
    double avg = gaps.Count>0 ? sum/gaps.Count : 0;
    double p95gap = gaps.Count>0 ? gaps[Math.Min(gaps.Count-1,(int)(gaps.Count*0.95))] : 0;
    double maxgap = gaps.Count>0 ? gaps[gaps.Count-1] : 0;
    double lagp95 = lags.Count>0 ? lags[Math.Min(lags.Count-1,(int)(lags.Count*0.95))] : 0;
    double lagmax = lags.Count>0 ? lags[lags.Count-1] : 0;
    double secs = durationMs/1000.0;
    return string.Format("更新 {0} 次/{1:N1}s = {2:N1}/s；间隔 平{3:N1} P95={4:N1} 最大{5:N1}ms；采样{6} 次；最大单步{7}px；滞后 P95={8:N1} 最大{9:N1}px",
      gaps.Count, secs, gaps.Count/secs, avg, p95gap, maxgap, samples, maxStep, lagp95, lagmax);
  }
}
'@

Get-Process | Where-Object { $_.ProcessName -like 'input-tip-ng*' } | Stop-Process -Force -Confirm:$false
Start-Sleep -Milliseconds 800
$env:ITNG_CONFIG = $cfgPath
if ($Mood) { $env:ITNG_ROBOT_MOOD = $Mood } else { Remove-Item Env:ITNG_ROBOT_MOOD -ErrorAction SilentlyContinue }
Start-Process -FilePath $Exe -WorkingDirectory (Split-Path -Parent $Exe) | Out-Null
Remove-Item Env:ITNG_CONFIG -ErrorAction SilentlyContinue
Remove-Item Env:ITNG_ROBOT_MOOD -ErrorAction SilentlyContinue
$hwnd=[IntPtr]::Zero
for ($i=0; $i -lt 40; $i++){ Start-Sleep -Milliseconds 250; $hwnd=[FastMover]::Find(); if($hwnd -ne [IntPtr]::Zero){break} }
if ($hwnd -eq [IntPtr]::Zero) { Write-Host '拿不到提示窗口'; exit 1 }
[FastMover]::SetCursorPos(900,650) | Out-Null
Start-Sleep -Milliseconds 700
$r0=New-Object FastMover+RECT; $c0=New-Object FastMover+POINT
[FastMover]::GetWindowRect($hwnd,[ref]$r0)|Out-Null; [FastMover]::GetCursorPos([ref]$c0)|Out-Null
Write-Host ([FastMover]::Run($hwnd, ($r0.L-$c0.X), ($r0.T-$c0.Y), $DurationMs))
if ($HoldMs -gt 0) { Start-Sleep -Milliseconds $HoldMs }
Get-Process | Where-Object { $_.ProcessName -like 'input-tip-ng*' } | Stop-Process -Force -Confirm:$false
