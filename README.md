# Kosh

A file manager for Linux, for people who work with many files on their computer and on servers.

![Two folders side by side with a terminal below them](docs/screenshot.png)

- Two folders side by side, tabs, workspaces, and a terminal that belongs to the folder
- Search by name and inside files, PDF and Office documents included
- Servers over SSH and WebDAV
- Undo for copying, moving, renaming and the trash on this computer, also after a restart
- Previews, made in a sandbox without network
- Rename many files, find duplicates, see what takes up room, compare and sync folders, encrypted backup
- Suggestions for sorting files, made on your computer and carried out only after you have ticked them

Kosh has no telemetry. It uses the network only for servers you open, for a model you choose to download, and for a language model program on your own computer if you turn that on.

**It is new.** There is no release yet, and it has mostly been tried on Ubuntu 22.04 with X11. Keep a backup of files that matter to you.

How to use it: [the guide](docs/GUIDE.md). What is new: [the changes](CHANGES.md). Want to help with testing? See [the trial](docs/TRIAL.md).

## Build it

These steps are for Ubuntu 22.04. A newer Ubuntu or Debian should work the same way, but has not been tried. You need about 4 GB of free space, most of it for Rust and what is built.

1. Install what is needed to build and to run it:

   ```sh
   sudo apt update
   sudo apt install build-essential pkg-config curl git ca-certificates libgtk-4-dev libsecret-1-dev bubblewrap librsvg2-common
   ```

2. Install Rust, the language it is written in. This is the official installer from <https://rustup.rs>; it asks a question, and Enter is the right answer.

   ```sh
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   . "$HOME/.cargo/env"
   ```

3. Get the source and build it:

   ```sh
   git clone https://github.com/karan-aithal/kosh.git
   cd kosh
   cargo build --release --locked
   ```

4. Start it:

   ```sh
   ./target/release/app
   ```

To have it in the applications menu, run `./scripts/install-launcher.sh`. The entry starts the program where you built it, so keep the folder. `./scripts/install-launcher.sh remove` takes the entry out again.

### For more features

| Package | What for |
|---|---|
| `openssh-client` | servers over SSH |
| `glib-networking` | servers over WebDAV with encryption |
| `gvfs` | phones, network shares and drives in the sidebar |
| `gnome-keyring` | remembering passwords, if you ask for it |
| `ffmpeg` | a picture of a video in the preview |
| `restic` | encrypted backup |
| `curl` | downloading the model for sorting |

### Make a package

`packaging/build-deb.sh` builds a `.deb` in a clean Ubuntu 22.04 and puts it into `target/deb`. It needs Docker.

## Remove it

Run `./scripts/install-launcher.sh remove` and delete the folder with the source. With a package: `sudo apt remove kosh`.

Your settings and history stay, in three folders named `io.github.karan_aithal.kosh` in `~/.config`, `~/.local/share` and `~/.cache`. Delete them if you want nothing left. The one in `~/.local/share` can also hold changes to files of servers that were not uploaded yet, and a downloaded model.

## Help and problems

- Something does not work: [open an issue](https://github.com/karan-aithal/kosh/issues). Kosh never sends a report by itself.
- A security problem: please keep it private and see [SECURITY.md](SECURITY.md).
- You want to change something: see [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence

GPL-3.0-or-later, see [LICENSE](LICENSE). The symbols in the window are from [Lucide](https://lucide.dev), see [their licence](crates/app/icons/LICENSE).
