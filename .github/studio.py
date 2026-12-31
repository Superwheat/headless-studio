"""Check the published Headless Studio against Roblox's public Studio channels."""
import hashlib
import json
import os
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

CHANNELS = {
    "WindowsStudio64": {"windows-2025": "windows-x64.zip", "ubuntu-24.04": "linux-x64.tar.gz"},
    "MacStudio": {"macos-15": "macos-arm64.tar.gz"},
}
CURL = ["curl", "-fsSL", "--retry", "3", "--connect-timeout", "15"]


def github(path, *options):
    endpoint = f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"
    return json.loads(subprocess.check_output(["gh", "api", endpoint, *options]))


def offers():
    release = github("releases/latest")
    assets = {a["name"]: a for a in release["assets"]}
    results = Counter()
    if os.environ["GITHUB_EVENT_NAME"] != "workflow_dispatch" or os.environ["GITHUB_ACTOR"] == "github-actions[bot]":
        pages = github("actions/artifacts?per_page=100", "--paginate", "--slurp")
        results.update(a["name"] for page in pages for a in page["artifacts"] if not a["expired"])
    checks = []
    errors = []
    for channel, systems in CHANNELS.items():
        try:
            url = "https://clientsettingscdn.roblox.com/v2/client-version/" + channel
            offer = json.loads(subprocess.check_output([*CURL, "--max-time", "15", url]))
            folder, version = offer["clientVersionUpload"], offer["version"]
            if not re.fullmatch(r"version-[a-f0-9]{16}", folder) or not re.fullmatch(r"[0-9]+(\.[0-9]+){3}", version):
                raise ValueError("invalid Studio version")
            print(channel, folder, version)
        except (KeyError, TypeError, ValueError, subprocess.CalledProcessError) as error:
            errors.append(f"{channel}: {error}")
            continue
        for system, suffix in systems.items():
            asset = assets.get("headless-studio-" + suffix)
            if not asset or not asset.get("digest"):
                errors.append(f"No checked download for {system} in {release['tag_name']}")
                continue
            key = f"studio-{system}-{asset['id']}-{folder}-{version}"
            if not results[key + "-success"]:
                checks.append(dict(os=system, key=key, folder=folder, version=version, tag=release["tag_name"],
                                   held=results[key + "-failure"] >= 2,
                                   url=asset["browser_download_url"], digest=asset["digest"]))
    if checks:
        with open(os.environ["GITHUB_OUTPUT"], "a") as out:
            print("checks=" + json.dumps(checks), file=out)
    if errors:
        sys.exit("\n".join(errors))


def run(*args, expected=0, **env):
    result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            env={**os.environ, **env}, encoding="utf-8", errors="replace")
    if result.returncode != expected:
        sys.exit(f"{' '.join(map(str, args))} exited with {result.returncode}\n{result.stdout}")
    return result.stdout


def unpack(job, kit):
    archive = Path(job["url"].split("/")[-1])
    subprocess.run([*CURL, "-o", archive, job["url"]], check=True)
    if "sha256:" + hashlib.sha256(archive.read_bytes()).hexdigest() != job["digest"]:
        sys.exit(f"Wrong checksum for {archive}")
    if sys.platform == "win32":
        kit.mkdir()
        run("tar", "-xf", archive, "-C", kit)
    else:
        run("tar", "-xf", archive)


def check():
    job = json.loads(os.environ["CHECK"])
    folder, version = job["folder"], job["version"]
    print(job["tag"], job["os"], folder, version)
    Path("checked.txt").write_text(json.dumps(job, indent=2))
    work = Path(os.environ["RUNNER_TEMP"])
    os.chdir(work)
    kit = work / "headless-studio"
    unpack(job, kit)
    bundle = work / version
    source = work / "studio"
    signed_out = "renium-headless: nobody is signed in to Studio here:"
    if sys.platform == "win32":
        prep = kit / "renium-prep.exe"
        run(prep, "fetch", source, "--only", folder, version)
        log = run(prep, "prepare", source / "Versions" / folder, bundle,
                  "--backend", kit / "renium_backend.dll", "--link")
        answer = run(kit / "renium-headless.exe", "--bundle", bundle, "--try", expected=1)
    elif sys.platform == "darwin":
        script = kit / "prepare.sh"
        run("bash", script, source, "--fetch", folder, version)
        # As in a background update, a partial layout fails and no other copy may answer.
        log = run("bash", script, bundle, source / "RobloxStudio.app", RENIUM_CHECK=version)
        if (bundle / "version").read_text().strip() != version or "Keeping the pointer tables" in log:
            sys.exit(f"Incomplete preparation of Mac Studio {version}\n{log}")
        (bundle / ".trial").touch()
        answer = run(kit / "renium-headless", "--bundle", bundle, "--try", expected=1)
        signed_out = "renium-headless: Mac Studio is signed out."
    else:
        data = work / "renium-studio"
        source = data / "studio"
        # The Linux launcher normally starts with the proven version on a new machine.
        fetched = run(kit / "lib/renium-setup", "fetch", source).splitlines()[-1]
        if fetched != f"{folder} {version}":
            sys.exit(f"Roblox offered {fetched} during the check")
        current = source / "current"
        current.write_text(fetched + "\n")
        answer = run(kit / "renium-headless", "--try", expected=1, XDG_DATA_HOME=str(work), RENIUM_KEEP_STUDIO="1")
        log = (data / "last-headless-start.txt").read_text(errors="replace")
        if current.read_text().strip() != fetched:
            sys.exit(f"Linux switched Studio during the check\n{log}")
        package = (kit / "package.txt").read_text().split()[0]
        bundle = data / "headless" / package / version

    print(log, answer, sep="\n")
    if not any(line.startswith(signed_out) for line in answer.splitlines()):
        sys.exit(f"Studio {version} did not reach sign-in")
    if sys.platform != "darwin":
        manifest = json.loads((bundle / "manifest.json").read_bytes())
        if manifest["version"] != version or manifest.get("missing") or "keeping Studio's allocation sizes" in log:
            sys.exit(f"Incomplete preparation of Studio {version}\n"
                     f"Manifest version {manifest['version']}, missing {manifest.get('missing', [])}")


if __name__ == "__main__":
    if sys.argv[1] == "offers":
        offers()
    else:
        check()
