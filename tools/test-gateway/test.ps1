# The whole VPN test on one Windows computer, without administrator rights:
#
#   this program -> OpenConnect -> ocserv in WSL -> SSH host behind it
#
# Needs WSL with ocserv and python3, and these two steps first:
#   native\openconnect\build-windows.ps1
#   cargo build -p harborterm-vpn-test --bins --examples

$ErrorActionPreference = 'Stop'
$repo = Split-Path (Split-Path $PSScriptRoot)
$tester = Join-Path $repo 'target\debug\harborterm-vpn-test.exe'
$sshServer = Join-Path $repo 'target\debug\examples\ssh-server.exe'
$sshPort = 2222
$script:failed = 0

function New-Password { [Guid]::NewGuid().ToString('N') }

function Test-Case {
    param([string]$Name, [bool]$Passed, [string]$Detail)
    if ($Passed) { "PASS  $Name" } else { $script:failed++; "FAIL  $Name`n$Detail" }
}

# Runs the tester and returns its exit code and everything it printed.
function Invoke-Tester {
    param([string[]]$Arguments)
    $out = Join-Path $temp 'out.txt'
    $err = Join-Path $temp 'err.txt'
    $none = Join-Path $temp 'empty.txt'
    $process = Start-Process $tester -ArgumentList $Arguments -NoNewWindow -PassThru `
        -RedirectStandardInput $none -RedirectStandardOutput $out -RedirectStandardError $err
    $null = $process.Handle
    $time = [Diagnostics.Stopwatch]::StartNew()
    if (-not $process.WaitForExit(60000)) {
        Stop-Process -Id $process.Id -Force
        return @{ Code = -1; Text = "stopped after 60 s`n" + (Get-Content $out, $err -Raw) }
    }
    @{ Code = $process.ExitCode; Text = (Get-Content $out, $err -Raw) -join "`n"; Size = (Get-Item $out).Length; Seconds = $time.Elapsed.TotalSeconds }
}

$identity = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
Test-Case 'runs without administrator rights' `
    (-not $identity.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) 'this shell is elevated'

$temp = Join-Path ([IO.Path]::GetTempPath()) "harborterm-test-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory $temp | Out-Null
New-Item -ItemType File (Join-Path $temp 'empty.txt') | Out-Null
$gateway = (& wsl -e wslpath -a ($PSScriptRoot.Replace('\', '/'))).Trim() + '/gateway.sh'
$server = $null
$awake = $null
try {
    $vpnPassword = New-Password
    $env:HARBORTERM_VPN_PASSWORD = $vpnPassword
    $env:HARBORTERM_SSH_PASSWORD = New-Password
    $key = Join-Path $temp 'key'
    & cmd /c "ssh-keygen -q -t ed25519 -N `"`" -C test -f `"$key`""

    $log = Join-Path $temp 'ssh-server.txt'
    $server = Start-Process $sshServer -ArgumentList $sshPort, "`"$key.pub`"" -NoNewWindow -PassThru `
        -RedirectStandardOutput $log -RedirectStandardError (Join-Path $temp 'ssh-server-errors.txt')
    # WSL stops its services when no program from Windows runs in it.
    $awake = Start-Process wsl -ArgumentList '-e', 'sleep', '300' -WindowStyle Hidden -PassThru
    $pin = ($vpnPassword | & wsl -u root -e sh $gateway start $sshPort | Select-Object -Last 1)
    if ($LASTEXITCODE -ne 0 -or $pin -notlike 'pin-sha256:*') { throw 'the test gateway did not start' }
    $hostKey = Get-Content $log -TotalCount 1

    $direct = New-Object Net.Sockets.TcpClient
    $open = try { $direct.ConnectAsync('198.18.77.10', 22).Wait(3000) } catch { $false }
    $direct.Dispose()
    Test-Case 'the host is out of reach without the VPN' (-not $open) 'it answered directly'

    $sign = @('https://127.0.0.1:4443', '--user', 'tester', '--group', 'Staff', '--accept-cert', $pin)

    $run = Invoke-Tester ($sign + @('--ssh', 'tester@db1.corp.test', '--key', "`"$key`"", '--accept-host-key', $hostKey))
    Test-Case 'SSH by name and key' ($run.Code -eq 0 -and $run.Text -match 'internal-test-host') $run.Text
    Test-Case 'the app sees that the host is behind this VPN' ($run.Text -match 'db1\.corp\.test is behind this VPN') $run.Text
    Test-Case 'the gateway''s networks and names arrive' (
        $run.Text -match 'Networks\s+198\.18\.77\.0/24' -and
        $run.Text -match 'Not through VPN\s+198\.18\.77\.200/32' -and
        $run.Text -match 'Name servers\s+198\.18\.77\.53' -and
        $run.Text -match 'Names\s+(corp\.test, db\.test|db\.test, corp\.test)') $run.Text
    Test-Case 'the session ends in the normal way' ($run.Text -match 'has ended: Disconnected') $run.Text
    if ($run.Code -eq 0) { $run.Text }

    $run = Invoke-Tester ($sign + @('--ssh', 'tester@198.18.77.10', '--accept-host-key', $hostKey, '--run', '"send 20"', '-v'))
    Test-Case '20 MB over SSH by address and password' ($run.Code -eq 0 -and $run.Size -gt 20000000) (
        $run.Text.Substring(0, [Math]::Min(2000, $run.Text.Length)))
    Test-Case 'the faster UDP channel works' ($run.Text -match 'Established DTLS connection') 'only the TLS channel came up'
    '      20 MB took {0:N1} s, sign-in included' -f $run.Seconds

    $run = Invoke-Tester ($sign + @('--ssh', 'tester@nobody.corp.test'))
    Test-Case 'an unknown name is reported' ($run.Code -eq 1 -and $run.Text -match 'do not know nobody') $run.Text

    $run = Invoke-Tester ($sign + @('--ssh', 'tester@db1', '--accept-host-key', 'SHA256:wrong'))
    Test-Case 'a short name gets the gateway''s domain' ($run.Text -match 'Its address is 198\.18\.77\.10') $run.Text
    Test-Case 'a wrong SSH host key stops it' ($run.Code -eq 1 -and $run.Text -notmatch 'sign-in works') $run.Text

    $wrong = $sign.Clone(); $wrong[-1] = 'pin-sha256:wrong'
    $run = Invoke-Tester $wrong
    Test-Case 'a wrong gateway certificate stops it' ($run.Code -eq 1 -and $run.Text -notmatch 'Connected') $run.Text

    $env:HARBORTERM_VPN_PASSWORD = 'wrong'
    $run = Invoke-Tester $sign
    Test-Case 'a wrong VPN password stops it' ($run.Code -eq 1 -and $run.Text -match 'Login failed' -and $run.Text -notmatch 'Connected') $run.Text
}
finally {
    $env:HARBORTERM_VPN_PASSWORD = $null
    $env:HARBORTERM_SSH_PASSWORD = $null
    & wsl -u root -e sh $gateway stop
    foreach ($process in $server, $awake) {
        if ($process -and -not $process.HasExited) { Stop-Process -Id $process.Id -Force }
    }
    Remove-Item $temp -Recurse -Force
}

if ($script:failed) { "$script:failed failed"; exit 1 }
'All passed'
