$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class LigpitDesktopNative {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder text, int maxCount);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder text, int maxCount);
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdcBlt, uint nFlags);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
  public static bool SetTopmost(IntPtr hWnd, bool topmost) {
    IntPtr after = topmost ? new IntPtr(-1) : new IntPtr(-2);
    return SetWindowPos(hWnd, after, 0, 0, 0, 0, (uint)(0x0001 | 0x0002 | 0x0040));
  }
  [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
  [DllImport("user32.dll")] public static extern bool AllowSetForegroundWindow(int dwProcessId);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  public class WindowInfo {
    public long hwnd;
    public int pid;
    public string title;
    public string className;
    public bool visible;
    public bool iconic;
    public int left;
    public int top;
    public int right;
    public int bottom;
    public int width;
    public int height;
    public int area;
  }
  public static uint GetWindowProcessId(IntPtr hWnd) {
    uint processId = 0;
    GetWindowThreadProcessId(hWnd, out processId);
    return processId;
  }
  public static uint GetWindowThread(IntPtr hWnd) {
    uint processId = 0;
    return GetWindowThreadProcessId(hWnd, out processId);
  }
  public static string GetWindowText(IntPtr hWnd) {
    StringBuilder text = new StringBuilder(512);
    int length = GetWindowTextW(hWnd, text, text.Capacity);
    return length > 0 ? text.ToString() : "";
  }
  public static string GetClassName(IntPtr hWnd) {
    StringBuilder text = new StringBuilder(256);
    int length = GetClassNameW(hWnd, text, text.Capacity);
    return length > 0 ? text.ToString() : "";
  }
  public static int[] GetWindowRectArray(IntPtr hWnd) {
    RECT rect;
    if (!GetWindowRect(hWnd, out rect)) { return null; }
    return new int[] { rect.Left, rect.Top, rect.Right, rect.Bottom };
  }
  public static List<WindowInfo> GetTopLevelWindows(int processId) {
    List<WindowInfo> list = new List<WindowInfo>();
    EnumWindows(delegate(IntPtr hWnd, IntPtr lParam) {
      uint pid = 0;
      GetWindowThreadProcessId(hWnd, out pid);
      if ((int)pid != processId) { return true; }
      WindowInfo info = new WindowInfo();
      info.hwnd = hWnd.ToInt64();
      info.pid = (int)pid;
      info.title = GetWindowText(hWnd);
      info.className = GetClassName(hWnd);
      info.visible = IsWindowVisible(hWnd);
      info.iconic = IsIconic(hWnd);
      int[] rect = GetWindowRectArray(hWnd);
      if (rect != null) {
        info.left = rect[0];
        info.top = rect[1];
        info.right = rect[2];
        info.bottom = rect[3];
        info.width = rect[2] - rect[0];
        info.height = rect[3] - rect[1];
        if (info.width > 0 && info.height > 0) { info.area = info.width * info.height; }
      }
      list.Add(info);
      return true;
    }, IntPtr.Zero);
    return list;
  }
}
"@

$requestJson = $env:LIGPIT_DESKTOP_REQUEST
if ([string]::IsNullOrWhiteSpace($requestJson)) { throw 'LIGPIT_DESKTOP_REQUEST is missing' }
$request = $null
try {
  $request = $requestJson | ConvertFrom-Json
} catch {
  throw "LIGPIT_DESKTOP_REQUEST is not valid JSON: $($_.Exception.Message)"
}
$desktopPath = ''
if ($null -ne $request.desktopPath) { $desktopPath = [string]$request.desktopPath }
$windowPath = ''
if ($null -ne $request.windowPath) { $windowPath = [string]$request.windowPath }
$pidValue = 0
if ($null -ne $request.processId) { $pidValue = [int]$request.processId }
if ([string]::IsNullOrWhiteSpace($desktopPath)) { throw 'desktopPath is missing' }

function Ensure-Parent([string]$Path) {
  $parent = [System.IO.Path]::GetDirectoryName($Path)
  if ($parent -and -not [System.IO.Directory]::Exists($parent)) {
    [void][System.IO.Directory]::CreateDirectory($parent)
  }
}

function Get-ProcessNameForPid([int]$ProcessId) {
  if ($ProcessId -le 0) { return '' }
  try {
    return [string](Get-Process -Id $ProcessId -ErrorAction Stop).ProcessName
  } catch {
    return ''
  }
}

function Get-ForegroundInfo {
  $h = [LigpitDesktopNative]::GetForegroundWindow()
  $p = [int][LigpitDesktopNative]::GetWindowProcessId($h)
  return [ordered]@{
    hwnd = [int64]($h.ToInt64())
    pid = $p
    title = [string][LigpitDesktopNative]::GetWindowText($h)
    className = [string][LigpitDesktopNative]::GetClassName($h)
    process = [string](Get-ProcessNameForPid $p)
  }
}

function Test-BitmapHasContent($Bitmap) {
  $w = $Bitmap.Width
  $h = $Bitmap.Height
  if ($w -le 0 -or $h -le 0) { return $false }
  $first = $Bitmap.GetPixel([int]($w / 2), [int]($h / 2))
  $stepX = [Math]::Max(1, [int]($w / 12))
  $stepY = [Math]::Max(1, [int]($h / 12))
  for ($y = 0; $y -lt $h; $y += $stepY) {
    for ($x = 0; $x -lt $w; $x += $stepX) {
      $c = $Bitmap.GetPixel($x, $y)
      if ([Math]::Abs($c.R - $first.R) -gt 8 -or [Math]::Abs($c.G - $first.G) -gt 8 -or [Math]::Abs($c.B - $first.B) -gt 8) {
        return $true
      }
    }
  }
  return $false
}

$handle = [IntPtr]::Zero
$targetTitle = ''
$selectedWindow = $null
$targetWindows = @()
if ($pidValue -gt 0) {
  for ($attempt = 0; $attempt -lt 20; $attempt += 1) {
    try {
      $targetWindows = @([LigpitDesktopNative]::GetTopLevelWindows($pidValue))
      $visible = @($targetWindows | Where-Object { $_.visible -and $_.width -gt 0 -and $_.height -gt 0 })
      $candidates = @($visible | Where-Object { $_.width -ge 300 -and $_.height -ge 200 })
      if ($candidates.Count -eq 0) { $candidates = $visible }
      if ($candidates.Count -eq 0) { $candidates = @($targetWindows | Where-Object { $_.title }) }
      if ($candidates.Count -gt 0) {
        $best = $null
        $bestScore = [int64](-1)
        foreach ($candidate in $candidates) {
          $score = [int64]($candidate.area)
          if ($candidate.title -ieq 'Ligpit') { $score += [int64]1000000000 }
          if ($score -gt $bestScore) {
            $best = $candidate
            $bestScore = $score
          }
        }
        $selectedWindow = $best
        if ($null -ne $selectedWindow -and $selectedWindow.width -gt 0) { break }
      }
    } catch {
      $targetWindows = @()
    }
    Start-Sleep -Milliseconds 150
  }
}
if ($null -ne $selectedWindow) {
  $handle = [IntPtr]::new([int64]($selectedWindow.hwnd))
  $targetTitle = [string]$selectedWindow.title
}

$broughtToFront = $false
$topmostSet = $false
$bringError = ''
if ($handle -ne [IntPtr]::Zero) {
  try {
    if ([LigpitDesktopNative]::IsIconic($handle)) {
      [void][LigpitDesktopNative]::ShowWindow($handle, 9)
    } else {
      [void][LigpitDesktopNative]::ShowWindow($handle, 5)
    }
    $topmostSet = [LigpitDesktopNative]::SetTopmost($handle, $true)
    [void][LigpitDesktopNative]::BringWindowToTop($handle)
    $fg = [LigpitDesktopNative]::GetForegroundWindow()
    $fgThread = [LigpitDesktopNative]::GetWindowThread($fg)
    $targetThread = [LigpitDesktopNative]::GetWindowThread($handle)
    $currentThread = [LigpitDesktopNative]::GetCurrentThreadId()
    $attachedFg = $false
    $attachedTarget = $false
    if ($fgThread -ne 0 -and $fgThread -ne $currentThread) {
      $attachedFg = [LigpitDesktopNative]::AttachThreadInput($currentThread, $fgThread, $true)
    }
    if ($targetThread -ne 0 -and $targetThread -ne $currentThread -and $targetThread -ne $fgThread) {
      $attachedTarget = [LigpitDesktopNative]::AttachThreadInput($currentThread, $targetThread, $true)
    }
    try {
      [void][LigpitDesktopNative]::AllowSetForegroundWindow(-1)
      [LigpitDesktopNative]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero)
      [LigpitDesktopNative]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
      [void][LigpitDesktopNative]::SetForegroundWindow($handle)
      [void][LigpitDesktopNative]::BringWindowToTop($handle)
    } finally {
      if ($attachedFg) { [void][LigpitDesktopNative]::AttachThreadInput($currentThread, $fgThread, $false) }
      if ($attachedTarget) { [void][LigpitDesktopNative]::AttachThreadInput($currentThread, $targetThread, $false) }
    }
    Start-Sleep -Milliseconds 500
    $foregroundNow = Get-ForegroundInfo
    if ($foregroundNow.hwnd -eq $handle.ToInt64() -or ($pidValue -gt 0 -and $foregroundNow.pid -eq $pidValue)) {
      $broughtToFront = $true
    } else {
      try {
        $shell = New-Object -ComObject WScript.Shell
        [void]$shell.AppActivate($pidValue)
        Start-Sleep -Milliseconds 500
        $foregroundNow = Get-ForegroundInfo
        if ($foregroundNow.hwnd -eq $handle.ToInt64() -or ($pidValue -gt 0 -and $foregroundNow.pid -eq $pidValue)) {
          $broughtToFront = $true
        } else {
          $bringError = "foreground stayed on $($foregroundNow.title) (pid $($foregroundNow.pid), $($foregroundNow.process))"
        }
      } catch {
        $bringError = $_.Exception.Message
      }
    }
  } catch {
    $bringError = $_.Exception.Message
  }
} else {
  $bringError = 'Ligpit window handle was not found'
}

if ($topmostSet -and $handle -ne [IntPtr]::Zero) {
  [void][LigpitDesktopNative]::SetTopmost($handle, $true)
  Start-Sleep -Milliseconds 150
}
$foregroundAtCapture = Get-ForegroundInfo

$windowInfo = [ordered]@{
  ok = $false
  path = $windowPath
  error = ''
}

try {
  $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $desktopBitmap = New-Object System.Drawing.Bitmap($bounds.Width, $bounds.Height)
  $desktopGraphics = [System.Drawing.Graphics]::FromImage($desktopBitmap)
  try {
    $desktopGraphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    Ensure-Parent $desktopPath
    $desktopBitmap.Save($desktopPath, [System.Drawing.Imaging.ImageFormat]::Png)
  } finally {
    $desktopGraphics.Dispose()
    $desktopBitmap.Dispose()
  }
  $desktopInfo = [ordered]@{
    ok = $true
    path = $desktopPath
    width = $bounds.Width
    height = $bounds.Height
    bytes = (Get-Item -LiteralPath $desktopPath).Length
  }

  if (-not [string]::IsNullOrWhiteSpace($windowPath)) {
    if ($handle -ne [IntPtr]::Zero) {
      $rect = [LigpitDesktopNative]::GetWindowRectArray($handle)
      if ($null -ne $rect) {
        $left = [int]$rect[0]
        $top = [int]$rect[1]
        $right = [int]$rect[2]
        $bottom = [int]$rect[3]
        $width = $right - $left
        $height = $bottom - $top
        if ($width -gt 0 -and $height -gt 0) {
          $captured = $false
          $method = ''
          $warnings = @()
          $capturedWidth = 0
          $capturedHeight = 0
          try {
            $windowBitmap = New-Object System.Drawing.Bitmap($width, $height)
            $windowGraphics = [System.Drawing.Graphics]::FromImage($windowBitmap)
            $printOk = $false
            try {
              $hdc = $windowGraphics.GetHdc()
              try {
                $printOk = [LigpitDesktopNative]::PrintWindow($handle, $hdc, 2)
              } finally {
                $windowGraphics.ReleaseHdc($hdc)
              }
            } finally {
              $windowGraphics.Dispose()
            }
            if ($printOk -and (Test-BitmapHasContent $windowBitmap)) {
              Ensure-Parent $windowPath
              $windowBitmap.Save($windowPath, [System.Drawing.Imaging.ImageFormat]::Png)
              $captured = $true
              $method = 'printwindow'
              $capturedWidth = $width
              $capturedHeight = $height
            } else {
              $warnings += "PrintWindow returned $printOk or a blank image"
            }
            $windowBitmap.Dispose()
          } catch {
            $warnings += "PrintWindow failed: $($_.Exception.Message)"
          }
          if (-not $captured) {
            try {
              $screen = [System.Windows.Forms.SystemInformation]::VirtualScreen
              $clampLeft = [Math]::Max($left, $screen.Left)
              $clampTop = [Math]::Max($top, $screen.Top)
              $clampRight = [Math]::Min($right, $screen.Right)
              $clampBottom = [Math]::Min($bottom, $screen.Bottom)
              if ($clampRight -gt $clampLeft -and $clampBottom -gt $clampTop) {
                $cropWidth = $clampRight - $clampLeft
                $cropHeight = $clampBottom - $clampTop
                if ($clampLeft -gt $left -or $clampTop -gt $top -or $clampRight -lt $right -or $clampBottom -lt $bottom) {
                  $warnings += 'window is larger than the screen; saved the part that fits'
                }
                $cropBitmap = New-Object System.Drawing.Bitmap($cropWidth, $cropHeight)
                $cropGraphics = [System.Drawing.Graphics]::FromImage($cropBitmap)
                try {
                  $sourcePoint = New-Object System.Drawing.Point($clampLeft, $clampTop)
                  $size = New-Object System.Drawing.Size($cropWidth, $cropHeight)
                  $cropGraphics.CopyFromScreen($sourcePoint, [System.Drawing.Point]::Empty, $size)
                } finally {
                  $cropGraphics.Dispose()
                }
                Ensure-Parent $windowPath
                $cropBitmap.Save($windowPath, [System.Drawing.Imaging.ImageFormat]::Png)
                $cropBitmap.Dispose()
                $captured = $true
                $method = 'copyfromscreen'
                $capturedWidth = $cropWidth
                $capturedHeight = $cropHeight
              } else {
                $warnings += 'window rect is outside the virtual screen'
              }
            } catch {
              $warnings += "CopyFromScreen failed: $($_.Exception.Message)"
            }
          }
          if ($captured) {
            $windowInfo.ok = $true
            $windowInfo.method = $method
            $windowInfo.width = $capturedWidth
            $windowInfo.height = $capturedHeight
            $windowInfo.bytes = (Get-Item -LiteralPath $windowPath).Length
            $windowInfo.warnings = @($warnings)
          } else {
            $windowInfo.error = ($warnings -join '; ')
          }
        } else {
          $windowInfo.error = "window rect has no area: $left,$top,$right,$bottom"
        }
      } else {
        $windowInfo.error = 'could not read the Ligpit window rect'
      }
    } else {
      $windowInfo.error = 'Ligpit window handle was not found'
    }
  } else {
    $windowInfo.error = 'windowPath is missing'
  }
} finally {
  if ($topmostSet -and $handle -ne [IntPtr]::Zero) {
    [void][LigpitDesktopNative]::SetTopmost($handle, $false)
  }
}

$result = [ordered]@{
  ok = $true
  desktop = $desktopInfo
  window = $windowInfo
  foreground = $foregroundAtCapture
  target = [ordered]@{
    hwnd = [int64]($handle.ToInt64())
    pid = $pidValue
    title = $targetTitle
    className = $(if ($null -ne $selectedWindow) { [string]$selectedWindow.className } else { '' })
    left = $(if ($null -ne $selectedWindow) { [int]$selectedWindow.left } else { 0 })
    top = $(if ($null -ne $selectedWindow) { [int]$selectedWindow.top } else { 0 })
    width = $(if ($null -ne $selectedWindow) { [int]$selectedWindow.width } else { 0 })
    height = $(if ($null -ne $selectedWindow) { [int]$selectedWindow.height } else { 0 })
  }
  windows = @($targetWindows | ForEach-Object {
    [ordered]@{
      hwnd = [int64]($_.hwnd)
      title = [string]$_.title
      className = [string]$_.className
      visible = [bool]$_.visible
      iconic = [bool]$_.iconic
      left = [int]$_.left
      top = [int]$_.top
      width = [int]$_.width
      height = [int]$_.height
    }
  })
  pinnedForPicture = [bool]$topmostSet
  broughtToFront = [bool]$broughtToFront
  bringError = $bringError
}
[Console]::Out.WriteLine(($result | ConvertTo-Json -Compress -Depth 6))
