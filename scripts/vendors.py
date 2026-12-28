"""Build data/vendors.txt from the npm package oui-data (see data/README.md).

Usage: python scripts/vendors.py path/to/package/index.json VERSION
"""

import json
import pathlib
import re
import sys

LEGAL = re.compile(
    r"[\s,.]+(co|ltd|inc|corp|corporation|company|limited|llc|gmbh|s\.?a|b\.?v|ag|pte|pty|plc)\.?$",
    re.IGNORECASE,
)


def short(name: str) -> str:
    """Drop legal forms: "TP-LINK TECHNOLOGIES CO.,LTD." -> "TP-LINK TECHNOLOGIES"."""
    name = " ".join(name.replace("，", ",").replace("（", " (").replace("）", ") ").split())
    while (cut := LEGAL.sub("", name).rstrip(" ,.")) and cut != name:
        name = cut
    return name


def main() -> None:
    source, version = sys.argv[1:]
    vendors: dict[str, list[str]] = {}
    for prefix, text in json.loads(pathlib.Path(source).read_text("utf-8")).items():
        name = short(text.split("\n")[0])
        # Longer prefixes are small blocks, hardly used by access points.
        if len(prefix) == 6 and name not in ("", "Private", "IEEE Registration Authority"):
            vendors.setdefault(name, []).append(prefix.lower())
    lines = [f"# oui-data {version}, BSD-2-Clause, see data/README.md"]
    lines += [f"{name}\t{''.join(sorted(p))}" for name, p in sorted(vendors.items())]
    out = pathlib.Path(__file__).parent.parent / "data" / "vendors.txt"
    out.write_text("\n".join(lines) + "\n", "utf-8", newline="\n")


main()
