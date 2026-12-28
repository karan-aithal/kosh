"""Writes the licences of everything that is built into Kosh."""
import json
import pathlib
import subprocess
import sys

data = json.loads(subprocess.check_output([
    "cargo", "metadata", "--locked", "--format-version=1",
    "--filter-platform=x86_64-unknown-linux-gnu"]))
nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
todo, used = list(data["workspace_members"]), set()
while todo:
    one = todo.pop()
    if one in used:
        continue
    used.add(one)
    # Not what is only for tests or for building.
    todo += [d["pkg"] for d in nodes[one]["deps"]
             if any(k["kind"] is None for k in d["dep_kinds"])]

print("The symbols in the window of Kosh are from Lucide:\n")
print(pathlib.Path("crates/app/icons/LICENSE").read_text())
print("The programs below are built into Kosh. Their texts follow each name.")
texts = {}
for p in sorted(data["packages"], key=lambda p: (p["name"], p["version"])):
    if p["id"] not in used or p["source"] is None:
        continue
    home = pathlib.Path(p["manifest_path"]).parent
    found = sorted(f for f in home.iterdir() if f.is_file() and f.name.lower().startswith(
        ("licen", "copying", "copyright", "notice", "unlicense")))
    print("\n" + "=" * 78)
    print(p["name"], p["version"], "-", p["license"] or "see the text")
    print(p["repository"] or "https://crates.io/crates/" + p["name"])
    if not found:
        print("no licence text in its package:", p["name"], file=sys.stderr)
        print("Authors:", ", ".join(p["authors"]) or "see the address above")
    for f in found:
        text = f.read_text(errors="replace").strip()
        if text in texts:
            print(f"\n{f.name}: the same text as for {texts[text]}")
        else:
            texts[text] = f"{p['name']}, {f.name}"
            print(f"\n{f.name}:\n\n{text}")
