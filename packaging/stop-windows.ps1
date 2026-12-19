param([Parameter(Mandatory = $true)][string] $Executable)
$ErrorActionPreference = 'Stop'

try {
    $copies = @(Get-Process -Name 'skills-sync' -ErrorAction SilentlyContinue)
    $running = @($copies | Where-Object { $_.Path -eq $Executable })
    if ($running.Count -eq 0) { exit 0 }

    # --stop はユーザーの設定フォルダを使う。他のコピーが動く場合は対象 PID だけを終了する。
    $gracePeriod = 0
    if ($copies.Count -eq $running.Count) {
        $stop = Start-Process -FilePath $Executable -ArgumentList '--stop' -PassThru
        if ($stop.WaitForExit(5000)) {
            if ($stop.ExitCode -eq 0) { $gracePeriod = 10000 }
        } else {
            $running += $stop
        }
    }
    foreach ($process in $running) {
        if ($process.WaitForExit($gracePeriod)) { continue }
        try { $process.Kill() }
        catch { if (-not $process.HasExited) { throw } }
        if (-not $process.WaitForExit(5000)) {
            throw "Skills Sync did not exit (PID $($process.Id))."
        }
    }
} catch {
    [Console]::Error.WriteLine($_)
    exit 1
}
