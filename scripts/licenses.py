"""Collect the licenses of everything built into wisak.exe.

Writes THIRD-PARTY-LICENSES.txt, which ships next to the program. With --check
it only fails when the file is out of date. Needs cargo and the crates that
`cargo fetch` downloads.

    python scripts/licenses.py [--check]
"""

import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY-LICENSES.txt"
TARGET = "x86_64-pc-windows-msvc"
NAMES = ("license", "licence", "copying", "unlicense", "notice", "copyright", "ofl", "ufl")
RULE = "=" * 78


def shipped() -> list[dict]:
    """Packages linked into the program, without build scripts' own needs."""
    command = ["cargo", "metadata", "--format-version", "1", "--locked"]
    command += ["--filter-platform", TARGET]
    result = subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE)
    data = json.loads(result.stdout)
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    found, queue = set(), [data["resolve"]["root"]]
    while queue:
        package = queue.pop()
        if package in found:
            continue
        found.add(package)
        for dep in nodes[package]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                queue.append(dep["pkg"])
    found.remove(data["resolve"]["root"])
    packages = [p for p in data["packages"] if p["id"] in found]
    return sorted(packages, key=lambda p: (p["name"], p["version"]))


def texts(package: dict) -> list[str]:
    folder = pathlib.Path(package["manifest_path"]).parent
    files = [f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(NAMES)]
    # egui's fonts have their own licenses next to them.
    files += [f for f in folder.glob("fonts/*.txt")]
    read = (f.read_text("utf-8", errors="replace") for f in sorted(files, key=lambda f: f.name))
    return ["\n".join(line.rstrip() for line in t.strip().splitlines()) for t in read]


def build() -> str:
    packages = shipped()
    owners: dict[str, list[str]] = {}
    missing = []
    for p in packages:
        name = f"{p['name']} {p['version']}"
        found = texts(p)
        if not found:
            authors = ", ".join(p["authors"]) or "see repository"
            missing.append(f"  {name}: {p['license']}; {authors}; {p['repository']}")
        for text in found:
            owners.setdefault(text, []).append(name)
    vendors = (ROOT / "data" / "README.md").read_text("utf-8").split("```")[-2].strip()
    owners.setdefault(vendors, []).append("oui-data (list of vendors)")

    parts = ["WiSAK contains the following third-party software.", ""]
    parts += [f"  {p['name']} {p['version']}: {p['license']}" for p in packages]
    parts += ["  oui-data: BSD-2-Clause", ""]
    if missing:
        parts += ["Published without a license file; the standard texts below apply:", *missing, ""]
    for text, names in sorted(owners.items(), key=lambda item: (item[1], item[0])):
        parts += [RULE, *(f"  {n}" for n in sorted(names)), RULE, "", text, ""]
    return "\n".join(parts)


def main() -> None:
    text = build()
    if "--check" not in sys.argv:
        OUT.write_text(text, "utf-8", newline="\n")
    elif not OUT.exists() or OUT.read_text("utf-8") != text:
        sys.exit("THIRD-PARTY-LICENSES.txt is out of date: run python scripts/licenses.py")


main()
