#Requires -Version 5.1
# Installs, starts and uninstalls Moorlet. Run only in a disposable Windows Sandbox, under a fresh
# standard account (see the windows-sandbox-test skill), with setup.exe and package.json (the
# .json that scripts/package.ps1 writes next to the installer) beside this file.
# -Desktop runs on the sandbox's own desktop (WDAGUtilityAccount), where Moorlet can open its
# windows, so that the uninstaller's graceful close is exercised too.
param([switch]$Desktop)
$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if ($Desktop) {
    if ($env:USERNAME -ne 'WDAGUtilityAccount' -or $PSScriptRoot -notlike 'C:\Users\Public\Moorlet-*') { throw 'Use the disposable sandbox desktop' }
} elseif ($env:USERNAME -notlike 'MoorletTest*' -or
    !(Test-Path 'C:\Users\WDAGUtilityAccount') -or
    ([Security.Principal.WindowsPrincipal]$identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator) -or
    $PSScriptRoot -notlike 'C:\Users\Public\Moorlet-*') { throw 'Use a disposable sandbox account' }

$setup = Join-Path $PSScriptRoot 'setup.exe'
$manifest = Get-Content (Join-Path $PSScriptRoot 'package.json') -Raw | ConvertFrom-Json
$folder = Join-Path $env:LOCALAPPDATA 'Moorlet'
$exe = Join-Path $folder 'moorlet.exe'
$uninstall = Join-Path $folder 'uninstall.exe'
$registered = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Moorlet'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Moorlet.lnk'

Add-Type -Namespace Moorlet -Name Win -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern IntPtr FindWindow(string cls, string title);
'@

function Confirm-Result($value, [string]$message) {
    if (!$value) { throw "FAIL $message" }
    "PASS $message"
}
function Get-Startup { (Get-ItemProperty -LiteralPath $run -Name 'Moorlet' -ErrorAction SilentlyContinue).Moorlet }
function Invoke-Package([string]$path) {
    $job = Start-Process -WindowStyle Hidden -FilePath $path -ArgumentList '/S' -PassThru
    if (!$job.WaitForExit(60000)) { throw "Timeout $path" }
    Confirm-Result ($job.ExitCode -eq 0) "Exit code 0 for $(Split-Path $path -Leaf)"
}

# Installation.
Confirm-Result ((Get-Item $setup).VersionInfo.ProductVersion -eq $manifest.Version) "Installer version $($manifest.Version)"
Invoke-Package $setup
Confirm-Result (Test-Path -LiteralPath $exe) 'Installed moorlet.exe'
Confirm-Result ((Get-FileHash -LiteralPath $exe).Hash -eq $manifest.ExecutableSha256) 'Installed executable matches the build'
Confirm-Result (Test-Path -LiteralPath (Join-Path $folder 'THIRD-PARTY-NOTICES.txt')) 'Installed third-party notices'
Confirm-Result (Test-Path -LiteralPath $uninstall) 'Installed uninstaller'
Confirm-Result (Test-Path -LiteralPath $shortcut) 'Start menu shortcut'
$entry = Get-ItemProperty -LiteralPath $registered
Confirm-Result ($entry.DisplayVersion -eq $manifest.Version -and $entry.DisplayName -eq 'Moorlet' -and $entry.Publisher -eq 'devohmycode') 'Uninstall entry in Apps'
Confirm-Result ($entry.UninstallString -eq "`"$uninstall`"") 'Uninstall command'

# Start Moorlet, as the finish page would, and give it its sign-in entry as its own switch does.
$app = Start-Process -FilePath $exe -PassThru
$window = [IntPtr]::Zero
for ($i = 0; $i -lt 120 -and $window -eq [IntPtr]::Zero -and !$app.HasExited; $i++) {
    Start-Sleep -Milliseconds 250
    $window = [Moorlet.Win]::FindWindow('MoorletWindow', $null)
}
$started = $window -ne [IntPtr]::Zero
if (!$started) {
    $state = if ($app.HasExited) { "exited with code $($app.ExitCode)" } else { 'still running, no window' }
    "NOTE Moorlet after 30 s: $state; session $([Diagnostics.Process]::GetCurrentProcess().SessionId); adapters: $((Get-CimInstance Win32_VideoController | ForEach-Object Name) -join ', ')"
}
if ($Desktop) { Confirm-Result $started 'Moorlet started and opened its windows on the desktop' }
if ($started) { 'PASS Moorlet started and opened its windows' } else { "NOTE Moorlet did not open its windows in this session (exited: $($app.HasExited))" }
"NOTE running before uninstall: $((Get-Process moorlet -ErrorAction SilentlyContinue | ForEach-Object { $_.Path }) -join ', ')"
New-ItemProperty -LiteralPath $run -Name 'Moorlet' -Value "`"$exe`"" -PropertyType String -Force | Out-Null

# Uninstallation: Moorlet closes, its files, shortcut, entries and sign-in value go.
Invoke-Package $uninstall
for ($i = 0; $i -lt 80 -and ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $registered)); $i++) { Start-Sleep -Milliseconds 150 }
if ($started) {
    Confirm-Result ([Moorlet.Win]::FindWindow('MoorletWindow', $null) -eq [IntPtr]::Zero) 'Uninstaller closed Moorlet'
}
Confirm-Result ($app.WaitForExit(5000)) 'Moorlet process ended'
Confirm-Result (!(Test-Path -LiteralPath $folder)) 'Removed the installation folder'
Confirm-Result (!(Test-Path -LiteralPath $shortcut)) 'Removed the Start menu shortcut'
Confirm-Result (!(Test-Path -LiteralPath $registered)) 'Removed the uninstall entry'
Confirm-Result (!(Get-Startup)) 'Removed the sign-in value of this copy'
'PASS Moorlet installer'
