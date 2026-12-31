"""parts.py off SOURCE PARTS > config.site   what Wine's configure is to leave out: all but PARTS and what they import at load time
parts.py inf WINE                            cuts the setup file of a finished Wine down to what that Wine has
parts.py check WINE WINDOWS APP              fails if a program in APP or a part of WINE imports a library that is neither in WINE nor in WINDOWS"""
import os, re, subprocess, sys

def off(source, parts):
    imports, library = {}, {}
    for kind in "dlls", "programs":
        for name in os.listdir(f"{source}/{kind}"):
            try: text = open(f"{source}/{kind}/{name}/Makefile.in").read().replace("\\\n", " ")
            except OSError: continue
            words = lambda key: (m := re.search(rf"^{key}\s*=\s*(.*)$", text, re.M)) and m[1].split() or []
            imports[name if kind == "dlls" else name + ".exe"] = words("MODULE"), words("IMPORTS")
            for other in words("IMPORTLIB"): library.setdefault(other, name)
    keep, todo = set(), [w for l in open(parts) if l[0] != "#" for w in l.split()]
    missing = [w for w in todo if w not in imports]
    if missing: sys.exit(f"Wine has no {missing}")
    while todo:
        word = todo.pop(); name = next((n for n in (word, re.sub(r"\.dll$", "", word), word + ".dll", library.get(word)) if n in imports), None)
        if name and name not in keep: keep.add(name); todo += imports[name][1]
    keep -= {"d3d9", "d3d10core", "d3d11", "dxgi"}  # DXVK's are used
    print("\n".join(f"enable_{re.sub('[^A-Za-z0-9_]', '_', n[:-4] if n.endswith('.exe') else n)}=no" for n, (module, _) in sorted(imports.items()) if n not in keep and not (module and module[0].endswith(".a"))))

def inf(wine):
    path = f"{wine}/share/wine/wine.inf"; dlls = set(os.listdir(f"{wine}/lib/wine/x86_64-windows")); data = {f for *_, files in os.walk(f"{wine}/share/wine") for f in files}
    services = ("MountMgr", "RpcSs", "nsiproxy") if "services.exe" in dlls else ()
    out, section = [], ""
    for line in open(path, encoding="utf8"):
        text = line.strip(); head = re.fullmatch(r"\[(.+)\]", text)
        if head: section = head[1]
        elif text and text[0] != ";":
            if section in ("Wow64", "LicenseInformation", "SystemIni", "InfFiles", "WinmdFiles", "Printing", "DirectX", "MCI") or section.startswith("FakeDllsW"): continue
            if section == "ThemeManager" and "aero.msstyles" not in dlls: continue
            if "winemenubuilder.exe" in text: continue
            if text == "11,,*" and not services: line = "11,,*,@\n"  # System32 uses the package's DLLs (0044)
            if text.startswith("AddService=") and text[11:].split(",")[0] not in services: continue
            if section in ("RegisterDllsSection", "FakeDlls", "FakeDllsPreInstall") and (f := text.split(",")[2]) and "*" not in f and f not in dlls: continue
            if section == "NlsFiles" and text not in data: continue
            if section == "Debugger": line = line.replace('"Auto",2,"1"', '"Auto",2,"0"')
        out.append(line)
    open(path, "w", encoding="utf8", newline="\n").write("".join(out))

def check(wine, windows, app):
    have = {f.lower() for d in (f"{wine}/lib/wine/x86_64-windows", windows) for f in os.listdir(d)}; bad = 0
    for program in [f"{d}/{f}" for d in (app, windows, f"{wine}/lib/wine/x86_64-windows") for f in sorted(os.listdir(d))]:
        dump = subprocess.run(["x86_64-w64-mingw32-objdump", "-p", program], capture_output=True, text=True, errors="replace").stdout
        for dll in re.findall(r"DLL Name: (\S+)", dump):
            if not dll.lower().startswith(("api-ms-", "ext-ms-")) and dll.lower() not in have: print(f"{program} needs {dll}: add it to linux/wine/parts.txt"); bad = 1
    sys.exit(bad)

globals()[sys.argv[1]](*sys.argv[2:])
