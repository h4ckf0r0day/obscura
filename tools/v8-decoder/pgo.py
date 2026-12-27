#!/usr/bin/env python3
"""Build V8 profile-guided archives from a completed private GN release build."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import re
import shlex
import subprocess as sp
import threading
import tomllib

from variant import pinned_hash

PINS = {
    "deserializer.cc": (pinned_hash("loop", 2), pinned_hash("loop", 3)),
    "snapshot-source-sink.h": (pinned_hash("load", 2),),
}
BASE = "obj/v8/v8_base_without_compiler/"
DECODER = BASE + "deserializer.o"
HOT = {BASE + name + ".o" for name in """
api assert-scope builtins bytecode-array-builder bytecode-array-writer
bytecode-generator bytecode-register-optimizer compiler context-deserializer
deserializer factory-base factory feedback-vector heap-write-barrier heap ic
isolate js-objects json-parser lookup map-updater map object-deserializer
objects parser read-only-deserializer regexp-compiler runtime-literals scanner
scopes shared-function-info shared-heap-deserializer startup-deserializer
string-table string stub-cache transitions
""".split()}


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def output(*cmd, **kwargs):
    return sp.check_output(cmd, text=True, **kwargs)


def members(path):
    """GNU ar members in order. Basenames need not be unique."""
    names = b""
    with path.open("rb") as archive:
        require(archive.read(8) == b"!<arch>\n", f"Expected a regular archive: {path}")
        while header := archive.read(60):
            require(len(header) == 60 and header.endswith(b"`\n"), "Invalid ar header")
            name, size = header[:16].rstrip(), int(header[48:58])
            data = archive.read(size)
            require(len(data) == size, "Truncated archive")
            if size % 2:
                require(archive.read(1) == b"\n", "Invalid ar padding")
            if name == b"//":
                names = data
            elif name not in (b"/", b"/SYM64/"):
                if name.startswith(b"/"):
                    start = int(name[1:])
                    name = names[start:names.index(b"/\n", start)]
                yield name.rstrip(b"/").decode(), hashlib.sha256(data).hexdigest()


def plan(out):
    prefix = "build obj/librusty_v8.a: alink "
    edges = [line[len(prefix):] for line in (out / "obj/rusty_v8.ninja").read_text().splitlines()
             if line.startswith(prefix)]
    require(len(edges) == 1, "Expected a single GN archive edge")
    objects = edges[0].split(" |", 1)[0].split()
    require(len(HOT) == 37 and HOT <= set(objects) and len(objects) == len(set(objects))
            and all(re.fullmatch(r"obj/[\w./+-]+\.o", obj) and ".." not in obj for obj in objects),
            "Unexpected GN object list")
    commands = {}
    # The Ninja tools query the graph without running a build edge.
    for line in output("ninja", "-t", "commands", "rusty_v8", cwd=out).splitlines():
        obj = line.rsplit(" -o ", 1)[-1]
        if obj not in HOT:
            continue
        cmd = shlex.split(line)
        require(len(cmd) >= 5 and obj not in commands and Path(cmd[0]).name == "clang++"
                and cmd[-4] == "-c" and cmd[-2:] == ["-o", obj]
                and cmd.count("-o") == cmd.count("-MF") == 1 and "-MD" in cmd
                and "-DNDEBUG" in cmd and "-DV8_COMPRESS_POINTERS" not in cmd
                and not any(a.startswith(("@", "-fprofile", "-MJ", "-save-temps", "-ivfsoverlay"))
                            for a in cmd), f"Unsupported GN command for {obj}")
        commands[obj] = cmd
    require(commands.keys() == HOT, f"Missing commands for {HOT - commands.keys()}")
    return objects, commands


def compile_commands(commands, stage):
    result = {}
    for obj, original in commands.items():
        cmd = original.copy()
        cmd[cmd.index("-MF") + 1] = str(stage / (obj + ".d"))
        cmd[-1] = str(stage / obj)
        if stage.name == "instrument":
            cmd += [f"-fprofile-generate={stage / 'discard'}", "-fprofile-update=atomic"]
        else:
            cmd += [f"-fprofile-use={stage / 'training.profdata'}", "-Werror=profile-instr-out-of-date"]
        result[obj] = cmd
    return result


def build(args, stage, objects, commands):
    instrument = stage.name == "instrument"
    if instrument:
        (stage / "discard").mkdir()
        runtime = args.runtime or Path(output(commands[DECODER][0],
            "--print-file-name=libclang_rt.profile-x86_64.a", cwd=args.out).strip())
        require(runtime.is_file(), "Supply --runtime with Clang's x86-64 profile archive")
    else:
        train_dir = stage.parent / "train"
        checked = json.loads((train_dir / "manifest.json").read_text())
        require(checked["instrument"] == digest(stage.parent / "instrument/librusty_v8.a"),
                "Training used a different archive")
        profiles = sorted(train_dir.glob("*.profraw"))
        require(len(profiles) == 4 and checked["profiles"] == {p.name: digest(p) for p in profiles},
                "Missing, changed or extra raw profiles")
        merged = stage / "training.profdata"
        sp.run(["llvm-profdata", "merge", "-failure-mode=any", "-o", merged, *profiles], check=True)
        stats = output("llvm-profdata", "show", "--all-functions", "--counts", merged)
        (stage / "profile.txt").write_text(stats)
        for symbol in ("Deserializer", "ReadObject", "ReadData", "LookupIterator", "StringTable"):
            require(re.search(rf"^  [^\n]*{symbol}[^\n]*:\n(?:    [^\n]*\n)*?    Block counts: \[[^\]\n]*[1-9]", stats, re.M),
                    f"No executed blocks for {symbol} in merged profile")

    (stage / BASE).mkdir(parents=True)
    jobs = compile_commands(commands, stage)
    (stage / "commands.json").write_text(json.dumps(jobs, indent=2))

    def compile_one(obj):
        with (stage / (obj + ".log")).open("w") as log:
            sp.run(jobs[obj], cwd=args.out, stdout=log, stderr=sp.STDOUT, check=True)

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(compile_one, sorted(HOT)))
    paths = [stage / obj if obj in HOT else args.out / obj for obj in objects]
    if instrument:
        # The Cargo snapshot builder and the training CLI both link this member.
        linked = stage / "deserializer.o"
        sp.run([args.lld, "-r", "-u", "__llvm_profile_runtime", stage / DECODER,
                runtime, "-o", linked], check=True)
        paths[objects.index(DECODER)] = linked
        symbols = output("llvm-nm", "--defined-only", linked)
        require("__llvm_profile_runtime" in symbols and "__llvm_profile_write_file" in symbols,
                "Profile runtime missing")
    rsp = stage / "objects.rsp"
    rsp.write_text(shlex.join(map(str, paths)) + "\n")
    archive = stage / "pending.a"
    sp.run(["llvm-ar", "rcsD", archive, "@" + str(rsp)], check=True)
    require(list(members(archive)) == [(p.name, digest(p)) for p in paths],
            "Archive contents or order changed")
    if not instrument:
        symbols = output("llvm-nm", "--defined-only", archive)
        require(not re.search(r"__llvm_profile_|__profc_|__profd_", symbols),
                "Instrumentation leaked into final archive")
    require(digest(paths[objects.index(DECODER)]) != digest(args.out / DECODER),
            "Decoder object unchanged")
    archive.rename(stage / "librusty_v8.a")
    return digest(stage / "librusty_v8.a")


TABLE = b"""<!doctype html><table><tbody id="items"></tbody></table>
<script>
const body = document.getElementById("items");
for (let index = 0; index < 5000; ++index) {
  const row = document.createElement("tr");
  const cell = document.createElement("td");
  cell.textContent = "item " + index;
  cell.setAttribute("data-index", String(index));
  row.appendChild(cell);
  body.appendChild(row);
}
window.result = "rows:" + document.querySelectorAll("#items tr").length;
</script>"""


def train(cli, stage):
    pages = {
        "blank": (b"<!doctype html><body></body>", "document.body.tagName", "BODY"),
        "doc": (b'<!doctype html><main>sample</main><script>document.querySelector("main").textContent += " page"</script>',
                'document.querySelector("main").textContent', "sample page"),
        "table": (TABLE, "window.result", "rows:5000"),
        "net": (b'<!doctype html><body><script src="/client.js"></script>',
                "document.body.dataset.value", "network-ok"),
    }
    routes = {"/" + name: ("text/html", page[0]) for name, page in pages.items()}
    routes["/client.js"] = ("application/javascript",
        b'fetch("/value.json").then(r => r.json()).then(x => document.body.dataset.value = x.value)')
    routes["/value.json"] = ("application/json", b'{"value":"network-ok"}')
    seen = set()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path not in routes:
                self.send_error(404)
                return
            seen.add(self.path)
            mime, data = routes[self.path]
            self.send_response(200)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    profiles = {}
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            for name, (_, expr, expected) in pages.items():
                url = f"http://127.0.0.1:{server.server_port}/{name}"
                env = dict(os.environ, LLVM_PROFILE_FILE=str(stage / f"{name}-%p-%m.profraw"))
                result = output(cli, "fetch", url, "--quiet", "--allow-private-network",
                                "--eval", expr, env=env, timeout=30, cwd=stage)
                require(result.strip() in (expected, json.dumps(expected)), f"Bad {name} result: {result!r}")
                files = list(stage.glob(f"{name}-*.profraw"))
                require(len(files) == 1 and files[0].stat().st_size, f"Expected one profile for {name}")
                profiles[files[0].name] = digest(files[0])
        finally:
            server.shutdown()
            worker.join()
    require(seen == routes.keys(), "Training requests missing")
    return {"cli": digest(cli), "profiles": profiles}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("plan", "instrument", "train", "use"))
    parser.add_argument("source", type=Path, help="Private v8 150.4.0 crate")
    parser.add_argument("work", type=Path, help="Dedicated directory outside source")
    parser.add_argument("--out", type=Path, help="GN output (default SOURCE/out)")
    parser.add_argument("--cli", type=Path, help="Instrumented Obscura executable for train")
    parser.add_argument("--runtime", type=Path, help="compiler-rt profile archive for instrument")
    parser.add_argument("--lld", default="ld.lld")
    parser.add_argument("-j", "--jobs", type=int, default=2)
    args = parser.parse_args()
    source, work = args.source.resolve(), args.work.resolve()
    args.out = (args.out or source / "out").resolve()
    require(platform.system() == "Linux" and platform.machine() == "x86_64", "Expected Linux x86-64")
    require(not {"registry", ".cargo"}.intersection(source.parts) and not work.is_relative_to(source)
            and not work.is_relative_to(args.out), "Use a private source copy and separate work directory")
    require(args.jobs > 0, "Use a positive job count")
    package = tomllib.loads((source / "Cargo.toml").read_text())["package"]
    require((package["name"], package["version"]) == ("v8", "150.4.0"), "Wrong source version")
    snapshot = source / "v8/src/snapshot"
    extended = all(digest(snapshot / file) in pins for file, pins in PINS.items())
    dispatch = extended and digest(snapshot / "deserializer.cc") == pinned_hash("loop", 3)
    objects, commands = plan(args.out)
    require((args.out / commands[DECODER][-3]).resolve() == snapshot / "deserializer.cc",
            "GN output points to a different checkout")
    if args.phase == "plan":
        print(json.dumps({"extended": extended, "dispatch": dispatch, "members": len(objects), "selected": len(HOT),
                          **{mode: compile_commands(commands, work / mode)
                             for mode in ("instrument", "use")}}, indent=2))
        return

    require(extended, "Select extended or dispatch with variant.py before building the GN archive")
    require(args.phase != "train" or (args.cli and args.cli.is_file()), "Specify --cli for training")
    archive = args.out / "obj/librusty_v8.a"
    require((args.out / DECODER).stat().st_mtime_ns >= max((snapshot / f).stat().st_mtime_ns for f in PINS),
            "Rebuild rusty_v8 after selecting extended or dispatch")
    require(list(members(archive)) == [(Path(obj).name, digest(args.out / obj)) for obj in objects],
            "GN archive and object files disagree")
    record = {"base": digest(archive),
              "commands": hashlib.sha256(json.dumps(commands, sort_keys=True).encode()).hexdigest()}
    if args.phase != "instrument":
        prior = json.loads((work / "instrument/manifest.json").read_text())
        require(all(prior[k] == v for k, v in record.items()), "Base archive or GN commands changed")
        require(prior["archive"] == digest(work / "instrument/librusty_v8.a"), "Instrumented archive changed")
        record["instrument"] = prior["archive"]

    stage = work / args.phase
    stage.mkdir(parents=True, exist_ok=False)
    os.environ.pop("LLVM_PROFILE_FILE", None)
    if args.phase == "train":
        record.update(train(args.cli.resolve(), stage))
    else:
        record["archive"] = build(args, stage, objects, commands)
    require(digest(archive) == record["base"], "Base archive changed during this phase")
    (stage / "manifest.json").write_text(json.dumps(record, indent=2) + "\n")
    print(stage, json.dumps(record))


if __name__ == "__main__":
    main()
