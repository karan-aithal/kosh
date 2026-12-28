# Contributing

Reports, ideas and changes are welcome. For anything larger than a small fix, please open an issue first, so that nobody works for nothing.

## Set up

Build it as the [README](README.md) says. The tests need a few more programs:

```sh
sudo apt install openssh-client openssh-server ffmpeg zip unzip p7zip-full zstd xz-utils bzip2 rclone restic dbus procps less openssl glib-networking
```

Tests whose program is missing are skipped. The full list is in [the checks that GitHub runs](.github/workflows/ci.yml).

## Before you send a change

```sh
cargo fmt --all
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

**Take care with tests that delete, move or replace files.** They must work only on demo files in a folder they made themselves. If you try out such a change by hand, do it in a sandbox or a virtual machine, never on your own files.

## Rules of the project

- **Never lose data.** Nothing is replaced without a decision of the user, and an original goes only after its copy is safe.
- **The window never waits.** Reading files, drives and servers happens off its thread.
- **Names of files are bytes from strangers.** No shell strings, no markup, no assumption that they are text.
- **The main program does not decode files of the user.** That is the job of `crates/worker`, in its sandbox.
- **Nothing goes over the network unless the user asked for it.** No telemetry, no crash reports sent by themselves.
- **It has to run on Ubuntu 22.04**, so nothing newer than GTK 4.6.
- **New libraries need a reason.** Say in the pull request what it is for, its licence, whether it is looked after, and what else you looked at. It should have been out for at least 14 days, and `cargo deny check` has to pass.
- Only the crate `app` uses GTK.

## Where things are

| Folder | What it does |
|---|---|
| `crates/app` | the window |
| `crates/ops` | everything that changes files, the journal and undo |
| `crates/listing` | reading and sorting folders, live updates |
| `crates/search` | search, duplicates, disk usage, comparing |
| `crates/remote` | SSH and WebDAV |
| `crates/worker` | reads files of others, in a sandbox |
| `crates/organizer`, `crates/classify` | suggestions for sorting, and the models |
| `crates/term` | the terminal |
| `crates/backup` | encrypted backup with `restic` |

[PROGRESS.md](PROGRESS.md) says why things are as they are, what is known not to work, and what was never tested.

## Licence

What you contribute is published under GPL-3.0-or-later, the licence of the project. Only send work that is yours to give. Everyone here follows the [code of conduct](CODE_OF_CONDUCT.md).
