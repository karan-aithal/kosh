#!/bin/bash
# Shows that the preview sandbox can read its input and nothing else.
# Changes nothing outside a temporary folder. Needs: bubblewrap.
set -u
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
echo secret > "$T/secret"; echo hello > "$T/input"; fail=0
box() {
  bwrap --unshare-all --die-with-parent --new-session --cap-drop ALL --clearenv \
    --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib64 /lib64 --symlink usr/bin /bin \
    --proc /proc --dev /dev --tmpfs /tmp "$@"
}
say() { if [ "$1" = 0 ]; then echo "PASS  $2"; else echo "FAIL  $2"; fail=1; fi; }
[ "$(box cat /proc/self/fd/3 3<"$T/input" 2>/dev/null)" = hello ] ||
  [ "$(box sh -c 'cat <&3' 3<"$T/input")" = hello ]; say $? "worker can read the file it was handed"
if ! box true; then echo "FAIL  sandbox does not start"; exit 1; fi
! box cat "$T/secret" >/dev/null 2>&1; say $? "worker cannot read other files"
! box cat /etc/passwd >/dev/null 2>&1; say $? "worker cannot read system settings"
! box ls "$HOME" >/dev/null 2>&1; say $? "worker cannot see the home folder"
[ "$(box cat /proc/net/dev | tail -n +3 | grep -vc 'lo:')" = 0 ]; say $? "worker has no network"
! box touch /usr/x >/dev/null 2>&1; say $? "worker cannot change system files"
[ "$(box sh -c 'echo ${HOME-none}')" != "$HOME" ]; say $? "worker does not inherit the environment"
exit $fail
