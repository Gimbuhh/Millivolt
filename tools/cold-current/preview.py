"""Render Cold Current dailies or showcases, resuming at whole-second boundaries."""

import argparse
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import bpy

args = argparse.ArgumentParser(description=__doc__)
args.add_argument("--showcase", action="store_true", help="Render 1080p60 at full sample count")
checks = args.add_mutually_exclusive_group()
checks.add_argument("--check", action="store_true", help="Verify timing without rendering")
checks.add_argument(
    "--verify", action="store_true", help="Check the finished video without rendering"
)
options = args.parse_args(sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else [])
scene = bpy.context.scene
if not bpy.app.background or not bpy.data.filepath or not scene.camera:
    raise RuntimeError("Open the generated Cold Current scene in background mode first.")
duration, remainder = divmod(scene.frame_end, 30)
if scene.frame_start != 1 or remainder or scene.render.fps != 30 or scene.render.fps_base != 1:
    raise RuntimeError("Expected a whole number of seconds starting at frame 1 at 30 fps.")


source = Path(bpy.data.filepath)
folder = Path.home() / "Downloads" / "Cold Current Demo Videos"
folder.mkdir(parents=True, exist_ok=True)
width, height, fps = (1920, 1080, 60) if options.showcase else (1280, 720, 30)
preset = f"{height}p{fps}"
output = folder / f"{source.stem} - {preset}.mp4"
if output.exists() and not (options.check or options.verify):
    raise FileExistsError(output)

ffmpeg, ffprobe = shutil.which("ffmpeg"), shutil.which("ffprobe")
if not options.check and not (ffmpeg and ffprobe):
    raise RuntimeError("Put ffmpeg and ffprobe on PATH to assemble and verify videos.")


def verify(path, seconds):
    """Check all presentation timestamps, including those at segment boundaries."""
    fields = (
        "stream=codec_name,width,height,avg_frame_rate,duration:frame=best_effort_timestamp_time"
    )
    info = json.loads(
        subprocess.check_output(
            [
                ffprobe,
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                fields,
                "-of",
                "json",
                str(path),
            ]
        )
    )
    stream = info["streams"][0]
    if (stream["codec_name"], stream["width"], stream["height"], stream["avg_frame_rate"]) != (
        "h264",
        width,
        height,
        f"{fps}/1",
    ):
        raise ValueError(f"{path} does not match {preset}")
    frames = info["frames"]
    if len(frames) != fps * seconds or abs(float(stream["duration"]) - seconds) > 0.001:
        raise ValueError(f"Unexpected length for {path}")
    for i, frame in enumerate(frames):
        if abs(float(frame["best_effort_timestamp_time"]) - i / fps) > 0.0001:
            raise ValueError(f"Bad timestamp at frame {i} of {path}")
    if seconds > 1:
        # These camera moves have no holds. Repeated decoded frames would
        # indicate dropped motion even if the container timestamps were valid.
        hashes = subprocess.check_output(
            [ffmpeg, "-v", "error", "-xerror", "-i", str(path), "-f", "framemd5", "-"], text=True
        )
        unique = {line.split(",")[-1] for line in hashes.splitlines() if not line.startswith("#")}
        if len(unique) != len(frames):
            raise ValueError(f"Duplicate frames in {path}")
        print(f"Verified {len(unique)} distinct frames at {preset} in {path}")


# Output frame 2 samples source frame 1. Frame 3 samples 1.5, and so on.
render = scene.render
render.frame_map_old = 1
step = fps // 30
render.frame_map_new = step
render.fps = fps
render.fps_base = 1
scene.frame_step = 1
render.resolution_x = width
render.resolution_y = height
if not options.showcase:
    scene.cycles.samples = min(scene.cycles.samples, 12)
render.resolution_percentage = 100
render.image_settings.media_type = "VIDEO"
render.image_settings.file_format = "FFMPEG"
render.ffmpeg.format = "MPEG4"
render.ffmpeg.codec = "H264"
render.ffmpeg.constant_rate_factor = "PERC_LOSSLESS"
render.use_persistent_data = True

prefs = bpy.context.preferences.addons["cycles"].preferences
if "OPTIX" in {item[0] for item in prefs.get_device_types(bpy.context)}:
    prefs.compute_device_type = "OPTIX"
    prefs.refresh_devices()
    for device in prefs.devices:
        device.use = device.type == "OPTIX"
    if any(device.use for device in prefs.devices):
        scene.cycles.device = "GPU"
        scene.cycles.denoiser = "OPTIX"

if options.verify:
    verify(output, duration)
elif options.check:
    for frame in range(duration * fps):
        scene.frame_set(step + frame)
        if abs(scene.frame_current_final - (1 + frame / step)) > 1e-4:
            raise RuntimeError(f"Incorrect time at frame {frame}")
    print(f"Checked {fps * duration} frames at {preset} for {output}")
else:
    # Bump cycles-v1 only for changes to how frames are rendered. Changes to
    # validation and packaging must not discard completed render work.
    key = hashlib.sha256(
        source.read_bytes()
        + f"cycles-v1-{bpy.app.version_string}-{preset}-{scene.cycles.samples}".encode()
    ).hexdigest()[:16]
    cache = source.parent / f"demo-{key}"
    cache.mkdir(exist_ok=True)
    segments = []
    for second in range(duration):
        part = cache / f"part-{second}.mp4"
        segments.append(part)
        if part.exists():
            verify(part, 1)
            continue
        scene.frame_start = step + second * fps
        scene.frame_end = scene.frame_start + fps - 1
        temp = cache / "rendering.mp4"
        render.filepath = str(temp)
        if "FINISHED" not in bpy.ops.render.render(animation=True):
            raise RuntimeError("Render interrupted")
        verify(temp, 1)
        temp.replace(part)

    playlist = cache / "segments.txt"
    playlist.write_text("".join(f"file '{part.name}'\n" for part in segments), encoding="ascii")
    # Finalize beside the destination to allow a cross-drive source scene.
    with tempfile.TemporaryDirectory(dir=folder) as temp_dir:
        combined = Path(temp_dir) / "complete.mp4"
        subprocess.run(
            [
                ffmpeg,
                "-hide_banner",
                "-loglevel",
                "error",
                "-n",
                "-f",
                "concat",
                "-i",
                str(playlist),
                "-c",
                "copy",
                str(combined),
            ],
            check=True,
        )
        verify(combined, duration)
        combined.rename(output)
    for part in [*segments, playlist]:
        part.unlink()
    cache.rmdir()
    print(output)
