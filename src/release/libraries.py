#!/usr/bin/env python3
"""Prints the licences of the Rust libraries that are compiled into our programs, for the package they come in.

    libraries.py TARGET [--manifest-path Cargo.toml] [--no-default-features] PACKAGE...

Libraries ending in -src bring C++ that is built into ours. Run it after the build, when their sources are there."""
import argparse, json, re, subprocess, sys
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("target")
parser.add_argument("--manifest-path")
parser.add_argument("--no-default-features", action="store_true")
parser.add_argument("packages", nargs="+")
args = parser.parse_args()
cmd = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", args.target]
if args.manifest_path: cmd.extend(["--manifest-path", args.manifest_path])
if args.no_default_features: cmd.append("--no-default-features")
meta = json.loads(subprocess.check_output(cmd))
packages = {p["id"]: p for p in meta["packages"]}
missing = set(args.packages) - {p["name"] for p in packages.values()}
if missing: sys.exit("unknown packages: " + ", ".join(sorted(missing)))
needs = {n["id"]: [d["pkg"] for d in n["deps"] if any(k["kind"] is None for k in d["dep_kinds"]) or packages[d["pkg"]]["name"].endswith("-src")] for n in meta["resolve"]["nodes"]}
todo, inside = [i for i, p in packages.items() if p["name"] in args.packages], set()
while todo:
    if (one := todo.pop()) not in inside:
        inside.add(one)
        todo += needs[one]
named = r"licen[sc]e|copying|notice|copyright"
texts, bare = {}, []
for p in sorted((packages[i] for i in inside if packages[i]["source"]), key=lambda p: (p["name"], p["version"])):
    name, folder = f'{p["name"]} {p["version"]}', Path(p["manifest_path"]).parent
    files = sorted(f for f in folder.rglob("*") if f.is_file() and (re.search(named, f.name, re.I) and f.suffix.lower() in ("", ".md", ".txt", ".html") or re.fullmatch(r"LICENSE-[\w.-]+", f.name)))
    if p.get("license_file") and folder / p["license_file"] not in files:
        files.append(folder / p["license_file"])
    if not files:
        bare.append(f'{name} ({p["license"]}{", " + ", ".join(p["authors"]) if p["authors"] else ""}, {p["repository"] or "crates.io"})')
    for f in files:
        text = "\n".join(line.rstrip() for line in f.read_text("utf-8", "replace").strip().splitlines())
        texts.setdefault(" ".join(text.split()), (text, []))[1].append(name)
out = ["These Rust libraries are compiled into Headless Studio's programs, together with Rust's own standard library (MIT or Apache License 2.0, https://github.com/rust-lang/rust)."]
if bare:
    out.append("These name their licence and bring no text of it:\n" + "\n".join(bare))
out += [f"{'=' * 80}\n{', '.join(dict.fromkeys(names))}\n{'=' * 80}\n{text}" for text, names in texts.values()]
sys.stdout.buffer.write(("\n\n".join(out) + "\n").encode())
