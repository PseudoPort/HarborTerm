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

function Save-Picture([string]$Name) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = [System.Drawing.Bitmap]::new($screen.Width, $screen.Height)
    $canvas = [System.Drawing.Graphics]::FromImage($picture)
    $canvas.CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
    New-Item -ItemType Directory -Force (Join-Path $env:RUNNER_TEMP 'pictures') | Out-Null
    $picture.Save((Join-Path $env:RUNNER_TEMP "pictures\$Name.png"))
}

function Open-App {
    $app = Start-Process (Join-Path $folder 'harborterm-desktop.exe') -PassThru
    $end = (Get-Date).AddSeconds(60)
    do {
        Start-Sleep 1
        $app.Refresh()
    } until ($app.HasExited -or $app.MainWindowTitle -or (Get-Date) -gt $end)
    Assert-That (-not $app.HasExited) 'the app stays open'
    Assert-That ($app.MainWindowTitle -eq 'HarborTerm') 'its window opens'
    $app
}

function Close-App([System.Diagnostics.Process]$App, [string]$When, [int]$Limit) {
    $start = Get-Date
    $asked = $App.CloseMainWindow()
    $closed = $App.WaitForExit(1000 * $Limit)
    $seconds = [int]((Get-Date) - $start).TotalSeconds
    $App.Refresh()
    $state = if ($closed) { 'closed' } else { "open, answers: $($App.Responding), window: '$($App.MainWindowTitle)'" }
    Write-Host "Closing it ${When}: asked $asked, $state after $seconds s"
    $closed
}

# Tells what an app that does not close is waiting for.
function Show-Threads([System.Diagnostics.Process]$App) {
    Get-CimInstance Win32_Process -Filter "Name = 'msedgewebview2.exe'" |
        ForEach-Object { Write-Host "web view $($_.ProcessId) of $($_.ParentProcessId), since $($_.CreationDate)" }
    $debugger = "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\cdb.exe"
    if (Test-Path $debugger) { & $debugger -pv -p $App.Id -c '~*k 40; qd' | Out-Host }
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
$app = Open-App
Assert-That (Test-Path (Join-Path $env:HARBORTERM_DATA 'hosts.db')) 'it saves its hosts'
# The first start of the web view takes a while, and the window closes after it.
$early = Close-App $app 'right after its start' 90
if (-not $early) { Save-Picture 'closed-early' } else { $app = Open-App }
Start-Sleep 15
Save-Picture 'open'
$late = Close-App $app 'after a while' 20
if (-not $late) { Show-Threads $app }
Assert-That $late 'it closes with its window'
Assert-That $early 'it closes right after its start'

# The uninstaller goes on in a copy of itself, so there is nothing to wait for.
Start-Process (Join-Path $folder 'uninstall.exe') -ArgumentList '/S' -Wait
$end = (Get-Date).AddSeconds(60)
while ((Test-Path (Join-Path $folder '*.dll')) -and (Get-Date) -lt $end) { Start-Sleep 1 }
Assert-That (-not (Test-Path (Join-Path $folder '*.dll'))) 'the uninstaller takes the libraries away'
Assert-That (-not (Find-Entry 'HKCU')) 'Windows does not list the app any more'
