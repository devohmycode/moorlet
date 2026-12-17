#Requires -Version 7.2
# Builds Moorlet in release and its installer, then checks what the installer holds.
# Output: target/release/bundle/nsis/Moorlet_<version>_x64-setup.exe, with .sha256 and .json.
# -VerifyOnly checks an installer already built without building again.
param([switch]$VerifyOnly)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot)
try {
    if (!$IsWindows -or (rustc -vV) -notcontains 'host: x86_64-pc-windows-msvc') {
        throw 'Use an x64 Windows MSVC toolchain.'
    }
    $metadata = cargo metadata --format-version 1 --locked | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq 'moorlet').version
    $release = Join-Path $PWD 'target/release'
    $app = Join-Path $release 'moorlet.exe'
    $bundle = Join-Path $release 'bundle/nsis'
    $file = "Moorlet_$($version)_x64-setup.exe"
    $setup = Join-Path $bundle $file
    $notices = Join-Path $PWD 'target/THIRD-PARTY-NOTICES.txt'
    # Built by the icon-creator skill from Icons/_source (Vitrail3D); build.rs also puts it in the exe.
    $icon = Join-Path $PWD 'Icons/Moorlet.ico'

    # The NSIS that Tauri downloads and keeps (as for Holmlet), else one on the PATH.
    $makensis = Join-Path $env:LOCALAPPDATA 'tauri/NSIS/makensis.exe'
    if (!(Test-Path -LiteralPath $makensis)) { $makensis = (Get-Command makensis.exe).Source }
    $nsisCopying = Join-Path (Split-Path $makensis) 'COPYING'

    if (!$VerifyOnly) {
        cargo build --release --locked
        if ($LASTEXITCODE) { throw 'Release build failed' }

        # Third-party notices: the brand marks, the Rust crates built in, and NSIS's stub.
        $crates = $metadata.packages |
            Where-Object name -ne 'moorlet' |
            Sort-Object name, version |
            ForEach-Object { "- $($_.name) $($_.version): $($_.license)" }
        $text = @(
            'Moorlet third-party notices'
            '==========================='
            ''
            'Brand marks (assets/brand-marks.ttf)'
            '------------------------------------'
            (Get-Content -Raw 'assets/NOTICE').TrimEnd()
            ''
            'Rust crates (name, version, licence)'
            '------------------------------------'
            $crates
            ''
            'NSIS (installer stub)'
            '---------------------'
            (Get-Content -Raw $nsisCopying).TrimEnd()
            ''
        ) -join "`n"
        [IO.File]::WriteAllText($notices, $text, [Text.UTF8Encoding]::new($false))

        New-Item -ItemType Directory -Force -Path $bundle | Out-Null
        & $makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$version" "/DSOURCE=$release" "/DNOTICES=$notices" "/DOUTFILE=$setup" "/DICON=$icon" 'installer/moorlet.nsi'
        if ($LASTEXITCODE) { throw 'NSIS build failed' }
    }

    foreach ($path in @($app, $setup)) {
        $info = (Get-Item -LiteralPath $path).VersionInfo
        if ($info.ProductVersion -ne $version -or $info.ProductName -ne 'Moorlet') { throw "Incorrect Windows metadata: $path" }
    }
    $binary = [IO.File]::ReadAllBytes($app)
    if ([BitConverter]::ToUInt16($binary, [BitConverter]::ToInt32($binary, 60) + 4) -ne 0x8664) { throw 'Expected AMD64 binary' }

    # The installer must hold exactly the files just built.
    $inspector = Join-Path $env:ProgramFiles '7-Zip/7z.exe'
    if (!(Test-Path -LiteralPath $inspector)) { $inspector = (Get-Command 7z.exe).Source }
    $payload = Join-Path $release ('payload-' + [guid]::NewGuid().ToString())
    try {
        & $inspector e $setup "-o$payload" moorlet.exe THIRD-PARTY-NOTICES.txt -r | Out-Null
        if ($LASTEXITCODE) { throw 'Cannot inspect the installer' }
        foreach ($source in $app, $notices) {
            $packed = Join-Path $payload (Split-Path $source -Leaf)
            if (!(Test-Path -LiteralPath $packed)) { throw "Missing from the installer: $(Split-Path $source -Leaf)" }
            if ((Get-FileHash $packed).Hash -ne (Get-FileHash $source).Hash) { throw "Payload mismatch: $source" }
        }
    } finally {
        if (Test-Path -LiteralPath $payload) { Remove-Item -LiteralPath $payload -Recurse -Force }
    }

    $hash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash
    "$hash  $file" | Set-Content -LiteralPath "$setup.sha256" -Encoding ascii
    [ordered]@{
        Version          = $version
        Signature        = "$((Get-AuthenticodeSignature -LiteralPath $setup).Status)"
        Installer        = $file
        Sha256           = $hash
        ExecutableSha256 = (Get-FileHash -LiteralPath $app).Hash
        NoticesSha256    = (Get-FileHash -LiteralPath $notices).Hash
    } | ConvertTo-Json | Tee-Object -FilePath "$setup.json"
} finally { Pop-Location }
