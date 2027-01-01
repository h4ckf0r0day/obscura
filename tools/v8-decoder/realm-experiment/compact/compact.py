#!/usr/bin/env python3
"""Generate a verified Clang VFS overlay for one trusted Obscura bindings frame."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import struct
import sys
import tempfile

if not __debug__:
    raise SystemExit("Run Python without -O, -OO or PYTHONOPTIMIZE.")
if sys.version_info < (3, 11):
    raise SystemExit("Python 3.11 or later is required.")

import tomllib
import lower
import verify

HERE = Path(__file__).resolve().parent
DECODER = "snapshot/deserializer.cc"
PINS = {
    DECODER: "bf67f4a2b21817143fe0d7b507d36f54a80f9905dfd99cbaa153cfa867d76c92",
    "snapshot/snapshot-source-sink.h": "e326fa992de7033001a5e74bb555aedaf1374321d3b518587efb2f74a58b266e",
    "snapshot/serializer-deserializer.h": "166ac7a34951ae7ec2586366e5953c81efd43dd7fe5fcda9721187b760b2c34c",
    "snapshot/context-deserializer.cc": "b4bc98c73f5675aafaba1017d78dc7f23a42677269d4b1f51e3c6c397969fc82",
    "snapshot/deserializer.h": "711873fea40cdc95f6d7f3076c6711194df58ea75f5401d7696c945759e87503",
    "heap/finalization-registry-cleanup-task.cc": "fc74594ed0d0a317c0e56b748d98c3b6cf76f27a1302f274c1e278bad2d91441",
}
READER_SHA = "6d523a011872e6c49bb61ef5161b1226666fcc595b55f46d93428b48b04fec44"
HEADER = 48
MAX_LAYOUT = 256 * 1024
MAX_BLOB = 32 * 1024 * 1024


def require(ok, message):
    if not ok:
        raise ValueError(message)


def frame_data(path):
    require(path.is_file(), f"Expected a trusted OBSCURA_OPS.bin file at {path}")
    upper = HEADER + MAX_LAYOUT + MAX_BLOB
    with path.open("rb") as stream:
        frame = stream.read(upper + 1)
    require(HEADER < len(frame) <= upper and frame[:8] == b"OBSBIND1", "Invalid bindings frame header")
    size, length = struct.unpack_from("<II", frame, 8)
    require(0 < size <= MAX_LAYOUT and 104 <= length <= MAX_BLOB
            and HEADER + size + length == len(frame), "Invalid layout or snapshot length")
    require(sha256(frame[HEADER:]).digest() == frame[16:HEADER], "Bindings frame digest mismatch")
    layout = frame[HEADER:HEADER + size]
    lines = layout.decode("ascii").splitlines()
    # The external-reference layout adds four entries for each extension op.
    # Pin the name order as well as the size of each supported render profile.
    profiles = {
        "882 10 1 213": (213, "c91e383a8a077badd50d9e7e3a8de719e487058c29403dc856bcad03b89bcd25"),
        "906 10 1 219": (219, "250cf2147ccadec1f4ab0d28c7be1fe77631e6e593ecbc4698829612312d02ba"),
        "922 10 1 223": (223, "9a2a73be8445adb744b53d275417385655eda3cd219d6fec4e417f505c9c0737"),
    }
    require(lines and lines[0] in profiles, "Unknown render profile")
    count, expected_order = profiles[lines[0]]
    require(len(lines) == count + 1, "Unexpected binding manifest length")
    names = []
    for index, row in enumerate(lines[1:]):
        fields = row.split()
        slot = 10 + 4 * index
        require(len(fields) == 11 and fields[0] == str(index) and fields[2].isdigit()
                and all(x in ("true", "false") for x in fields[3:9])
                and fields[9] == str(slot) and fields[10].isdigit() and int(fields[10]) <= slot + 1,
                f"Invalid op declaration at index {index}")
        names.append(fields[1])
    require(len(set(names)) == count
            and sha256("\n".join(names).encode()).hexdigest() == expected_order
            and names[99] == "op_dom" and names[-1] == "op_frame_preload_scripts",
            "Unexpected binding names or extension order")
    if count == 223:
        require(sha256(layout).hexdigest()
                == "50aa5bb3318e9029167737a627bc9103e0bb329eaadbfa8411560214c64c10b4",
                "Unexpected render binding metadata or slot aliases")

    blob = frame[-length:]
    require(blob[16:80].split(b"\0", 1)[0] == b"15.0.245.2-rusty", "Expected V8 15.0.245.2-rusty")
    require(struct.unpack_from("<I", blob)[0] == 2, "Expected exactly two contexts")
    end = int.from_bytes(blob[-8:], "little")
    offsets = (*struct.unpack_from("<4I", blob, 80), end)
    require(96 <= offsets[0] and end <= len(blob) - 8, "Invalid V8 section boundary")
    for start, stop in zip(offsets, offsets[1:]):
        require(start + 8 <= stop <= end, "Invalid V8 section order")
        magic, payload_size = struct.unpack_from("<II", blob, start)
        require(magic == 0xc0de06b5 and payload_size == stop - start - 8,
                "Unsupported snapshot codec or V8 section size")
    return blob, blob[offsets[-2] + 8:end], {
        "frame_sha256": sha256(frame).hexdigest(),
        "manifest_sha256": sha256(layout).hexdigest(),
    }


def checked_source(root):
    require(not {".cargo", "registry"}.intersection(root.parts), "Use a private rusty_v8 source copy")
    package = tomllib.loads((root / "Cargo.toml").read_text())["package"]
    require((package["name"], package["version"]) == ("v8", "150.4.0"), "Expected rusty_v8 150.4.0")
    base = root / "v8/src"
    for name, digest in PINS.items():
        path = base / name
        require(path.resolve() == path and sha256(path.read_bytes()).hexdigest() == digest,
                f"Unexpected {path}. Apply the dispatch variant and native retirement patch first")
    return base / DECODER


def reader():
    text = (HERE / "read.inc").read_bytes()
    require(sha256(text).hexdigest() == READER_SHA, "Unexpected read.inc revision")
    require(text.count(b'"PLAN_DATA"') == 1, "Missing reader include anchor")
    return text.decode("utf-8")


def build(frame, stage, checks):
    blob, payload, report = frame_data(frame)
    try:
        lower.generate(payload, stage)
        report.update(verify.verify(blob, stage / "plan.inc", checks))
    except (AssertionError, KeyError, IndexError, StopIteration, RecursionError) as error:
        raise ValueError(f"Unsupported snapshot graph or invalid plan ({type(error).__name__}: {error})") from error
    report["context_sha256"] = sha256(payload).hexdigest()
    report["reader_sha256"] = READER_SHA
    return report


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n")


def overlay(source, destination, frame):
    target = checked_source(source)
    require(not destination.is_relative_to(source), "Output must be outside the rusty_v8 tree")
    require(destination.parent.is_dir() and not os.path.lexists(destination), "Choose an unused output directory")
    require(not set('"\\\n\r').intersection(str(destination)), "Output path cannot contain quotes, backslashes or newlines")
    anchor = "DirectHandle<HeapObject> Deserializer<IsolateT>::ReadObject() {\n"
    original = target.read_bytes()
    require(sha256(original).hexdigest() == PINS[DECODER], "Decoder changed during validation")
    text = original.decode("utf-8")
    require(text.count(anchor) == 1, "Missing ReadObject insertion point")
    insert = reader().replace("PLAN_DATA", str(destination / "plan.inc"))
    with tempfile.TemporaryDirectory(prefix=".compact-", dir=destination.parent) as folder:
        stage = Path(folder)
        report = build(frame, stage, False)
        headers = "#include <inttypes.h>"
        require(text.count(headers) == 1, "Missing Linux include location")
        patched = text.replace(headers, headers + "\n#include <sys/auxv.h>\n#include <elf.h>")
        patched = patched.replace(anchor, anchor + insert)
        (stage / "deserializer.cc").write_text(patched)
        write_json(stage / "overlay.json", {
            "version": 0, "use-external-names": False,
            "roots": [{"type": "file", "name": str(target),
                       "external-contents": str(destination / "deserializer.cc")}],
        })
        report["source_sha256"] = PINS
        report["decoder_sha256"] = sha256((stage / "deserializer.cc").read_bytes()).hexdigest()
        write_json(stage / "verified.json", report)
        require(not os.path.lexists(destination), "Output appeared during generation")
        stage.rename(destination)
    print(f"Verified {report['events']} ordered events. Use -ivfsoverlay {destination / 'overlay.json'}")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("frame", type=Path, help="trusted embedded OBSCURA_OPS.bin from the bindings build")
    cli.add_argument("--check", action="store_true", help="run offline round-trip and mutation checks only")
    cli.add_argument("--source", type=Path, help="private rusty_v8 crate root in dispatch mode")
    cli.add_argument("--out", type=Path, help="new directory outside the checkout")
    args = cli.parse_args()
    if args.check:
        if args.source or args.out:
            cli.error("--check takes only the bindings frame")
        reader()
        with tempfile.TemporaryDirectory() as folder:
            print(json.dumps(build(args.frame, Path(folder), True), indent=2, sort_keys=True))
    else:
        if not args.source or not args.out:
            cli.error("supply --source and --out or choose --check")
        require(not args.out.is_symlink(), "Output path cannot be a symlink")
        overlay(args.source.resolve(), args.out.resolve(), args.frame)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, TypeError, struct.error) as exc:
        raise SystemExit(f"compact: {exc}") from exc
