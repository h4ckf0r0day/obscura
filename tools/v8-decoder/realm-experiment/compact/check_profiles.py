"""Check binding layout validation against trusted local OBSCURA_OPS.bin files."""
import argparse
from hashlib import sha256
from pathlib import Path
import struct
import tempfile

from compact import HEADER, frame_data


def check(path):
    blob, _, _ = frame_data(path)
    data = path.read_bytes()
    size = struct.unpack_from("<I", data, 8)[0]
    lines = data[HEADER:HEADER + size].splitlines()
    count = len(lines) - 1
    other = b"906 10 1 219" if count == 213 else b"882 10 1 213"
    first, second = lines[100].split(), lines[101].split()
    first[1], second[1] = second[1], first[1]
    reordered = lines.copy()
    reordered[100:102] = [b" ".join(first), b" ".join(second)]
    wrong_slot = lines.copy()
    row = wrong_slot[101].split()
    row[9] = b"10"
    wrong_slot[101] = b" ".join(row)

    with tempfile.TemporaryDirectory() as tmp:
        bad = Path(tmp) / "bad.bin"
        cases = [
            ([b"0 10 1 0", *lines[1:]], "Unknown render profile"),
            ([other, *lines[1:]], "Unexpected binding manifest length"),
            (lines[:-1], "Unexpected binding manifest length"),
            (reordered, "Unexpected binding names or extension order"),
            (wrong_slot, "Invalid op declaration at index 100"),
        ]
        if count == 223:
            # Both changes preserve names and valid field syntax.
            for column in (2, 10):
                changed = lines.copy()
                row = changed[101].split()
                row[column] = b"1" if row[column] != b"1" else b"0"
                changed[101] = b" ".join(row)
                cases.append((changed, "Unexpected render binding metadata or slot aliases"))
        for rows, message in cases:
            layout = b"\n".join(rows) + b"\n"
            body = layout + blob
            # Exercise the layout checks after the outer integrity check.
            bad.write_bytes(data[:8] + struct.pack("<II", len(layout), len(blob))
                            + sha256(body).digest() + body)
            try:
                frame_data(bad)
            except ValueError as error:
                if str(error) != message:
                    raise
            else:
                raise AssertionError(f"Expected rejection for {message}")
    print(f"{count} operations passed validation. Rejected {len(cases)} invalid layouts.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("frames", nargs="+", type=Path)
    for frame in parser.parse_args().frames:
        check(frame)
