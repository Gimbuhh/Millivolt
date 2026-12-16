"""Compare software DX12 renders before and after batching on the same host."""

import argparse
import hashlib
import subprocess
from pathlib import Path

args = argparse.ArgumentParser(description=__doc__)
args.add_argument("--exe", type=Path, default=Path("target/debug/examples/cold-current.exe"))
options = args.parse_args()
# Exercise a room switch inside a batch, a return to the start, and a short final batch.
frames = (1, 492, 493, 709, 960, 1)


def capture(batch):
    command = [str(options.exe.resolve()), "--1440p", "--rgba"]
    if batch:
        command.append("--batch")
    command.extend(map(str, frames))
    hashes = []
    with subprocess.Popen(command, stdout=subprocess.PIPE) as process:
        for frame in frames:
            pixels = process.stdout.read(2560 * 1440 * 4)
            if len(pixels) != 2560 * 1440 * 4:
                raise RuntimeError(f"Incomplete frame {frame}")
            hashes.append(hashlib.sha256(pixels).digest())
        if process.stdout.read(1) or process.wait():
            raise RuntimeError("Unexpected output or renderer failure")
    if len(set(hashes)) != len(set(frames)) or hashes[0] != hashes[-1]:
        raise RuntimeError("Unexpected duplicate or inconsistent replay")
    return hashes


if capture(False) != capture(True):
    raise RuntimeError("Batched frames differ from individual frames")
print("All six 1440p frames match, including the repeat.")
