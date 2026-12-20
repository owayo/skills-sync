# Exercise the installer only on an isolated GitHub-hosted Windows runner.
param([string] $Setup, [string] $Binary, [string] $Version)
$ErrorActionPreference = 'Stop'
$root = Join-Path $env:LOCALAPPDATA 'Programs\Skills Sync'
$app = Join-Path $root 'skills-sync.exe'
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'Skills Sync.lnk'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\dev.skills-sync.desktop'
if ($env:GITHUB_ACTIONS -ne 'true' -or (Test-Path $root) -or (Test-Path $link) -or (Test-Path $key)) {
    throw 'Expected a clean Actions runner'
}
$previousHome = $env:SKILLS_SYNC_HOME
$testHome = Join-Path $env:TEMP ([guid]::NewGuid().ToString('N'))
$worker = $null
$other = $null
try {
    $env:SKILLS_SYNC_HOME = $testHome
    $data = New-Item -ItemType Directory -Path "$testHome/.skills-sync" -Force
    @{
        enabled = $true
        key = [guid]::NewGuid().ToString('N') + [guid]::NewGuid().ToString('N')
        folders = @( (Join-Path $testHome 'skills') )
    } | ConvertTo-Json | Set-Content "$data/settings.json" -Encoding utf8NoBOM
    foreach ($pass in 1..2) {
        $run = Start-Process -FilePath $Setup -ArgumentList '/S' -Wait -PassThru
        if ($run.ExitCode -ne 0) { throw "Installation failed on pass $pass" }
        if ((Get-FileHash $Binary).Hash -ne (Get-FileHash $app).Hash) { throw 'Wrong binary' }
        if ((Get-FileHash "$root\LICENSE").Hash -ne (Get-FileHash LICENSE).Hash) { throw 'Wrong license' }
        if ((Get-ItemProperty $key).DisplayVersion -ne $Version) { throw 'Wrong version' }
        if (-not (Test-Path $link)) { throw 'Missing Start menu shortcut' }
        if (Get-Process -Name 'skills-sync' -ErrorAction SilentlyContinue | Where-Object Path -eq $app) {
            throw 'Silent installation must leave the app stopped'
        }
        if ($pass -eq 1) {
            $worker = Start-Process -FilePath $app -ArgumentList '--headless' -PassThru
            $marker = Join-Path $data 'headless.running'
            for ($i = 0; $i -lt 100 -and -not (Test-Path $marker) -and -not $worker.HasExited; $i++) {
                Start-Sleep -Milliseconds 100
            }
            if ($worker.HasExited -or -not (Test-Path $marker)) { throw 'Worker did not start' }
        }
    }
    if (-not $worker.HasExited -or $worker.ExitCode -ne 0) { throw 'Worker did not shut down cleanly' }

    # 終了要求を扱わない旧版を模擬し、別の場所の同名プロセスが残ることを確かめる。
    $otherApp = Join-Path $testHome 'skills-sync.exe'
    Copy-Item "$env:SystemRoot/System32/ping.exe" $app -Force
    Copy-Item $app $otherApp
    $worker = Start-Process $app -ArgumentList '-t 127.0.0.1' -WindowStyle Hidden -PassThru
    $other = Start-Process $otherApp -ArgumentList '-t 127.0.0.1' -WindowStyle Hidden -PassThru
    $run = Start-Process $Setup -ArgumentList '/S' -Wait -PassThru
    if ($run.ExitCode -ne 0 -or -not $worker.HasExited -or $other.HasExited) {
        throw 'Update failed to stop only the installed copy'
    }
    if ((Get-FileHash $Binary).Hash -ne (Get-FileHash $app).Hash) { throw 'Update did not replace the binary' }
} finally {
    if ($other -and -not $other.HasExited) { $other.Kill(); $other.WaitForExit() }
    if ($worker -and -not $worker.HasExited) { $worker.Kill(); $worker.WaitForExit() }
    $env:SKILLS_SYNC_HOME = $previousHome
    Remove-Item -LiteralPath $testHome -Recurse -Force
}
# A negative ID selects the same icon resource that GPUI loads, regardless of its index.
Add-Type -AssemblyName System.Drawing.Common
foreach ($size in 16, 32) {
    $icon = [System.Drawing.Icon]::ExtractIcon($app, -1, $size)
    if ($null -eq $icon) { throw "Missing app icon (resource 1, $size px)" }
    $icon.Dispose()
}
$run = Start-Process -FilePath (Join-Path $root 'Uninstall.exe') -ArgumentList '/S' -Wait -PassThru
if ($run.ExitCode -ne 0 -or (Test-Path $app) -or (Test-Path "$root\LICENSE") -or (Test-Path $key) -or (Test-Path $link)) {
    throw 'Uninstall failed'
}
