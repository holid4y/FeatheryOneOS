# Installs and updates FeatheryOne Link (the phone app's service) and Tailscale on this Windows.
$ErrorActionPreference = 'Continue'
$dir = Split-Path -Parent $MyInvocation.MyCommand.Path
$log = Join-Path $dir 'install.log'
function Log($m) { "$(Get-Date -Format s) $m" | Add-Content -Encoding UTF8 $log }
if ((Test-Path $log) -and (Get-Item $log).Length -gt 200KB) { Remove-Item $log -Force }

$hostName = ''
try { $hostName = (Get-Content -Raw (Join-Path $dir 'config.json') | ConvertFrom-Json).windows_host } catch { Log "config.json unreadable: $_" }

$ts = Join-Path $env:ProgramFiles 'Tailscale\tailscale.exe'
if (-not (Test-Path $ts)) {
    $msi = Get-ChildItem (Join-Path $dir 'tailscale-setup-*-amd64.msi') -ErrorAction SilentlyContinue | Sort-Object Name | Select-Object -Last 1
    if ($msi) {
        Log "installing $($msi.Name)"
        $p = Start-Process msiexec.exe -ArgumentList "/i `"$($msi.FullName)`" /quiet /norestart TS_UNATTENDEDMODE=always" -Wait -PassThru
        Log "msiexec exited with $($p.ExitCode)"
    } else { Log 'Tailscale installer is not in the folder' }
}
if (Test-Path $ts) {
    $state = $null
    for ($i = 0; $i -lt 15 -and -not $state; $i++) {
        try { $state = (& $ts status --json 2>$null | Out-String | ConvertFrom-Json).BackendState } catch { }
        if (-not $state) { Start-Sleep -Seconds 2 }
    }
    if ($state -eq 'NeedsLogin' -or $state -eq 'NoState') {
        $out = Join-Path $env:TEMP 'featheryone-tailscale-up.txt'
        Remove-Item $out -ErrorAction SilentlyContinue
        $upArgs = @('up', '--unattended', '--timeout=15m')
        if ($hostName) { $upArgs += "--hostname=$hostName" }
        Start-Process $ts -ArgumentList $upArgs -WindowStyle Hidden -RedirectStandardError $out
        for ($i = 0; $i -lt 30; $i++) {
            Start-Sleep -Seconds 1
            $m = Select-String -Path $out -Pattern 'https://login\.tailscale\.com/\S+' -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($m) { Start-Process $m.Matches[0].Value; Log 'Tailscale login opened in the browser'; break }
        }
    } elseif ($state -eq 'Running') {
        $setArgs = @('set', '--unattended=true')
        if ($hostName) { $setArgs += "--hostname=$hostName" }
        $out = & $ts @setArgs 2>&1 | Out-String
        if ($LASTEXITCODE -ne 0) { Log "tailscale set: $($out.Trim())" }
    } else { Log "Tailscale is $state" }
}

$exe = Join-Path $dir 'featheryone-link.exe'
$installed = Join-Path $env:ProgramFiles 'FeatheryOne\featheryone-link.exe'
if (Test-Path $exe) {
    $svc = Get-Service FeatheryOneLink -ErrorAction SilentlyContinue
    $same = (Test-Path $installed) -and ((Get-FileHash $exe).Hash -eq (Get-FileHash $installed).Hash)
    if (-not $svc -or -not $same) {
        $out = & $exe install 2>&1 | Out-String
        Log "service ($LASTEXITCODE): $($out.Trim())"
    } elseif ($svc.Status -ne 'Running') {
        Start-Service FeatheryOneLink -ErrorAction SilentlyContinue
        Log 'the service was stopped; started it'
    }
}
