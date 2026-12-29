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
# applying or reversing any hunk. The hashes are ordered by patch level.
CHANGES = {
    "loop": (
        "deserializer.cc", ("heap-loop.patch", "map-read.patch", "dispatch.patch"),
        "091e48fbcbd1fd3aafe177e75ccaf4919887b423a3a6fead0950b5355ea015f9",
        "84060e0f779f9c350f5731af263e9b432290c28b188e56576303b4c71d1aa6f3",
        "5b265d50b1bfb3d9a40894d7aa3a37b9090311d7cd56e8774f9b617f577949bb",
        "bf67f4a2b21817143fe0d7b507d36f54a80f9905dfd99cbaa153cfa867d76c92",
    ),
    "load": (
        "snapshot-source-sink.h", ("getuint30.patch", "copy-slots.patch"),
        "64442d669f6575da0b2b0e320fe459c8a4cd9162ab4cb87bc42c01f37ffe42e0",
        "d35ac0b32a464b699cd5748b4a507454001ff2ffcfca07d28b9486939edc4414",
        "e326fa992de7033001a5e74bb555aedaf1374321d3b518587efb2f74a58b266e",
    ),
}


# Each tuple begins with a filename and an ordered list of patches.
# Level zero is the original file.
def pinned_hash(key, level):
    return CHANGES[key][2 + level]


def select(root, mode):
    if any(part in ("registry", ".cargo") for part in root.parts):
        raise SystemExit("Use a private copy outside the Cargo registry.")
    package = tomllib.loads((root / "Cargo.toml").read_text())["package"]
    if (package["name"], package["version"]) != ("v8", "150.4.0"):
        raise SystemExit("Expected the v8 150.4.0 crate root.")
    updates = {}
    for key, (name, patches, *hashes) in CHANGES.items():
        path = root / "v8/src/snapshot" / name
        if path.resolve() != path:
            raise SystemExit(f"Unexpected symlink in {path}")
        data = path.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        if digest not in hashes:
            raise SystemExit(f"Unrecognized file {path}")
        current = hashes.index(digest)
        if mode == "dispatch":
            target = len(patches)
        elif mode == "extended":
            target = 2
        else:
            target = int(mode in ("both", key))
        if current == target:
            continue
        step = 1 if current < target else -1
        for level in range(current, target, step):
            patch = patches[min(level, level + step)]
            with NamedTemporaryFile() as temp:
                temp.write(data)
                temp.flush()
                command = ["patch", "--batch", "--fuzz=0", "-o", "-", "-i", str(HERE / patch),
                           "--forward" if step == 1 else "--reverse", temp.name]
                data = subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout
            if hashlib.sha256(data).hexdigest() != hashes[level + step]:
                raise SystemExit(f"Unexpected output for {patch}")
        updates[path] = data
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
    parser.add_argument("mode", choices=("stock", "loop", "load", "both", "extended", "dispatch"))
    args = parser.parse_args()
    select(args.source.resolve(), args.mode)
