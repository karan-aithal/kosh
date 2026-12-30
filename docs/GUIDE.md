# Kosh guide

Two keys are enough to begin with. **Ctrl+Shift+P** finds every command by name and shows its key. **F1** lists all keys and lets you change them.

- [Moving around](#moving-around)
- [Working with files](#working-with-files)
- [Undo and the trash](#undo-and-the-trash)
- [Search](#search)
- [Preview](#preview)
- [Terminal](#terminal)
- [Servers](#servers)
- [Archives](#archives)
- [Tools](#tools)
- [Tidy up: suggestions for sorting](#tidy-up-suggestions-for-sorting)
- [Settings and where things are kept](#settings-and-where-things-are-kept)
- [When something does not work](#when-something-does-not-work)

## Moving around

| Key | What it does |
|---|---|
| Enter, Backspace | open; parent folder |
| Alt+Left, Alt+Right | back, forward |
| Ctrl+L | type an address, with suggestions |
| Ctrl+K | go to a folder you use often |
| Ctrl+P | go to a file here or below |
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | new tab, close it, open it again |
| F3, F6 | second pane, go to the other pane |
| Ctrl+1, Ctrl+2, Ctrl+3 | list, grid, columns |
| Ctrl+H | hidden files |
| Ctrl+D | bookmark the folder |

Type letters in the file list to show only names that contain them. Escape shows everything again.

A **workspace** (Ctrl+Shift+W) is a set of tabs with a name. Switching to another one stops nothing: copies and terminals go on.

## Working with files

| Key | What it does |
|---|---|
| Ctrl+C, Ctrl+X, Ctrl+V | copy, cut, paste |
| F7, F8 | copy or move to the other pane |
| F2 | rename; with several files, rename them all by steps |
| Ctrl+Shift+N, Ctrl+Alt+N | new folder, new file |
| Delete | move to the trash |
| Shift+Delete | delete for good, after a question |
| Alt+Enter | properties and permissions |
| F4 | edit a small text file |

If a name is already taken, Kosh asks. Copies are written completely before they get their name, so a copy that broke off never looks finished. After a crash, unfinished copies are offered again.

The **Drop Stack** at the bottom of the sidebar collects files from several folders, so that you can drop them all somewhere else at once.

Programs and scripts are never started by a double click alone. Kosh asks first, and offers to show them as text.

## Undo and the trash

**Ctrl+Z** takes back the last action, **Ctrl+Shift+Z** does it again. **Ctrl+Shift+H** shows the history, where any action can be undone, also after a restart.

Undo leaves alone what you have changed since, and says so.

**These can't be undone:**

- deleting for good and emptying the trash
- anything that changes files on a server, and moving to or from one

## Search

**Ctrl+F** searches names in the folder and below, **Ctrl+Shift+F** searches inside files.

- Words can be in any order. `*` stands for any letters, `?` for one.
- Filters narrow by kind, ending, size (`10 MB`) and date (`yesterday`, `7 days`, `2026-12-31`).
- Results are ordinary files: copy, move, rename and delete them right there.
- Ctrl+Shift+S keeps a search in the sidebar.

Inside files covers text, PDF, and Office documents of today's kinds (`.docx`, `.xlsx`, `.pptx`, `.odt` and so on). It can't read scanned pages, files with a password, or the old `.doc`, `.xls` and `.ppt`. Places and files that could not be searched are listed under the results.

## Preview

**Space** opens the selected file in a quick view, **Alt+P** shows a panel beside the files. Both show text, pictures, PDF pages, the contents of archives, and details of music and videos.

Files are read in a sandbox that has no network and can't see your other files. If the sandbox can't start, Kosh shows no preview rather than an unsafe one.

## Terminal

**Ctrl+J** opens a terminal below the files, in the folder of the tab. Each tab has its own.

| Key | What it does |
|---|---|
| Ctrl+Shift+G | take the terminal to the folder shown |
| Ctrl+Shift+C, Ctrl+Shift+V | copy, paste |
| Ctrl+Shift+F | find in the terminal |
| Ctrl+click | open a path or a link |

The arrow up in its bar makes the files follow the terminal.

## Servers

**Add a server…** in the sidebar takes an address:

| Kind | Address |
|---|---|
| SSH | `me@example.org`, or a name from your `~/.ssh/config` |
| WebDAV | `https://me@example.org/folder` |
| WebDAV without encryption | `dav://me@example.org/folder` (others in the network can read everything, the password too) |

The first time, an SSH server shows its fingerprint. Compare it with what the owner of the server gives you before you agree.

Browse, search and copy as in any folder. Things that differ from your own computer:

- **There is no trash and no undo.** Deleting is for good.
- The list does not renew itself. F5 does.
- Opening a file makes a private copy here. When you save it, it goes back to the server. If the file on the server was changed meanwhile, Kosh asks and overwrites nothing.
- Interrupted copies over SSH go on where they stopped.
- Copies between two servers pass through your computer.

Passwords are saved only if you tick "Remember", and only in the keyring of your system. "Forget saved passwords" is in the window about the server.

## Archives

**Ctrl+Shift+E** extracts into a new folder. "Choose what to extract…" and "Compress…" are in the right-click menu.

Reads ZIP, 7z and TAR (also with gzip, xz, bzip2 and zstd). Makes ZIP and TAR. Can't read RAR or archives with a password.

## Tools

All of them are in the menu and in Ctrl+Shift+P.

- **Find duplicate files here and below.** Only files with exactly the same contents. You tick what should go to the trash; one of each group always stays.
- **Disk usage.** What takes up room, largest first.
- **Compare or sync two folders.** Comparing changes nothing. One-way sync shows the whole list of what it would do before it does it, and stops if too much would be removed.
- **Encrypted backup.** Makes and restores backups with the program `restic`, which has to be installed. **Without the password a backup can't be read, by anybody.** Backups are only made when you press the button, and old ones are never removed.

## Tidy up: suggestions for sorting

"Tidy up this drive" looks through folders you choose and suggests where files could go. **Nothing moves until you press the button, and only what is ticked moves.** "Undo all" puts it back.

1. Choose the folders to look through.
2. Say which folders files may go to.
3. Look through the suggestions. Space ticks, M sends a file to another folder, R makes a rule for files like it, P shows beside the list what is in the selected file.

Files stay on their drive. The system, installed programs and projects are never sorted. Folders with a project of a video or sound editor (Premiere Pro, Kdenlive, Audacity and others) count as projects, and `Users/Public` on a Windows drive counts as belonging to programs. Folders named `temp` or `tmp`, saved games and Rainmeter are left alone too. On a Windows drive you can tidy up the folder of a person, such as `Users/anna`. Only drives with ext4 or NTFS are offered.

Suggestions come from rules at first. Two helpers can look at the text of documents as well, both off until you turn them on in "Language model for sorting":

- **A small model.** The window shows its source, licence and size (about 530 MB) before you download it. It runs on your computer without network.
- **LM Studio or llama.cpp**, if you use one of them. Kosh asks the program on your own computer. If you have set that program up to use another computer, the text of your documents goes there; Kosh can't tell.

What they suggest is marked as experimental and is not ticked. They can be wrong.

Archives such as `.zip` are not ticked either, because many belong with what is packed in them. A rule of your own for them does tick.

## Settings and where things are kept

**Ctrl+comma** opens the settings. Changes count at once.

**Open folders with Kosh** makes Kosh the program other programs use for folders. The same button gives this back to the program from before. It can only be pressed if Kosh is in the applications menu. "Show in folder" in a web browser may still open another file manager.

| Folder | What is in it |
|---|---|
| `~/.config/io.github.karan_aithal.kosh` | settings |
| `~/.local/share/io.github.karan_aithal.kosh` | history for undo, bookmarks, servers, workspaces, rules, a downloaded model, copies of server files that are being edited |
| `~/.cache/io.github.karan_aithal.kosh` | text of searched documents and lists of names |

Text of PDF and Office files that were searched is kept in the cache to make the next search faster, even after a document is deleted, and also if it was on an encrypted drive. "Clear kept text" in the settings removes it, and "Keep text of PDF and Office files" turns this off.

## When something does not work

- **No previews, or nothing found inside PDF files:** Kosh needs `bubblewrap` (`sudo apt install bubblewrap`). Newer versions of Ubuntu may also restrict sandboxes. Please report it.
- **The window has no icons:** `sudo apt install librsvg2-common`.
- **The list does not renew itself:** the system may have run out of watches, because other programs use many. F5 always works.
- **A drive is not offered for tidying up:** it is read-only, a network drive, or has a file system that was not tested.
- **Kosh refuses to start with `sudo`.** It does not need it, and every mistake could then change the system.

Anything else: [open an issue](https://github.com/karan-aithal/kosh/issues). Kosh sends nothing by itself, so say what you did and what happened. Leave out names of files that nobody should see.
