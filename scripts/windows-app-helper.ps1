param(
  [Parameter(Position = 0)][string]$Action,
  [Parameter(Position = 1)][AllowEmptyString()][string]$Arg1 = '',
  [Parameter(Position = 2)][AllowEmptyString()][string]$Arg2 = '',
  [Parameter(Position = 3)][AllowEmptyString()][string]$Arg3 = ''
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding

function Get-ExtendedPath([string]$Path) {
  if ($Path.StartsWith('\\?\')) { return $Path }
  return '\\?\' + ($Path -replace '/', '\')
}

function Write-Json($Value) {
  Write-Output ($Value | ConvertTo-Json -Compress -Depth 6)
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
      if (-not [IO.File]::Exists($ext)) { throw "file not found: $Arg1" }
      $attrs = [IO.File]::GetAttributes($ext)
      $readOnly = (([int]$attrs -band [int][IO.FileAttributes]::ReadOnly) -ne 0)
      Write-Json ([ordered]@{ attributes = [string]$attrs; readOnly = $readOnly })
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
      $closed = $process.CloseMainWindow()
      $exited = $process.WaitForExit(4000)
      Write-Json ([ordered]@{
        found = $true
        hadWindow = $hadWindow
        closed = $closed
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

    default {
      throw "unknown helper action: $Action"
    }
  }
} catch {
  [Console]::Error.WriteLine($_.Exception.Message)
  exit 1
}
