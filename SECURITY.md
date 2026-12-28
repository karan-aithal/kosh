# Security

## Report a problem

Please report it privately: on the page of this repository, under **Security**, press **Report a vulnerability**. Please do not open a public issue for it.

Tell us the version or commit, your system, what an attacker could do, and the steps that show it.

Only the newest version gets fixes. Kosh is made by volunteers, so there is no promised time for an answer.

## What counts

- Harm from opening, previewing, searching, extracting or sorting a hostile file
- Hostile servers
- Files lost, overwritten, or moved to another drive
- Passwords or private data that leak
- Code that runs without consent

Not covered: attackers who already run programs as your user, or who have administrator access.

## How Kosh protects you

- PDF and Office files, pictures, archives and media files are read by a separate program in a sandbox: no network, none of your other files, limits on memory and time. If the sandbox can't start, they are not read.
- Files are never replaced without a question. What Kosh does to files on this computer is written to a journal first, so that it can be undone or cleaned up after a crash.
- Names of files are never part of a command and never shown as markup.
- SSH is done by the system's own `ssh`, which checks the key of the server.
- Passwords are saved only if you ask for it, and only in the keyring of the system.
- A language model can only choose one of your folders for a file. It can't move anything.
- There is no telemetry.
