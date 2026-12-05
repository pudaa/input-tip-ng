# 设置页体检：类光标、当前光标、响应性、整窗重绘耗时。
#
# 用法（进程已在本机运行时）：
#   pwsh -NoProfile -ExecutionPolicy Bypass -File tools/probe-settings.ps1
#
# 判据：
#   - ClassCursor 不能是 0x0 —— 为 0 时窗口没有类光标，指针会挂着系统"忙"光标，
#     这就是老大反馈的"鼠标长时间处于加载状态"。
#   - ping 全部 ok=1 且 ms 很小 —— 说明消息循环没被阻塞。
#   - 整窗重绘单次应在几毫秒量级；拖滑块走的是单行重绘，比这个更快。
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
using System.Collections.Generic;
public class W {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern IntPtr GetClassLongPtrW(IntPtr hWnd, int nIndex);
  [DllImport("user32.dll")] public static extern int GetWindowLongW(IntPtr hWnd, int nIndex);
  [DllImport("user32.dll")] public static extern IntPtr LoadCursorW(IntPtr hInst, IntPtr name);
  [DllImport("user32.dll")] public static extern IntPtr GetCursor();
  [DllImport("user32.dll")] public static extern bool IsHungAppWindow(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeoutW(IntPtr hWnd, uint msg, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern bool InvalidateRect(IntPtr h, IntPtr r, bool erase);
  [DllImport("user32.dll")] public static extern bool UpdateWindow(IntPtr h);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X; public int Y; }
  public static List<IntPtr> ByClass(string cls) {
    var found = new List<IntPtr>();
    EnumWindows((h, l) => {
      var sb = new StringBuilder(256);
      GetClassNameW(h, sb, 256);
      if (sb.ToString() == cls) found.Add(h);
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
'@
$list = [W]::ByClass("InputTipNgSettings")
if ($list.Count -eq 0) { Write-Output "WINDOW_NOT_FOUND（设置窗口没开着）"; exit 1 }
$hwnd = $list[0]

$classCursor = [W]::GetClassLongPtrW($hwnd, -12)
$style = [W]::GetWindowLongW($hwnd, -16)
Write-Output ("HWND=0x{0:X}" -f [int64]$hwnd)
Write-Output ("ClassCursor=0x{0:X} null={1}  {2}" -f [int64]$classCursor, ($classCursor -eq [IntPtr]::Zero),
  $(if ($classCursor -eq [IntPtr]::Zero) { "有问题：没设类光标" } else { "正常" }))
Write-Output ("Style=0x{0:X8} CAPTION={1} THICKFRAME={2} MAXBOX={3}" -f $style,
  (($style -band 0x00C00000) -ne 0), (($style -band 0x00040000) -ne 0), (($style -band 0x00010000) -ne 0))

$old = New-Object W+POINT
[void][W]::GetCursorPos([ref]$old)
$arrow = [W]::LoadCursorW([IntPtr]::Zero, [IntPtr]32512)
[void][W]::SetCursorPos(1280, 720)
Start-Sleep -Milliseconds 250
$cur = [W]::GetCursor()
Write-Output ("CursorInside=0x{0:X} is_arrow={1}（注意：GetCursor 读的是调用线程的光标，跨进程仅作参考）" -f [int64]$cur, ($cur -eq $arrow))

for ($i = 0; $i -lt 5; $i++) {
  $res = [IntPtr]::Zero
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  $ok = [W]::SendMessageTimeoutW($hwnd, 0, [IntPtr]::Zero, [IntPtr]::Zero, 0x0002, 5000, [ref]$res)
  $sw.Stop()
  Write-Output ("  ping#{0} ok={1} ms={2} hung={3}" -f $i, $ok, $sw.ElapsedMilliseconds, [W]::IsHungAppWindow($hwnd))
}

$sw = [System.Diagnostics.Stopwatch]::StartNew()
for ($i = 0; $i -lt 20; $i++) {
  [void][W]::InvalidateRect($hwnd, [IntPtr]::Zero, $false)
  [void][W]::UpdateWindow($hwnd)
}
$sw.Stop()
Write-Output ("FullRepaint avg_ms={0}" -f [math]::Round($sw.ElapsedMilliseconds / 20.0, 2))
[void][W]::SetCursorPos($old.X, $old.Y)
