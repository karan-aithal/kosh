"""Writes the list of the libraries built into Kosh, for programs that look for known faults.

The format is CycloneDX 1.5. The same source always gives the same list.
"""
import datetime
import json
import os
import pathlib
import re
import sys

from licences import built_in

lock = pathlib.Path("Cargo.lock").read_text()
sums = {(n, v): s for n, v, s in re.findall(
    r'name = "(.+)"\nversion = "(.+)"\nsource = ".+"\nchecksum = "(.+)"', lock)}
when = datetime.datetime.fromtimestamp(
    int(os.environ["SOURCE_DATE_EPOCH"]), datetime.timezone.utc)


def part(p):
    name, version = p["name"], p["version"]
    address = f"pkg:cargo/{name}@{version.replace('+', '%2B')}"
    # Old packages write "MIT/Apache-2.0" for "one of the two".
    licence = (p["license"] or "").replace("/", " OR ")
    return {
        "type": "library", "bom-ref": address, "name": name, "version": version, "purl": address,
        "hashes": [{"alg": "SHA-256", "content": sums[name, version]}],
        **({"licenses": [{"expression": licence}]} if licence else {}),
    }


json.dump({
    "bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
    "metadata": {
        "timestamp": when.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "component": {"type": "application", "bom-ref": "kosh", "name": "kosh",
                      "version": sys.argv[1], "licenses": [{"expression": "GPL-3.0-or-later"}]},
    },
    "components": [part(p) for p in built_in()],
}, sys.stdout, indent=1)
print()
