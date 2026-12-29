"""Compare the same local video before and after minimizing two Phoenix builds on Windows."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

import psutil

bench = runpy.run_path(str(Path(__file__).with_name("benchmark-windows.py")))
user = ctypes.windll.user32


def sample(proc, seconds):
    def cpu():
        t = proc.cpu_times()
        return t.user + t.system

    start = time.perf_counter()
    initial = cpu()
    time.sleep(seconds)
    used = cpu() - initial
    cores = psutil.cpu_count() or 1
    return round(100 * used / ((time.perf_counter() - start) * cores), 3)


def measure(exe, clip, seconds):
    with tempfile.TemporaryDirectory(prefix="phoenix-idle-") as temp:
        config = {
            "video": {"width": 1920, "height": 1080, "fps": 60, "eco_preview": False},
            "audio": {"mic_enabled": False, "system_enabled": False},
            "scenes": [{"id": 201, "name": "Preview", "sources": [{
                "id": 301, "name": "Motion", "visible": True, "locked": False,
                "kind": {"Video": {"path": str(clip), "looping": True, "muted": False}},
                "x": 0, "y": 0, "w": 1920, "h": 1080, "opacity": 1.0,
            }]}],
            "active_scene": 201, "ui": {"language": "English"},
            "check_updates": False, "last_version": "0.5.1",
        }
        (Path(temp) / "config.json").write_text(json.dumps(config), encoding="utf8")
        env = dict(os.environ, PHOENIX_LIVE_CONFIG_DIR=temp, PHOENIX_LIVE_LOG_DIR=temp,
                   PHOENIX_LIVE_D3D11="1")
        app = subprocess.Popen([str(exe)], env=env)
        try:
            proc = psutil.Process(app.pid)
            for _ in range(80):
                hwnd = bench["find_window_for_pid"](app.pid)
                if hwnd:
                    break
                time.sleep(0.25)
            if not hwnd:
                raise RuntimeError("No preview window")
            time.sleep(4)
            log = (Path(temp) / "phoenix-live.log").read_bytes()
            if b"VideoFileReader active" not in log:
                raise RuntimeError("Video reader did not start")
            user.ShowWindow(hwnd, 6)
            time.sleep(4)
            if not user.IsIconic(hwnd):
                raise RuntimeError("Minimize failed")
            idle = sample(proc, seconds)
            if not user.IsIconic(hwnd):
                raise RuntimeError("Window restored during idle measurement")
            user.ShowWindow(hwnd, 9)
            time.sleep(2)
            restored = sample(proc, 4)
            if user.IsIconic(hwnd) or not user.IsWindowVisible(hwnd):
                raise RuntimeError("Restore failed")
            return {"minimized_cpu_pct": idle, "restored_cpu_pct": restored}
        finally:
            app.terminate()
            app.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("clip", type=Path)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--seconds", type=int, default=15)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.seconds < 1 or not args.clip.is_file():
        parser.error("Provide an existing video and a positive sample duration")
    results = {"seconds": args.seconds, "clip_sha256": bench["digest"](args.clip), "runs": []}
    for name in ["before", "after", "after", "before"]:
        exe = getattr(args, name).resolve()
        result = measure(exe, args.clip.resolve(), args.seconds)
        print(name, result, flush=True)
        results["runs"].append({"build": name, "sha256": bench["digest"](exe), **result})
        args.output.write_text(json.dumps(results, indent=2) + "\n", encoding="utf8")
