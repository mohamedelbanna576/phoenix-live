"""Compare corresponding source frames below the logo in a retained benchmark directory.

Usage: python scripts/compare-frames.py target/bench-<commit>
Requires the same FFmpeg and FFprobe as benchmark-windows.py. Prints JSON to stdout.
"""
import argparse
import json
import re
import subprocess
from pathlib import Path

# Source is the untagged, full-range MJPEG fixture from prepare_clip().
CONVERT = ("scale=in_color_matrix=bt601:in_range=full:out_color_matrix=bt709:"
           "out_range=limited,format=yuv420p")
CROP = "crop=1920:928:0:152"
TIMES = (20, 28, 36, 44, 52, 60)
SIZE = 96 * 46


def ffmpeg(*args):
    return subprocess.check_output(["ffmpeg", "-nostdin", "-v", "error", *args])


def frames(data):
    if len(data) % SIZE:
        raise ValueError("Incomplete thumbnail")
    return [data[i:i + SIZE] for i in range(0, len(data), SIZE)]


def fingerprints(path, reference):
    select = "+".join(f"eq(n\\,{t * 30})" for t in TIMES)
    prefix = f"select={select},{CONVERT}," if reference else ""
    return frames(ffmpeg("-i", str(path), "-an", "-vf", prefix + CROP + ",scale=96:46,format=yuv420p,extractplanes=y",
                         "-fps_mode", "passthrough", "-f", "rawvideo", "-"))


def nearest(template, candidates):
    # Coarse search at reduced resolution. Record the score and index for review.
    return min((sum(abs(a - b) for a, b in zip(template[::4], frame[::4])) / (SIZE // 4), i)
               for i, frame in candidates)


def score(reference, output, indexes):
    def branch(index, numbers, extra):
        select = "+".join(f"eq(n\\,{n})" for n in numbers)
        return (f"[{index}:v]select={select},{extra}{CROP},settb=1/30,setpts=N,"
                f"split=2[s{index}][p{index}];")

    graph = (branch(0, [t * 30 for t in TIMES], CONVERT + ",") + branch(1, indexes, "")
             + "[s0][s1]ssim=stats_file=-[ss];[p0][p1]psnr=stats_file=-[ps]")
    data = ffmpeg("-i", str(reference), "-i", str(output), "-filter_complex", graph,
                  "-map", "[ss]", "-map", "[ps]", "-f", "null", "-").decode()
    ssim = [float(v) for v in re.findall(r"All:([\d.]+)", data)]
    psnr = [float(v) for v in re.findall(r"psnr_avg:([\d.]+)", data)]
    if len(ssim) != len(TIMES) or len(psnr) != len(TIMES):
        raise ValueError(f"Unexpected score count in {output}")
    return ssim, psnr


def compare(root):
    clip = root / "clip.avi"
    templates = fingerprints(clip, True)
    if len(templates) != len(TIMES):
        raise ValueError("Unexpected source duration")
    results = {}
    for path in sorted(root.glob("[1-6]-*/received.flv")):
        pictures = fingerprints(path, False)
        pts = json.loads(subprocess.check_output([
            "ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
            "packet=pts_time", "-of", "json", str(path)
        ]))["packets"]
        if len(pts) != len(pictures):
            raise ValueError("Expected one H.264 frame per packet without B-frames")
        candidates = [(i, pic) for i, pic in enumerate(pictures) if 10 <= float(pts[i]["pts_time"]) < 70]
        matches = [nearest(template, candidates) for template in templates]
        indexes = [i for _, i in matches]
        if sorted(set(indexes)) != indexes:
            raise ValueError(f"Ambiguous temporal alignment in {path}")
        offsets = [float(pts[i]["pts_time"]) - t for i, t in zip(indexes, TIMES)]
        if max(offsets) - min(offsets) > 0.1:
            raise ValueError(f"Check temporal alignment manually in {path}: {offsets}")
        ssim, psnr = score(clip, path, indexes)
        results[path.parent.name] = [
            dict(source_seconds=t, output_frame=i, output_seconds=float(pts[i]["pts_time"]),
                 thumbnail_mae=round(err, 4), ssim=s, psnr_db=p)
            for t, (err, i), s, p in zip(TIMES, matches, ssim, psnr)
        ]
    if len(results) != 6:
        raise ValueError("Expected six completed streams")
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    print(json.dumps(compare(parser.parse_args().root), indent=2))
