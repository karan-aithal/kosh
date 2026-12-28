#!/bin/sh
# Builds the .deb from the last commit, in a clean Ubuntu 22.04 in a container. Needs docker.
#     packaging/build-deb.sh [folder for the result]
# Only what is committed gets in, so pictures and notes that git leaves out can't.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$here/target/deb}
mkdir -p "$out"
out=$(cd "$out" && pwd)
src=$(mktemp -d)
trap 'rm -rf "$src"' EXIT
git -C "$here" archive HEAD | tar -x -C "$src"
docker run --rm \
    -e SOURCE_DATE_EPOCH="$(git -C "$here" log -1 --format=%ct)" \
    -e OWNER="$(id -u):$(id -g)" \
    -v "$src:/given:ro" -v "$out:/out" ubuntu:22.04 sh -euc '
        export DEBIAN_FRONTEND=noninteractive
        apt-get -qq update >/dev/null
        apt-get -qq install -y --no-install-recommends build-essential pkg-config curl \
            ca-certificates python3 dpkg-dev lintian file binutils \
            libgtk-4-dev libsecret-1-dev >/dev/null
        # The version of Rust is fixed: another one makes another program.
        export RUSTUP_TOOLCHAIN=1.100.1
        curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs |
            sh -s -- -q -y --profile minimal --default-toolchain $RUSTUP_TOOLCHAIN
        . "$HOME/.cargo/env"
        cp -r /given /kosh-source
        cd /kosh-source
        packaging/pack.sh /out
        lintian --allow-root --fail-on error --info /out/kosh_*.deb
        chown "$OWNER" /out/kosh_*.deb
    '
ls -l "$out"/kosh_*.deb
