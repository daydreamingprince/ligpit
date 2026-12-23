param(
  [Parameter(Mandatory = $true, Position = 0)][string]$Path,
  [Parameter(Position = 1)][int]$ProcessId = 0
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

if ($ProcessId -gt 0) {
  try {
    $process = [System.Diagnostics.Process]::GetProcessById($ProcessId)
    $process.Refresh()
    $handle = $process.MainWindowHandle
    if ($handle -ne [IntPtr]::Zero) {
      Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class LigpitDesktopWindow {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
}
"@
      [void][LigpitDesktopWindow]::ShowWindow($handle, 5)
      [void][LigpitDesktopWindow]::SetForegroundWindow($handle)
      Start-Sleep -Milliseconds 500
    }
  } catch {
    # The window may already be closing; the desktop is still captured.
  }
}

$bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bitmap = New-Object System.Drawing.Bitmap($bounds.Width, $bounds.Height)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
try {
  $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
  $parent = [System.IO.Path]::GetDirectoryName($Path)
  if ($parent -and -not [System.IO.Directory]::Exists($parent)) {
    [void][System.IO.Directory]::CreateDirectory($parent)
  }
  $bitmap.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
  $result = [ordered]@{
    ok = $true
    path = $Path
    width = $bounds.Width
    height = $bounds.Height
    bytes = (Get-Item -LiteralPath $Path).Length
  }
  [Console]::Out.WriteLine(($result | ConvertTo-Json -Compress))
} finally {
  $graphics.Dispose()
  $bitmap.Dispose()
}
