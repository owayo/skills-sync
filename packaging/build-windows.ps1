param(
    [Parameter(Mandatory = $true)] [string] $Script,
    [Parameter(Mandatory = $true)] [string] $Binary,
    [string] $Version
)
$ErrorActionPreference = 'Stop'
$scriptPath = (Resolve-Path -LiteralPath $Script).Path
$binaryPath = (Resolve-Path -LiteralPath $Binary).Path
Push-Location "$PSScriptRoot/.."
try {
    $manifest = Select-String -Path Cargo.toml -Pattern '^version = "([0-9]+\.[0-9]+\.[0-9]+)"$' | Select-Object -First 1
    if (-not $manifest) { throw 'Missing package version in Cargo.toml' }
    $packageVersion = $manifest.Matches[0].Groups[1].Value
    if ($Version -and $Version -ne $packageVersion) {
        throw "Expected version $Version, found $packageVersion in Cargo.toml"
    }

    $compiler = mise which makensis.exe
    if ($LASTEXITCODE -ne 0 -or -not $compiler) { throw 'Run mise install to install NSIS' }
    $pinned = mise current github:tauri-apps/binary-releases
    if ($LASTEXITCODE -ne 0 -or -not $pinned) { throw 'Cannot determine the NSIS version from mise' }
    $actual = & $compiler /VERSION
    if ($LASTEXITCODE -ne 0 -or $actual -ne ($pinned -replace '^nsis-', 'v')) {
        throw "Expected $pinned, found $actual at $compiler"
    }

    $setup = Join-Path $PWD "skills-sync-$packageVersion-windows-x64-setup.exe"
    & $compiler /V2 "/DVERSION=$packageVersion" "/DBINARY=$binaryPath" "/DOUTPUT=$setup" $scriptPath
    if ($LASTEXITCODE -ne 0) { throw 'NSIS build failed' }
} finally {
    Pop-Location
}
