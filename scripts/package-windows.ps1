param([string]$Target = "x86_64-pc-windows-msvc")
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
Push-Location (Join-Path $PSScriptRoot "..")
try {
    $root = (Get-Location).Path
    $version = (Select-String -Path "Cargo.toml" -Pattern '^version = "([^"]+)"$').Matches[0].Groups[1].Value
    $arch = $Target.Split("-")[0]
    $dist = New-Item -Path (Join-Path $root "dist") -ItemType Directory -Force
    cargo build --locked --release --target $Target --bins
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed with exit code $LASTEXITCODE" }
    cargo build --locked --release --target $Target -p cratezip-far
    if ($LASTEXITCODE -ne 0) { throw "FAR plugin build failed with exit code $LASTEXITCODE" }

    $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
    $build = (Resolve-Path (Join-Path $targetDir "$Target/release")).Path
    $base = Join-Path $dist.FullName "CrateZip-$version-Windows-$arch"
    $docs = Join-Path $root "README.md"
    $licenseFiles = (Join-Path $root "LICENSE"), (Join-Path $root "LICENSE-MIT"), (Join-Path $root "NOTICE")
    $notices = Join-Path $root "packaging/licenses"
    Compress-Archive -LiteralPath ((Join-Path $build "cratezip.exe"), (Join-Path $build "cratezip-gui.exe"), $docs, $notices + $licenseFiles) `
        -DestinationPath "$base-portable.zip" -Force
    Compress-Archive -LiteralPath ((Join-Path $build "cratezip_far.dll"), (Join-Path $notices "far-plugin-api.txt") + $licenseFiles) `
        -DestinationPath "$base-far.zip" -Force

    $compiler = Get-Command makensis -ErrorAction SilentlyContinue
    if ($compiler) {
        $compiler = $compiler.Source
    } else {
        $compiler = Join-Path "${env:ProgramFiles(x86)}" "NSIS/makensis.exe"
    }
    & $compiler "/DBIN_DIR=$build" "/DINSTALLER_OUT=$base-setup.exe" "/DCRATEZIP_VERSION=$version" (Join-Path $root "packaging/windows.nsi")
    if ($LASTEXITCODE -ne 0) { throw "NSIS failed with exit code $LASTEXITCODE" }
} finally {
    Pop-Location
}
