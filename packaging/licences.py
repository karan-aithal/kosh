"""Writes the licences of everything that is built into Kosh."""
import json
import pathlib
import subprocess
import sys

# These come without a text. Taken from their sources, at the commit each package was made of.
OWN = pathlib.Path(__file__).parent / "licences"
MISSING = {
    "adobe-cmap-parser": "mit-without-a-text",
    "alloc-stdlib": "alloc-stdlib",
    "libsecret": "libsecret",
    "libsecret-sys": "libsecret",
    "lofty": "lofty",
    "lofty_attr": "lofty",
    "ogg_pager": "lofty",
    "pdf-extract": "mit-without-a-text",
    "type1-encoding-parser": "mit-without-a-text",
}


def built_in():
    """What cargo knows about each library that ends up in the programs."""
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
    return sorted((p for p in data["packages"] if p["id"] in used and p["source"]),
                  key=lambda p: (p["name"], p["version"]))


def main():
    print("The symbols in the window of Kosh are from Lucide:\n")
    print(pathlib.Path("crates/app/icons/LICENSE").read_text())
    print("The programs below are built into Kosh. Their texts follow each name.")
    texts = {}
    for p in built_in():
        home = pathlib.Path(p["manifest_path"]).parent
        found = sorted(f for f in home.iterdir() if f.is_file() and f.name.lower().startswith(
            ("licen", "copying", "copyright", "notice", "unlicense")))
        print("\n" + "=" * 78)
        print(p["name"], p["version"], "-", p["license"] or "see the text")
        print(p["repository"] or "https://crates.io/crates/" + p["name"])
        if not found:
            if p["name"] not in MISSING:
                sys.exit(f"{p['name']} has no licence text: add one to packaging/licences")
            print("Authors:", ", ".join(p["authors"]) or "see the address above")
            found = [OWN / (MISSING[p["name"]] + ".txt")]
        for f in found:
            text = f.read_text(errors="replace").strip()
            if text in texts:
                print(f"\n{f.name}: the same text as for {texts[text]}")
            else:
                texts[text] = f"{p['name']}, {f.name}"
                print(f"\n{f.name}:\n\n{text}")


if __name__ == "__main__":
    main()
