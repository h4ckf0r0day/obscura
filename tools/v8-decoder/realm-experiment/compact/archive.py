"""Compile one verified context reader and substitute its object in a private V8 archive."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import tempfile

from compact import checked_source, reader, require

TARGET = "obj/v8/v8_base_without_compiler/deserializer.o"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def compile_command(out, source):
    graph = subprocess.check_output(["ninja", "-t", "commands", TARGET], cwd=out, text=True)
    lines = [line for line in graph.splitlines() if line.endswith(" -o " + TARGET)]
    require(len(lines) == 1, "Expected a single GN decoder command")
    cmd = shlex.split(lines[0])
    require(Path(cmd[0]).name == "clang++" and cmd[-4] == "-c" and
            (out / cmd[-3]).resolve() == source and cmd.count("-MF") == 1 and
            cmd.count("-o") == 1 and "-MD" in cmd, "Unsupported compiler command")
    require({"-DNDEBUG", "-DV8_TARGET_ARCH_X64", "-DV8_TARGET_OS_LINUX"} <= set(cmd),
            "Expected an x86-64 Linux release build")
    rejected = ("@", "-fprofile", "-ivfsoverlay", "-save-temps", "-MJ",
                "-DV8_COMPRESS_POINTERS", "-DV8_ENABLE_SANDBOX", "-DV8_ENABLE_DIRECT_HANDLE")
    require(not any(arg.startswith(rejected) for arg in cmd), "Unsupported GN flags")
    return cmd


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--source", type=Path, required=True)
    cli.add_argument("--overlay", type=Path, required=True)
    cli.add_argument("--archive", type=Path, required=True)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--ar", default="llvm-ar")
    cli.add_argument("--profile", type=Path, help="matching trained context reader profile")
    args = cli.parse_args()
    root = args.source.resolve()
    source = checked_source(root)
    objdir = root / "out"
    overlay = args.overlay.resolve()
    manifest = json.loads((overlay / "verified.json").read_text())
    plan = overlay / "plan.inc"
    decoder = overlay / "deserializer.cc"
    require(digest(plan) == manifest["plan_sha256"] and digest(decoder) == manifest["decoder_sha256"]
            and hashlib.sha256(reader().encode()).hexdigest() == manifest["reader_sha256"],
            "Overlay has changed since verification")
    require(json.loads((overlay / "overlay.json").read_text()) == {
        "version": 0, "use-external-names": False,
        "roots": [{"type": "file", "name": str(source), "external-contents": str(decoder)}]
    }, "Incorrect VFS mapping")
    output = args.out.resolve()
    require(not os.path.lexists(args.out) and not output.is_relative_to(root),
            "Choose a fresh output directory outside rusty_v8")
    archive = args.archive.resolve(strict=True)

    def ar(*options):
        return subprocess.check_output([args.ar, *options])

    members = ar("t", archive).splitlines()
    require(members.count(b"deserializer.o") == 1, "Expected one decoder member")
    cmd = compile_command(objdir, source)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        work = Path(temp)
        obj, dep = work / "deserializer.o", work / "obj.d"
        cmd[-1] = str(obj)
        cmd[cmd.index("-MF") + 1] = str(dep)
        cmd += ["-ivfsoverlay", str(overlay / "overlay.json")]
        if args.profile:
            cmd += ["-fprofile-use=" + str(args.profile.resolve(strict=True)),
                    "-Werror=profile-instr-out-of-date"]
        subprocess.run(cmd, cwd=objdir, check=True)
        require(str(plan) in dep.read_text().replace("\\ ", " "), "Generated plan missing from dependencies")
        result = work / "compact.a"
        result.write_bytes(archive.read_bytes())
        ar("rD", result, obj)
        require(ar("t", result).splitlines() == members and
                ar("p", result, "deserializer.o") == obj.read_bytes(), "Archive member check failed")
        manifest.update(archive_sha256=digest(result), input_sha256=digest(archive),
                        object_sha256=digest(obj), command=cmd)
        (work / "build.json").write_text(json.dumps(manifest, indent=2) + "\n")
        work.rename(output)
    print(output / "compact.a")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, subprocess.CalledProcessError) as exc:
        raise SystemExit(f"archive: {exc}") from exc
