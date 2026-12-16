r"""
Reproducible Windows head-to-head benchmark: Phoenix Live vs OBS Studio.

Streams the exact same scene (1080p primary display capture + default microphone +
PNG logo overlay + text overlay) at 1920x1080 30 fps, H.264 hardware encoder,
6000 kbps CBR, AAC 160 kbps 48 kHz stereo to a local FFmpeg RTMP server.

Requirements:
  - Python 3.10+ with `psutil` (`pip install psutil`)
  - `ffmpeg` on PATH (used only as the local RTMP test server sink)
  - Built Phoenix Live executable (`dist\PhoenixLive.exe` or `target\release\phoenix-live.exe`)
  - OBS Studio installed on Windows

Usage:
  python scripts/benchmark-windows.py --warmup 10 --duration 60
"""
import argparse
import ctypes
import ctypes.wintypes as wt
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import uuid
import winreg
from pathlib import Path

import psutil

ROOT = Path(__file__).resolve().parent.parent
OBS_APPDATA = Path(os.path.expandvars(r"%APPDATA%\obs-studio"))
OVERLAY_IMG = ROOT / "resources" / "AppIcon.png"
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
    for cand in [ROOT / "dist" / "PhoenixLive.exe", ROOT / "target" / "release" / "phoenix-live.exe"]:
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


def primary_display_device() -> str:
    class DISPLAY_DEVICEW(ctypes.Structure):
        _fields_ = [
            ("cb", wt.DWORD),
            ("DeviceName", wt.WCHAR * 32),
            ("DeviceString", wt.WCHAR * 128),
            ("StateFlags", wt.DWORD),
            ("DeviceID", wt.WCHAR * 128),
            ("DeviceKey", wt.WCHAR * 128),
        ]

    user32 = ctypes.windll.user32
    dd = DISPLAY_DEVICEW()
    dd.cb = ctypes.sizeof(dd)
    i = 0
    while user32.EnumDisplayDevicesW(None, i, ctypes.byref(dd), 0):
        # DISPLAY_DEVICE_PRIMARY_DEVICE = 0x4
        if dd.StateFlags & 0x4:
            return dd.DeviceName
        i += 1
    return r"\\.\DISPLAY1"


def fnv1a_32(s: str) -> int:
    h = 2166136261
    for b in s.encode("utf-8"):
        h ^= b
        h = (h * 16777619) & 0xFFFFFFFF
    return h or 1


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
    def __init__(self, url: str):
        self.url = url
        self.proc = None
        self.packets_started = threading.Event()
        self.latest_stats: dict[str, str] = {}

    def start(self):
        self.proc = subprocess.Popen(
            [
                "ffmpeg", "-y", "-hide_banner", "-loglevel", "info",
                "-listen", "1", "-i", self.url,
                "-c", "copy", "-f", "null", "-",
                "-progress", "pipe:1",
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
                self.proc.terminate()
                self.proc.wait(timeout=5)
            except Exception:
                self.proc.kill()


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
                    f"  t={sec+1:2d}s | cpu(1c)={s['cpu_one_core_pct']:5.1f}% | rss={s['mem_rss_mb']:6.1f} MB "
                    f"| priv={s['mem_priv_mb']:6.1f} MB | gpu={s['gpu_ms_s']:5.1f} ms/s | thr={s['threads']} "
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
    dev = primary_display_device()

    cfg = {
        "video": {"width": 1920, "height": 1080, "fps": 30, "eco_preview": True},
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
        "audio": {"mic_enabled": True, "system_enabled": False, "voice_processing": False},
        "destinations": [
            {"id": 101, "platform": "Custom", "name": "Local RTMP", "enabled": True, "server": RTMP_SERVER, "key": RTMP_KEY, "canvas": "Main"}
        ],
        "scenes": [
            {
                "id": 201,
                "name": "Benchmark",
                "sources": [
                    {"id": 301, "name": "Primary Display", "kind": {"Display": {"display_id": fnv1a_32(dev), "show_cursor": True, "uuid": dev}}, "visible": True, "locked": False, "x": 0.0, "y": 0.0, "w": 1920.0, "h": 1080.0, "opacity": 1.0},
                    {"id": 302, "name": "Logo Overlay", "kind": {"Image": {"path": str(OVERLAY_IMG)}}, "visible": True, "locked": False, "x": 36.0, "y": 36.0, "w": 96.0, "h": 96.0, "opacity": 1.0},
                    {"id": 303, "name": "Label Overlay", "kind": {"Text": {"text": "LIVE 1080p30 BENCHMARK", "size": 36.0, "rgb": 0xFFFFFF}}, "visible": True, "locked": False, "x": 152.0, "y": 58.0, "w": 520.0, "h": 48.0, "opacity": 1.0},
                ],
            }
        ],
        "active_scene": 201,
        "ui": {"language": "English"},
        "check_updates": False,
        "last_version": "0.4.1",
    }
    (pdir / "config.json").write_text(json.dumps(cfg, indent=2), encoding="utf-8")

    sink = LocalRtmpSink(RTMP_FULL)
    sink.start()
    time.sleep(0.7)

    env = os.environ.copy()
    env["PHOENIX_LIVE_CONFIG_DIR"] = str(pdir)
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


def run_obs(obs_exe: Path, warmup: int, duration: int) -> dict:
    print("\n=== OBS Studio ===", flush=True)
    require_obs_closed()
    prof_name = f"PhoenixBench{uuid.uuid4().hex[:12]}"
    prof_dir = OBS_APPDATA / "basic" / "profiles" / prof_name
    scene_file = OBS_APPDATA / "basic" / "scenes" / f"{prof_name}.json"
    user_ini = OBS_APPDATA / "user.ini"
    user_ini_backup = user_ini.read_bytes() if user_ini.exists() else None
    prof_dir.mkdir(parents=True, exist_ok=False)

    (prof_dir / "basic.ini").write_text(
        f"[General]\nName={prof_name}\n\n[Output]\nMode=Advanced\n\n[Stream1]\nIgnoreRecommended=true\n\n"
        "[AdvOut]\nApplyServiceSettings=false\nTrackIndex=1\nEncoder=obs_nvenc_h264_tex\nAudioEncoder=ffmpeg_aac\nTrack1Bitrate=160\n\n"
        "[Video]\nBaseCX=1920\nBaseCY=1080\nOutputCX=1920\nOutputCY=1080\nFPSType=0\nFPSCommon=30\nFPSInt=30\nFPSNum=30\nFPSDen=1\n\n"
        "[Audio]\nSampleRate=48000\nChannelSetup=Stereo\n",
        encoding="utf-8",
    )
    (prof_dir / "streamEncoder.json").write_text(
        json.dumps({"rate_control": "CBR", "bitrate": 6000, "keyint_sec": 2, "preset2": "p5", "profile": "high"}),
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
            {"name": "Primary Display", "id": "monitor_capture", "versioned_id": "monitor_capture", "settings": {"capture_cursor": True}, "enabled": True, "mixers": 0},
            {"name": "Mic/Aux", "id": "wasapi_input_capture", "versioned_id": "wasapi_input_capture", "settings": {"device_id": "default"}, "enabled": True, "mixers": 255},
            {"name": "Logo Overlay", "id": "image_source", "versioned_id": "image_source", "settings": {"file": str(OVERLAY_IMG).replace("\\", "/")}, "enabled": True, "mixers": 0},
            {"name": "Label Overlay", "id": "text_gdiplus_v3", "versioned_id": "text_gdiplus_v3", "settings": {"text": "LIVE 1080p30 BENCHMARK", "font": {"face": "Segoe UI", "size": 36, "style": "Bold", "flags": 1}, "color": 0xFFFFFFFF}, "enabled": True, "mixers": 0},
            {
                "name": "Benchmark",
                "id": "scene",
                "versioned_id": "scene",
                "settings": {
                    "id_counter": 4,
                    "custom_size": False,
                    "items": [
                        {"name": "Primary Display", "id": 1, "visible": True, "pos": {"x": 0.0, "y": 0.0}, "scale": {"x": 1.0, "y": 1.0}},
                        {"name": "Mic/Aux", "id": 2, "visible": True, "pos": {"x": 0.0, "y": 0.0}, "scale": {"x": 1.0, "y": 1.0}},
                        {"name": "Logo Overlay", "id": 3, "visible": True, "pos": {"x": 36.0, "y": 36.0}, "scale": {"x": 0.1875, "y": 0.1875}},
                        {"name": "Label Overlay", "id": 4, "visible": True, "pos": {"x": 152.0, "y": 58.0}, "scale": {"x": 1.0, "y": 1.0}},
                    ],
                },
                "enabled": True,
            },
        ],
    }
    scene_file.write_text(json.dumps(scene_json, indent=2), encoding="utf-8")

    sink = LocalRtmpSink(RTMP_FULL)
    sink.start()
    time.sleep(0.7)

    proc = subprocess.Popen(
        [str(obs_exe), "--profile", prof_name, "--collection", prof_name, "--disable-missing-files-check", "--disable-updater", "--disable-shutdown-check", "--multi", "--startstreaming"],
        cwd=str(obs_exe.parent),
    )
    try:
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
        time.sleep(0.5)
        shutil.rmtree(prof_dir, ignore_errors=True)
        for f in (scene_file, scene_file.with_suffix(".json.bak")):
            f.unlink(missing_ok=True)
        if user_ini_backup is not None:
            user_ini.write_bytes(user_ini_backup)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--warmup", type=int, default=10)
    ap.add_argument("--duration", type=int, default=60)
    ap.add_argument("--phoenix-exe", default=None)
    ap.add_argument("--obs-exe", default=None)
    args = ap.parse_args()

    if args.duration < 1 or args.warmup < 0:
        ap.error("Duration must be positive and warm-up must be nonnegative.")
    phoenix_exe = find_phoenix_exe(args.phoenix_exe)
    obs_exe = find_obs_exe(args.obs_exe)
    require_obs_closed()

    with tempfile.TemporaryDirectory(prefix="phoenix-bench-") as tmp:
        p = run_phoenix(phoenix_exe, Path(tmp), args.warmup, args.duration)
        time.sleep(3.0)
        o = run_obs(obs_exe, args.warmup, args.duration)

    print("\n=== HEAD-TO-HEAD SUMMARY ===")
    for label, key, unit in [
        ("Memory (RSS)", "mem_rss_mb", "MB"),
        ("Private memory", "mem_priv_mb", "MB"),
        ("GPU time", "gpu_ms_s", "ms/s"),
        ("CPU (one core)", "cpu_one_core_pct", "%"),
        ("CPU (all threads)", "cpu_time_pct", "%"),
        ("Threads", "threads", ""),
    ]:
        pv, ov = p[key], o[key]
        diff = ((ov - pv) / ov * 100.0) if ov > 0 else 0.0
        print(f"  {label:16s}: Phoenix={pv:6.2f} {unit:4s} | OBS={ov:6.2f} {unit:4s} | diff={diff:+5.1f}%")


if __name__ == "__main__":
    main()
