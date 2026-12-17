param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('bundle', 'install', 'uninstall', 'test-install')]
    [string] $Action,
    [Parameter(Position = 1)]
    [string] $InstallDirectory,
    [Parameter(Position = 2)]
    [ValidateSet('debug', 'release')] [string] $ProfileName = 'release',
    [string] $ExecutablePath
)
$ErrorActionPreference = 'Stop'
$id = 'dev.skills-sync.desktop'

if ($Action -in 'bundle', 'install', 'test-install') {
    if (-not $ExecutablePath) {
        $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0 -or -not $metadata.target_directory) { throw 'Cannot locate the Cargo target directory.' }
        $ExecutablePath = Join-Path $metadata.target_directory "$ProfileName/skills-sync.exe"
    }
    $ExecutablePath = (Resolve-Path -LiteralPath $ExecutablePath).Path
    if ($Action -eq 'bundle') {
        Write-Output $ExecutablePath
        return
    }
}

function Invoke-LocalInstall([string] $Operation, [string] $Directory, [string] $Programs) {
    if (-not $Directory) { throw 'Set INSTALL_DIR to an application directory.' }
    $root = [IO.Path]::GetFullPath($Directory)
    $app = Join-Path $root 'skills-sync.exe'
    $marker = Join-Path $root '.skills-sync-install'
    $link = Join-Path $Programs 'Skills Sync (Local).lnk'
    foreach ($item in $root, $app, $marker, $link) {
        if ((Test-Path -LiteralPath $item) -and
            ((Get-Item -LiteralPath $item -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Cannot use a link or junction at $item"
        }
    }
    $managed = (Test-Path -LiteralPath $marker -PathType Leaf) -and
        (Get-Content -LiteralPath $marker -Raw).Trim() -eq $id
    if ((Test-Path -LiteralPath (Join-Path $root 'Uninstall.exe')) -or
        (-not $managed -and ((Test-Path -LiteralPath $app) -or (Test-Path -LiteralPath $marker)))) {
        throw 'Existing installation is not managed by Make. Choose a different INSTALL_DIR.'
    }
    if ($Operation -eq 'uninstall' -and -not $managed) { return }
    $running = @(Get-Process -Name 'skills-sync' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $app })
    if ($Operation -eq 'uninstall') {
        if ($running.Count) { throw 'Quit Skills Sync from the system tray before uninstalling.' }
        if (Test-Path -LiteralPath $app) {
            if ($Action -eq 'test-install') {
                Remove-Item -LiteralPath $app
            } else {
                Add-Type -AssemblyName Microsoft.VisualBasic
                [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($app, 'OnlyErrorDialogs', 'SendToRecycleBin')
            }
        }
        if (Test-Path -LiteralPath $link) {
            $shell = New-Object -ComObject WScript.Shell
            if ($shell.CreateShortcut($link).TargetPath -eq $app) { Remove-Item -LiteralPath $link }
        }
        if ($Action -ne 'test-install') {
            $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
            $entry = Get-ItemProperty -LiteralPath $key -Name $id -ErrorAction SilentlyContinue
            if ($entry.$id -eq ('"' + $app + '" --login')) {
                Remove-ItemProperty -LiteralPath $key -Name $id
            }
        }
        Remove-Item -LiteralPath $marker -Force
        if (-not (Get-ChildItem -LiteralPath $root -Force)) { [IO.Directory]::Delete($root) }
        return
    }

    $null = [IO.Directory]::CreateDirectory($root)
    $stage = Join-Path $root ([IO.Path]::GetRandomFileName())
    $stopped = $false
    try {
        [IO.File]::Copy($ExecutablePath, $stage)
        if ((Get-FileHash -LiteralPath $stage).Hash -ne (Get-FileHash -LiteralPath $ExecutablePath).Hash) {
            throw 'The staged executable does not match the build.'
        }
        if (-not $managed) { Set-Content -LiteralPath $marker -Value $id -Encoding ASCII }
        if ($Action -eq 'install' -and $running.Count) {
            Write-Output 'Stopping Skills Sync...'
            $stop = Start-Process -FilePath $ExecutablePath -ArgumentList '--stop' -Wait -PassThru
            if ($stop.ExitCode -ne 0) { throw 'Could not request shutdown.' }
            foreach ($process in $running) {
                if (-not $process.WaitForExit(30000)) { throw 'Skills Sync did not exit. Update cancelled.' }
            }
            $stopped = $true
        }
        if (Test-Path -LiteralPath $app) {
            [IO.File]::Replace($stage, $app, "$stage.old")
            Remove-Item -LiteralPath "$stage.old"
        } else {
            [IO.File]::Move($stage, $app)
        }
    } catch {
        if ($stopped -and (Test-Path -LiteralPath $app)) { Start-Process -FilePath $app }
        throw
    } finally {
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage }
    }
    Write-Output "Installed: $app"
    if ($Action -eq 'install') {
        $started = Start-Process -FilePath $app -PassThru
        if ($started.WaitForExit(1000)) { throw 'Skills Sync exited during startup.' }
        Write-Output "Started Skills Sync (PID $($started.Id))."
    }
    if ($env:OS -eq 'Windows_NT') {
        $shell = New-Object -ComObject WScript.Shell
        $shortcut = $shell.CreateShortcut($link)
        if ((Test-Path -LiteralPath $link) -and $shortcut.TargetPath -ne $app) {
            Write-Warning "Leaving existing shortcut unchanged: $link"
            return
        }
        $shortcut.TargetPath = $app
        $shortcut.WorkingDirectory = $root
        $shortcut.IconLocation = "$app,0"
        $shortcut.Save()
    }
}

if ($Action -eq 'test-install') {
    $temp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString('N'))
    $null = [IO.Directory]::CreateDirectory($temp)
    try {
        $folder = Join-Path $temp 'Installation Test'
        $app = Join-Path $folder 'skills-sync.exe'
        $link = Join-Path $temp 'Skills Sync (Local).lnk'
        foreach ($pass in 1..2) {
            Invoke-LocalInstall 'install' $folder $temp
            if ((Get-FileHash -LiteralPath $app).Hash -ne (Get-FileHash -LiteralPath $ExecutablePath).Hash) {
                throw "Installation failed on pass $pass"
            }
            if ($env:OS -eq 'Windows_NT' -and -not (Test-Path -LiteralPath $link)) { throw 'Missing shortcut.' }
        }
        $other = Join-Path $folder 'unrelated.txt'
        Set-Content -LiteralPath $other -Value 'keep'
        Invoke-LocalInstall 'uninstall' $folder $temp
        if ((Test-Path -LiteralPath $app) -or (Test-Path -LiteralPath $link) -or
            -not (Test-Path -LiteralPath $other)) { throw 'Uninstall check failed.' }
        Write-Output 'Installation checks passed.'
    } finally {
        Remove-Item -LiteralPath $temp -Recurse -Force
    }
} else {
    Invoke-LocalInstall $Action $InstallDirectory ([Environment]::GetFolderPath('Programs'))
}
