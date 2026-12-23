#!/bin/bash
# Checks the SSH prompt design against a throwaway server on 127.0.0.1.
# Uses temporary keys only and never touches ~/.ssh.
# Needs: openssh-server (installed is enough; its service need not run).
set -u
P=${PORT:-22991}; T=$(mktemp -d); fail=0
trap '[ -f "$T/pid" ] && kill "$(cat "$T/pid")" 2>/dev/null; rm -rf "$T"' EXIT
say() { if [ "$1" = 0 ]; then echo "PASS  $2"; else echo "FAIL  $2"; fail=1; fi; }
ssh-keygen -qt ed25519 -N '' -f "$T/host"; ssh-keygen -qt ed25519 -N '' -f "$T/other"
ssh-keygen -qt ed25519 -N 'test phrase' -f "$T/user"; cp "$T/user.pub" "$T/auth"
cat > "$T/conf" <<C
Port $P
ListenAddress 127.0.0.1
HostKey $T/host
AuthorizedKeysFile $T/auth
StrictModes no
UsePAM no
PidFile $T/pid
Subsystem sftp internal-sftp
C
[ "$(id -u)" = 0 ] && mkdir -p /run/sshd
/usr/sbin/sshd -f "$T/conf" -E "$T/log" || { cat "$T/log"; exit 1; }
cat > "$T/ask" <<C
#!/bin/sh
printf '%s\n' "\$1" >> "$T/prompts"
case "\$1" in *fingerprint*) echo "\$TEST_ANSWER";; *passphrase*) echo 'test phrase';; esac
C
chmod +x "$T/ask"
go() {
  : > "$T/prompts"
  TEST_ANSWER=$1 LC_ALL=C SSH_ASKPASS="$T/ask" SSH_ASKPASS_REQUIRE=force setsid -w timeout 20 \
    ssh -F none -p "$P" -i "$T/user" -o IdentitiesOnly=yes -o IdentityAgent=none -o StrictHostKeyChecking=ask \
    -o UserKnownHostsFile="$T/known" -o GlobalKnownHostsFile=/dev/null 127.0.0.1 echo REMOTE_OK 2>/dev/null
}
[ "$(go no)" != REMOTE_OK ]; say $? "saying no to an unknown server stops the connection"
FP=$(ssh-keygen -lf "$T/host.pub" | cut -d' ' -f2)
grep -qF "$FP" "$T/prompts"; say $? "the prompt carries the server's real fingerprint"
[ ! -s "$T/known" ]; say $? "a refused key is not remembered"
[ "$(go yes)" = REMOTE_OK ]; say $? "saying yes connects, and the passphrase prompt works"
go yes >/dev/null; ! grep -q fingerprint "$T/prompts"; say $? "a known server is not asked about again"
echo "[127.0.0.1]:$P $(cut -d' ' -f1,2 "$T/other.pub")" > "$T/known"
[ "$(go yes)" != REMOTE_OK ]; say $? "a changed key is blocked even if every prompt says yes"
! grep -q . "$T/prompts"; say $? "a changed key never reaches a prompt"
exit $fail
