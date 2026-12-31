#!/usr/bin/env python3
"""Makes the files of a release: the downloads, and what the copies that people have fetch by themselves. See docs/updates.md.

    release.py pack OUT NUMBER OLDEST_STUDIO --windows DIR --linux DIR --mac KIT.tar.gz
    release.py sign OUT KEY.pem

NUMBER is one more than that of the last release, OLDEST_STUDIO the oldest version this one works with. DIR of --windows holds
renium-headless.exe, renium-prep.exe, renium_backend.dll and libraries.txt (libraries.py), DIR of --linux is the folder renium-engine
that linux/build.sh made with the same programs, KIT.tar.gz the archive of mac/headless/package.sh. Each has build.txt with that NUMBER.
`pack` needs Linux or a Mac, for the rights of the files. `sign` needs OpenSSL 3 and runs where the key is. It makes the file `feed`,
without which nobody's copy takes this release. Then upload everything in OUT but `list` as one release."""
import argparse, gzip, hashlib, io, json, os, stat, subprocess, sys, tarfile, tempfile, time, zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROGRAMS = ["renium-headless.exe", "renium-prep.exe", "renium_backend.dll"]


def tree(folder):
    """Every file and link of a folder. No link may lead out of it."""
    files = {p.relative_to(folder).as_posix(): p for p in sorted(folder.rglob("*")) if p.is_symlink() or p.is_file()}
    for name, p in files.items():
        if p.is_symlink() and folder.resolve() not in p.resolve().parents: sys.exit(f"{name} leads out of its folder")
    return files


def mode(path):
    return 0o755 if path.lstat().st_mode & 0o111 else 0o644


def zipped(files, notes={}):
    """The same bytes for the same files. `notes` are files we write ourselves."""
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for name, path in sorted(files.items()):
            info = zipfile.ZipInfo(name); info.create_system = 3; info.compress_type = zipfile.ZIP_DEFLATED
            link = path.is_symlink()
            info.external_attr = (stat.S_IFLNK | 0o777 if link else stat.S_IFREG | mode(path)) << 16
            z.writestr(info, os.readlink(path) if link else path.read_bytes())
        for name, text in notes.items(): z.writestr(zipfile.ZipInfo(name), text)
    return out.getvalue()


def tarred(files, notes={}):
    out, now = io.BytesIO(), int(time.time())
    with gzip.GzipFile("", "wb", 9, out, 0) as packed, tarfile.open(fileobj=packed, mode="w") as t:
        for name, path in sorted(files.items()):
            info = tarfile.TarInfo(f"headless-studio/{name}"); info.mtime = now
            if path.is_symlink():
                info.type, info.linkname, info.mode = tarfile.SYMTYPE, os.readlink(path), 0o777; t.addfile(info)
            else:
                data = path.read_bytes(); info.size, info.mode = len(data), mode(path); t.addfile(info, io.BytesIO(data))
        for name, text in notes.items():
            info = tarfile.TarInfo(f"headless-studio/{name}"); info.size, info.mtime = len(text), now; t.addfile(info, io.BytesIO(text.encode()))
    return out.getvalue()


def pack(a):
    a.out.mkdir(parents=True)
    note = {"build.txt": f"{a.number}\n"}
    listed = {"build": a.number, "studio": a.studio}

    def put(name, data):
        (a.out / name).write_bytes(data); print(f"{name}: {len(data) / 1e6:.1f} MB")
        return hashlib.sha256(data).hexdigest()

    def part(name, data):
        digest = hashlib.sha256(data).hexdigest(); file = f"{name}-{digest[:16]}.zip"; put(file, data)
        listed[name] = {"file": file, "size": len(data), "sha256": digest}

    with tempfile.TemporaryDirectory() as kit:
        with tarfile.open(a.mac) as t: t.extractall(kit, filter="tar")
        [mac] = Path(kit).iterdir()
        linux = tree(a.linux)
        for name, folder in (("Windows", a.windows), ("Linux", a.linux / "app"), ("the Mac", mac)):
            if (folder / "build.txt").read_text() != note["build.txt"]: sys.exit(f"what is given for {name} was built for another release")
        for f in ("renium-headless.exe", "renium_backend.dll"):
            if (a.windows / f).read_bytes() != (a.linux / "app" / f).read_bytes(): sys.exit(f"the package for Linux has another {f}")
        windows = {f: a.windows / f for f in [*PROGRAMS, "libraries.txt"]} | {"LICENSE.txt": HERE.parent / "LICENSE"}
        sums = {
            "headless-studio-windows-x64.zip": zipped(windows, note),
            "headless-studio-linux-x64.tar.gz": tarred(linux),
            "headless-studio-macos-arm64.tar.gz": tarred(tree(mac)),
            "install.sh": (HERE / "install.sh").read_bytes(),
            "install.ps1": (HERE / "install.ps1").read_bytes(),
        }
        sums = {name: put(name, data) for name, data in sums.items()}
        part("programs", zipped({f: a.windows / f for f in PROGRAMS}, note))
        # Linux gets its programs as that part too. The first of the two sums in package.txt is of everything, here of the rest.
        rest = {name: p for name, p in linux.items() if name != "package.txt" and not name.startswith("app/")}
        wine = (a.linux / "package.txt").read_text().split()[1]
        part("linux", zipped(rest, {"package.txt": f"{hashlib.sha256(zipped(rest)).hexdigest()[:16]} {wine}\n"}))
        part("mac-arm64", zipped(tree(mac)))
    (a.out / "SHA256SUMS").write_text("".join(f"{digest}  {name}\n" for name, digest in sums.items()))
    (a.out / "list").write_text(json.dumps([listed], indent=1))


def sign(a):
    signed = subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", a.key, "-in", a.out / "list"], check=True, capture_output=True, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)).stdout
    (a.out / "feed").write_bytes(signed.hex().encode() + b"\n" + (a.out / "list").read_bytes())


p = argparse.ArgumentParser(usage=__doc__)
steps = p.add_subparsers(required=True)
one = steps.add_parser("pack", usage=__doc__); one.set_defaults(do=pack)
one.add_argument("out", type=Path); one.add_argument("number", type=int); one.add_argument("studio")
for system in ("windows", "linux", "mac"): one.add_argument(f"--{system}", type=Path, required=True)
two = steps.add_parser("sign", usage=__doc__); two.set_defaults(do=sign)
two.add_argument("out", type=Path); two.add_argument("key")
a = p.parse_args(); a.do(a)
