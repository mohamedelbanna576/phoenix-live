"""Check published Windows development measurements against the raw runs."""
import json
import math
import statistics
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ROWS = {
    "CPU across 20 logical processors": ("cpu_time_pct", "%"),
    "CPU relative to one logical processor": ("cpu_one_core_pct", "%"),
    "Resident memory": ("mem_rss_mb", " MiB"),
    "Private memory": ("mem_priv_mb", " MiB"),
    "GPU engine time": ("gpu_ms_s", " ms/s"),
}


def check(report, readme):
    runs = report["runs"]
    if [r["app"] for r in runs] != ["phoenix", "obs", "obs", "phoenix", "phoenix", "obs"]:
        raise ValueError("Unexpected run order or missing measurements")
    if [r["run"] for r in runs] != list(range(1, 7)):
        raise ValueError("Duplicate or missing run")
    if report["logical_processors"] != 20:
        raise ValueError("Check CPU normalization and README label")
    for r in runs:
        if abs(r["cpu_time_pct"] - r["cpu_one_core_pct"] / report["logical_processors"]) > 0.01:
            raise ValueError(f"CPU mismatch in run {r['run']}")
    for app in ("phoenix", "obs"):
        group = [r for r in runs if r["app"] == app]
        for k in group[0].keys() - {"app", "run"}:
            values = [r[k] for r in group]
            if not all(math.isfinite(v) for v in values) or statistics.median(values) != report["median"][app][k]:
                raise ValueError(f"Invalid {app} median for {k}")
    if readme:
        if report["phoenix_commit"] not in readme:
            raise ValueError("README commit does not match the measured executable")
        samples = report["quality_samples"]
        for r in runs:
            rows = samples[f"{r['run']}-{r['app']}"]
            if [row["source_seconds"] for row in rows] != [20, 28, 36, 44, 52, 60]:
                raise ValueError("Missing quality samples")
            for row in rows:
                if not (0 <= row["ssim"] <= 1 and math.isfinite(row["psnr_db"])):
                    raise ValueError("Invalid frame score")
        for label, key, fmt, unit in (("SSIM", "ssim", ".5f", ""), ("PSNR", "psnr_db", ".2f", " dB")):
            values = []
            for app in ("phoenix", "obs"):
                scores = [s[key] for name, rows in samples.items() if name.endswith(app) for s in rows]
                values.append(format(statistics.median(scores), fmt) + unit)
            if f"| Sampled {label} | {values[0]} | {values[1]} |" not in readme.splitlines():
                raise ValueError(f"README differs from sampled {label}")
        for label, (key, unit) in ROWS.items():
            values = [str(report["median"][app][key]) + unit for app in ("phoenix", "obs")]
            if f"| {label} | {values[0]} | {values[1]} |" not in readme.splitlines():
                raise ValueError(f"README differs from measurements for {label}")


def check_capture_cpu():
    report = json.loads((ROOT / "docs/cpu-033ea2c.json").read_text(encoding="utf-8"))
    page = (ROOT / "web/index.html").read_text(encoding="utf-8")
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    groups = []
    for prefix in ("before", "after"):
        runs = [r for name, r in report["samples"].items() if name.startswith(prefix)]
        if len(runs) != 3 or any(
            r["video_frames"] != 1800 or r["verified_game_samples"] != 150 or r["freezes_500ms"]
            for r in runs
        ):
            raise ValueError(f"Incomplete fullscreen CPU measurements for {prefix}")
        groups.append(runs)

    def medians(field):
        return [statistics.median(r[field] for r in runs) for runs in groups]

    old, new = medians("capture_million_cycles_per_sec")
    change = round(100 * (old - new) / old)
    if f"{old} → {new}" not in page or f"fell {change}%" not in page:
        raise ValueError("Website capture cost differs from measured cycles")
    cpu = medians("cpu_time_pct")
    if f"| Total CPU | {cpu[0]}% | {cpu[1]}% |" not in readme or any(f"{v}%" not in page for v in cpu):
        raise ValueError("Total CPU differs from the fullscreen follow-up")
    print("Verified development CPU comparison")


def check_idle_cpu():
    report = json.loads((ROOT / "docs/cpu-8623f7e.json").read_text(encoding="utf-8"))
    page = (ROOT / "web/index.html").read_text(encoding="utf-8")
    runs = report["runs"]
    if report["seconds"] != 12 or [r["build"] for r in runs] != ["before", "after", "after", "before"]:
        raise ValueError("Invalid minimized playback comparison")
    values = [
        statistics.mean(r["minimized_cpu_pct"] for r in runs if r["build"] == build)
        for build in ("before", "after")
    ]
    if f"{values[0]:.2f}% → {values[1]:.2f}%" not in page:
        raise ValueError("Website differs from minimized playback measurements")
    live = report["fullscreen"]
    for app in ("before", "after", "obs"):
        row = live[app]
        if row["verified_game_samples"] != 150 or row["freezes_500ms"] or row["video_frames"] < 1770:
            raise ValueError(f"Incomplete stream for {app}")
    for label, field, unit in (
        ("raceCpu", "cpu_time_pct", "%"),
        ("racePriv", "mem_priv_mb", " MiB"),
        ("raceGpu", "gpu_ms_s", " ms/s"),
        ("raceFrames", "video_frames", ""),
        ("raceFPS", "present_fps", ""),
        ("raceLow", "one_percent_low", ""),
    ):
        cells = "".join(f"<td>{live[app][field]}{unit}</td>" for app in ("after", "obs"))
        row = page.split(f'data-i18n="{label}"', 1)[-1].split("</tr>", 1)[0]
        if cells not in row:
            raise ValueError(f"Website differs from fullscreen measurements for {label}")
    for field, unit in (
        ("mem_rss_mb", " MiB"), ("mem_priv_mb", " MiB"), ("gpu_ms_s", " ms/s"),
        ("cpu_one_core_pct", "%"), ("cpu_time_pct", "%"),
    ):
        values = [live[app][field] for app in ("after", "obs")]
        for app, value in zip(("ml", "obs"), values):
            bar = f'<div class="b {app}" style="--v: {value}; --max: {max(values)}"><span>{value}{unit}</span></div>'
            if bar not in page:
                raise ValueError(f"Incorrect fullscreen bar for {app} {field}")
    print("Verified minimized playback and live samples")


def main():
    check_idle_cpu()
    check_capture_cpu()
    readme = (ROOT / "README.md").read_text(encoding="utf-8").split("## Performance on Windows", 1)[1]
    readme = readme.split("## Build from source", 1)[0]
    linked = 0
    for path in sorted((ROOT / "docs").glob("benchmark-windows-*.json")):
        current = f"(docs/{path.name})" in readme
        linked += current
        check(json.loads(path.read_text(encoding="utf-8")), readme if current else None)
        print(f"Verified {path.name}")
    if linked != 1:
        raise ValueError("Link exactly one current development report in the performance table")


if __name__ == "__main__":
    main()
