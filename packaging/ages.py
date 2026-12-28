"""Stops if a library in Cargo.lock is younger than 14 days, or was withdrawn.

Faulty or hostile versions are mostly found and withdrawn within days. Asks crates.io for each.
"""
import concurrent.futures
import datetime
import json
import pathlib
import re
import sys
import urllib.request

LEAST = datetime.timedelta(days=14)
INDEX = 'source = "registry+https://github.com/rust-lang/crates.io-index"'


def folder(name):
    n = name.lower()
    return f"{len(n)}/{n}" if len(n) < 3 else f"3/{n[0]}/{n}" if len(n) == 3 else f"{n[:2]}/{n[2:4]}/{n}"


def look(lib):
    """What is wrong with it, or None."""
    name, version = lib
    with urllib.request.urlopen(f"https://index.crates.io/{folder(name)}", timeout=30) as r:
        lines = map(json.loads, r.read().decode().splitlines())
    one = next(v for v in lines if v["vers"] == version)
    if one["yanked"]:
        return f"{name} {version} was withdrawn"
    if not one.get("pubtime"):
        return f"{name} {version}: crates.io does not say how old it is"
    age = datetime.datetime.now(datetime.timezone.utc) - datetime.datetime.fromisoformat(
        one["pubtime"].replace("Z", "+00:00"))
    if age < LEAST:
        return f"{name} {version} is {age.days} days old"
    return None


lock = pathlib.Path("Cargo.lock").read_text()
# Every package has a source, except those of this project. Any other source is not looked at here.
libs = re.findall(r'name = "(.+)"\nversion = "(.+)"\n' + re.escape(INDEX), lock)
if len(libs) != lock.count("\nsource = "):
    sys.exit("some libraries don't come from crates.io")
with concurrent.futures.ThreadPoolExecutor(8) as pool:
    bad = [b for b in pool.map(look, libs) if b]
print(f"{len(libs)} libraries looked at")
if bad:
    sys.exit("\n".join(bad))
