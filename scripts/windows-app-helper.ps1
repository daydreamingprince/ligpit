$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding

$requestJson = $env:LIGPIT_HELPER_REQUEST
if ([string]::IsNullOrWhiteSpace($requestJson)) {
  [Console]::Error.WriteLine('LIGPIT_HELPER_REQUEST is missing')
  exit 1
}
try {
  $request = $requestJson | ConvertFrom-Json
} catch {
  [Console]::Error.WriteLine("LIGPIT_HELPER_REQUEST is not valid JSON: $($_.Exception.Message)")
  exit 1
}
$Action = ''
if ($null -ne $request.action) { $Action = [string]$request.action }
$Arg1 = ''
if ($null -ne $request.arg1) { $Arg1 = [string]$request.arg1 }
$Arg2 = ''
if ($null -ne $request.arg2) { $Arg2 = [string]$request.arg2 }
$Arg3 = ''
if ($null -ne $request.arg3) { $Arg3 = [string]$request.arg3 }

function Get-ExtendedPath([string]$Path) {
  if ($Path.StartsWith('\\?\')) { return $Path }
  return '\\?\' + ($Path -replace '/', '\')
}

function Write-Json($Value) {
  Write-Output ($Value | ConvertTo-Json -Compress -Depth 6)
}

$script:WebViewPolicySubKey = 'Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments'
$script:WebViewPolicyValue = 'ligpit.exe'

function Get-PolicyRoot([string]$Hive) {
  if ($Hive -eq 'HKLM') { return [Microsoft.Win32.Registry]::LocalMachine }
  return [Microsoft.Win32.Registry]::CurrentUser
}

function Read-WebViewPolicy([string]$Hive) {
  $root = Get-PolicyRoot $Hive
  $key = $root.OpenSubKey($script:WebViewPolicySubKey, $false)
  if ($null -eq $key) {
    return [ordered]@{ keyExisted = $false; valueExisted = $false; value = $null; kind = $null }
  }
  try {
    $value = $key.GetValue($script:WebViewPolicyValue, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    if ($null -eq $value) {
      return [ordered]@{ keyExisted = $true; valueExisted = $false; value = $null; kind = $null }
    }
    return [ordered]@{
      keyExisted = $true
      valueExisted = $true
      value = [string]$value
      kind = [string]$key.GetValueKind($script:WebViewPolicyValue)
    }
  } finally {
    $key.Close()
  }
}

function Set-WebViewPolicyValue([string]$Hive, [string]$Arguments) {
  $root = Get-PolicyRoot $Hive
  $key = $root.OpenSubKey($script:WebViewPolicySubKey, $true)
  if ($null -eq $key) { $key = $root.CreateSubKey($script:WebViewPolicySubKey) }
  if ($null -eq $key) { throw "could not open or create WebView2 policy key for $Hive" }
  try {
    $key.SetValue($script:WebViewPolicyValue, $Arguments, [Microsoft.Win32.RegistryValueKind]::String)
  } finally {
    $key.Close()
  }
}

function Remove-WebViewPolicyValue([string]$Hive, [bool]$RemoveEmptyKey) {
  $root = Get-PolicyRoot $Hive
  $key = $root.OpenSubKey($script:WebViewPolicySubKey, $true)
  if ($null -eq $key) { return }
  try {
    $key.DeleteValue($script:WebViewPolicyValue, $false)
    if ($RemoveEmptyKey -and $key.ValueCount -eq 0 -and $key.SubKeyCount -eq 0) {
      $key.Close()
      $key = $null
      $root.DeleteSubKey($script:WebViewPolicySubKey, $false)
    }
  } finally {
    if ($null -ne $key) { $key.Close() }
  }
}

try {
  switch ($Action) {
    'known-paths' {
      Write-Json ([ordered]@{
        profile = [Environment]::GetFolderPath('UserProfile')
        documents = [Environment]::GetFolderPath('MyDocuments')
        appdata = [Environment]::GetFolderPath('ApplicationData')
        localappdata = [Environment]::GetFolderPath('LocalApplicationData')
      })
    }

    'get-documents' {
      $keyPath = 'Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders'
      $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($keyPath, $false)
      if ($null -eq $key) { throw 'User Shell Folders registry key is missing' }
      $raw = $key.GetValue('Personal', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
      $kind = [string]$key.GetValueKind('Personal')
      $key.Close()
      Write-Json ([ordered]@{
        value = [string]$raw
        kind = $kind
        resolved = [Environment]::GetFolderPath('MyDocuments')
      })
    }

    'resolve-documents' {
      Write-Json ([ordered]@{ resolved = [Environment]::GetFolderPath('MyDocuments') })
    }

    'set-documents' {
      $keyPath = 'Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders'
      $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($keyPath, $true)
      if ($null -eq $key) { throw 'User Shell Folders registry key is missing' }
      $key.SetValue('Personal', $Arg1, [Microsoft.Win32.RegistryValueKind]::ExpandString)
      $key.Close()
      Write-Json ([ordered]@{ ok = $true; set = $Arg1 })
    }

    'restore-documents' {
      $state = Get-Content -LiteralPath $Arg1 -Raw -Encoding UTF8 | ConvertFrom-Json
      $kind = [Microsoft.Win32.RegistryValueKind]$state.kind
      $keyPath = 'Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders'
      $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($keyPath, $true)
      if ($null -eq $key) { throw 'User Shell Folders registry key is missing' }
      $key.SetValue('Personal', [string]$state.value, $kind)
      $key.Close()
      Write-Json ([ordered]@{ ok = $true; restored = [string]$state.value; kind = [string]$state.kind })
    }

    'write-extended' {
      $ext = Get-ExtendedPath $Arg1
      $bytes = [Convert]::FromBase64String($Arg2)
      $parent = [IO.Path]::GetDirectoryName($Arg1)
      if ($parent -and -not [IO.Directory]::Exists((Get-ExtendedPath $parent))) {
        [void][IO.Directory]::CreateDirectory((Get-ExtendedPath $parent))
      }
      [IO.File]::WriteAllBytes($ext, $bytes)
      Write-Json ([ordered]@{ ok = $true; length = $bytes.Length })
    }

    'read-extended' {
      $ext = Get-ExtendedPath $Arg1
      if (-not [IO.File]::Exists($ext)) { throw "file not found: $Arg1" }
      $bytes = [IO.File]::ReadAllBytes($ext)
      Write-Output ([Convert]::ToBase64String($bytes))
    }

    'exists-extended' {
      $ext = Get-ExtendedPath $Arg1
      Write-Json ([ordered]@{ exists = [IO.File]::Exists($ext); directory = [IO.Directory]::Exists($ext) })
    }

    'set-readonly' {
      $ext = Get-ExtendedPath $Arg1
      if ($Arg2 -eq 'true') {
        [IO.File]::SetAttributes($ext, [IO.FileAttributes]::ReadOnly)
      } else {
        [IO.File]::SetAttributes($ext, [IO.FileAttributes]::Normal)
      }
      Write-Json ([ordered]@{ ok = $true; attributes = [string][IO.File]::GetAttributes($ext) })
    }

    'get-attributes' {
      $ext = Get-ExtendedPath $Arg1
      $isFile = [IO.File]::Exists($ext)
      $isDirectory = [IO.Directory]::Exists($ext)
      if (-not $isFile -and -not $isDirectory) { throw "path not found: $Arg1" }
      $attrs = [IO.File]::GetAttributes($ext)
      $readOnly = (([int]$attrs -band [int][IO.FileAttributes]::ReadOnly) -ne 0)
      $hidden = (([int]$attrs -band [int][IO.FileAttributes]::Hidden) -ne 0)
      Write-Json ([ordered]@{ attributes = [string]$attrs; readOnly = $readOnly; hidden = $hidden; file = $isFile; directory = $isDirectory })
    }

    'list-extended' {
      $ext = Get-ExtendedPath $Arg1
      $names = @()
      foreach ($entry in [IO.Directory]::GetFileSystemEntries($ext)) {
        $names += [IO.Path]::GetFileName($entry)
      }
      Write-Json ([ordered]@{ names = $names })
    }

    'remove-tree' {
      $ext = Get-ExtendedPath $Arg1
      if ([IO.Directory]::Exists($ext)) {
        [IO.Directory]::Delete($ext, $true)
      } elseif ([IO.File]::Exists($ext)) {
        [IO.File]::Delete($ext)
      }
      Write-Json ([ordered]@{ ok = $true })
    }

    'hold-file' {
      $handle = [System.IO.File]::Open($Arg1, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)
      [Console]::Out.WriteLine('LOCKED')
      [Console]::Out.Flush()
      try {
        [void][Console]::In.ReadLine()
      } finally {
        $handle.Close()
      }
    }

    'close-window' {
      $pidToClose = [int]$Arg1
      $process = $null
      try { $process = [System.Diagnostics.Process]::GetProcessById($pidToClose) } catch { }
      if ($null -eq $process -or $process.HasExited) {
        Write-Json ([ordered]@{ found = $false; closed = $false; exited = $true; title = '' })
        break
      }
      $process.Refresh()
      $title = $process.MainWindowTitle
      $hadWindow = $process.MainWindowHandle -ne [IntPtr]::Zero
      $closed = $false
      $method = ''
      $taskkillExit = $null
      $taskkillOutput = ''
      $exited = $false
      if ($hadWindow -and $title) {
        try {
          $closed = $process.CloseMainWindow()
          if ($closed) { $method = 'CloseMainWindow' }
        } catch {
          $taskkillOutput = $_.Exception.Message
        }
        if ($closed) { $exited = $process.WaitForExit(1500) }
      }
      if (-not $exited) {
        try {
          $taskkillOutput = ((& taskkill.exe /PID $pidToClose 2>&1 | Out-String).Trim())
          $taskkillExit = $LASTEXITCODE
          if ($taskkillExit -eq 0) {
            $closed = $true
            if ($method) { $method = "$method;taskkill" } else { $method = 'taskkill' }
          }
        } catch {
          if (-not $taskkillOutput) { $taskkillOutput = $_.Exception.Message }
        }
        $exited = $process.WaitForExit(3500)
        if ($exited -and -not $closed) { $closed = $true }
      }
      Write-Json ([ordered]@{
        found = $true
        hadWindow = $hadWindow
        closed = $closed
        method = $method
        taskkillExit = $taskkillExit
        taskkillOutput = $taskkillOutput
        exited = $exited
        title = $title
      })
    }

    'process-info' {
      $pidToRead = [int]$Arg1
      $found = $false
      $title = ''
      $responding = $false
      $path = ''
      try {
        $process = [System.Diagnostics.Process]::GetProcessById($pidToRead)
        $found = -not $process.HasExited
        if ($found) {
          $title = $process.MainWindowTitle
          $responding = $process.Responding
          $path = $process.MainModule.FileName
        }
      } catch { }
      Write-Json ([ordered]@{ pid = $pidToRead; alive = $found; title = $title; responding = $responding; path = $path })
    }

    'foreground-window' {
      Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class LigpitForegroundNative {
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder text, int maxCount);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder text, int maxCount);
  public static uint ProcessId(IntPtr hWnd) {
    uint pid = 0;
    GetWindowThreadProcessId(hWnd, out pid);
    return pid;
  }
  public static string Title(IntPtr hWnd) {
    StringBuilder text = new StringBuilder(512);
    int length = GetWindowTextW(hWnd, text, text.Capacity);
    return length > 0 ? text.ToString() : "";
  }
  public static string ClassName(IntPtr hWnd) {
    StringBuilder text = new StringBuilder(256);
    int length = GetClassNameW(hWnd, text, text.Capacity);
    return length > 0 ? text.ToString() : "";
  }
}
"@
      $foregroundHandle = [LigpitForegroundNative]::GetForegroundWindow()
      $foregroundPid = [int][LigpitForegroundNative]::ProcessId($foregroundHandle)
      $foregroundProcess = ''
      if ($foregroundPid -gt 0) {
        try { $foregroundProcess = [string](Get-Process -Id $foregroundPid -ErrorAction Stop).ProcessName } catch { }
      }
      Write-Json ([ordered]@{
        hwnd = [int64]($foregroundHandle.ToInt64())
        pid = $foregroundPid
        title = [string][LigpitForegroundNative]::Title($foregroundHandle)
        className = [string][LigpitForegroundNative]::ClassName($foregroundHandle)
        process = $foregroundProcess
      })
    }

    'windows-of' {
      Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class LigpitWindowList {
  public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc callback, IntPtr lParam);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder text, int maxCount);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder text, int maxCount);
  public static List<string[]> Of(uint wanted) {
    List<string[]> found = new List<string[]>();
    EnumWindows(delegate (IntPtr hWnd, IntPtr lParam) {
      uint pid = 0;
      GetWindowThreadProcessId(hWnd, out pid);
      if (pid == wanted) {
        StringBuilder title = new StringBuilder(512);
        StringBuilder name = new StringBuilder(256);
        GetWindowTextW(hWnd, title, title.Capacity);
        GetClassNameW(hWnd, name, name.Capacity);
        found.Add(new string[] { title.ToString(), name.ToString(), IsWindowVisible(hWnd) ? "1" : "0" });
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@
      $rows = @()
      foreach ($window in [LigpitWindowList]::Of([uint32]$Arg1)) {
        $rows += [ordered]@{ title = $window[0]; className = $window[1]; visible = ($window[2] -eq '1') }
      }
      Write-Json ([ordered]@{ windows = @($rows) })
    }

    'processes' {
      $prefix = $Arg1
      $rows = @()
      $titles = @{}
      try {
        foreach ($p in Get-Process) {
          if ($p.MainWindowTitle) { $titles[[int]$p.Id] = $p.MainWindowTitle }
        }
      } catch { }
      foreach ($p in Get-CimInstance Win32_Process) {
        $name = [string]$p.Name
        $exe = [string]$p.ExecutablePath
        $cmd = [string]$p.CommandLine
        $isOurs = $false
        if ($prefix -and $exe -and $exe.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)) { $isOurs = $true }
        if ($name -ieq 'ligpit.exe') { $isOurs = $true }
        if ($name -ieq 'msedgewebview2.exe') { $isOurs = $true }
        if ($cmd -and $cmd.Contains('--ligpit-ocr-helper')) { $isOurs = $true }
        if ($cmd -and $cmd.Contains('--ligpit-pdf-helper')) { $isOurs = $true }
        if ($cmd -and $cmd.Contains('windows-app-helper.ps1')) { $isOurs = $true }
        if ($isOurs) {
          $title = ''
          if ($titles.ContainsKey([int]$p.ProcessId)) { $title = $titles[[int]$p.ProcessId] }
          $rows += [ordered]@{
            pid = [int]$p.ProcessId
            parent = [int]$p.ParentProcessId
            name = $name
            path = $exe
            command = $cmd
            title = $title
          }
        }
      }
      Write-Json ([ordered]@{ processes = $rows })
    }

    'elevation' {
      $identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
      $principal = [System.Security.Principal.WindowsPrincipal]::new($identity)
      $isAdmin = $principal.IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)
      $groups = (& whoami /groups) -join "`n"
      $integrity = (($groups -split "`r?`n") | Where-Object { $_ -match 'S-1-16-' } | Select-Object -First 1)
      Write-Json ([ordered]@{
        user = [string]$identity.Name
        isAdmin = [bool]$isAdmin
        integrity = $(if ($integrity) { $integrity.Trim() } else { '' })
        whoami = ((& whoami) | Out-String).Trim()
      })
    }

    'webview2-version' {
      $root = 'C:\Program Files (x86)\Microsoft\EdgeWebView\Application'
      $versions = @()
      if ([IO.Directory]::Exists($root)) {
        $versions = @(Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object { $_.Name })
      }
      $running = @()
      try {
        foreach ($p in Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'") {
          if ($p.ExecutablePath) { $running += [string]$p.ExecutablePath }
        }
      } catch { }
      Write-Json ([ordered]@{ installRoot = $root; versions = @($versions); runningPaths = @($running | Select-Object -Unique) })
    }

    'port-listeners' {
      $port = [int]$Arg1
      $listeners = @()
      try {
        foreach ($connection in Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue) {
          $listeners += [ordered]@{
            address = [string]$connection.LocalAddress
            port = [int]$connection.LocalPort
            pid = [int]$connection.OwningProcess
          }
        }
      } catch { }
      if ($listeners.Count -eq 0) {
        try {
          $needle = ':' + $port
          foreach ($line in (& netstat -ano -p tcp 2>$null)) {
            if ($line -match '^\s*TCP\s+(\S+):(\d+)\s+(\S+):(\d+)\s+LISTENING\s+(\d+)\s*$') {
              $address = $Matches[1]
              $localPort = [int]$Matches[2]
              $owningPid = [int]$Matches[5]
              if ($localPort -eq $port) {
                $listeners += [ordered]@{ address = [string]$address; port = $localPort; pid = $owningPid }
              }
            }
          }
        } catch { }
      }
      Write-Json ([ordered]@{ listeners = $listeners })
    }

    'webview-policy-get' {
      Write-Json ([ordered]@{
        HKLM = Read-WebViewPolicy 'HKLM'
        HKCU = Read-WebViewPolicy 'HKCU'
      })
    }

    'webview-policy-set' {
      $results = [ordered]@{}
      foreach ($hive in @('HKLM', 'HKCU')) {
        try {
          Set-WebViewPolicyValue $hive $Arg1
          $results[$hive] = [ordered]@{ ok = $true }
        } catch {
          $results[$hive] = [ordered]@{ ok = $false; error = $_.Exception.Message }
        }
      }
      Write-Json $results
    }

    'webview-policy-clear' {
      $results = [ordered]@{}
      foreach ($hive in @('HKLM', 'HKCU')) {
        try {
          Remove-WebViewPolicyValue $hive $false
          $results[$hive] = [ordered]@{ ok = $true }
        } catch {
          $results[$hive] = [ordered]@{ ok = $false; error = $_.Exception.Message }
        }
      }
      Write-Json $results
    }

    'webview-policy-restore' {
      $state = Get-Content -LiteralPath $Arg1 -Raw -Encoding UTF8 | ConvertFrom-Json
      $results = [ordered]@{}
      foreach ($hive in @('HKLM', 'HKCU')) {
        try {
          $prop = $state.PSObject.Properties[$hive]
          if ($null -ne $prop) { $saved = $prop.Value } else { $saved = $null }
          $root = Get-PolicyRoot $hive
          $key = $root.OpenSubKey($script:WebViewPolicySubKey, $true)
          $removeKey = $false
          if ($null -ne $key) {
            try {
              if ($null -ne $saved -and $saved.valueExisted) {
                $kind = [Microsoft.Win32.RegistryValueKind]::String
                if ($saved.kind) {
                  try { $kind = [Microsoft.Win32.RegistryValueKind][string]$saved.kind } catch { }
                }
                $key.SetValue($script:WebViewPolicyValue, [string]$saved.value, $kind)
              } else {
                $key.DeleteValue($script:WebViewPolicyValue, $false)
                if ($null -ne $saved -and -not $saved.keyExisted) { $removeKey = $true }
              }
            } finally {
              $key.Close()
              $key = $null
            }
            if ($removeKey) {
              $probe = $root.OpenSubKey($script:WebViewPolicySubKey, $false)
              if ($null -ne $probe) {
                $empty = ($probe.ValueCount -eq 0 -and $probe.SubKeyCount -eq 0)
                $probe.Close()
                if ($empty) { $root.DeleteSubKey($script:WebViewPolicySubKey, $false) }
              }
            }
          }
          $results[$hive] = [ordered]@{ ok = $true }
        } catch {
          $results[$hive] = [ordered]@{ ok = $false; error = $_.Exception.Message }
        }
      }
      Write-Json $results
    }

    default {
      throw "unknown helper action: $Action"
    }
  }
} catch {
  [Console]::Error.WriteLine($_.Exception.Message)
  exit 1
}
