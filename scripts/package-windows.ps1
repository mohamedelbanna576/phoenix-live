# Build and package Phoenix Live for Windows (x64)
# Produces:
#   dist\PhoenixLive.exe
#   dist\PhoenixLive-<version>-windows-x64.zip
#   dist\PhoenixLive-<version>-windows-x64.zip.sha256
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root
try {
    $Version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
    Write-Host "Building Phoenix Live $Version for Windows x64..."

    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

    $DistDir = Join-Path $Root "dist"
    $StageDir = Join-Path $DistDir "PhoenixLive-$Version-windows-x64"
    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

    $TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root "target" }
    $ExeSrc = Join-Path $TargetDir "release\phoenix-live.exe"
    $ExeDist = Join-Path $DistDir "PhoenixLive.exe"
    Copy-Item $ExeSrc $ExeDist -Force
    Copy-Item $ExeSrc (Join-Path $StageDir "phoenix-live.exe") -Force
    Copy-Item (Join-Path $Root "LICENSE") $StageDir -Force
    Copy-Item (Join-Path $Root "NOTICE.md") $StageDir -Force
    Copy-Item (Join-Path $Root "TRADEMARKS.md") $StageDir -Force
    Copy-Item (Join-Path $Root "THIRD_PARTY_LICENSES.md") $StageDir -Force

    $ZipPath = Join-Path $DistDir "PhoenixLive-$Version-windows-x64.zip"
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal

    $Hash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    "$Hash  $(Split-Path -Leaf $ZipPath)" | Set-Content -Path "$ZipPath.sha256" -Encoding Ascii

    Write-Host "Ready:"
    Write-Host "  $ExeDist"
    Write-Host "  $ZipPath"
    Write-Host "  $ZipPath.sha256"
} finally {
    Pop-Location
}
