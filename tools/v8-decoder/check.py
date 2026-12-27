#!/usr/bin/env python3
"""Compile the inline decoder test with the exact local V8 release flags."""
from pathlib import Path
import argparse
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
source = Path(__file__).resolve().with_name("native-check.cc")
with tempfile.TemporaryDirectory(dir=out) as directory:
    exe = Path(directory) / "check"
    subprocess.run([args.compiler, *options, source, "-o", exe], cwd=out, check=True)
    subprocess.run([exe], check=True)
