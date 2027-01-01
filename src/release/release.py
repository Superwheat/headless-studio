#!/usr/bin/env python3
"""Makes the files of a release: the downloads, and what the copies that people have fetch by themselves. See docs/updates.md.

    release.py pack OUT VERSION OLDEST_STUDIO --windows DIR --linux DIR --mac KIT.tar.gz
    release.py sign OUT KEY.pem

VERSION is MAJOR.MINOR.PATCH, for example 5.1.0. OLDEST_STUDIO is the oldest Studio this release works with. DIR of --windows holds
renium-headless.exe, renium-prep.exe, renium_backend.dll and libraries.txt (libraries.py), DIR of --linux is the folder renium-engine
that linux/build.sh made with the same programs, KIT.tar.gz the archive of mac/headless/package.sh. Each has build.txt with the integer MAJOR * 1000000 + MINOR * 1000 + PATCH.
`pack` needs Linux or a Mac, for the rights of the files. `sign` needs OpenSSL 3 and runs where the key is. It makes the file `feed`,
without which nobody's copy takes this release. Then upload everything in OUT but `list` as one release."""
import argparse, gzip, hashlib, io, json, os, re, stat, subprocess, sys, tarfile, tempfile, zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROGRAMS = ["renium-headless.exe", "renium-prep.exe", "renium_backend.dll"]


def tree(folder):
    """Every file and link of a folder. No link may lead out of it."""
    files = {p.relative_to(folder).as_posix(): p for p in sorted(folder.rglob("*")) if p.is_symlink() or p.is_file()}
    for name, p in files.items():
        if p.is_symlink() and (p.readlink().is_absolute() or folder.resolve() not in p.resolve(strict=True).parents):
            sys.exit(f"{name} must link to a relative path inside its folder")
    return files


def mode(path):
    return 0o755 if path.lstat().st_mode & 0o111 else 0o644


def zipped(files, notes=None):
    """The same bytes for the same files. `notes` are files we write ourselves."""
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for name, path in sorted(files.items()):
            info = zipfile.ZipInfo(name); info.create_system = 3; info.compress_type = zipfile.ZIP_DEFLATED
            link = path.is_symlink()
            info.external_attr = (stat.S_IFLNK | 0o777 if link else stat.S_IFREG | mode(path)) << 16
            z.writestr(info, os.readlink(path) if link else path.read_bytes())
        for name, text in (notes or {}).items(): z.writestr(zipfile.ZipInfo(name), text)
    return out.getvalue()


def tarred(files):
    out = io.BytesIO()
    with gzip.GzipFile("", "wb", 9, out, 0) as packed, tarfile.open(fileobj=packed, mode="w") as t:
        for name, path in sorted(files.items()):
            info = tarfile.TarInfo(f"rodium/{name}")
            if path.is_symlink():
                info.type, info.linkname, info.mode = tarfile.SYMTYPE, os.readlink(path), 0o777; t.addfile(info)
            else:
                info.size, info.mode = path.stat().st_size, mode(path)
                with path.open("rb") as src: t.addfile(info, src)
    return out.getvalue()


def pack(a):
    if not re.fullmatch(r"[1-9][0-9]{0,3}(?:\.(?:0|[1-9][0-9]{0,2})){2}", a.version):
        sys.exit("expected MAJOR.MINOR.PATCH with minor and patch in 0..999")
    major, minor, patch = map(int, a.version.split("."))
    build = major * 1_000_000 + minor * 1_000 + patch
    if not 5_001_000 <= build < 2**32 or not re.fullmatch(r"[0-9]+(?:\.[0-9]+)+", a.studio):
        sys.exit("expected a release from 5.1.0 that fits in 32 bits and a dotted Studio version")
    # Releases 1 through 5 read this integer from the signed list and the installed files.
    note = {"build.txt": f"{build}\n"}
    listed = {"build": build, "version": a.version, "studio": a.studio}
    sums = {}

    def put(name, data, *, update=False):
        digest = hashlib.sha256(data).hexdigest()
        if update:
            file = f"{name}-{digest[:16]}.zip"
            listed[name] = {"file": file, "size": len(data), "sha256": digest}
            name = file
        else:
            sums[name] = digest
        (a.out / name).write_bytes(data); print(f"{name}: {len(data) / 1e6:.1f} MB")

    with tempfile.TemporaryDirectory() as kit:
        with tarfile.open(a.mac) as t: t.extractall(kit, filter="data")
        [mac] = Path(kit).iterdir()
        linux, apple = tree(a.linux), tree(mac)
        for name, folder in (("Windows", a.windows), ("Linux", a.linux / "app"), ("the Mac", mac)):
            if (folder / "build.txt").read_text() != note["build.txt"]: sys.exit(f"what is given for {name} was built for another release")
        for f in ("renium-headless.exe", "renium_backend.dll", "libraries.txt"):
            if (a.windows / f).read_bytes() != (a.linux / "app" / f).read_bytes(): sys.exit(f"the package for Linux has another {f}")
        for folder, commands in ((a.linux, ("renium-headless", "lib/renium-setup", "lib/renium-prep", "wine/bin/wine", "wine/bin/wineserver")),
                                 (mac, ("renium-headless", "studio", "prepare.sh", "layout", "python/bin/python3.13", "SignIn.app/Contents/MacOS/SignIn"))):
            for name in commands:
                p = folder / name
                if not p.is_file() or not p.stat().st_size or not p.stat().st_mode & 0o111:
                    sys.exit(f"missing or not executable: {p}")
        package = re.fullmatch(rb"[0-9a-f]{16} ([0-9a-f]{16}-engine)\n", linux["package.txt"].read_bytes())
        if not package: sys.exit("invalid Linux package.txt")
        wine = package[1].decode()
        windows = {f: a.windows / f for f in [*PROGRAMS, "libraries.txt"]} | {"LICENSE.txt": HERE.parents[1] / "LICENSE"}
        for path in windows.values():
            if not path.is_file() or path.is_symlink() or not path.stat().st_size:
                sys.exit(f"missing or invalid Windows file: {path}")
        # Keep the names that installed copies use to fetch and try updates.
        # The Mac's prepare.sh creates the old links before that trial.
        windows["rodium.exe"] = windows.pop("renium-headless.exe")
        for kit in (linux, apple):
            kit["rodium"] = kit.pop("renium-headless")
        a.out.mkdir(parents=True)
        put("rodium-windows-x64.zip", zipped(windows, note))
        put("rodium-linux-x64.tar.gz", tarred(linux))
        put("rodium-macos-arm64.tar.gz", tarred(apple))
        for name in ("install.sh", "install.ps1"): put(name, (HERE / name).read_bytes())
        put("programs", zipped({f: a.windows / f for f in PROGRAMS}, note), update=True)
        # Linux gets its programs as that part too. The first of the two sums in package.txt is of everything, here of the rest.
        rest = {name: p for name, p in linux.items() if name != "package.txt" and not name.startswith("app/")}
        rest["renium-headless"] = rest["rodium"]
        # Append to the archive we hashed instead of compressing Wine twice.
        archive = io.BytesIO(zipped(rest))
        identifier = hashlib.sha256(archive.getbuffer()).hexdigest()[:16]
        with zipfile.ZipFile(archive, "a") as z:
            z.writestr(zipfile.ZipInfo("package.txt"), f"{identifier} {wine}\n")
        put("linux", archive.getvalue(), update=True)
        put("mac-arm64", zipped(apple), update=True)
    (a.out / "SHA256SUMS").write_text("".join(f"{digest}  {name}\n" for name, digest in sums.items()))
    (a.out / "list").write_text(json.dumps([listed], indent=1))


def sign(a):
    signed = subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", a.key, "-in", a.out / "list"], check=True, capture_output=True, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)).stdout
    (a.out / "feed").write_bytes(signed.hex().encode() + b"\n" + (a.out / "list").read_bytes())


p = argparse.ArgumentParser(usage=__doc__)
steps = p.add_subparsers(required=True)
one = steps.add_parser("pack", usage=__doc__); one.set_defaults(do=pack)
one.add_argument("out", type=Path); one.add_argument("version"); one.add_argument("studio")
for system in ("windows", "linux", "mac"): one.add_argument(f"--{system}", type=Path, required=True)
two = steps.add_parser("sign", usage=__doc__); two.set_defaults(do=sign)
two.add_argument("out", type=Path); two.add_argument("key")
a = p.parse_args(); a.do(a)
