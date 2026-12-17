r"""
Reproducible Windows head-to-head benchmark: Phoenix Live vs OBS Studio.

Streams the exact same scene (1080p moving test video + stereo tone +
96 px PNG logo overlay) at 1920x1080 30 fps, H.264 hardware encoder,
6000 kbps CBR, AAC 160 kbps 48 kHz stereo to a local FFmpeg RTMP server.

Requirements:
  - Python 3.10+ with `psutil` (`pip install psutil`)
  - `ffmpeg` and `ffprobe` on PATH for generation, reception and verification
  - Built Phoenix Live executable (`dist\PhoenixLive.exe` or `target\release\phoenix-live.exe`)
  - OBS Studio installed on Windows

Usage:
  python scripts/benchmark-windows.py --warmup 10 --duration 60 --output results.json
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import hashlib
import json
import runpy
import os
import re
import shutil
import statistics
import subprocess
import tempfile
import threading
import time
import winreg
from pathlib import Path

import psutil

ROOT = Path(__file__).resolve().parent.parent

OVERLAY_IMG = ROOT / "resources" / "AppIcon.png"
FFMPEG = Path(r"C:\ProgramData\chocolatey\lib\ffmpeg\tools\ffmpeg\bin\ffmpeg.exe")
if not FFMPEG.is_file():
    FFMPEG = Path("ffmpeg")
RTMP_PORT = 19355
RTMP_SERVER = f"rtmp://127.0.0.1:{RTMP_PORT}/live"
RTMP_KEY = "bench"
RTMP_FULL = f"{RTMP_SERVER}/{RTMP_KEY}"


def find_phoenix_exe(explicit: str | None) -> Path:
    if explicit:
        p = Path(explicit)
        if p.exists():
            return p
        raise FileNotFoundError(f"Phoenix Live executable not found: {p}")
    for cand in [ROOT / "target" / "release" / "phoenix-live.exe", ROOT / "dist" / "PhoenixLive.exe"]:
        if cand.exists():
            return cand
    raise FileNotFoundError("Build Phoenix Live first (`cargo build --release` or `./scripts/package-windows.ps1`).")


def find_obs_exe(explicit: str | None) -> Path:
    if explicit:
        p = Path(explicit)
        if p.exists():
            return p
        raise FileNotFoundError(f"OBS Studio executable not found: {p}")
    for key_path in [r"SOFTWARE\OBS Studio", r"SOFTWARE\WOW6432Node\OBS Studio"]:
        for root in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
            try:
                with winreg.OpenKey(root, key_path) as k:
                    install_dir, _ = winreg.QueryValueEx(k, "")
                    cand = Path(install_dir) / "bin" / "64bit" / "obs64.exe"
                    if cand.exists():
                        return cand
            except OSError:
                pass
    for cand in [
        Path(r"C:\Program Files\obs-studio\bin\64bit\obs64.exe"),
        Path(r"D:\obs-studio\bin\64bit\obs64.exe"),
    ]:
        if cand.exists():
            return cand
    raise FileNotFoundError("OBS Studio (obs64.exe) not found. Pass --obs-exe <path>.")


class GpuEngineMonitor:
    r"""Queries Windows WDDM '\GPU Engine(*)\Utilization Percentage' directly via pdh.dll."""

    PDH_FMT_DOUBLE = 0x00000200
    PDH_MORE_DATA = 0x800007D2

    def __init__(self):
        self.pdh = ctypes.windll.pdh
        self.pdh.PdhOpenQueryW.restype = wt.DWORD
        self.pdh.PdhAddEnglishCounterW.restype = wt.DWORD
        self.pdh.PdhCollectQueryData.restype = wt.DWORD
        self.pdh.PdhGetFormattedCounterArrayW.restype = wt.DWORD
        self.query = wt.HANDLE()
        self.counter = wt.HANDLE()
        if self.pdh.PdhOpenQueryW(None, 0, ctypes.byref(self.query)) != 0:
            raise RuntimeError("PdhOpenQueryW failed")
        if self.pdh.PdhAddEnglishCounterW(self.query, r"\GPU Engine(*)\Utilization Percentage", 0, ctypes.byref(self.counter)) != 0:
            raise RuntimeError("PdhAddEnglishCounterW failed")
        self.pdh.PdhCollectQueryData(self.query)

    def sample_by_pid(self) -> dict[int, float]:
        self.pdh.PdhCollectQueryData(self.query)
        buf_size = wt.DWORD(0)
        item_count = wt.DWORD(0)
        rc = self.pdh.PdhGetFormattedCounterArrayW(
            self.counter, self.PDH_FMT_DOUBLE, ctypes.byref(buf_size), ctypes.byref(item_count), None
        )
        if rc != self.PDH_MORE_DATA or buf_size.value == 0:
            return {}
        buf = (ctypes.c_byte * buf_size.value)()
        rc = self.pdh.PdhGetFormattedCounterArrayW(
            self.counter, self.PDH_FMT_DOUBLE, ctypes.byref(buf_size), ctypes.byref(item_count), buf
        )
        if rc != 0:
            return {}
        base = ctypes.addressof(buf)
        pid_totals: dict[int, float] = {}
        pid_re = re.compile(r"pid_(\d+)_")
        for i in range(item_count.value):
            addr = base + i * 24
            name_ptr = ctypes.c_void_p.from_address(addr).value
            cstatus = ctypes.c_uint32.from_address(addr + 8).value
            val = ctypes.c_double.from_address(addr + 16).value
            if not name_ptr or cstatus != 0 or val <= 0.0:
                continue
            m = pid_re.search(ctypes.wstring_at(name_ptr))
            if m:
                pid = int(m.group(1))
                pid_totals[pid] = pid_totals.get(pid, 0.0) + val
        return pid_totals

    def close(self):
        if self.query:
            self.pdh.PdhCloseQuery(self.query)
            self.query = None


class LocalRtmpSink:
    def __init__(self, url: str, output: Path):
        self.output = output
        self.url = url
        self.proc = None
        self.packets_started = threading.Event()
        self.latest_stats: dict[str, str] = {}

    def start(self):
        self.proc = subprocess.Popen(
            [
                str(FFMPEG), "-y", "-hide_banner", "-loglevel", "info",
                "-timeout", "55", "-listen", "1", "-i", self.url,
                "-progress", "pipe:1", "-c", "copy", "-f", "flv", str(self.output),
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        threading.Thread(target=self._read_stdout, daemon=True).start()
        threading.Thread(target=self._read_stderr, daemon=True).start()

    def _read_stdout(self):
        assert self.proc and self.proc.stdout
        for line in self.proc.stdout:
            line = line.strip()
            if "=" in line:
                k, v = line.split("=", 1)
                self.latest_stats[k] = v
                if k == "frame" and v.isdigit() and int(v) >= 5:
                    self.packets_started.set()

    def _read_stderr(self):
        assert self.proc and self.proc.stderr
        for line in self.proc.stderr:
            if "Video: h264" in line:
                self.packets_started.set()

    def wait_connected(self, timeout: float = 25.0) -> bool:
        return self.packets_started.wait(timeout)

    def stop(self):
        if self.proc:
            try:
                self.proc.wait(timeout=5)
            except Exception:
                self.proc.kill()
                self.proc.wait()


def find_window_for_pid(pid: int) -> int | None:
    user32 = ctypes.windll.user32
    found = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def cb(hwnd, _lp):
        if not user32.IsWindowVisible(hwnd):
            return True
        wpid = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(wpid))
        if wpid.value == pid and user32.GetWindowTextLengthW(hwnd) > 0:
            found.append(hwnd)
        return True

    user32.EnumWindows(cb, 0)
    return found[0] if found else None


def trigger_start_stream_button(hwnd: int):
    user32 = ctypes.windll.user32
    user32.SetProcessDPIAware()
    user32.SetWindowPos(hwnd, 0, 80, 40, 1600, 1020, 0x0004)
    time.sleep(0.8)

    crect = wt.RECT()
    user32.GetClientRect(hwnd, ctypes.byref(crect))
    x = (crect.right - crect.left) - 120
    y = (crect.bottom - crect.top) - 28 - 282 + 32 + 12 + 18
    lp = ((y & 0xFFFF) << 16) | (x & 0xFFFF)
    user32.PostMessageW(hwnd, 0x0200, 0, lp)
    time.sleep(0.05)
    user32.PostMessageW(hwnd, 0x0201, 0x0001, lp)
    time.sleep(1.5)
    user32.PostMessageW(hwnd, 0x0202, 0, lp)


def get_tree_procs(root_pid: int) -> list[psutil.Process]:
    try:
        root = psutil.Process(root_pid)
        return [p for p in [root] + root.children(recursive=True) if p.is_running()]
    except psutil.NoSuchProcess:
        return []


def collect_metrics(root_pid: int, duration: int, sink: LocalRtmpSink) -> dict:
    gpu_mon = GpuEngineMonitor()
    try:
        prev_cpu: dict[int, float] = {}
        for p in get_tree_procs(root_pid):
            try:
                ct = p.cpu_times()
                prev_cpu[p.pid] = ct.user + ct.system
            except (psutil.NoSuchProcess, psutil.AccessDenied):
                pass
        prev_t = time.perf_counter()
        gpu_mon.sample_by_pid()

        samples = []
        for sec in range(duration):
            sleep_s = (prev_t + 1.0) - time.perf_counter()
            if sleep_s > 0:
                time.sleep(sleep_s)
            now = time.perf_counter()
            dt = max(now - prev_t, 0.001)
            prev_t = now

            procs = get_tree_procs(root_pid)
            if not procs:
                break
            pids = {p.pid for p in procs}
            d_cpu, rss, priv, threads = 0.0, 0, 0, 0
            new_cpu: dict[int, float] = {}
            for p in procs:
                try:
                    ct = p.cpu_times()
                    tot = ct.user + ct.system
                    new_cpu[p.pid] = tot
                    if p.pid in prev_cpu:
                        d_cpu += max(0.0, tot - prev_cpu[p.pid])
                    mi = p.memory_info()
                    rss += mi.rss
                    priv += getattr(mi, "private", mi.rss)
                    threads += p.num_threads()
                except (psutil.NoSuchProcess, psutil.AccessDenied):
                    pass
            prev_cpu = new_cpu

            gpu_by_pid = gpu_mon.sample_by_pid()
            gpu_pct = sum(gpu_by_pid.get(pid, 0.0) for pid in pids)
            samples.append({
                "cpu_one_core_pct": (d_cpu / dt) * 100.0,
                "mem_rss_mb": rss / (1024 * 1024),
                "mem_priv_mb": priv / (1024 * 1024),
                "gpu_ms_s": gpu_pct * 10.0,
                "threads": threads,
            })
            if (sec + 1) % 10 == 0 or sec == 0 or sec == duration - 1:
                s = samples[-1]
                print(
                    f"  t={sec+1:2d}s | cpu(1c)={s['cpu_one_core_pct']:5.1f}% | rss={s['mem_rss_mb']:6.1f} MiB "
                    f"| priv={s['mem_priv_mb']:6.1f} MiB | gpu={s['gpu_ms_s']:5.1f} ms/s | thr={s['threads']} "
                    f"| frames={sink.latest_stats.get('frame', '?')}",
                    flush=True,
                )

        if len(samples) != duration:
            raise RuntimeError("Application exited before all samples were collected")
        one_core = statistics.mean(s["cpu_one_core_pct"] for s in samples)
        return {
            "cpu_one_core_pct": round(one_core, 1),
            "cpu_time_pct": round(one_core / (psutil.cpu_count(logical=True) or 1), 2),
            "mem_rss_mb": round(statistics.mean(s["mem_rss_mb"] for s in samples), 1),
            "mem_priv_mb": round(statistics.mean(s["mem_priv_mb"] for s in samples), 1),
            "gpu_ms_s": round(statistics.mean(s["gpu_ms_s"] for s in samples), 1),
            "threads": round(statistics.mean(s["threads"] for s in samples), 1),
            "frames": sink.latest_stats.get("frame"),
        }
    finally:
        gpu_mon.close()


def run_phoenix(phoenix_exe: Path, workdir: Path, warmup: int, duration: int) -> dict:
    print("\n=== Phoenix Live ===", flush=True)
    pdir = workdir / "phoenix_cfg"
    pdir.mkdir(parents=True, exist_ok=True)
    clip = workdir.parent / "clip.avi"

    cfg = {
        "video": {"width": 1920, "height": 1080, "fps": 30, "eco_preview": False},
        "vertical": {"enabled": False, "width": 1080, "height": 1920, "bitrate_kbps": 6000},
        "output": {
            "encoder": "H264Hardware",
            "rate_control": "Cbr",
            "profile": "High",
            "video_bitrate_kbps": 6000,
            "keyframe_interval_sec": 2,
            "audio_bitrate_kbps": 160,
            "record_dir": str(workdir),
            "auto_reconnect": True,
            "dynamic_bitrate": False,
        },
        "audio": {"mic_enabled": False, "system_enabled": False, "voice_processing": False},
        "destinations": [
            {"id": 101, "platform": "Custom", "name": "Local RTMP", "enabled": True, "server": RTMP_SERVER, "key": RTMP_KEY, "canvas": "Main"}
        ],
        "scenes": [
            {
                "id": 201,
                "name": "Benchmark",
                "sources": [
                    {"id": 301, "name": "Motion", "kind": {"Video": {"path": str(clip), "looping": True, "muted": False}}, "visible": True, "locked": False, "x": 0.0, "y": 0.0, "w": 1920.0, "h": 1080.0, "opacity": 1.0},
                    {"id": 302, "name": "Logo Overlay", "kind": {"Image": {"path": str(OVERLAY_IMG)}}, "visible": True, "locked": False, "x": 36.0, "y": 36.0, "w": 96.0, "h": 96.0, "opacity": 1.0},
                ],
            }
        ],
        "active_scene": 201,
        "ui": {"language": "English"},
        "check_updates": False,
        "last_version": "0.5.0",
    }
    (pdir / "config.json").write_text(json.dumps(cfg, indent=2), encoding="utf-8")

    sink = LocalRtmpSink(RTMP_FULL, workdir / "received.flv")
    sink.start()
    time.sleep(0.7)
    if sink.proc.poll() is not None:
        raise RuntimeError("Local RTMP receiver failed to start")

    env = os.environ.copy()
    env["PHOENIX_LIVE_CONFIG_DIR"] = str(pdir)
    env["PHOENIX_LIVE_LOG_DIR"] = str(pdir)
    proc = subprocess.Popen([str(phoenix_exe)], env=env)
    try:
        hwnd = None
        for _ in range(40):
            time.sleep(0.25)
            hwnd = find_window_for_pid(proc.pid)
            if hwnd:
                break
        if not hwnd:
            raise RuntimeError("Phoenix Live window did not appear")
        time.sleep(3.0)
        trigger_start_stream_button(hwnd)
        if not sink.wait_connected(timeout=8.0):
            trigger_start_stream_button(hwnd)
        if not sink.wait_connected(timeout=15.0):
            raise RuntimeError("Phoenix Live did not connect to local RTMP server")
        time.sleep(warmup)
        return collect_metrics(proc.pid, duration, sink)
    finally:
        for p in get_tree_procs(proc.pid):
            try:
                p.terminate()
            except Exception:
                pass
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()
        sink.stop()


def require_obs_closed():
    if any((proc.info["name"] or "").lower() == "obs64.exe" for proc in psutil.process_iter(["name"])):
        raise RuntimeError("Close OBS before benchmarking so its settings can be restored safely.")


def run_obs(obs_exe: Path, workdir: Path, warmup: int, duration: int) -> dict:
    print("\n=== OBS Studio ===", flush=True)
    require_obs_closed()
    prof_name = "PhoenixBench"
    if obs_exe.parents[2] != workdir.parent / "portable":
        raise ValueError("OBS must run from the isolated benchmark copy")
    config = obs_exe.parents[2] / "config" / "obs-studio"
    (config / "basic" / "scenes").mkdir(parents=True, exist_ok=True)
    prof_dir = config / "basic" / "profiles" / prof_name
    scene_file = config / "basic" / "scenes" / f"{prof_name}.json"
    user_ini = config / "user.ini"
    user_ini.write_text(f"[Basic]\nProfile={prof_name}\nProfileDir={prof_name}\nSceneCollection={prof_name}\nSceneCollectionFile={prof_name}\n\n[BasicWindow]\nPreviewEnabled=true\n", encoding="utf-8")
    prof_dir.mkdir(parents=True, exist_ok=True)

    (prof_dir / "basic.ini").write_text(
        f"[General]\nName={prof_name}\n\n[Output]\nMode=Advanced\n\n[Stream1]\nIgnoreRecommended=true\n\n"
        "[AdvOut]\nApplyServiceSettings=false\nTrackIndex=1\nEncoder=obs_nvenc_h264_tex\nAudioEncoder=ffmpeg_aac\nTrack1Bitrate=160\n\n"
        "[Video]\nBaseCX=1920\nBaseCY=1080\nOutputCX=1920\nOutputCY=1080\nFPSType=0\nFPSCommon=30\nFPSInt=30\nFPSNum=30\nFPSDen=1\n\n"
        "[Audio]\nSampleRate=48000\nChannelSetup=Stereo\n",
        encoding="utf-8",
    )
    (prof_dir / "streamEncoder.json").write_text(
        json.dumps({"rate_control": "CBR", "bitrate": 6000, "keyint_sec": 2, "preset2": "p5", "profile": "high", "bf": 0, "lookahead": False}),
        encoding="utf-8",
    )
    (prof_dir / "service.json").write_text(
        json.dumps({"type": "rtmp_custom", "settings": {"server": RTMP_SERVER, "key": RTMP_KEY}}),
        encoding="utf-8",
    )
    scene_json = {
        "current_scene": "Benchmark",
        "current_program_scene": "Benchmark",
        "scene_order": [{"name": "Benchmark"}],
        "name": prof_name,
        "sources": [
            {"name": "Motion", "id": "ffmpeg_source", "versioned_id": "ffmpeg_source", "settings": {"is_local_file": True, "local_file": (workdir.parent / "clip.avi").as_posix(), "looping": True, "hw_decode": False}, "enabled": True, "mixers": 1},
            {"name": "Logo Overlay", "id": "image_source", "versioned_id": "image_source", "settings": {"file": str(OVERLAY_IMG).replace("\\", "/")}, "enabled": True, "mixers": 0},
            {
                "name": "Benchmark",
                "id": "scene",
                "versioned_id": "scene",
                "settings": {
                    "id_counter": 4,
                    "custom_size": False,
                    "items": [
                        {"name": "Motion", "id": 1, "visible": True, "pos": {"x": 0.0, "y": 0.0}, "scale": {"x": 1.0, "y": 1.0}},
                        {"name": "Logo Overlay", "id": 3, "visible": True, "pos": {"x": 36.0, "y": 36.0}, "scale": {"x": 0.1875, "y": 0.1875}},
                    ],
                },
                "enabled": True,
            },
        ],
    }
    scene_file.write_text(json.dumps(scene_json, indent=2), encoding="utf-8")

    sink = LocalRtmpSink(RTMP_FULL, workdir / "received.flv")
    sink.start()
    time.sleep(0.7)
    if sink.proc.poll() is not None:
        raise RuntimeError("Local RTMP receiver failed to start")

    proc = subprocess.Popen(
        [str(obs_exe), "--portable", "--profile", prof_name, "--collection", prof_name, "--disable-missing-files-check", "--disable-updater", "--disable-shutdown-check", "--multi", "--startstreaming"],
        cwd=str(obs_exe.parent),
    )
    try:
        for _ in range(60):
            hwnd = find_window_for_pid(proc.pid)
            if hwnd:
                ctypes.windll.user32.SetProcessDPIAware()
                ctypes.windll.user32.SetWindowPos(hwnd, 0, 80, 40, 1600, 1020, 0x0004)
                break
            time.sleep(0.25)
        if not sink.wait_connected(timeout=30.0):
            raise RuntimeError("OBS Studio did not connect to local RTMP server")
        time.sleep(warmup)
        return collect_metrics(proc.pid, duration, sink)
    finally:
        for p in get_tree_procs(proc.pid):
            try:
                p.terminate()
            except Exception:
                pass
        try:
            proc.wait(timeout=8)
        except Exception:
            for p in get_tree_procs(proc.pid):
                try:
                    p.kill()
                except Exception:
                    pass
        sink.stop()


def portable_obs(exe, root):
    base = root / "portable"
    for name in ("bin", "data", "obs-plugins", "core"):
        src = exe.parents[2] / name
        if src.is_dir():
            shutil.copytree(src, base / name)
    (base / "portable_mode.txt").touch()
    return base / "bin" / "64bit" / "obs64.exe"

def verify_output(file: Path, start: int, duration: int) -> dict:
    """Count packets in equal media-time windows, independent of receiver start delays."""
    probe = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_entries",
        "stream=index,codec_name,width,height,profile,has_b_frames,sample_rate,channels:"
        "packet=stream_index,pts_time,size,flags", "-of", "json", str(file),
    ]))
    streams = {s["codec_name"]: s for s in probe["streams"]}
    video, audio = streams["h264"], streams["aac"]
    if (video["width"], video["height"], video["profile"], video["has_b_frames"]) != (1920, 1080, "High", 0):
        raise RuntimeError(f"Unexpected H.264 stream: {video}")
    if (audio["sample_rate"], audio["channels"]) != ("48000", 2):
        raise RuntimeError(f"Unexpected audio: {audio}")

    result = {}
    for name, stream in [("video", video), ("audio", audio)]:
        packets = [p for p in probe["packets"] if p["stream_index"] == stream["index"]]
        if not packets or float(packets[-1]["pts_time"]) < start + duration - 0.05:
            raise RuntimeError(f"Truncated {name} in {file}")
        selected = [p for p in packets if start <= float(p["pts_time"]) < start + duration]
        result[name + "_kbps"] = round(sum(int(p["size"]) for p in selected) * 0.008 / duration, 1)
        if name == "video":
            pts = [float(p["pts_time"]) for p in selected]
            result["video_frames"] = len(pts)
            result["max_gap_ms"] = round(max(b - a for a, b in zip(pts, pts[1:])) * 1000)
            keys = [float(p["pts_time"]) for p in selected if "K" in p["flags"]]
            if len(keys) >= 2:
                result["median_gop_seconds"] = round(statistics.median(b - a for a, b in zip(keys, keys[1:])), 3)

    check = subprocess.run([
        str(FFMPEG), "-nostdin", "-hide_banner", "-xerror", "-ss", str(start),
        "-i", str(file), "-t", str(duration), "-vf", "freezedetect=n=0.001:d=0.5",
        "-af", "silencedetect=n=-50dB:d=0.5,volumedetect", "-f", "null", "-",
    ], stderr=subprocess.PIPE, text=True, check=True)
    level = re.search(r"mean_volume: ([-.0-9]+) dB", check.stderr)
    if not level or float(level[1]) < -60:
        raise RuntimeError(f"Missing test tone in {file}")
    result["silences_500ms"] = check.stderr.count("silence_start:")
    result["audio_mean_db"] = float(level[1])
    result["freezes_500ms"] = check.stderr.count("lavfi.freezedetect.freeze_start")
    return result

def prepare_clip(root: Path, seconds: int):
    # Use the same H.264 intermediate for every run, then decode to MJPEG/PCM.
    subprocess.run([
        str(FFMPEG), "-nostdin", "-v", "error",
        "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
        "-t", str(seconds), "-c:v", "libx264", "-preset", "ultrafast",
        "-crf", "18", "-pix_fmt", "yuv420p", "-c:a", "aac", "-ac", "2",
        "-b:a", "160k", str(root / "clip.mp4"),
    ], check=True)
    subprocess.run([
        str(FFMPEG), "-nostdin", "-v", "error", "-i", str(root / "clip.mp4"),
        "-t", str(seconds), "-c:v", "mjpeg", "-q:v", "4", "-c:a", "pcm_s16le",
        str(root / "clip.avi"),
    ], check=True)


def summarize(root: Path, warmup: int, duration: int) -> dict:
    runs = []
    for path in sorted(root.glob("[0-9]*-*/stats.json"), key=lambda p: int(p.parent.name.split("-")[0])):
        number, app = path.parent.name.split("-")
        metrics = json.loads(path.read_text())
        metrics.pop("frames", None)  # FFmpeg progress also includes setup and warm-up.
        metrics.update(verify_output(path.parent / "received.flv", warmup, duration))
        runs.append({"run": int(number), "app": app, **metrics})
    summary = {}
    for app in ("phoenix", "obs"):
        group = [run for run in runs if run["app"] == app]
        if not group:
            raise ValueError(f"No results for {app}")
        summary[app] = {k: statistics.median(row[k] for row in group)
                        for k in group[0] if k not in ("run", "app")}
    return {"warmup_seconds": warmup, "sample_seconds": duration,
            "logical_processors": psutil.cpu_count(logical=True), "runs": runs, "median": summary}


def digest(path: Path) -> str:
    value = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            value.update(block)
    return value.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--warmup", type=int, default=10)
    parser.add_argument("--duration", type=int, default=60)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--phoenix-exe")
    parser.add_argument("--obs-exe")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--quality", action="store_true",
                        help="Compare six sampled frames per stream after the default 3 x 60s benchmark")
    args = parser.parse_args()
    if args.quality and ((args.rounds, args.warmup, args.duration) != (3, 10, 60) or not args.output):
        parser.error("--quality requires --output and default rounds, warm-up and duration.")
    if args.warmup < 0 or min(args.duration, args.rounds) < 1:
        parser.error("Duration and rounds must be positive and warm-up must be nonnegative.")
    require_obs_closed()
    phoenix = find_phoenix_exe(args.phoenix_exe).resolve()
    installed = find_obs_exe(args.obs_exe).resolve()
    with tempfile.TemporaryDirectory(prefix="phoenix-bench-") as temp:
        root = Path(temp).resolve()
        obs = portable_obs(installed, root)
        prepare_clip(root, args.warmup + args.duration + 20)
        pair = [("phoenix", run_phoenix, phoenix), ("obs", run_obs, obs)]
        number = 0
        for index in range(args.rounds):
            for name, run, exe in (pair if index % 2 == 0 else reversed(pair)):
                number += 1
                work = root / f"{number}-{name}"
                work.mkdir()
                result = run(exe, work, args.warmup, args.duration)
                (work / "stats.json").write_text(json.dumps(result))
                time.sleep(4)
        report = summarize(root, args.warmup, args.duration)
        report["sha256"] = {file.name: digest(file) for file in (phoenix, obs, root / "clip.avi", OVERLAY_IMG)}
        if args.quality:
            # Preserve the performance results even if optional frame alignment fails.
            args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
            compare = runpy.run_path(str(ROOT / "scripts" / "compare-frames.py"))["compare"]
            report["quality_samples"] = compare(root)
    print(json.dumps(report["median"], indent=2))
    if args.output:
        args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
