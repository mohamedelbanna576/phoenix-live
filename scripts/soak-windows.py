"""Sustain one local Phoenix Live 1080p60 stream and verify the received packets."""
import argparse
import json
import runpy
import shutil
import subprocess
import tempfile
from pathlib import Path

BENCH = runpy.run_path(str(Path(__file__).with_name("benchmark-windows.py")))


def audit(path, start, duration):
    # Stream FFprobe records to keep memory bounded across multi-hour runs.
    streams = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_streams", "-of", "json", str(path)
    ]))["streams"]
    video = next(s for s in streams if s["codec_name"] == "h264")
    audio = next(s for s in streams if s["codec_name"] == "aac")
    if (video["width"], video["height"], video["profile"], video["has_b_frames"],
            audio["sample_rate"], audio["channels"]) != (1920, 1080, "High", 0, "48000", 2):
        raise RuntimeError("Unexpected input format")
    ids = {video["index"]: "video", audio["index"]: "audio"}
    counts = dict(video=0, audio=0)
    sizes = dict(video=0, audio=0)
    gaps = dict(video=0, audio=0)
    previous = {}
    command = ["ffprobe", "-v", "error", "-show_entries", "packet=stream_index,pts_time,size",
               "-of", "csv=p=0", str(path)]
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True) as probe:
        for line in probe.stdout:
            index, stamp, size = line.strip().split(",")[:3]
            kind = ids.get(int(index))
            if not kind or stamp == "N/A":
                continue
            pts = round(float(stamp) * 1000)
            if start * 1000 <= pts < (start + duration) * 1000:
                counts[kind] += 1
                sizes[kind] += int(size)
                delta = pts - previous.get(kind, start * 1000)
                if delta < 0:
                    raise RuntimeError(f"{kind} timestamp went backwards")
                gaps[kind] = max(gaps[kind], delta)
                previous[kind] = pts
        if probe.wait():
            raise RuntimeError("FFprobe failed")
    for kind in counts:
        if previous.get(kind, 0) < (start + duration) * 1000 - 50:
            raise RuntimeError(f"Truncated {kind}")
    return dict(packets=counts, max_gap_ms=gaps,
                kbps={k: round(n * 0.008 / duration, 2) for k, n in sizes.items()})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--duration", default=7200, type=int)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--phoenix-exe")
    parser.add_argument("--full-preview", action="store_true")
    args = parser.parse_args()
    if args.duration < 60:
        parser.error("Measure for at least one minute")
    exe = BENCH["find_phoenix_exe"](args.phoenix_exe).resolve()
    with tempfile.TemporaryDirectory(prefix="soak-", dir=BENCH["ROOT"] / "target") as folder:
        root = Path(folder)
        if shutil.disk_usage(root).free < 5_000_000_000 + args.duration * 900_000:
            raise RuntimeError("Insufficient space for looped source and received stream")
        BENCH["prepare_clip"](root, 90, 60)
        report = dict(sample_seconds=args.duration, warmup_seconds=10, fps=60,
                      eco_preview=not args.full_preview, sha256=BENCH["digest"](exe))
        work = root / "phoenix"
        report["resources"] = BENCH["run_phoenix"](exe, work, 10, args.duration, 60,
                                                  eco_preview=not args.full_preview)
        path = work / "received.flv"
        report["output"] = audit(path, 10, args.duration)
        # Decode representative intervals as an additional content check.
        report["windows"] = {}
        for offset in sorted({10, 10 + args.duration // 2, args.duration}):
            # Remux only this interval instead of parsing all packets into RAM.
            sample = work / f"sample-{offset}.flv"
            subprocess.run([str(BENCH["FFMPEG"]), "-nostdin", "-v", "error", "-ss", str(offset - 4),
                            "-i", str(path), "-t", "14", "-c", "copy", str(sample)], check=True)
            report["windows"][offset] = BENCH["verify_output"](sample, 4, 8)
        args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(report)
        if report["output"]["packets"]["video"] < args.duration * 59.9 or any(
                w["freezes_500ms"] or w["silences_500ms"] for w in report["windows"].values()):
            raise RuntimeError("Check delivery or media continuity in the saved report")


if __name__ == "__main__":
    main()
