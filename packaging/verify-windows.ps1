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
foreach ($pass in 1..2) {
    $run = Start-Process -FilePath $Setup -ArgumentList '/S' -Wait -PassThru
    if ($run.ExitCode -ne 0) { throw "Installation failed on pass $pass" }
    if ((Get-FileHash $Binary).Hash -ne (Get-FileHash $app).Hash) { throw 'Wrong binary' }
    if ((Get-ItemProperty $key).DisplayVersion -ne $Version) { throw 'Wrong version' }
    if (-not (Test-Path $link)) { throw 'Missing Start menu shortcut' }
}
$run = Start-Process -FilePath (Join-Path $root 'Uninstall.exe') -ArgumentList '/S' -Wait -PassThru
if ($run.ExitCode -ne 0 -or (Test-Path $app) -or (Test-Path $key) -or (Test-Path $link)) {
    throw 'Uninstall failed'
}
