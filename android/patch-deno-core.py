#!/usr/bin/env python3
"""Patch deno_core 0.412.0 for Android Bionic and print the vendored path.

Android Bionic exposes errno through __errno(), not __errno_location().
deno_core's uv_compat/tty.rs implements only macOS and Linux and raises a
compile_error on every other platform. This script copies the registry source
into target/android-vendor/deno_core and adds the Android branch.

The caller passes the printed path to cargo:

    --config 'patch.crates-io.deno_core.path="<path>"'

Run `cargo fetch --locked` first so the crate is in the cargo cache.
"""
import argparse
import glob
import os
from pathlib import Path
import shutil
import sys
import tarfile

VERSION = "0.412.0"

OLD = '  #[cfg(not(any(target_os = "macos", target_os = "linux")))]'
NEW = '''  // Android Bionic exposes errno through __errno(), not __errno_location().
  #[cfg(target_os = "android")]
  fn errno_location() -> *mut c_int {
    unsafe extern "C" {
      fn __errno() -> *mut c_int;
    }
    unsafe { __errno() }
  }

  #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]'''


def cargo_home():
    return Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")


def find_source(root):
    home = cargo_home()
    src_pattern = str(home / "registry" / "src" / "*" / f"deno_core-{VERSION}")
    matches = sorted(glob.glob(src_pattern))
    if matches:
        return Path(matches[0])

    cache_pattern = str(home / "registry" / "cache" / "*" / f"deno_core-{VERSION}.crate")
    crates = sorted(glob.glob(cache_pattern))
    if not crates:
        raise SystemExit(
            f"deno_core {VERSION} not found under {home}/registry. "
            "Run `cargo fetch --locked` first."
        )
    extracted = root / "target" / "android-vendor" / f"deno_core-{VERSION}-src"
    if extracted.exists():
        shutil.rmtree(extracted)
    extracted.mkdir(parents=True)
    with tarfile.open(crates[0], "r:gz") as archive:
        archive.extractall(extracted, filter="data")
    return extracted / f"deno_core-{VERSION}"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", type=Path, help="extracted deno_core source directory")
    parser.add_argument("--dest", type=Path, help="destination directory")
    args = parser.parse_args()

    root = Path(__file__).resolve().parent.parent
    source = args.source or find_source(root)
    if not (source / "uv_compat" / "tty.rs").is_file():
        raise SystemExit(f"{source} does not look like deno_core {VERSION}")

    dest = args.dest or root / "target" / "android-vendor" / "deno_core"
    if dest.exists():
        shutil.rmtree(dest)
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(source, dest)

    tty = dest / "uv_compat" / "tty.rs"
    text = tty.read_text(encoding="utf-8")
    if NEW.splitlines()[0] in text:
        print(dest)
        return
    if text.count(OLD) != 1:
        raise SystemExit(
            f"Unexpected uv_compat/tty.rs: expected one Android patch anchor, found {text.count(OLD)}"
        )
    text = text.replace(OLD, NEW)
    if "__errno()" not in text or 'target_os = "android"' not in text:
        raise SystemExit("Android errno patch did not apply")
    tty.write_text(text, encoding="utf-8")
    print(dest)


if __name__ == "__main__":
    main()
