#!/usr/bin/env python3
"""Compile the inline decoder test with the exact local V8 release flags."""
from pathlib import Path
import argparse
import hashlib
from variant import pinned_hash
import shlex
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("out", type=Path, help="Generated GN output directory")
parser.add_argument("--compiler", default="clang++")
args = parser.parse_args()
out = args.out.resolve()
flags = {}
for line in (out / "obj/v8/v8_base_without_compiler.ninja").read_text().splitlines():
    key, sep, value = line.partition(" = ")
    if sep and key in ("defines", "include_dirs", "cflags", "cflags_cc"):
        flags[key] = shlex.split(value)
options = [flag for group in ("defines", "include_dirs", "cflags", "cflags_cc")
           for flag in flags[group]]
here = Path(__file__).resolve().parent
with tempfile.TemporaryDirectory(dir=out) as directory:
    exe = Path(directory) / "check"
    sources = [here / "native-check.cc", here / "slots-check.cc"]
    snapshot = out.parent / "v8/src/snapshot"
    decoder = (snapshot / "deserializer.cc").read_bytes()
    if hashlib.sha256(decoder).hexdigest() in (pinned_hash("loop", 2), pinned_hash("loop", 3)):
        # The template checks all 256 opcodes with spies for the native helpers.
        table = (snapshot / "serializer-deserializer.h").read_bytes()
        if hashlib.sha256(table).hexdigest() != "166ac7a34951ae7ec2586366e5953c81efd43dd7fe5fcda9721187b760b2c34c":
            raise SystemExit("Unexpected bytecode table")
        body = decoder.decode()
        start = body.index("  DirectHandle<HeapObject> map_object;")
        end = body.index("  AllocationType allocation = SpaceToAllocation(space);", start)
        template = (here / "map-routing.cc.in").read_text()
        harness = Path(directory) / "map-routing.cc"
        harness.write_text(template.replace("@MAP_READ@", body[start:end]))
        sources.append(harness)
    for source in sources:
        subprocess.run([args.compiler, *options, source, "-o", exe], cwd=out, check=True)
        subprocess.run([exe], check=True)
