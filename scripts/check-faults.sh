#!/bin/bash
# Full, read-only, forbidden and pulled drives. Everything is mounted in a private namespace, from
# throwaway files: no root, and no real drive is touched. Needs: ntfs-3g, gcc.
set -eu
cd "$(dirname "$0")/.."
if [ "${1:-}" != inside ]; then
  exe=$(cargo test --offline --release -p ops --test faults --no-run 2>&1 | sed -n 's/.*(\(.*\))$/\1/p' | tail -1)
  T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
  # ntfs-3g insists on a call that a private namespace does not allow.
  echo "int setgroups(unsigned long n, const void *g) { return 0; }" | gcc -shared -fPIC -xc - -o "$T/shim.so"
  EXE=$(realpath "$exe") T=$T unshare -Urm "$0" inside
  exit
fi
export FM_FAULTS=$T; fail=0
mkdir -p "$T"/{plain,full,fullhome,ro,pull}
mount -t tmpfs -o size=6M none "$T/full"
mount -t tmpfs -o size=2M none "$T/fullhome"
mount -t tmpfs none "$T/ro"
mkdir -p "$T/ro/dir/in"; for i in 1 2 3; do echo $i >"$T/ro/dir/in/$i"; done; echo big >"$T/ro/big"
mount -o remount,bind,ro "$T/ro"
# Without the powers of this private root, so that permissions count.
t() {
  if setpriv --bounding-set=-all --inh-caps=-all "$EXE" --nocapture --test-threads=1 --exact "$1" >"$T/log" 2>&1
  then grep '^    ' "$T/log" || true; echo "PASS"
  else cat "$T/log"; echo "FAIL"; fail=1; fi
}
for x in full_drive read_only_drive forbidden_places; do echo "== $x"; t $x; done

mkdir -p "$T/plain/whole/dir/in"
for i in 0 1 2 3 4 5 6 7; do head -c 6M /dev/urandom >"$T/plain/whole/dir/in/$i"; done
head -c 60M /dev/urandom >"$T/plain/whole/big"
for how in copy-to move-to copy-from move-from; do
  echo "== pulled: $how"; img=$T/$how.img
  truncate -s 300M "$img"; mkfs.ntfs -qFf "$img" >/dev/null 2>&1
  LD_PRELOAD=$T/shim.so ntfs-3g -o silent "$img" "$T/pull"
  mkdir -p "$T/plain/$how/dst" "$T/pull/dst"
  case $how in
    *-to) cp -r "$T/plain/whole" "$T/plain/$how/src" ;;
    *) cp -r "$T/plain/whole" "$T/pull/src"; sync -f "$T/pull/src" ;;
  esac
  export FM_PULL=$how FM_PID; FM_PID=$(pgrep -f "ntfs-3g.*$img")
  t pulled_drive
  umount -l "$T/pull"; LD_PRELOAD=$T/shim.so ntfs-3g -o silent,recover "$img" "$T/pull"
  FM_AGAIN=1 t pulled_drive
  umount "$T/pull"; rm -f "$img"; rm -rf "$T/plain/$how"
done
if [ $fail = 0 ]; then echo "All passed."; else echo "Something FAILED."; exit 1; fi
