# Installs the finished Windows app for this user, starts it, and removes it
# again. It is for the machines of GitHub, because it would take away the
# HarborTerm that you use.
#
#   tools\test-package\windows.ps1 target\release\bundle\nsis\HarborTerm_0.0.1_x64-setup.exe

param([Parameter(Mandatory)][string]$Setup)

$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'This test removes an installed HarborTerm, so it only runs in CI.' }

function Assert-That([bool]$Condition, [string]$What) {
    if (-not $Condition) { throw "Wrong: $What" }
    Write-Host "Fine: $What"
}

function Find-Entry([string]$Root) {
    $key = "${Root}:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*"
    Get-ItemProperty $key -ErrorAction SilentlyContinue | Where-Object DisplayName -eq 'HarborTerm'
}

# This decides whether Windows asks for an administrator.
$text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes((Resolve-Path $Setup)))
Assert-That ($text -match 'requestedExecutionLevel level="asInvoker"') 'the installer asks for no administrator'

$run = Start-Process $Setup -ArgumentList '/S' -Wait -PassThru
Assert-That ($run.ExitCode -eq 0) 'the installer ends well'
$folder = Join-Path $env:LOCALAPPDATA 'HarborTerm'
foreach ($file in 'harborterm-desktop.exe', 'libopenconnect-5.dll', 'licenses\SOURCES.txt') {
    Assert-That (Test-Path (Join-Path $folder $file)) "$file is there"
}
Assert-That ([bool](Find-Entry 'HKCU')) 'Windows lists the app for this user'
Assert-That (-not (Find-Entry 'HKLM')) 'Windows does not list it for everybody'

$env:HARBORTERM_DATA = Join-Path $env:RUNNER_TEMP 'harborterm-data'
$app = Start-Process (Join-Path $folder 'harborterm-desktop.exe') -PassThru
$end = (Get-Date).AddSeconds(60)
do {
    Start-Sleep 1
    $app.Refresh()
} until ($app.HasExited -or $app.MainWindowTitle -or (Get-Date) -gt $end)
Assert-That (-not $app.HasExited) 'the app stays open'
Assert-That ($app.MainWindowTitle -eq 'HarborTerm') 'its window opens'
Assert-That (Test-Path (Join-Path $env:HARBORTERM_DATA 'hosts.db')) 'it saves its hosts'
Assert-That ($app.CloseMainWindow() -and $app.WaitForExit(20000)) 'it closes with its window'

# The uninstaller goes on in a copy of itself, so there is nothing to wait for.
Start-Process (Join-Path $folder 'uninstall.exe') -ArgumentList '/S' -Wait
$end = (Get-Date).AddSeconds(60)
while ((Test-Path (Join-Path $folder '*.dll')) -and (Get-Date) -lt $end) { Start-Sleep 1 }
Assert-That (-not (Test-Path (Join-Path $folder '*.dll'))) 'the uninstaller takes the libraries away'
Assert-That (-not (Find-Entry 'HKCU')) 'Windows does not list the app any more'
