# Changes

## 0.1.0 (not released yet)

This is the first version. Everything is new, so this is what Kosh can do.

**Files**

- Two folders side by side, tabs and workspaces; list, grid and columns
- Copy, move, rename, trash and links, with undo and a history that survive a restart
- Rename many files at once
- Look into, extract and make archives
- Edit small text files

**Finding and looking**

- Search by name and inside files, PDF and Office documents included; saved searches
- Previews of text, pictures, PDF pages, music and videos, made in a sandbox without network

**Servers**

- Open folders over SSH and WebDAV; copy, search, and edit files there
- Interrupted copies over SSH go on where they stopped

**Tools**

- A terminal below the files, on this computer and on servers
- Duplicate files, disk usage, comparing folders, one-way sync, encrypted backup with `restic`
- Suggestions for sorting files, carried out only after you have ticked them

**Known limits**

- There is no trash and no undo on servers.
- RAR and archives with a password can't be opened.
- "Show in folder" in a web browser may open another file manager.
- Tried on Ubuntu 22.04 with X11, a little with Wayland. Other systems have not been tried. The package is for ordinary PCs (amd64), not for ARM.
