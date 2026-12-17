# Run from x64 Visual Studio Developer PowerShell on an interactive Windows desktop.
$ErrorActionPreference = "Stop"
$previous = $env:PHOENIX_TEST_FULLSCREEN
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    New-Item -ItemType Directory -Force -Path target | Out-Null
    cl /nologo /EHsc /W4 /Fo:target/fullscreen-fixture.obj /Fe:target/fullscreen-fixture.exe scripts/fullscreen-fixture.cpp user32.lib d3d11.lib dxgi.lib
    if ($LASTEXITCODE -ne 0) { throw "D3D11 fixture build failed" }
    $env:PHOENIX_TEST_FULLSCREEN = (Resolve-Path target/fullscreen-fixture.exe).Path
    cargo test --locked exclusive_dxgi_game_focus_and_recovery -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw "DXGI fullscreen recording test failed" }
} finally {
    $env:PHOENIX_TEST_FULLSCREEN = $previous
    Pop-Location
}
