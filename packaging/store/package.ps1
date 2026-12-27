param([string] $Binary, [string] $Version, [switch] $TestOnly)
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath("$PSScriptRoot\..\..")
if (!$Binary) {
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -or !$metadata.target_directory) { throw 'Cannot locate the Cargo target directory.' }
    $Binary = Join-Path $metadata.target_directory 'release\skills-sync.exe'
}
$binaryPath = (Get-Item -LiteralPath $Binary).FullName
$info = [Diagnostics.FileVersionInfo]::GetVersionInfo($binaryPath)
$fileVersion = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart)"
$cargo = Select-String -Path "$root\Cargo.toml" -Pattern '^version = "(\d+\.\d+\.\d+)"$' | Select-Object -First 1
if (!$cargo -or $fileVersion -ne $cargo.Matches[0].Groups[1].Value -or $info.FilePrivatePart -ne 0 -or
    $info.OriginalFilename -cne 'skills-sync.exe' -or ($Version -and $fileVersion -ne $Version)) {
    throw "Expected a matching Skills Sync release binary, found $fileVersion at $binaryPath"
}
$Version = $fileVersion

# The build machine has the VC++ redistributable even when the user's PC does not.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$dumpbin = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
    -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
if (!$dumpbin) { throw 'Install the x64 Visual Studio C++ build tools.' }
$report = & $dumpbin /nologo /headers /dependents $binaryPath
if ($LASTEXITCODE -or !($report -match '^\s*8664\s+.*x64') -or !($report -match '^\s*kernel32\.dll\s*$')) {
    throw "Cannot verify x64 executable dependencies for $binaryPath"
}
if ($runtime = $report -match '^\s*(vcruntime|msvcp|concrt|vcomp)\d.*\.dll\s*$') {
    throw "Unexpected Visual C++ dependency: $runtime. Check that RUSTFLAGS does not override .cargo/config.toml."
}

function Save-StoreLogo([Drawing.Image] $Source, [string] $Path, [int] $Size) {
    $bitmap = New-Object Drawing.Bitmap $Size, $Size
    try {
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        try {
            $graphics.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            # Center samples to keep the bottom-right corner transparent at 16 and 20 px.
            $graphics.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::Half
            $graphics.DrawImage($Source, 0, 0, $Size, $Size)
        } finally {
            $graphics.Dispose()
        }
        $bitmap.Save($Path, [Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $bitmap.Dispose()
    }
}

function Assert-StoreLogo([string] $Path, [int] $Size) {
    $bitmap = [Drawing.Image]::FromFile($Path)
    try {
        if ($bitmap.Width -ne $Size -or $bitmap.Height -ne $Size) {
            throw "Expected a ${Size}x${Size} logo: $Path"
        }
        $last = $Size - 1
        foreach ($x in 0, $last) {
            foreach ($y in 0, $last) {
                if ($bitmap.GetPixel($x, $y).A -ne 0) {
                    throw "Expected a transparent corner at ($x, $y): $Path"
                }
            }
        }
    } finally {
        $bitmap.Dispose()
    }
}

$xml = New-Object System.Xml.XmlDocument
$xml.XmlResolver = $null
$xml.Load("$PSScriptRoot\AppxManifest.xml")
$identity = $xml.Package.Identity
$identity.Version = "$version.0"
if (!$TestOnly) {
    if ($env:STORE_IDENTITY_NAME -cnotmatch '^[A-Za-z0-9.-]{3,50}$' -or
        $env:STORE_IDENTITY_NAME -eq $identity.Name -or
        $env:STORE_PUBLISHER -cnotmatch '^CN=.+' -or
        $env:STORE_PUBLISHER -eq $identity.Publisher -or
        [string]::IsNullOrWhiteSpace($env:STORE_PUBLISHER_DISPLAY_NAME)) {
        throw 'Set STORE_IDENTITY_NAME, STORE_PUBLISHER and STORE_PUBLISHER_DISPLAY_NAME from Partner Center product identity.'
    }
    $identity.Name = $env:STORE_IDENTITY_NAME
    $identity.Publisher = $env:STORE_PUBLISHER
    $xml.Package.Properties.PublisherDisplayName = $env:STORE_PUBLISHER_DISPLAY_NAME
}

$sdk = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
$makeappx = Get-ChildItem -Path "$sdk\bin\10.*\x64\makeappx.exe" |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.DirectoryName 'makepri.exe') -PathType Leaf } |
    Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
if (!$makeappx) { throw 'Install the Windows SDK with MakeAppx.exe and MakePri.exe.' }
$makepri = Join-Path $makeappx.DirectoryName 'makepri.exe'
$work = Join-Path 'C:\temp' ('skills-sync-' + (Get-Date -Format yyyyMMddHHmmss))
$work = (New-Item -ItemType Directory -Path $work).FullName
$stage = Join-Path $work 'app'
try {
    [void][IO.Directory]::CreateDirectory("$stage\Assets")
    $xml.Save("$stage\AppxManifest.xml")
    Add-Type -AssemblyName System.Drawing
    $baseLogos = @{ 'Square44x44Logo.png' = 44; 'StoreLogo.png' = 50; 'Square150x150Logo.png' = 150 }
    # Include the 24px taskbar icon at 100%, 125%, 150% and 200% scaling.
    $targetSizes = 16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256
    $unplatedForms = 'unplated', 'lightunplated'
    $icon = [Drawing.Image]::FromFile("$root\assets\app-icon.png")
    try {
        foreach ($name in $baseLogos.Keys) {
            Save-StoreLogo $icon "$stage\Assets\$name" $baseLogos[$name]
        }
        foreach ($size in $targetSizes) {
            $target = "$stage\Assets\Square44x44Logo.targetsize-$size"
            Save-StoreLogo $icon "$target.png" $size
            foreach ($form in $unplatedForms) {
                Copy-Item -LiteralPath "$target.png" -Destination "${target}_altform-$form.png"
            }
        }
    } finally {
        $icon.Dispose()
    }

    # Index the shell assets before staging binaries. Keep the SDK configuration outside the package.
    $config = "$work\priconfig.xml"
    & $makepri createconfig /cf $config /dq en-US /pv 10.0.0 /o
    if ($LASTEXITCODE) { throw 'MakePri createconfig failed.' }
    & $makepri new /pr $stage /cf $config /mn "$stage\AppxManifest.xml" /of "$stage\resources.pri" /o
    if ($LASTEXITCODE) { throw 'MakePri new failed.' }

    Copy-Item -LiteralPath $binaryPath -Destination "$stage\skills-sync.exe"
    Copy-Item -LiteralPath "$root\LICENSE" -Destination "$stage\LICENSE.txt"
    # Keep MakeAppx semantic validation enabled. Check the actual package before exporting it.
    $msix = "$work\skills-sync.msix"
    & $makeappx.FullName pack /d $stage /p $msix /o
    if ($LASTEXITCODE) { throw 'MakeAppx pack failed.' }
    & $makeappx.FullName unpack /p $msix /d "$work\unpacked" /o
    if ($LASTEXITCODE) { throw 'MakeAppx unpack failed.' }
    $manifest = New-Object System.Xml.XmlDocument
    $manifest.XmlResolver = $null
    $manifest.Load("$work\unpacked\AppxManifest.xml")
    $packed = $manifest.Package.Identity
    if ($packed.Name -cne $identity.Name -or $packed.Publisher -cne $identity.Publisher -or
        $packed.Version -ne "$Version.0" -or $packed.ProcessorArchitecture -ne 'x64' -or
        $manifest.Package.Properties.PublisherDisplayName -cne $xml.Package.Properties.PublisherDisplayName) {
        throw 'Unexpected MSIX identity or publisher.'
    }
    $app = $manifest.Package.Applications.Application
    $startup = $app.Extensions.Extension
    if ($app.Executable -cne 'skills-sync.exe' -or $startup.StartupTask.TaskId -cne 'SkillsSyncLogin' -or
        $startup.Parameters -cne '--login' -or $startup.Executable -cne $app.Executable -or
        $startup.Category -cne 'windows.startupTask' -or $startup.StartupTask.Enabled -ne 'false') {
        throw 'Missing or incorrect login task in the MSIX.'
    }
    # A Git Bash session started from PowerShell 7 may pass its module path to powershell.exe.
    if (!(Get-Command Get-FileHash -ErrorAction SilentlyContinue)) {
        Import-Module "$PSHOME\Modules\Microsoft.PowerShell.Utility\Microsoft.PowerShell.Utility.psd1"
    }
    if ((Get-FileHash -LiteralPath "$work\unpacked\skills-sync.exe").Hash -ne (Get-FileHash -LiteralPath $binaryPath).Hash -or
        (Get-FileHash -LiteralPath "$work\unpacked\LICENSE.txt").Hash -ne (Get-FileHash -LiteralPath "$root\LICENSE").Hash) {
        throw 'The MSIX binary or license differs from the source.'
    }
    $languages = @($manifest.Package.Resources.Resource | ForEach-Object { $_.Language })
    if ($languages.Count -ne 2 -or $languages -notcontains 'en-us' -or $languages -notcontains 'ja-jp') {
        throw "Unexpected display languages in MSIX: $($languages -join ', ')"
    }
    $visuals = $manifest.Package.Applications.Application.VisualElements
    if ($visuals.BackgroundColor -ne 'transparent' -or $visuals.Square44x44Logo -ne 'Assets\Square44x44Logo.png') {
        throw 'Expected a transparent Square44x44Logo in the packaged manifest.'
    }
    foreach ($name in $baseLogos.Keys) {
        Assert-StoreLogo "$work\unpacked\Assets\$name" $baseLogos[$name]
    }

    & $makepri dump /if "$work\unpacked\resources.pri" /of "$work\dump.xml" /dt detailed /o
    if ($LASTEXITCODE) { throw 'MakePri dump failed.' }
    $index = New-Object System.Xml.XmlDocument
    $index.XmlResolver = $null
    $index.Load("$work\dump.xml")
    $uri = "ms-resource://$($manifest.Package.Identity.Name)/Files/Assets/Square44x44Logo.png"
    $logo = $index.SelectSingleNode("//NamedResource[@uri='$uri']")
    if (!$logo -or !$logo.SelectSingleNode("Candidate[Value='Assets\Square44x44Logo.png' and not(QualifierSet/Qualifier)]")) {
        throw "Missing default logo in resources.pri: $uri"
    }
    foreach ($size in $targetSizes) {
        foreach ($form in @('') + $unplatedForms) {
            $suffix = if ($form) { "_altform-$form" } else { '' }
            $path = "Assets\Square44x44Logo.targetsize-$size$suffix.png"
            $candidate = $logo.SelectSingleNode("Candidate[@type='Path' and Value='$path']")
            if (!$candidate -or
                $candidate.SelectSingleNode("QualifierSet/Qualifier[@name='TargetSize']").value -ne "$size" -or
                [string]$candidate.SelectSingleNode("QualifierSet/Qualifier[@name='AlternateForm']").value -ne $form) {
                throw "Missing or incorrectly qualified logo in resources.pri: $path"
            }
            Assert-StoreLogo "$work\unpacked\$path" $size
        }
    }

    if (!$TestOnly) {
        $dist = [IO.Directory]::CreateDirectory("$root\dist\store").FullName
        $output = "$dist\skills-sync-$Version-windows-x64.msix"
        Copy-Item -LiteralPath $msix -Destination $output -Force
        Get-FileHash -LiteralPath $output -Algorithm SHA256 | Format-List Path, Hash
    }
} finally {
    if ((Resolve-Path -LiteralPath $work).Path -cmatch '^C:\\temp\\skills-sync-\d{14}$') {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
