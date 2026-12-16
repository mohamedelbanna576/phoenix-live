# Compare the Windows pixel converter against the last pre-0.4.1 revision.
# Run from a Visual Studio Developer PowerShell with stable Rust on PATH.
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $work = Join-Path 'target' 'bench-nv12'
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    $baseline = git show 040b5851b39f4ee8ca85fccb2a168e7d8fa7ca81:crates/platform/src/win/cv.rs
    if ($LASTEXITCODE -ne 0) { throw 'The baseline commit is missing. Fetch the full Git history first.' }
    $baseline | Set-Content "$work/baseline.rs" -Encoding UTF8
    Copy-Item -LiteralPath crates/platform/src/win/cv.rs -Destination "$work/current.rs"
    @'
mod baseline;
mod current;
use std::{hint::black_box, time::Instant};

fn measure(mut convert: impl FnMut(&mut Vec<u8>)) -> f64 {
    let mut out = Vec::new();
    convert(&mut out);
    let start = Instant::now();
    for _ in 0..80 {
        convert(&mut out);
        black_box(&out);
    }
    start.elapsed().as_secs_f64() * 1000.0 / 80.0
}

fn main() {
    let (w, h) = (1920, 1080);
    let bytes: Vec<_> = (0..w * h * 4)
        .map(|x: usize| x.wrapping_mul(2654435761).rotate_right(13) as u8)
        .collect();
    let a = baseline::PixelBuffer::new_bgra(w, h, bytes.clone()).unwrap();
    let b = current::PixelBuffer::new_bgra(w, h, bytes).unwrap();
    assert!(a.to_nv12(w, h) == b.to_nv12(w, h), "NV12 bytes differ");
    let mut old = [0.0; 7];
    let mut new = [0.0; 7];
    for i in 0..7 {
        let before = || measure(|out| a.write_nv12_into(w, h, out));
        let after = || measure(|out| b.write_nv12_into(w, h, out));
        if i % 2 == 0 {
            old[i] = before();
            new[i] = after();
        } else {
            new[i] = after();
            old[i] = before();
        }
    }
    old.sort_by(f64::total_cmp);
    new.sort_by(f64::total_cmp);
    println!("1080p NV12, identical bytes, median of 7 batches of 80 frames");
    println!("040b585 = {:.3} ms/frame, current = {:.3} ms/frame, time change = {:+.1}%",
             old[3], new[3], 100.0 * (new[3] / old[3] - 1.0));
}
'@ | Set-Content "$work/bench.rs" -Encoding UTF8
    rustc --edition 2024 -O -A dead-code "$work/bench.rs" -o "$work/bench.exe"
    if ($LASTEXITCODE -ne 0) { throw 'Compilation failed.' }
    & ".\$work\bench.exe"
    if ($LASTEXITCODE -ne 0) { throw 'Benchmark failed.' }
} finally {
    Pop-Location
}
