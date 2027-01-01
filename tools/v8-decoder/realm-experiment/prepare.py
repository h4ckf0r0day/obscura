"""Prepare a pinned experimental source tree without modifying the checkout."""

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

OBSCURA_REV = "303911fd36d9766069c1fb573c1c52c88e28155c"
DENO_SHA256 = "580cb2e0d797d75ff3dfc4a8f2b14aa7470f0fa31654a09a83d4cbb42b5eb9b4"
KIT = Path(__file__).resolve().parent


def deno_crate(path):
    if path is None:
        cargo_home = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo"))
        path = next(cargo_home.glob("registry/cache/*/deno_core-0.412.0.crate"), None)
    if not path or hashlib.sha256(path.read_bytes()).hexdigest() != DENO_SHA256:
        raise SystemExit("Expected deno_core 0.412.0 matching the checksum in Cargo.lock")
    return path.resolve()


def prepare(repo, crate, root, bindings=False, document_commit=False):
    project = root / "project"
    deno = root / "deno" / "deno_core"
    project.mkdir()
    deno.mkdir(parents=True)
    with tempfile.TemporaryFile() as archive:
        subprocess.run(
            ["git", "-C", repo, "archive", OBSCURA_REV], stdout=archive, check=True
        )
        archive.seek(0)
        subprocess.run(["tar", "xf", "-"], stdin=archive, cwd=project, check=True)
    subprocess.run(
        ["tar", "xf", crate, "--strip-components=1"], cwd=deno, check=True
    )

    guards = deno / "obscura-retire"
    guards.mkdir()
    for source in (KIT / "retire").glob("*.rs"):
        shutil.copyfile(source, guards / source.name)
    patches = [("obscura", project), ("deno", deno)]
    if bindings:
        patches.extend([("bindings-obscura", project), ("bindings-deno", deno)])
    if document_commit:
        patches.append(("document-commit", project))
    for name, target in patches:
        subprocess.run(
            ["patch", "--batch", "-F", "0", "-s", "-p1", "-i", KIT / f"{name}.patch"],
            cwd=target,
            check=True,
        )
    if bindings:
        from handlers import install
        install(project)


def verify_sources(directory, manifest):
    for line in (KIT / manifest).read_text().splitlines():
        expected, name = line.split("  ", 1)
        if hashlib.sha256((directory / name).read_bytes()).hexdigest() != expected:
            raise SystemExit(f"Unexpected ported source: {name}")


def stage_owned_liveness(root, lock_digest):
    cargo_home = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo"))
    archive = next(cargo_home.glob("registry/cache/*/v8-150.4.0.crate"), None)
    expected = "42a978ff11f15b24e5c05a7123cf2b68f41e763546699781a924ef4e2cf43a49"
    if archive is None or hashlib.sha256(archive.read_bytes()).hexdigest() != expected:
        raise SystemExit("Expected the cached v8 150.4.0 crate matching Cargo.lock")
    (root / "v8").mkdir()
    subprocess.run(
        ["tar", "xf", archive.resolve(), "--strip-components=1"],
        cwd=root / "v8", check=True,
    )
    subprocess.run(
        ["patch", "--batch", "--forward", "--no-backup-if-mismatch",
         "-F0", "-p1", "-i", KIT / "owned-liveness.patch"],
        cwd=root, check=True,
    )
    verify_sources(root, "owned-liveness.sha256")
    if hashlib.sha256((root / "project/Cargo.lock").read_bytes()).hexdigest() != lock_digest:
        raise SystemExit("Unexpected Cargo.lock after patching rusty_v8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dest", type=Path, help="new directory to create")
    parser.add_argument("--repo", type=Path, default=Path.cwd())
    parser.add_argument("--deno", type=Path, help="cached deno_core 0.412.0 crate")
    parser.add_argument("--bindings", action="store_true", help="prepare the opt-in static op snapshot experiment")
    parser.add_argument("--document-commit", action="store_true",
                        help="stage the optional early CDP document notification with --bindings")
    parser.add_argument("--owned-liveness", action="store_true",
                        help="stage reference-counted V8 handle markers and their lifetime test")
    args = parser.parse_args()
    if args.document_commit and not args.bindings:
        parser.error("--document-commit requires --bindings")
    crate = deno_crate(args.deno)
    target = args.dest.absolute()
    if target.exists() or target.is_symlink():
        raise SystemExit(f"Destination already exists {target}")
    with tempfile.TemporaryDirectory(dir=target.parent) as temporary:
        root = Path(temporary) / "source"
        root.mkdir()
        prepare(args.repo, crate, root, args.bindings, args.document_commit)
        if args.owned_liveness:
            stage_owned_liveness(root, "6a2496d561a801973e1e4ae9043cf54e418f9aff37a1fce5bc067e8b792f2429")
        root.rename(target)
    print(target / "project")
    print("Build with the matching rusty_v8 archive including native.patch.")


if __name__ == "__main__":
    main()
