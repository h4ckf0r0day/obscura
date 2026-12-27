#!/usr/bin/env python3
"""Select native snapshot decoder changes in a private rusty_v8 source tree."""
import argparse
import hashlib
from pathlib import Path
from tempfile import NamedTemporaryFile
import subprocess
import tomllib

HERE = Path(__file__).resolve().parent
# Reject local edits and changes to the pinned upstream implementation before
# applying or reversing any hunk. The two patches are independent.
CHANGES = {
    "loop": (
        "heap-loop.patch", "deserializer.cc",
        "091e48fbcbd1fd3aafe177e75ccaf4919887b423a3a6fead0950b5355ea015f9",
        "84060e0f779f9c350f5731af263e9b432290c28b188e56576303b4c71d1aa6f3",
    ),
    "load": (
        "getuint30.patch", "snapshot-source-sink.h",
        "64442d669f6575da0b2b0e320fe459c8a4cd9162ab4cb87bc42c01f37ffe42e0",
        "d35ac0b32a464b699cd5748b4a507454001ff2ffcfca07d28b9486939edc4414",
    ),
}


def select(root, mode):
    if any(part in ("registry", ".cargo") for part in root.parts):
        raise SystemExit("Use a private copy outside the Cargo registry.")
    package = tomllib.loads((root / "Cargo.toml").read_text())["package"]
    if (package["name"], package["version"]) != ("v8", "150.4.0"):
        raise SystemExit("Expected the v8 150.4.0 crate root.")
    updates = {}
    for key, (patch, name, before, after) in CHANGES.items():
        path = root / "v8/src/snapshot" / name
        if path.resolve() != path:
            raise SystemExit(f"Unexpected symlink in {path}")
        original = path.read_bytes()
        digest = hashlib.sha256(original).hexdigest()
        if digest not in (before, after):
            raise SystemExit(f"Unrecognized file {path}")
        enabled = mode in ("both", key)
        if (digest == after) == enabled:
            continue
        command = ["patch", "--batch", "--fuzz=0", "-o", "-", "-i", str(HERE / patch)]
        command += ["--forward" if enabled else "--reverse", str(path)]
        result = subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout
        if hashlib.sha256(result).hexdigest() != (after if enabled else before):
            raise SystemExit(f"Unexpected output for {name}")
        updates[path] = result
    for path, result in updates.items():
        # Break any hard link to a cached crate before writing.
        with NamedTemporaryFile(dir=path.parent, delete=False) as file:
            file.write(result)
        temporary = Path(file.name)
        temporary.chmod(path.stat().st_mode & 0o777)
        temporary.replace(path)
    print(f"V8 decoder mode {mode}, {len(updates)} file(s) changed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("mode", choices=("stock", "loop", "load", "both"))
    args = parser.parse_args()
    select(args.source.resolve(), args.mode)
