param(
    [switch]$EnableStartup,
    [switch]$Launch
)

$ErrorActionPreference = 'Stop'
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Split-Path -Parent $ScriptDir

$ExeSource = Join-Path $RepoRoot 'target\release\gantry-system-edition.exe'
if (-not (Test-Path $ExeSource)) {
    $AltSource = Join-Path $RepoRoot 'gantry-system-edition.exe'
    if (Test-Path $AltSource) {
        $ExeSource = $AltSource
    } else {
        throw "Could not find gantry-system-edition.exe. Run cargo build --release first or extract the release zip."
    }
}

$InstallDir = Join-Path $env:LOCALAPPDATA 'Programs\Gantry-System-Edition'
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

# Stop running instance cleanly before replacing exe
Get-Process -Name 'gantry-system-edition' -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300

$ExeDest = Join-Path $InstallDir 'gantry-system-edition.exe'
Copy-Item -LiteralPath $ExeSource -Destination $ExeDest -Force

$StartMenuDir = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$ShortcutPath = Join-Path $StartMenuDir 'Gantry System Edition.lnk'
$wsh = New-Object -ComObject WScript.Shell
$sc = $wsh.CreateShortcut($ShortcutPath)
$sc.TargetPath = $ExeDest
$sc.WorkingDirectory = $InstallDir
$sc.IconLocation = "$ExeDest,0"
$sc.Description = 'Gantry: System Edition - 3rd-party app and dev platform updater'
$sc.Save()

if ($EnableStartup) {
    $RunKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    Set-ItemProperty -Path $RunKey -Name 'GantrySystemEdition' -Value "`"$ExeDest`" --tray"
    Write-Host "Registered Windows startup key (tray mode)."
}

Write-Host "Installed Gantry: System Edition to $ExeDest"
Write-Host "Start Menu shortcut: $ShortcutPath"

if ($Launch) {
    Start-Process -FilePath $ExeDest
}
