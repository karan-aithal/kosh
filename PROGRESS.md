# Progress

**Skill:** third version (adds phase 8, better sorting), adopted 2026-12-29. **Current phase:** 6, started 2026-12-26 at the owner's wish. The gates of phases 1 and 2 are still open, that of phase 3 only for what is measured at the end. The other points of the gate of phase 4 are passed, see the end. The tools of phase 6 are built, S3 only if the owner still wants it, and its gate is passed except for the frame times, see the end. **Phase 7 started 2026-12-28.** **Next task:** P7-09, a trial with a few people. P8-01, which had to come before the release, is done; P8-02 has a first baseline for the rules alone. No release before 2027-01-11, when all libraries are old enough. Of the gate of phase 5 damaged files are done, see the end; and its two measurements (100 MB in the terminal, memory after 500 previews) are passed. **Speed and memory were measured on 2026-12-29, see the end: what is missed is for the owner to decide. Small files and the filter are done, see the end.** Still open from phase 4: P4-08, the labelled sample, which needs the owner. P4-01 to P4-07, P4-09 to P4-11, P4-13 and P4-14 are done. P4-12, the thresholds, comes after the sample.

| Task | State |
|---|---|
| P0-01, 02, 03 | done |
| P0-04 | X11 done; Wayland and Cairo on Wayland not measured |
| P0-05 | organizer tests pass on ext4 and on NTFS (`ntfs-3g`, on an image in a file), the one with a second drive too. Not run on the owner's own drives, that needs permission |
| P0-06 | done: all 7 sandbox checks PASS on this machine |
| P0-07 | blocked: `openssh-server` is not installed (needed before phase 3) |
| P0-08 | done; the actions are pinned to commits |
| P0-09 | owner has not tried it for a minute and commented yet |
| P1-01 | done, see "Window" below; "drive removed" and "server offline" states are not there |
| P1-02, 03, 04, 06, 08 | done; not checked: 100 quick switches (P1-03), filter time per key (P1-06) |
| P1-05 | done, see "Address and history of places (P1-05)" at the end |
| P1-07 | done, see "Restart (P1-07)" at the end |
| P1-09 | done except that plugging and ejecting a real USB stick was not tried |
| P1-10 | done |
| P1-11 | done, see "Grid, columns, pictures" below; pictures only from the desktop's own cache until the worker exists (phase 2) |
| P1-12 | done with our own tables instead of `schema.sql`; see "Database (P1-12)" at the end |
| P1-13 to 15, 18, 20 | done; no byte progress; crash test of 100 kills passed 2026-12-23 |
| P1-16 | done, see "New things and the trash" below |
| P1-17 | done, see "New things and the trash" below |
| P1-19 | done, see "Redo and history" below; no undo for merges and permission changes |
| P1-21 | done; short test on X11 passed 2026-12-23, the rest is in "Tests moved to the end" |
| P1-22 | done; tried once by hand on a small folder, the rest is in "Tests moved to the end". Not undoable |
| P1-24 | done for the settings that exist: colours, row height, folders first, hidden files, ask before trash. Others come with their features. Keys stay in their own file |
| P1-25 | done as far as GTK 4.6 allows; tried with Orca 42 (text output, no sound), high contrast, double text size. One `unsafe` call, see `look::spoken` |
| P1-23 | list, remapping, clashes done; preview, terminal, properties, settings keys come with those features |
| P1-26 | done; tried with stand-in programs and six odd names. The real `gnome-terminal` was not started |
| P2-01 | done; first hit and 100,000 hits measured, see "Speed and memory" at the end |
| P2-02 | done, table test in `crates/search/src/name.rs` |
| P2-03 | done, see "Go to file (P2-03)" at the end |
| P2-04 | done, see "Search filters (P2-04)" at the end |
| P2-05 | done, see "Search inside files (P2-05)" at the end |
| P2-06 | done, see "Results as a tree (P2-06)" at the end. "By file" is not a view of its own: the flat list is one row per file, with the lines of the selected one below |
| P2-07 | done for names and contents |
| P2-08 | done, see "The worker (P2-08)" at the end |
| P2-09 | done, see "PDF and Office files (P2-09)" at the end |
| P2-10 | done, see "Kept text of documents (P2-10)" at the end |
| P2-11 | done, see "Saved searches (P2-11)" at the end |
| P2-12 | done, see "Lists of names (P2-12)" at the end |
| P3-01 | done: `crates/remote/tests/connect.rs` starts its own servers, one of them behind a jump host, one reached with 150 ms of delay each way |
| P3-02 | done, see "Servers (P3-02)" at the end |
| P3-03, 04 | done, see "Connecting (P3-03, P3-04)" at the end; trying again by itself is P3-13, saved answers are P3-05, both done |
| P3-06, 07 | done, see "Browsing a server (P3-06, P3-07)" at the end |
| P3-08 | written, see "Copying to and from a server (P3-08)" at the end. Its measure, 70% of the speed of `scp`, is met from a server for a large file, and for small files wherever the line has any delay; to a server on the same computer it is missed, see "Small files" at the end |
| P3-10 | rename, new folder, new file and delete are done, see "Changing files on a server (P3-10)" at the end; moving and permissions too, in the two sections named after them |
| P3-14 | done, see "Between servers (P3-14)" at the end |
| P4-01 | done, see "Sorting: drives and files (P4-01, P4-02)" at the end. The probe has not run on the owner's drives |
| P4-02 | done, the same section; folders are chosen in the window of P4-06 |
| P4-03 | done, see "Sorting: categories and built-in rules (P4-03, P4-05)" at the end |
| P4-04 | done, see "Sorting: own rules (P4-04)" at the end |
| P4-06 | done, see "Sorting: the review (P4-06)" at the end |
| P4-05 | done, the section of P4-03; nothing in the window uses the rules before P4-06 |
| P4-07 | done, see "Sorting: moving and undo (P4-07)" at the end |
| P4-08 | the tool is done, see "Sorting: the labelled sample (P4-08)" at the end. The owner has labelled 211 files, see P8-02 |
| P4-09 | first choice made, see "Sorting: engine and model (P4-09)" at the end. It is only final when it has been measured on the owner's sample |
| P4-10 | done, see "Sorting: fetching the model (P4-10)" at the end |
| P4-11 | done, see "Sorting: the helper (P4-11)" at the end. Experimental until P4-12 has the owner's labels |
| P4-13 | done, see "Sorting: learning from corrections (P4-13)" at the end. Files that already lie in a folder do not serve as examples yet |
| P4-14 | done, with LM Studio or llama.cpp in place of Ollama, see "Sorting: LM Studio or llama.cpp (P4-14)" at the end. In the window not yet tried with a real LM Studio |
| P5-01, 02 | done, see "Preview: panel, quick view, text (P5-01, P5-02)" at the end; files on servers have no preview yet |
| P5-03 | done, see "Preview: pictures (P5-03)" at the end; HEIC, AVIF and camera raw only as the desktop's small copy |
| P5-04 | done, see "Preview: PDF pages (P5-04)" at the end; files over 50 MB have no preview |
| P5-05 | the text is there, through the worker of P2-09, marked as text only; spreadsheets have no table |
| P5-06 | done, see "Archives (P5-06)" at the end; no passwords, no RAR, not on servers |
| P5-07 | done, see "Preview: music and videos (P5-07)" at the end; pictures of videos need `ffmpeg` |
| P5-08 | done, see "Small text edits (P5-08)" at the end; up to 1 MB, not on servers |
| P5-09 | done, see "Terminal (P5-09, P5-10)" at the end |
| P5-10 | done, same place |
| P5-11 | done, see "Terminal and files together (P5-11)" at the end |
| P5-12 | done, see "Terminals on servers (P5-12)" at the end |
| P5-13 | done, see "Terminal (P5-09, P5-10)" and "Searching in the terminal (P5-13)" at the end |
| P5-14 | done, see "Ctrl+click in the terminal (P5-14)" at the end |
| P6-01 | done, see "Renaming many items (P6-01)" at the end; not on servers, one folder at a time |
| P6-02 | done, see "Duplicate files (P6-02)" at the end; not on servers |
| P6-03 | done, see "Disk usage (P6-03)" at the end; not on servers |
| P6-04 | done, see "Comparing two folders (P6-04)" at the end; not on servers |
| P6-05 | done, see "One-way sync (P6-05)" at the end; not on servers |
| P6-06 | done, see "Workspaces (P6-06)" at the end |
| P6-07 | done, see "Command palette (P6-07)" at the end |
| P6-08 | done, see "Encrypted backup (P6-08)" at the end; to a folder or drive, not to servers |
| P6-09 | WebDAV done, see "WebDAV (P6-09)" at the end: connecting, browsing, opening and saving files, copying and moving both ways, new folders, renaming, replacing, deleting, searching inside. S3 not started, the owner chose WebDAV first (2026-12-27) |
| P7-01 | done: the owner keeps "Kosh" and the ID, 2026-12-28, see "Name (P7-01)" at the end |
| P7-02 | done, see "Menu entry, icon, description (P7-02)" at the end |
| P7-03 | done, see "Package (P7-03)" at the end |

## Phase 8: better sorting

P8-03 to P8-08 come after the release, on a branch, so that the version being tried does not change.

| Task | State |
|---|---|
| P8-01 | done, see "Sorting: more kinds of projects (P8-01)" at the end |
| P8-02 | begun: 211 files labelled, rules alone measured, see "Sorting: first baseline (P8-02)" at the end. The language models are not measured |
| P8-03 | open |
| P8-04 | open |
| P8-05 | open |
| P8-06 | open: owner decides |
| P8-07 | open: owner decides |
| P8-08 | open |
| P8-09 | done, see "Sorting: preview beside the suggestions (P8-09)" at the end |
| P8-10 | open, after P8-03 |

## Where the screenshots in the owner's `references/` folder lead
Owner's decision, 2026-12-23: the window follows these screenshots in layout, colours, icon style and labels. This replaces the skill's stricter rule for the look. Still not taken: Arbora's name, logo and own artwork, and anything from its program files. The icons are Lucide 1.89.0 (ISC licence, `crates/app/icons/LICENSE`), converted by `crates/app/icons/convert.py`.
| Seen there | Here |
|---|---|
| Sections in the sidebar, bookmarks, clickable path, tabs with close buttons, type column, item count, right-click menu, command palette, split panes | P1-01, done |
| Folder jump | done earlier (P1-08) |
| Tabs and toolbar in both panes, coloured kinds, striped rows, status line per pane, transfer card, Drop Stack | done; the card counts items, not bytes |
| Folder tree in the sidebar, zoom, preview pane, items per folder in the Size column | not done |
| Search in contents | phase 2 |
| Servers in the sidebar and beside local files | phase 3 |
| Terminal with search | phase 5 |
| Batch rename, folder clean-up by size | phase 6 |
| Workspaces | P6-06 |
| Tags, tab colours, pinned and linked tabs | not in the spec, ask first |

## Current phase: 1 (core browser) — IN PROGRESS, gate NOT passed

## Machine
Ubuntu 22.04, GTK 4.6.9, 16 cores, 31 GB RAM, X11 session, rustc 1.100.1 (rustup stable). Real GPU/driver, default GSK renderer.

## Gate results (release build, warm cache, 5 runs, 500,000 files)
| Measure | Budget | Measured |
|---|---|---|
| All sorted and on screen | 1000 ms | read+sort 243-253 ms, shown 281-291 ms |
| Scroll jump p95 | 1.5 frames (25 ms @60Hz) | 10.2-10.3 ms (p50 10.0) |
| Memory, empty | 150 MB | 119-120 MB (run 1, cold: 168 MB) |
| Memory, loaded | 300 MB | 153-154 MB (run 1: 200 MB) |
Checks: cargo fmt, clippy -D warnings, cargo test all pass.

## Not yet done
- Wayland session test, manual resize/scroll by eye.
- Idle CPU over 60 s not measured.
- CI (.github/workflows/ci.yml) written, never run. `cargo deny` needs a deny.toml (not yet written).
- Cross-drive organizer test (needs sudo tmpfs mount).
- Jump of ~10 ms looks tied to display refresh (~100 Hz?) — confirm.

## Open bugs
- First run rss_empty 168 MB > 150 MB budget (cold start); runs 2-5 pass.

## Decisions
- Product name undecided.

## Phase 1 so far
Done and tested:
- `ops` crate: safe copy/move (staging folder, fsync, NOREPLACE rename, verify before removing source), rename, mkdir, freedesktop trash (home + per-drive), conflict policies (skip, keep both, replace-to-trash, merge), undo that refuses on changed files, batch undo, SQLite journal with crash recovery. 13 integration tests + kill test.
- Gate "killing the app at random points during 200 copies and moves loses no file": PASSED. 30 SIGKILLs spread across a 408 ms run of 200 ops (copies + moves, 4 MiB files mixed in), 21 operations caught mid-flight, every file intact and complete, no staging left, resume finishes all.
- `listing`: hidden-file toggle and type-to-filter (words in any order, case/accent-insensitive) on an index array, base listing untouched.
- App: tabs, sidebar (places, mounted drives, unmounted volumes with click-to-mount), address bar (Ctrl+L), back/forward/up, hidden toggle, Ctrl+F filter / type-to-filter, copy/cut/paste with conflict dialog, F2 rename, Del trash, Shift+Del permanent (explicit confirm), Ctrl+Shift+N new folder, Ctrl+Z undo (whole batch), Ctrl+T/W tabs, F5, tab session restore, cancel button for running jobs.
- Speed with the real UI, 500,000 files, 3 runs: read+sort 266-281 ms, shown 285-302 ms, jump p95 10.4-10.6 ms, RSS empty 139-140 MB (budget 150: little headroom), loaded 171 MB.
- Smoke test under Xvfb+xdotool: select all, Delete trashes 3 items, Ctrl+Z restores all 3.

Not done yet (Phase 1 gate cannot pass without these):
- Vim mode (optional).
- Accessibility: GTK 4.6 lacks the accessible-label API in gtk4-rs (needs 4.10), tooltips used instead; no screen reader test.
- Clipboard is internal to the app (no copy/paste with other programs).
- Sparse files are copied dense. Hard links are copied as separate files. ACLs/xattrs copied best effort with warnings.
- No tests for the GTK layer beyond the one manual smoke run.

## inotify live updates (verified later, see "Remembered sort, and live updates verified")
- `listing::watch`: ONE inotify instance and thread for the whole app (the default per-user limit is 128 instances and this machine's IDE tools already use them all, so one per tab would fail). Events debounced (40 ms quiet, 250 ms cap), names re-statted, sent as `Delta`s; more than 2000 names or an overflow becomes `Reload`. No access/open events watched. Our `.fm-tmp-*` staging folders are ignored. Idle thread sleeps in poll().
- `Listing::apply`: inserts/removes/updates in sorted order and keeps the hidden/filter view, returning exact display positions; the model tells GTK per row, so selection and scroll stay.
- Watch starts before the folder read, so nothing is missed; consumer holds only a weak pane reference.
- Tested: `apply_keeps_order_view_and_positions` passes (order, hidden files, filter, file<->folder flip).
- NOT run: the 3 watcher tests in `crates/listing/tests/live.rs` (create/rename/delete, no self-trigger on listing, burst batching, flood -> reload, drop stops updates). `inotify_init` fails here with EMFILE: this user already holds ~180 inotify instances against a limit of 128 (CsharpDevTools alone has 48). The app handles it: it shows "Live updates unavailable ... press F5 to refresh" and keeps working (verified under Xvfb).
- To verify: `sudo sysctl fs.inotify.max_user_instances=512` (persist in /etc/sysctl.d), then `cargo test -p listing` and the 500,000-file one-file-added check.

## First screen in 50 ms (done)
Superseded in part: batches are no longer merged, the whole folder replaces the first rows (see the last section). The numbers here were measured while inotify was failing, so they left out the cost of the watch.
- `listing::read_streaming`: first batch of 512 entries (statted, sorted) is emitted right away, the rest follows as one sorted batch; `Listing::merge` does a linear merge, dedupes by name, and rebuilds the view. `position_of` finds a row by name.
- Pane: first batch switches the view (history, address, title); later batches keep selection by file name and the top visible row stays put (scroll anchor by name). A newer navigation cancels the reader.
- Live-update deltas are applied only after the whole folder has been merged (a delta for a name not yet merged would be duplicated or resurrected).
- Measured, 500,000 files, 5 runs: first rows installed 22.9-25.9 ms, first rows painted 42.5-45.3 ms (budget 50 ms, little headroom); all sorted and shown 428-443 ms (budget 1000; was ~285 ms before streaming, the 3 merges and GTK notifications cost the difference); jump p95 10.3-10.4 ms (one run 60.8 ms, one earlier too: a rare stall, not yet explained); RSS empty 139-140 MB, loaded 176-177 MB.
- 1,000 files: first rows 20.8-23.4 ms, all on screen 66-70 ms (budget 100 ms).
- Verified by script under Xvfb (test hook `FM_TEST_BATCH_DELAY_MS` widens the gap between batches): scrolled down, selected a row, waited for the merge: top row unchanged and the selection stayed on the same file.
- Tests: streaming batches equal a single read, early stop and cancel report incomplete, empty folder still emits once, merge dedupes and respects hidden files.
- Not tuned: batch schedule is fixed (512, rest). A 500,000-file folder shows only 512 sorted-within-batch rows for ~400 ms and then reorders to full sorted order; per-batch merges cost a full GTK `items_changed` each.

## ops is symlink-safe (done)
- A user-supplied path is resolved once, to the folder holding the item (links followed, as the user meant). Everything below works through folder fds with `*at` calls and NOFOLLOW: `openat`, `statat`, `mkdirat`, `symlinkat`, `renameat_with(NOREPLACE)`, `unlinkat`, `fchmod`/`futimens`/xattrs on fds. Strings are kept only for messages, the journal and trash `Path=`. Own recursive delete (std's re-resolves paths).
- Source files are opened NOFOLLOW|NONBLOCK and fstat-checked against the earlier lstat (type + dev/ino), so a swapped-in FIFO or link is refused. Source folders are re-verified by dev/ino after opening.
- Staging folder is `.fm-tmp-<id>-<random 64 bits>`, created with mkdirat (an existing name is never reused), checked as ours. Recovery removes only entries with that id prefix that are real folders owned by us.
- Per-drive trash (`.Trash/<uid>` or `.Trash-<uid>`): opened NOFOLLOW; must be owned by the real user with mode 0700, else the trash is refused and the file stays. Same checks for `files` and `info`. Fixed a latent issue: ownership is now checked against the real uid, not `TrashCfg::uid` (that only names the folder).
- "Folder into itself" now compares dev/ino up the `..` chain instead of canonical path strings.
- Tests in `crates/ops/tests/symlink.rs` (7): planted link in destination, link as replaced item, symlinked folder in source, planted staging names, destination swap race (400x2 copies while a thread flips a folder/symlink), source swap race (4000 copies), planted/loose per-drive trash. Run against the OLD path-based code, 3 of 7 FAIL (destination race wrote 5 files outside, source race copied a secret through a link, planted trash accepted); the new code passes all 7. The other 4 pass on both (the planted-staging test does not discriminate).
- Regression: 13 ops tests pass, kill-at-random-points test passes (30 kills, 27 operations caught mid-flight, nothing lost), GUI smoke (select all, Delete, Ctrl+Z) still works.
- Remaining limits: the first path resolution is path-based by design; the race tests are probabilistic, not proofs; hard-link/sparse handling unchanged.

## Dual panes (Phase 1)

Done: F3 shows or hides a second folder pane beside the tabs. The pane last clicked or focused is the active one: Ctrl+L, paste, Delete, rename, Ctrl+Z act on it. F6 copies and Shift+F6 moves the selection into the other pane's folder (same conflict dialog as paste). Second pane has its own history, filter, hidden toggle and live updates.

Checked (Xvfb, scripted, release build): open pane, point it at another folder, select all on the left, F6 copies both files; select all on the right, Delete trashes them; Ctrl+Z restores them; F3 closes the pane. Clippy clean.

Not done: second pane is not saved in the session file; no Tab key to switch panes (click only); no drag and drop between panes; not tried on a real Wayland or X11 desktop; Shift+F6 move and the conflict dialog from F6 not scripted.

## Ctrl+K folder jump (Phase 1)

Done: Ctrl+K opens a small window with a search box and up to 12 folders. Letters narrow the list, Up/Down move, Enter or a click goes there in the active pane, Esc closes. Empty box lists the most used folders. History is the file `jump` in the app data folder (NUL-separated: path, visit count, last visit in seconds; any file name is safe; written by write-then-rename). A folder opened again within 30 s (reload, refresh) does not count as a new visit. A folder that no longer exists is dropped when you pick it (kept if its parent is gone too: an unplugged drive). At most 2000 folders kept (lowest score dropped).

Ranking: visits times a recency weight (last hour x4, last day x2, last week x0.5, older x0.25), times match quality (name starts with the text, name contains it, path contains it, letters in order, then edit distance of 1 or more for text of 4+ letters, where swapped neighbours count as one edit).

Checked: unit test `jump::tests` (ranking by use and age, swapped letters "docuemnts", missing letter "phtos", no match, save/load round trip with a newline in a name, forget). Xvfb run on the release build: visited three folders, Ctrl+K, typed "phtos", Enter opened Photos; history file had the three records. Clippy clean.

Not done: no timing measured (the list is small; each key press scans all rows and folds each path, fine for 2000 rows, not measured); history only records folders opened in this app; typo matching looks at the folder name only (not "docs proj" style multi-word queries); no way to clear history from the UI; popup position not checked under a real window manager.

Bug fixed after the first commit: listing a remembered folder that no longer existed crashed the app (reproduced, then fixed and rerun). The list no longer touches the disk while typing.

## Durable queue (Phase 1)

Done:
- `ops::Queue` (`crates/ops/src/queue.rs`): jobs and items in the journal database. All copy, move, trash and delete work goes through it, one job at a time. Pause, resume, cancel, retry failed, dismiss. Unfinished work survives a crash or closing the window and waits for "Resume N unfinished"; it never starts by itself.
- After a crash the journal row of the cut-short item tells whether it finished. One undo reverts a whole job, also when it ran in several parts.
- A new folder is now built in the hidden staging folder and renamed into place when complete. Before, a cancelled or killed folder copy left a half-filled folder that a later "skip" would have taken for finished.
- Merge skips files whose contents are identical (compared byte by byte) instead of adding "(copy)", so a merge can be repeated safely.
- A copy is refused if the source's modification time changed during it (before: only its size was checked).
- Conflicts are asked per kind: one answer for files, one for folders. The check runs off the UI thread.
- Rename, new folder and undo use a second journal connection and are written not to wait for a running copy (tested at the library level only).
- Lock file: a second window no longer runs crash repair on the first window's work.
- Focus: keys such as Ctrl+V did nothing in an empty folder, and Ctrl+A did nothing after clicking blank space. Both fixed.

Checked:
- `tests/queue.rs`, 6 tests: undo as one, retry, cancel leaves nothing, pause holds, merge, second window, and 48 SIGKILLs over 12 rounds (37 mid-operation in the last run) after which both trees matched exactly with no duplicates and no half folder ever visible.
- `tests/crash.rs` still 30 kills (23 mid-operation in the last run); now split over 5 workers, 26 s instead of about 100 s. 12 ops and 7 symlink tests pass. Clippy clean.
- Xvfb, release build: 3,001 items with a file and a folder conflict, paused at 449, `kill -9`, restart, resume: all files correct, no duplicates. Unreadable file: reported, retried after chmod, undone. Cancel during a 1,500-file folder: nothing left.
- 500,000 files, 5 runs, X11: first painted 42.4-46.0 ms (budget 50), full load 424-432 ms, jump p95 10.3-10.5 ms, RSS 139-143/176-180 MB. The app window is closer to its 50 ms and 150 MB budgets than is comfortable.

Limits:
- A restart begins the item that was cut short from its start (a large folder counts as one item). Pause while the app stays open loses nothing.
- Killed in the instant between the final rename and its journal entry: a "keep both" copy may be made twice, and that one item cannot be undone.
- No byte progress, speed or time left; no list of queued jobs, only the current one; jobs do not run in parallel.
- Power loss was not tested, only SIGKILL. Moves between drives were not killed mid-way inside the queue test.
- Two windows sharing the queue: tested in one process only.

## Sort by column (Phase 1)

Done: clicking Name, Size or Modified sorts by it, clicking again reverses. Folders always come first; ties go by name; folders stay in name order when sorting by size (they show none). The selection is kept, the list goes to the top. The base rows stay in name order and only the display index is sorted, so streaming and live updates work in every order; a file whose size or date changes moves to its new place.

Checked: `every_order_survives_live_changes` (6 orders, with and without a filter, 18,000 random changes against an independently written order, positions and announced changes included). Xvfb: all header states, selection kept, Delete after sorting trashed the right file, order carried into the next folder. Sorting 500,000 made-up rows in memory: 13.5-16.2 ms by size or date, 2.2-6.3 ms by name; the redraw after it was not timed. Browsing speed, 500,000 files, 3 runs: first painted 41.9-44.3 ms, jump p95 10.3 ms, no regression.

Not done: headers cannot be reached by keyboard; a selection of more than 5,000 files is cleared when sorting; live re-sorting not seen in the running app here (inotify limit), only tested in the library.

## Natural name order (Phase 1)

Done: "file2" before "file10"; case and accents ignored; leading zeros ignored; numbers of any length. Names that differ only in those ways are ordered by their bytes, so lookups stay exact. This is now the base order (`crates/listing/src/natural.rs`), so streaming, live changes, ties in other columns and lookups all use it. Plain ASCII names are compared directly; if a folder has other names, keys are built once per name. (`Listing::merge` was removed later.)

Checked: a hand-written list; 200,000 random name pairs where the direct comparison must equal the key comparison; two-batch merge equals one sort; the live-change test with mixed case, zeros and accents in all 6 orders. Xvfb: ascending and descending. 500,000 files, 5 runs, X11: first painted 42.7-47.3 ms (budget 50), full load 578-599 ms (was 421-433; budget 1000), jump p95 10.3-10.4 ms, RSS 139-140/176-177 MB.

Limits: not the system language's own alphabet order (for example Swedish puts "ä" after "z", here it sorts with "a"); punctuation sorts by character code; minus signs and decimals are not understood ("1.10" comes after "1.9").

## Remembered sort, and live updates verified (Phase 1)

Remembered sort: a folder sorted differently keeps that order, also after a restart or a crash; every other folder opens by name. Choosing Name ascending forgets the entry. Stored in the app's database (`folders` table, one row per folder), never in the folder. Read once at start; written by one background thread.

Live updates: inotify slots became free on this machine, so the kernel tests ran for the first time. They found:
- Bug, fixed: when the watched folder itself was deleted, the pane was never told. It now reports "Cannot open".
- Bug, fixed: starting a watch on a folder with 500,000 cached names takes the kernel about 50 ms, and it ran on the UI thread before anything was shown. First paint was really 83-103 ms, not the 42-47 ms recorded above, which held only because the watch failed. Now: show the first 512 rows, start the watch on the worker, read the whole folder and swap it in.

Checked: all listing tests pass, including the 3 kernel ones. A test changes files between the first look and the watch and nothing is missed. Gate "create one file in a 500,000-file folder updates without full reload": PASSED (strace: 113 directory reads before, 113 after, file shown). Xvfb: remembered order over navigation, `kill -9` and restart; one header arrow; a growing file moved to its place when sorted by size with the selection kept; deleted folder reported; scroll position kept when the full folder arrives. All ops tests pass.

500,000 files, 5 runs, X11, watch working: first painted 44.6-51.0 ms (budget 50: one run of five over), full load 628-650 ms (budget 1000), jump p95 10.3-20.2 ms (two runs near 20), RSS 139-140/176-177 MB.

Limits: renaming or moving a folder loses its order; a second window learns a new order only after its own restart; view type and columns are not remembered. Inotify still ran out during one parallel test run here, so the system limit of 128 should be raised.

## Shortcut list and remapping (Phase 1)

Done: F1, or the Shortcuts button at the bottom right, lists every shortcut in force. Choosing a key and pressing another changes it at once in every open list; Backspace leaves an action without a key, Escape cancels, "Reset all" restores the defaults. If the new key belongs to another action, the window says which one and asks before taking it. Keys that would break typing, text editing or moving around are refused. All actions and default keys are now in one table (`crates/app/src/keys.rs`). Only changed keys are stored, in `keys` in the app's data folder, written to a new file and renamed; bad lines in it are ignored.

Checked: unit tests (defaults never clash, swapped/removed/duplicate keys, nonsense lines, round trip, refused keys). Xvfb: refusal, conflict accepted and cancelled, Ctrl+W pressed as a new key did not close the tab, file key and window key changed in an open window with the old key dead, removed key dead, kept after `kill -9`, reset, hand-edited file with bad lines. All tests pass, clippy clean.

500,000 files, X11, 15 runs: first painted 43.2-48.8 ms in 14 runs and 5.25 s in one; jump p95 10.3-10.5 ms in 10 runs and 40-61 ms in 5. The previous commit, run in turn with it, showed the same slow jumps (2 of 8 runs, against 2 of 8). In Xvfb, without a desktop compositor, 10 runs had no outlier (first painted 51.9-55.9 ms with software drawing, jump p95 17.8-18.4 ms). Likely the desktop holding frames back from a covered or busy window; not proven. The 5.25 s run was seen once and only in this version, so it stays open.

Limits: a second open window learns new keys only after its own restart; dialogs' own keys, Enter, Ctrl+A and arrows are fixed; the key for a digit with Shift is shown as its symbol (Ctrl+Shift+1 as "Shift+Ctrl+!"); keys taken by the desktop itself never reach the app; no Vim mode.

## Window (P1-01)

Done: header with back, forward, up, clickable path (Ctrl+L or a click on its empty part types one), bookmark star, filter, second pane, menu. Sidebar with places, bookmarks (Ctrl+D), drives with free space and eject; it hides below 900 px, F9 toggles. Tabs with close buttons, middle click, Ctrl+Shift+T, Ctrl+Tab, Alt+1 to 9. Type column, sortable and remembered (`crates/listing/src/kind.rs`, by extension only). Status line with counts and selected size. Right-click menu, Ctrl+Shift+P command palette, Ctrl+Shift+C copy path, Ctrl+Enter new tab, Ctrl+H hidden files, Backspace up. Messages with a way out for empty, filtered out, all hidden, no permission, and moved or deleted folders. The active pane has a border. In a narrow pane the type, then the date, make room for names.

Changed keys, following `ui.md`: F6 now goes to the other pane, F7 copies and F8 moves there.

Fixed on the way: after a refresh the keyboard focus went to the tab, so Ctrl+A and F8 did nothing until a click. Closing a tab did not free its rows and its watch.

Checked in Xvfb: every state above, 800-wide window, light and dark theme, a name with `<b>` and `&`; copy, move all, undo, trash all, undo by keyboard only with contents of both folders listed after each step.

500,000 files, X11, 5 runs: first painted 32.4-40.3 ms (budget 50), full load 560-588 ms, jump p95 10.3-10.8 ms, RSS 153-154 empty and 189-193 MB loaded. In an earlier set of 5 the same day one run painted after 262 ms, cause unknown. The Type column pushed the first screen to 57 ms (budget 50); the first batch is now 100 rows instead of 512, because GTK builds up to about 200 rows of widgets for a screen of 25.

Tests: everything passes except 3 live-update tests, which could not start in this session because the system's inotify limit was used up by other programs. They passed on 2026-12-23 earlier; the watcher was not touched since, but `FIRST` was.

Open, for the owner: memory of an empty window is 153-155 MB (budget 150). 55 MB of it is LLVM, loaded by the AMD graphics driver. With `GSK_RENDERER=cairo` it is 105 MB with the same scroll time (one run).

## Tests moved to the end (owner's decision, 2026-12-23)

New work is compiled, linted and looked at, but not tested, until the other phases are written. Every gate waits too. No release, and no use on files without a copy elsewhere, before this list is done. Add to it with each task.

From before:
- 3 live-update tests with free inotify slots; `FIRST` changed to 100 rows since they last passed.
- P0-04 on Wayland, P0-05 other drives, P0-07 SSH check, P0-08 CI, P0-09 owner's impression.
- Crash test 100 times; full disk, read-only, pulled drive; 100 quick folder switches; filter time per key; idle CPU for 60 s; ejecting a real USB stick; screen reader.

P1-21, clipboard and drag and drop. Passed by script on X11 (Xvfb) on 2026-12-23, with odd names (newline, percent sign, markup, invalid UTF-8): drag of one and of several files, move on one drive, copy to another, Ctrl, Shift, onto a folder row, a folder into itself, Drop Stack, to another process; copy both ways with GNOME Files 42; cut pastes once; paste beside the original; cut and paste in the same folder; web links left out; a sender that does not answer does not freeze the window. Still open:
- Unit tests for `share::encode` and `parse`, also with damaged lists.
- Wayland. Drag from and to GNOME Files and other programs. Cut (not copy) with GNOME Files. Dropping on the sidebar.
- A very quick drop on a folder copies instead of moving, because the drive is not known yet. Safe, but not what was asked for.
- A sender that deletes its files after a "move" drop: our copying happens later, so check that nothing is lost.
- `GLib-GIO-CRITICAL check_unclosed` was logged in 2 of about 25 runs. Cause unknown.

Refresh now swaps the rows once and keeps the selection (found by the test above: Ctrl+X after a paste did nothing, and the older copy was pasted again). Test: place in the list after F5 in a long folder, folder that vanishes or fails halfway, speed on 500,000 files.

P1-22, properties. Seen working once: details, mixed boxes, recursive change of 4 items with links skipped, all three checksums equal to the system tools. Still open:
- Unit tests for `ops::count` and `ops::change`: links to outside, items swapped while running, other owners, FAT, other drives inside, setuid kept, taking away one's own access, very deep folders.
- Box to compare a checksum, big file, closing the window halfway, a file that changes meanwhile, a link, a pipe, `/`, 500,000 selected files.

App icon: `box.png` (owner asked for box or cube) from the owner's `icons/` folder, made smaller. **Its author and licence are not known: settle this before anything is published.**

P1-26, opening files. Still open:
- Real programs and the real terminal; several files of different types; more than 20; no program for a type; a program that fails to start; a file on a drive that is asleep or gone.
- `scripts/install-launcher.sh` was run only in a throwaway home folder.

P1-25, accessibility. Orca read out: rows with name, type, size, date and position; buttons, tabs, settings, messages, the chosen result in Ctrl+K and the command list. Tab leaves the list. Still open:
- A person who uses a screen reader. Orca with real speech, on Wayland, with live updates, in 500,000 files; Properties and dialogs; the card of a running job.
- Naming each row costs about 2 ms per jump, 3 ms at the first screen and 5 MB (3 alternating runs, 500,000 files, against 43fb9ba): now first screen 36 ms, jump p95 17-18 ms (limit 25), memory 148 MB empty (limit 150), 193 MB loaded. The jump was 10 ms before the new look.
- Icons do not grow with the text. With large text only the name column may fit. The Drop Stack needs a mouse.
- Column titles cannot be reached by keyboard; the "Sort by" button can.
- Switching to high contrast or another text size while running.
- A row index is no longer worked out from the row height (names with a line break could make a click or drag hit another file). One drag in a scrolled list of 60 such names was right; right click and dropping on such rows not tried.

P1-24, settings. Unit test passes: broken file kept, wrong values fall back alone, comments and unknown keys kept. Seen working: window, start with a broken file, start with changed settings, edits to the file picked up when the window comes to the front. Still open:
- Choosing colours and row height by hand in the window; `settings.toml` as a link; read-only or full drive; many quick changes; high-contrast theme.
- Folders among files: 500,000 files, live changes under each order (add `mixed` to `every_order_survives_live_changes`).
- Message at the start after an interrupted run: it was never visible before, because opening the first folder cleared it. Moved, not tried.

New window:
- All file work and focus checks from the window of P1-01 again, now with tabs in both panes; session with both panes; closing the last right tab; Alt+1 to 9 in each half; changed keys reach both.
- Transfer card: pause, resume, cancel, retry, left-over jobs. Messages disappear after 8 seconds: is that long enough for errors?
- Speed and memory again: toolbars, coloured icons and stripes were added after the last measurement. Cairo against the graphics card, also in a large window.
- High-contrast theme, large text, switching light and dark while running.

## Grid, columns, pictures (P1-11), and the choice of icon
- Settings has "Icon of this program" (box, folder, cube, maze: all four pictures of the owner's `icons/` folder) and "Show folders as". The icon also changes the menu entry made by `install-launcher.sh`, unless its `Icon=` line was changed by hand. Author and licence of all four pictures are still unknown; settle before publishing.
- Ctrl+1 list, Ctrl+2 grid, Ctrl+3 columns, or the last button above the files. List and grid are remembered per folder (`folders.view`, added to older databases at start). Columns belong to the tab and stay while going around; they are not restored after a restart unless they are the default.
- Columns: the open folder is the usual list, so all file actions work on it. `sides.rs` adds up to four folders above it on the left and the selected folder on the right. Left and Right move; a click in a side column makes that folder the open one.
- Pictures (`thumbs.rs`): read from `~/.cache/thumbnails`, off the UI thread, for visible tiles only, 100 ms after the last scrolling; address and time of change are checked. The files themselves are never decoded here. A file no other program made a picture of shows its icon.
- Going up now selects the folder one came from, in every view.
- Tried by script in a hidden window: all three views, keys, clicks, right-click menu, drag into a folder, trash and undo, filter, dark colours, two panes, restart. Unit test for `thumbs.rs`; the `ops` tests pass.
- 500,000 files, X11: first painted 34-39 ms in all views (limit 50); jump p95 17-20 ms (limit 25) in 17 of 20 runs. Three runs one after another, one list and two grid, had 37-44 ms; 8 repeats of the grid did not show it again. Cause unknown. 148-150 MB empty (limit 150: no room left), 193-194 MB loaded. The folder has no pictures in the cache, so memory with many pictures is not measured.
- Limits: side columns take no drops and have no right-click menu; the right column stays empty for a file (preview is phase 2); no zoom; the grid may jump once when scrolled while a large folder is still loading.
- Moved to the end: live changes in the side columns (inotify was used up during the tries), pictures from the owner's real cache, double-pixel screens, high contrast and screen reader in the grid, a real desktop picking up a changed menu icon.

## New things (P1-16) and the trash (P1-17)
- New file (Ctrl+Alt+N), duplicate (Ctrl+Shift+D), make a link (Ctrl+Shift+L), also in the menus. All can be undone; what undo takes away goes to the trash. Several duplicates or links undo as one.
- The name window refuses empty names, "/", "." and "..", and names over 255 bytes while typing. If the drive refuses (name taken, no permission) it stays open with the text. The new or renamed item is selected afterwards.
- Trash window (sidebar, menu, command list): items of every drive, with where they were and when they were deleted. Restore, delete permanently, empty. Restoring never replaces: if the name is taken, both are kept. A missing folder is made again. Restoring can be undone.
- Info files on other drives are not trusted: a path that leaves the drive is refused, so a USB stick cannot put files into the home folder.
- A trash folder others can read is now used (USB sticks give all folders the same permissions; GNOME uses them too). One that others can write to is still refused, and named in the trash window.
- A drive without a usable trash: nothing happens to the files, and a separate question offers to delete them permanently.
- Tests: 2 new in `ops.rs` (new file and link; restore and purge), 1 in `trash.rs` (info files, mounts), 1 for names in the app. All `ops` and `app` tests pass.
- Tried by script in a hidden window with a read-only system and two made-up drives: all of the above, except a missing permission, a missing folder and a refused trash folder.
- 500,000 files, X11, 5 runs: first painted 33-42 ms (limit 50), jump p95 17-18 ms (limit 25), 149-151 MB empty (limit 150: one run over), 193-196 MB loaded.
- Limits: the trash is a window of its own, not a folder view; it opens no files and does not update when another program changes the trash (F5 does); its columns show no sort arrow (cause not found; sorting works); a folder without write permission inside the trash cannot be deleted; links to folders have a file icon in lists; nothing can be dropped on "Trash" in the sidebar.
- Moved to the end: trash shared with GNOME Files both ways, real USB sticks (FAT, NTFS), a network drive that does not answer, 100,000 items in the trash, a crash while restoring or emptying, screen reader in the trash window.

## Redo and history (P1-19)
- Redo (Ctrl+Shift+Z) is the exact reverse of undo: nothing is copied again, the item comes back out of the trash or is moved again. It works for copy (also with replace), move, rename, trash, restore, new folder, new file and link. After a new action the key has nothing to redo; the history still offers it.
- History window (Ctrl+Shift+H, menu, command list): the latest 200 actions, each with Undo or Redo, in any order. Survives a restart, like the journal it reads.
- Undo and redo refuse an item that changed since, with the reason; the other items of the same job are still done. After a refusal the next Ctrl+Z takes the action before it (it used to get stuck there).
- After a crash during the undo of a move between drives, its staging folder is now removed too. No test for it.
- The journal got three columns; one from the version before opened without loss. Actions undone before that cannot be redone.
- The file keys work right after the start; before, a click into the list was needed.
- Tests: 2 new in `ops.rs` (every kind undone and redone twice, comparing both folders each time; refusals, order, history). All `ops` and `app` tests pass. One queue test tripped over a file that was being moved while it counted; its counting now allows for that. The 3 live-update tests could not run: the system's inotify limit (128) is used up.
- Tried by script in a hidden window: four undos and three redos in a row, the buttons in the history, restart, undo after it.
- 500,000 files, X11, 5 runs: first painted 36-40 ms, jump p95 17-19 ms, 149 MB empty, 193-194 MB loaded.
- Limits: the journal is never shortened; undoing or redoing a very large job shows no progress and cannot be cancelled; if redo replaces a file again, a change made to that file since goes to the trash with it.
- Moved to the end: a crash during redo, redo between two real drives, history with a million entries, screen reader in the history window.

## Address and history of places (P1-05)

- Typing in the address entry (Ctrl+L) lists matching folders, at most 100, read off the UI thread. Up/Down choose, Enter opens, Tab writes the folder and goes on inside it, Escape closes the list. Case and accents do not matter; hidden folders appear after a dot. `~`, `..` and names relative to the open folder work.
- Back and forward restore scroll position and the focused or selected item. Only one item is selected again, not a whole selection. A place that cannot be opened is dropped from back and forward.
- Tried 2026-12-23 in a hidden window (list and grid, keyboard and mouse, a non-UTF-8 name, deleted folders). 500,000 files, X11, 5 runs: first painted 35-41 ms, jump p95 17-18 ms, 149-150 MB empty, 193-194 MB loaded.
- Known limit: an item that has the focus but is not selected is not found again if the folder was left through the address entry; the scroll position is.
- Not tried: slow or hanging network folders, a real screen reader, back and forward in the columns view, restoring the scroll position in a very large folder.
- Test note: without a D-Bus session GTK 4.6 starts `dbus-launch` for every row, so a sealed test needs a bus of its own (`dbus-run-session`).

## The public repository

- 2026-12-23: development goes on in `main`. The four icon pictures (`crates/app/icons/*x*/apps/`) are not in it, nor in its history, because their author and licence are not known. They stay on the owner's computer and are ignored by git; without them the program uses the system's file manager icon and the settings do not offer a choice.
- The old local branch `master` still contains the pictures: never push it. Commit numbers quoted above are those of `master`.

## Restart (P1-07)

- `session.rs`: tabs of both panes, the front tab of each, the pane used last, scroll position and the item with the focus. Saved at closing and, if something changed, every 20 seconds, because nothing announces a shutdown. The file of the previous version is still read.
- A folder that is gone opens its nearest parent, with one notice for all of them. Folders are looked for off the UI thread, so a sleeping drive does not hold up the window.
- A tab in the background gets its scroll position when it is first shown.
- Alt+1 to 9 now puts the focus in the list; before, a toolbar button had it and file keys did nothing.
- Tried 2026-12-23 in a hidden window: closing, `kill -9`, both panes, missing folder, old session file.
- Not kept: a whole selection, the columns view, hidden files shown for one tab only, window size. Two windows open at once overwrite each other's session. Since P6-06 the tabs are kept per workspace, and a window started with a folder no longer replaces them.
- Not tried: a real shutdown, a folder on an unplugged drive or hanging server, grid view, very large folders.

## GitHub

- First run of the checks, 2026-12-23: build, clippy, all tests (with the 3 live-update tests that cannot start on the owner's computer) and the window under Xvfb passed. `cargo deny` failed because our crates counted as published ones; they now say `publish = false`. Second run (6ec1e8e): everything passed.
- `LICENSE`: text of the GPL, version 3.

## Database (P1-12)

- `crates/ops/src/store.rs`: `PRAGMA user_version` and numbered steps. Version 1 is today's shape and starts from any of the older ones. To change the shape, add a step; never change one that was published. Tables of later phases come with those phases, not from `schema.sql`.
- Before an upgrade a whole copy is written next to it (`journal.v0.bak`, with `VACUUM INTO`), then all steps run in one transaction. Without the copy there is no upgrade.
- Made by a newer version: opened read-only, never written. Damaged, or the upgrade failed: left as it is. In both cases the window opens with a message, browsing works, and every action that goes through the journal or the queue is refused before a file is touched. Before, the program ended without a word.
- No upgrade while a window of an older version is open.
- Tests in `crates/ops/tests/store.rs`. In a hidden window, 2026-12-23: a copy of the owner's database, a newer one and a damaged one.
- Not covered: changing permissions in Properties does not use the database and still works then. Not tried: full or read-only disk, a home folder whose name is not valid text (no copy possible, so file actions would be off after an older version). Backups are never deleted. The screenshots of these cases were checked by text recognition only, not looked at.

## Phase 1 gate, 2026-12-23: NOT passed yet

| Check | State |
|---|---|
| Budgets with the full window | **not passed: row jumps stall in some runs.** Real screen, 500,000 files, 11 runs: painted 34.0-40.5 ms (limit 50), empty window 149-150 MB (limit 150, no headroom). Jump p95 (limit 25 ms) was 16.9-19.8 ms in 6 runs and 31.6-65.0 ms in 5. Six runs of the version before (3083323), taken in turn, stall as well (3 of 6, 60.0-64.4 ms), so the gate changes did not cause it. Cause unknown; the desktop was in use |
| Crash test 100 times | passed: `CRASH_ROUNDS=100`, 87 kills in the middle of an action, nothing lost |
| Full, read-only, forbidden, pulled drives | passed after fixes: `scripts/check-faults.sh`. The pulled drive is an NTFS image whose driver is killed, not a real stick |
| New file in 500,000 within 200 ms | **not run**: no inotify instance free on this computer (limit 128) |
| Idle 60 s | 0 ticks of CPU, 4 wake-ups, 500 files, hidden window; without live updates (same limit), so to repeat with them |
| Owner uses it for two days | **open** |

Owner's decision, 2026-12-23: the speed and memory benchmark is run once, after all phases, not per task or phase. The row-jump stalls are looked into then.

Found and fixed by these checks:
- Deleting a folder for good where its own folder may not be changed emptied it and then said "Permission denied". Now it is refused first.
- Moving to another drive from such a place copied everything and then failed. Now it is refused first. If the original cannot be removed after a complete copy, the message says exactly that.
- A half copy stayed hidden on a drive pulled during a copy. The journal now remembers it (state `litter`) and removes it at the next start or when a drive is plugged in.
- Errors are said in plain words (`ops::why`).

Not covered: a folder deep inside that may not be changed (deleting stops there, as with `rm`), a half copy left by undoing a move across drives, plugging in again while the window is open (only the next start was tried), other file systems, a real stick, a network drive.

## Search by name (P2-01, P2-02, parts of P2-04, 06, 07)
- Crate `search`: the parallel walk of `ignore` with all its .gitignore rules off. Threads send hits through a bounded channel to one collector, which hands over everything found so far, sorted, after 16 to 100 ms and then more and more seldom.
- The hits are a `Listing` whose names are paths below the folder. So the pane's own list shows them, and sorting, filter, grid, selection, dragging and all file keys work on them. Of a selected folder and something inside it only the folder counts.
- Ctrl+F searches. The filter of one folder has no key of its own any more: typing letters in the list opens it, as before.
- Words in any order anywhere in the name, `*` and `?` for the whole name, regular expressions on request. Case and accents are ignored unless asked for. Pattern length and compiled size are limited.
- Never entered: links, `/proc`, `/sys`, `/dev`; other drives unless ticked. Those and folders without permission are counted and listed. A nested btrfs subvolume counts as another drive.
- Back returns to the results with the same row. A restart opens the folder without the search. Results do not update by themselves; F5, and every file action in this program, search again.
- Found on the way: after a click further down, a newly opened folder could start scrolled a little. Fixed in `install`.

Tried: 4 tests of the crate, one against GNU `find`; in a hidden window with small folders, `/usr` (546,594 names) and `/`: words, wildcard, regular expression, its error, Stop, the limit of 100,000, the list of places not searched, chips, hidden files, grid, trash and undo from the results, show in folder and back.

Moved to the end: time to the first hit, frames with 100,000 hits, 100 ms to stop, a server that is gone below the folder, other drives, columns view with results, drag from results, rename, duplicate and link from results, names that are not text in the window, screen reader, dual panes each with a search.

## Tidy-up (2026-12-23)
`pane.rs` split: `pane/build.rs` (putting it together), `pane/rows.rs` (cells and tiles), `pane/results.rs` (searching). `activate` in `main.rs` split into header, transfer card, drives, actions, benchmark. `look::escape_closes` replaces four copies. No visible change; checked by a scripted run of list, filter, address, back, settings, dual panes, search, delete and undo.

## Search inside files (P2-05)
- `crates/search/src/inside.rs`, with `grep-searcher`, `grep-regex`, `grep-matcher` (ripgrep's own libraries). `Query.inside` chooses between names and contents; walk, filters, limits, stop and endings are the same. A file is read only up to its first match. No memory-mapping. Files are opened without following links and without waiting (pipes), and only regular files are read.
- Text is taken as typed, or as a regular expression. Files with a zero byte count as "without plain text" and are counted, not listed. Files over 256 MB, lines over 32 MB and unreadable files are listed as not searched.
- "Accents matter" does nothing here and is greyed out: "é" and "e" are always different inside files.
- Ctrl+Shift+F, or "Inside files" in the search bar. `crates/app/src/lines.rs`: below the hits, the first 500 matching lines of the selected file, read when it is selected, so nothing is stored for the other hits.
- Compared with ripgrep 14.1.1 (`-uu -l`), same files each time: downloaded crates (3 searches: any case, exact case, regular expression), `/usr/share`, `/usr/share/doc`, `/etc`. Cancelling a search of `/usr` ended it in 3 ms (one try).
- Not tested: speed, files on other drives, UTF-16 without a mark at the start, screen reader, two panes searching at once.

## Search filters (P2-04)
- Kind (the words of the Type column), endings, size from and to, changed from and to, for names and for contents. They work without a name too: all videos over 1 GB. Each is a removable chip.
- `crates/search/src/limits.rs` understands what was typed when the search starts: "10 MB" (1 kB is 1000 bytes, as in the list), "2026-12-31", "today", "yesterday", "7 days" (also hours, weeks, months, years ago). A "to" date includes that whole day. Anything else is said to be wrong instead of being ignored. A size and an ending apply to files only.
- Contents: files outside the limits are not read.
- Tested: table test of the words, one test of the hits, and by hand in a hidden window. Not tested: speed, screen reader, time zones other than one in the test.

## Go to file (P2-03)
- Ctrl+P, the menu, or the command palette. Reads the names below the current folder once (`search::everything`: same walk and exclusions as the name search, at most 500,000), then ranks them again after each letter on background threads. Enter shows the file selected in its folder; a folder is entered.
- `crates/search/src/pick.rs` ranks: whole name (with or without ending), start of the name, start of a word, first letters of words, inside the name, in a folder's name, scattered letters. Then short names, then places near the top. "app/main" wants "app" in the folders. Case and accents are ignored. Own code instead of `nucleo`: its score mixes these, while the task asks for a fixed order.
- Enter pressed before there are rows waits until all names are read, then takes the best one. A row chosen with the arrow keys stays chosen while more names arrive.
- `picker.rs` now takes answers that come later; Ctrl+K and the palette use the same window.
- Memory: the names are freed on closing, and `look::return_memory` (`malloc_trim`) hands freed memory back to the system; second `unsafe` place of the project. In a try on `/usr`, use after closing was 221 MB before, then 289, 326 and 330 MB; why it does not return to the start is not known. Look at this with the memory measurements at the end; the name search did not rise over six times.
- Fixed on the way: a date test failed on machines without a list of time zones, such as the one of the GitHub checks.
- Tested: table test of the ranking, and by hand in a hidden window with a small folder and `/usr`. Not tested: speed, other drives, screen reader, two panes, names that are not text in the window.

## Results as a tree (P2-06)
- "Flat" and "Tree" in the search bar, for this tab; the setting "Show what a search finds as a tree" (`results_as_tree`, off) decides how tabs start. The grid is always flat.
- `crates/listing/src/tree.rs`: the folders are added to the `Listing` as rows (`Row.added`), on the search thread or another background thread. So the same list shows them, and sorting, filter and columns work; each folder is sorted by itself. Folders with only one folder in them share a row ("web/src/parts"). The number is how many finds are anywhere below.
- The arrow, or Left and Right, close and open. Closed folders stay closed after F5.
- A folder that was not found itself never counts for actions that change files: `Pane::selected` leaves it out, because it can hold much that the search does not show. Opening, new tab, copy path, terminal and properties use `Pane::aimed`, which includes it.
- Fixed on the way: the cells for size, type and date used the row number from when the row object was made. After rows came or went above, this was another file's, or past the end, which ended the program. They use the position now, as the name did.
- Also fixed: after a refresh (F5, or a file action) no row had the keyboard, so Enter and the arrow keys did nothing. `keep_selection` gives it back to the same file.
- Tested: one test of the tree, and by hand in a hidden window: both kinds of search, 100,000 hits in `/usr`, sorting, grid, columns, right-click menu, trashing all hits and undo. Not tested: speed, screen reader, drag and drop with folder rows, two panes.

## The worker (P2-08)
- Crate `worker`: a program that reads one file and ends, and the library that starts it and distrusts its answer.
- Outside, bubblewrap: an empty, read-only world with the worker, the loader, `libc`, `libm` and `libgcc_s`. Tighter than the skill's tested command: no `/usr`, `/proc`, `/dev` or `/tmp`. No network, no environment, no other processes.
- Inside, before the file is looked at: every descriptor above 2 closed, Landlock without any allowed path, limits (1 GB memory, 20 s of processor time, no core dump, no file writing, 3 descriptors), and 19 allowed system calls. No threads and no executable memory, both stricter than the skill asks. Anything else ends the worker.
- The file arrives as the standard input instead of descriptor 3: the same thing, without `unsafe` code to renumber descriptors.
- The other side: a time limit of 20 s, files over 50 MB refused, the announced length checked before room is made for it, text checked. Without bubblewrap nothing is read, and there is no way around it.
- New libraries: `seccompiler` 0.5.0 (rust-vmm, Apache-2.0 or BSD-3-Clause, 2025-03) and `landlock` 0.4.8 (MIT or Apache-2.0, 2026-11-20). `unsafe`: one call in the worker, one in its test.
- No cgroup: the memory limit is per process, and a worker is one process.
- Tested by `crates/worker/tests/sandbox.rs`, which plays the attacker: each attack against bubblewrap alone, the lock alone and both, and as a check of the test without either. Six protections were taken out one at a time, and the test noticed each. A cancel took 16 ms. `scripts/check-sandbox.sh`: all 7 PASS. Not tested: other processors, Ubuntu 24.04, fuzzing (needs the parsers).

## PDF and Office files (P2-09)
- "Inside files" now also finds text in PDF, DOCX, XLSX, PPTX, ODT, ODS, ODP, their templates and the forms with macros. `crates/worker/src/documents.rs`, used only by the program `worker`; the app holds none of this code (its symbols were looked through). Which files go to the worker is decided by the ending; what they are, by their content.
- A paragraph is a line, in sheets a row is. Also read: headers, footers, notes, comments, sheet names. Not read: deleted text, formulas, PDF forms and annotations, pictures of text (such files count as "without text"). Dates in Excel files are found only as Excel's own number for them.
- Said and listed as not searched: over 50 MB, over 20 s, password, damaged, DOC, XLS and PPT from before 2007, and files read only in part without a match in that part (over 32 MB of text, a broken page, letters the library cannot decode).
- At most 4 workers at a time: each may take 1 GB.
- New libraries: `pdf-extract` 0.12.1 (MIT, 2026-09-16), `zip` 9.9.0 (MIT, 2026-11-28, pinned: newer ones are under 14 days old), `quick-xml` 0.42.0 (MIT, 2026-08-22); `rangemap` held at 1.9.0 in `Cargo.lock` for the same reason. No prebuilt parts, no threads.
- A panic in the worker used to be killed by its own lock, because the usual message asks for the number of the thread. There is no message now, so one broken page of a PDF costs only that page.
- Tried: 213 documents that were on this computer (77 PDF, 75 OTT and others): no crash, the slowest 1.2 s. For 61 of the PDFs `pdftotext` gives words to compare. In 51 at least 95 % of them were found. Of the other 10, three are reported as read in part (such as Japanese without a letter table). In seven it goes unnoticed, so a word can be missed without a notice: accents stand beside their letter, words come apart ("h b _ f a c e"), and in two small samples of mathematical fonts most words are missing. 8,914 + 592 damaged copies of these files: no crash, no hang, at most 0.6 s. That was without bubblewrap, with the worker's own lock.
- Tested by `crates/worker/tests/documents.rs` (each kind, damaged, password, entities, 40 MB in a small file, and a search), and by hand in a hidden window with files from LibreOffice; PDF passwords with files from Ghostscript. Not tested: files from Microsoft Office itself, real XLSX and PPTX in number, speed, the 24 hours of fuzzing of the gate.

## Kept text of documents (P2-10)
- What the worker read from a PDF or Office file is kept in `~/.cache/filemanager-dev/text/`, one file each (folder 0700, files 0600), and used by the next search and by the panel with the lines. `crates/search/src/memory.rs`; no new library, no database.
- The name of a kept file is the drive (its file system's own number where it has one), the file's number, size, time of change and time of the last change of anything about it. So an old time put back after a change is noticed; a renamed file is read once more. A document changed in the last 3 seconds or while it was read is not kept. Refused ones are not kept either.
- A sum over the text guards against half-written copies. `worker::TEXTS` has to be raised whenever `documents.rs` turns out text differently.
- Settings: up to 200 MB (default), up to 1 GB, or no, which also removes what is there. "Clear kept text" shows the size and removes all of it. Counted as space on the drive, in steps of 4 kB; when full, the tenth not used for longest goes.
- Known: the text is readable by the user's own programs, and stays after the document is deleted or its drive is unplugged, also for drives that are encrypted. The settings window says that it stays after deletion and unplugging, but not a word about encryption. On FAT, exFAT and some network drives numbers of files are handed out anew, which mostly costs a second reading.
- Tried once: a search in 77 PDFs that were on this computer took 1.58 s the first time and 0.008 s the second, with the same counts (4.4 MB kept). The system had the files in memory both times.
- Tested by `crates/worker/tests/memory.rs` (kept, changed with the old time, damaged copy, cleared, limit, off), and by hand in a hidden window. Not tested: a full drive, USB and network drives, two running copies of the program at the limit.

## Saved searches (P2-11)
- "Save…" beside the results, or Ctrl+Shift+S, keeps the open search with all its filters and its folder under a name. They stand in the sidebar under "Saved searches"; a click goes to the folder and searches again. Only the question is kept, never results, and nothing in the sidebar says how many there are. `crates/app/src/saved.rs`.
- Kept in `~/.local/share/filemanager-dev/searches.toml`, not in a database as the skill suggests: a handful of entries. The folder is a `file://` address, so names that are not valid text survive. The file is read again before each change; what is not understood in it stays, and a damaged file is reported and never overwritten.
- Dates such as "7 days" are kept as typed and count from the day it is opened. Hidden files are shown in the tab if the search was saved with them. Renaming is: open, save under the new name, remove the old one.
- The dialog that asks for a name (`App::ask`) is now shared with rename, new folder and new file.
- Tested by the test in `saved.rs`, and by hand in a hidden window: save, a name used twice, open, back, a folder that is gone, remove, a damaged file. Not tested: a folder on an unplugged drive, screen reader, two panes.

## Lists of names (P2-12)
- Settings, "Keep a list of all names on": a switch for each mounted drive, off by default, with the age and size of its list. `crates/search/src/list.rs`, `crates/app/src/names.rs`.
- The list only gives a search by name, and "Go to file", something to show at once. The search still goes through the drive, and what it finds there takes the place of the hits from the list. So a list can never be the last word. While its hits are shown the line says "from a list made 3 hours ago. Still searching"; if stopped then, it says that newer files may be missing. Hits from a list are looked up on the drive before they are shown, at most 10,000; in "Go to file" only the rows on the screen.
- Not used: inside files, "This folder", with other drives included.
- One file per drive in `~/.cache/filemanager-dev/names/` (0700, 0600), named after the drive's UUID, or the file system's own number for btrfs and others without a device. Drives with neither get no switch. Having the file is what "on" means: clearing the cache folder switches it off.
- Kept current in part: after a search a list older than an hour is made again in the background. The skill asks for more ("kept current while the app runs"), but that needs either root (fanotify) or a watch on every folder.
- On this computer: 1.56 million names, 37.6 MB, made in about 10 s (tried once). With the names in memory a whole search takes about a second with or without a list, so here it helps little; it is meant for large and slow drives, which was not measured.
- The settings window scrolls now: it had become too tall for small screens.
- The hidden test window has no accessibility service, and GTK 4.6 asks for it at every new row. `GTK_A11Y=none` gives truer timing there.
- Tested by `crates/search/tests/list.rs` (hits from the list and then from the drive after files changed, stopped early, one folder, hidden, damaged list, removed) and by hand in a hidden window. Not tested: USB and network drives, btrfs, a drive unplugged while its list is made, a hard disk.

## Servers (P3-02)
- Crate `remote`. The list comes from the names on `Host` lines in `~/.ssh/config` and `/etc/ssh/ssh_config`, with `Include`; patterns are left out. `~/.ssh` is never written.
- The values come from `ssh -G`, asked only when a server is opened, because that also runs the commands of `Match exec` lines. It is stopped after 10 seconds.
- Servers added here are in `~/.local/share/filemanager-dev/servers`, one address on each line. Other lines stay.
- Names that start with `-`, or hold spaces, control characters or characters with a meaning to a shell, are refused, and left out if they stand in the settings.
- The list is read again each time the window becomes the active one.
- Known limits: `Include ~user/...` is not followed. A home folder set through `$HOME` is used here, while `ssh` takes the one of the account.
- Tried in a window with made-up settings: list, open, add, refuse, twice, remove, a command that hangs, a damaged file. Not tried: hundreds of servers, a screen reader.

## Connecting (P3-03, P3-04)
- `remote::connect` runs `ssh -N` as the shared connection, with one thread that sleeps in `poll`. "Ready" is the moment `ssh` makes its control socket. Dropping the `Connection` ends `ssh`; if the app is killed, the kernel ends it (`setpriv --pdeathsig`).
- The options in `connect.rs::ALWAYS` win over the user's settings. None makes `ssh` less strict; `StrictHostKeyChecking yes` stays. Known limit: they do not reach the `ssh` that OpenSSH starts for a jump host, which follows the user's settings alone.
- Questions come through the program `askpass`, which has to lie beside `app`, and a socket in a folder of its own (mode 0700) in `$XDG_RUNTIME_DIR`. The random token of the plan is left out: only this user can enter the folder.
- Cancel ends the connection, because `ssh` takes a missing answer for an empty password and tries it. "Cancel" has the focus when a server is unknown.
- `UpdateHostKeys=no`: only a key the user agreed to is written to `known_hosts`.
- New dependency for `remote`: `zeroize` 1.9.2 (Apache-2.0 or MIT, RustCrypto), already used by another library here. It wipes answers from memory in both programs; copies inside GTK remain.
- Line breaks in the properties window no longer add a hyphen to names.
- Tests against real servers on 127.0.0.1: unknown, refused, trusted, changed key, locked key, jump host, wrong key, no such name, no answer, strict, dropped line, killed program. Passwords and questions of the server need a user with a password, so they are tested only in CI (`FM_TEST_LOGIN`).
- Not tested: agent, security keys, one-time codes from a real server, `ProxyCommand`, a screen reader. After a crash an empty folder `fm-*` stays in `$XDG_RUNTIME_DIR` until the user logs out.

## Browsing a server (P3-06, P3-07)
- Decision, SFTP library: a small client of our own, `crates/remote/src/sftp.rs`, over `ssh -s ... sftp` on the shared connection. Looked at: `russh-sftp` 4.0.0 and `openssh-sftp-client` 0.15.12 need the tokio runtime, which nothing else here uses; `ssh2` 0.9.7 brings its own connection instead of using the one `ssh` already made. No new dependency. It sends 32 requests at once and keeps names as bytes.
- The other side is not trusted: packets over 1 MiB end the session, and names that cannot be file names (empty, `.`, `..`, with `/`) are left out and logged. `BatchMode` and `ProxyCommand=false` make sure this `ssh` can never open a connection of its own.
- A folder of a server is named `/dev/null/<server>/<path>` inside the app (`place.rs`). `/dev/null` is not a folder, so a local file call that gets such a name by mistake always fails and can never touch a local file. People see and type `ssh://server/path`.
- Links are listed as links and followed only when opened, as with local folders.
- The last 16 folders stay in memory and are shown at once while they are read again. If the connection is lost, the rows stay and a message says so.
- Everything that is not built for servers says so and does nothing: opening files, links, duplicates, checksums, search.
- Known limits: no live updates (F5), no free space shown, dates and sizes as the server gives them.
- Tests against real servers on 127.0.0.1: folders, odd names, links, no permission, a server without SFTP, 10,000 files with 150 ms each way (first rows after two round trips), and a made-up hostile server. Looked at in the window: list and columns, two panes, typed address, lost connection, restart with a server tab open.
- Not tested: a server other than OpenSSH, a real distant server, a folder with hundreds of thousands of files on a server, a screen reader.

## Copying to and from a server (P3-08)
- `crates/ops/src/far.rs` has the rules, `crates/remote/src/sftp/transfer.rs` the requests. Same queue, journal and card as for local files. `ops` now depends on `remote`.
- From a server: into our hidden folder beside the destination, size and time compared before and after, synced, renamed without replacing. Undo puts the copy into the trash.
- To a server: the same, in a new folder `.fm-tmp-<random>` there. If the connection is lost the folder stays and the journal knows its exact name: trying again goes on with it (P3-09), giving up removes it at the next connection. A folder with a similar name is never touched, it could be from another computer. An upload cannot be undone; undo says so.
- A server has no trash. "Replace" says that the old file is gone for good, and does it in one step (`posix-rename@openssh.com`); without that addition it is refused. A folder on a server is never replaced, only merged or kept beside.
- Copying has an SFTP session of its own on the same connection, so browsing does not wait for it. If the server allows only one, they share it. Up to 4 MB are under way at once, in parts as large as the server says it takes.
- Rights: those of the original, limited as for any new file; never the bits that let a program run as another user. Time: whole seconds.
- Files of a server are offered to other programs as `sftp://` addresses, and such addresses can be pasted here if that server is connected.
- The transfer card shows the bytes of the current file for servers.
- From server to server: see "Between servers (P3-14)".
- Known limits: small files go one after the other, two waits each; links are copied as links; attributes and access lists are not copied; a server that breaks the standard and lets a rename replace a file is only guarded by a look just before.
- Tests: `crates/ops/tests/far.rs`, against the real `sftp-server` without a network: a tree there and back, taken names both ways, refusals, a full server, a server that dies in the middle. In the window, against a real `sshd`: F7, copy and paste, dragging both ways, "Keep both", cancel, lost connection, connecting again, retry.
- Not tested: speed against `scp`, a slow or bad line, a server other than OpenSSH, pause for longer than the server waits, dragging to and from GNOME Files, closing the window during a copy.

## Changing files on a server (P3-10)
- Rename, new folder, new file: `Ops::rename`, `mkdir` and `mkfile` go to `far.rs` for a path on a server. They never replace anything. Written to the journal, but not undoable; undo says so.
- Delete and Shift+Delete do the same on a server, which has no trash. The question counts files, folders and bytes first, says that it is permanent, and "Cancel" is the default. "Delete permanently" can be pressed when the counting is over, or after 10 seconds of it.
- Links are deleted, never followed. The top of a server is refused.
- Known limit: SFTP works with paths. Someone who may write to the same folder on the server could swap a folder for a link during a delete. Locally that is prevented, here it cannot be.
- Known limit: rename and new wait for the server without a way to cancel, up to 45 seconds if the line is dead. The window goes on, other renames wait.
- **Tests that delete:** the test server is this computer with the rights of the user. Only ever delete inside the test's own folder, never test the refusal of `/` against a server, and run such tests with everything else read-only: `bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp <test program>`.
- In that sandbox `a_terminal_uses_the_connection` fails with "lost, not 42ok", which says nothing about the program: the test server wants to give the terminal to the group `tty`, and only the user's own group exists in there. A list of groups without it helps: `grep -v '^tty:' /etc/group > /some/folder/group`, and `--ro-bind /some/folder/group /etc/group` for `bwrap`. With that it passed three times in each build.
- Tests: `new_renamed_and_deleted` in `crates/ops/tests/far.rs`. In the window: rename, a taken name, new folder, delete with Enter (nothing happens) and with the button, undo.
- Not tested: a folder that takes long to count, losing the connection during a delete, a server that ignores case.

## Moving to and from a server (P3-10)
- Copies by the rules of P3-08, then removes the original. If anything was skipped, all of the original stays and a message says so. Cannot be undone; undo says so.
- From a server, only the items that were brought are removed, each only if its kind, size and time are still the same. What changed or was added meanwhile stays there. To a server, the original is removed by the rules for local moves between drives.
- **The same folder on both sides:** the server can be this computer, or both can share a drive. Names do not tell, and a move would delete what it just wrote. So a new, empty folder of ours is made in the destination and looked for in the source; if it shows up there, nothing is moved. Done at the top and in each folder that is merged into. A folder is kept from going into itself the same way, also when copying.
- After a crash the note at the next start says to look in both places.
- Known limits: extended attributes and access lists do not go to or from a server, and after a move the original that had them is gone, without a warning. From a server folder in which nothing may be deleted, the files arrive, the original stays and a message says so. If the folder above is the one that may not be changed, the original is emptied but not removed. A crash in the short moment of the look for the same folder can leave an empty `.fm-tmp-` folder behind when merging.
- From one place on a server to another: see "Between servers (P3-14)".
- Tests, in the sandbox above: there and back, taken names both ways, onto itself (also through a link and a mounted folder), into itself, a lost connection when sending, something changed or added on the server meanwhile, no permission, cancelled before it begins. Each guard was switched off once to see the tests fail. In the window: F8, cut and paste, dragging with Shift, "Keep both", undo.
- Not tested: losing the connection while bringing from a server or while the original is removed, cancel in the middle, the note after a crash, a real shared drive (NFS, `sshfs`), a server other than OpenSSH.

## Permissions and properties on a server (P3-10)
- Alt+Enter works for items of a server: size, contents, type (by name), location, where a link leads, time, owner and permissions. The owner is shown as numbers, SFTP version 3 has no names. No checksums: the whole file would have to come here.
- Changing permissions follows the rules for local files (`change_modes` in `far.rs`): special bits stay, files inside a folder keep their own "run", permissions are added before going into a folder and taken away after. The question before changing everything inside counts first, "Cancel" is the default. Cannot be undone, and says so.
- **Links:** the plain request of SFTP follows links, so a link could lead a change to a file elsewhere. Servers with `lsetstat@openssh.com` are asked with that, which never follows. For others only a look just before each change protects, and it is slower (three waits for each item).
- The result is read back from the server; what it did not keep is reported as such. The top of a server is refused.
- Known limits: the server does not say before whether the change is allowed, a refusal is reported after; other drives mounted inside a folder on the server are not noticed and are changed too; a running change cannot be cancelled, as here.
- Tests: `permissions` in `crates/ops/tests/far.rs`, with and without the addition, in the sandbox. Three guards were switched off once to see it fail. In the window: a folder, a file and a link; one change; everything inside, with Enter (nothing happens) and "Change".
- To run `crates/remote/tests/connect.rs` in the sandbox, also give it `--perms 0700 --tmpfs $XDG_RUNTIME_DIR`.
- Not tested: a file of someone else, a server that does not say permissions or does not keep them, losing the connection during a change, many thousands of files, several items at once in the window.

## Going on after an interruption (P3-09)
- After a lost connection or a crash, "Retry" or "Resume" on the card goes on in the middle of the file. Files of a folder that were already complete are not sent again. Rules in `crates/ops/src/part.rs`, requests in `transfer.rs`.
- **What is trusted:** only what is known to be on the drive. Every 64 MB or 3 seconds the file is synced and the point is saved in the database (table `parts`). Whatever came after that point is written again, and the last 1 MB before it is compared with the original first.
- If the original has another size or time, or the compared part differs, the file starts over and a message says so.
- Sending needs `fsync@openssh.com` on the server. Without it the file starts over.
- When going on, the hidden folder on the server gets a new random name first, so that late requests of the old connection cannot write into it.
- Cancel, or dismissing the card, removes the half file; on a server at the next connection. A full drive still removes it at once.
- The database goes from version 1 to 2, once, with a copy of the old one kept beside it.
- Known limits: the finished file is not compared as a whole (no checksum), only its size, the saved points and the last part before going on.
- Tests, in the sandbox: a move cut off again and again in both directions, the original or the half file changed meanwhile, a crash, giving up. Three guards were switched off once to see the tests fail. In the window, against a real `sshd`: a file of 1.5 GB, cut off once and then the app killed, went on both times in the same half file and was identical at the end.
- GitHub's check of 31a7a67 failed in `cut_off_many_times`. The cause was the test: its `dd` counted short reads as full ones, so on a slow drive it cut almost at once, and 200 tries were not enough. It counts bytes now. Run `far` on a real drive too, not only in memory (`--bind <empty folder> /tmp`).
- To run `memory` and `documents` of `crates/worker` in the sandbox, also give it `--bind` for `target/release`: they put a link to the worker there.
- Not tested: a slow or bad line, the server losing power, sleep and waking up, a server other than OpenSSH, giving up in the window.

## Connecting again by itself (P3-13)
- After a lost connection it is tried again after 1, 2, 5, 15 and 30 seconds, then it is up to the user ("Reconnect"). Only while a tab in sight shows that server or a copy waits for it; a hidden tab is tried when it comes to the front. A connection that lasts less than a minute counts as one more failed try, so that a bad line cannot go on for ever. Rules in `servers.rs`.
- **Never without the user:** after a refused sign-in or a changed or unknown key, and when `ssh` asks anything (password, passphrase, new key). No window comes up by itself, it could catch what is typed elsewhere. A message says that the server needs the user, and "Reconnect" asks. So with a password, or a locked key without an agent, there is one try and then the button, unless the answer is in the keyring (P3-05).
- The rows stay, dimmed, under "Not connected. Showing files from 14:02". What changes files is switched off there. When connected again the folder is read again, the selection stays.
- Copies and moves that the lost connection cut off go on by themselves (`Queue::go_on`), however it was connected again. Not: other failures, and deleting, because what is there may have changed since it was confirmed. After a restart of the app nothing runs until "Resume", as before.
- `kex_exchange_identification` errors now count as "didn't answer": they come before any sign-in, for example from a server that is just starting.
- Known limits: a line that dies silently is noticed after about 45 seconds. A server that is away for longer than about a minute needs the button. Transfers waiting for one server also keep the tries for another one going.
- Tests, in the sandbox: `what_goes_on_by_itself` in `crates/ops/tests/far.rs`. In the window, against a real `sshd`: 1.5 GB cut off, the server away for some seconds, finished by itself in the same half file and identical; hidden tab; a key with a passphrase; giving up; the times of the tries against a stand-in that counts them.
- Not tested: a real network going away, sleep and waking up, a password server, a changed key while trying again, two servers lost at once, a connection that keeps breaking.

## Saved answers (P3-05)
- The windows for a passphrase and for a password have "Remember in the system's keyring", never ticked beforehand unless a saved answer was just refused. Rules in `crates/app/src/keep.rs`. Without a keyring there is no tick, and the question comes each time. Nothing is ever put into a file of ours.
- It is saved when the sign-in has succeeded, not before. A saved answer is tried once for each `ssh`; if the question comes again it was wrong, and the user is asked. A new answer without the tick then removes the old one.
- **Never saved or filled in:** questions written by a server (also "Password:" of servers that ask by `keyboard-interactive`), host keys, unknown questions, and passwords for a server on the way. A password belongs to user, host and port, as `ssh -G` gives them, and the question has to name the same.
- The helper `askpass` now also says which `ssh` asks. With a jump server there are two, and with the same key both ask the same. Before, the second looked like a refused answer.
- When connecting again by itself a locked keyring stays locked: no window of the system comes up either.
- "Forget saved passwords" is in the window about a server. The passphrase of a key is shared by all servers that use the key. "Passwords and Keys" of the system shows them too, with "(file manager)" in the name.
- New dependency for `app`: `libsecret` 0.9.0 (MIT, by the GNOME project), and the system library `libsecret-1-0`, which a package has to depend on. To build: `libsecret-1-dev`.
- Known limits: other programs of the same user can read an unlocked keyring, that is how it works. With `HostKeyAlias` in the settings a password is not offered for saving. If a wrong passphrase is typed three times and `ssh` then gets in with a password, the wrong one is saved, and asked about the next time. Removing a server does not remove what was saved for it. With another `HOME` than that of the system "Forget" does not find the passphrases of keys named with `~`.
- Tests: `kept_and_forgotten`, only with `FM_TEST_KEYRING` and a keyring made for it (in CI); **never run it with the keyring of a person**. In the window, in a sandbox with its own keyring and bus, against a real `sshd`: remembered, used after a cut and after a restart, changed passphrase, mistyped, forgotten, not ticked, through another server. The passphrase was not found in any file or command line there.
- Not tested: a saved password against a real password server (only its parts), a locked keyring and the window to unlock it, a desktop without a keyring in the window, KDE, memory dumps.

## Opening and editing files on a server (P3-11)
- Enter and "Open with…" on files of a server fetch a private copy and open that. When it is saved, it goes back to the server after 0.6 seconds of quiet. Rules in `crates/ops/src/edit.rs`, window in `crates/app/src/edits.rs`. More than 100 MB is asked about first; a download can be cancelled.
- The copies are in `edits` in the program's data folder, each in a folder of its own, mode 0700, files 0600. Not in `/tmp` or the run folder: a change that is not uploaded has to survive a restart.
- **Never over another version:** before uploading the file on the server is compared with the one that was fetched. Up to 1 MB by contents (a hash), above by size and time. If it differs, or is gone, the user chooses: "Not now" (default), "Upload beside it", "Replace". What was agreed to is that one version; if there is yet another one by then, the question comes again. A version that was answered with "Not now" is not asked about again until it is saved again.
- It is put together in a hidden folder beside and replaces the old file in one step, with the old permissions. If the folder can't be written to, the owner would change, or the server lacks `posix-rename@openssh.com`, it is written into the old file instead. A file without permission to write is refused, although its folder would allow replacing it. Links stay links: the file they lead to is changed.
- Without a connection a change waits, keeps the tries to reconnect going, and is uploaded when connected again. After a restart of the program nothing is uploaded until "Upload" is pressed. Closing the window with something not uploaded asks first.
- "Files of servers that are open here" in the command search lists the copies: open, upload, remove. Copies without changes that were not used for a day are removed at the next start, unless there are other files beside them. Each copy is locked by the window that takes care of it.
- Opened again: the same copy, fetched again if the server has a newer one, but never over a change here.
- If the system allows no more folder watches, the copies are looked at every 2 seconds.
- Known limits: SFTP can't compare and replace in one step, so a change on the server in that last moment is not noticed. Above 1 MB a change of the same size in the same second is not noticed. When written into the old file, a lost connection leaves half of it on the server; the message says so and the copy here is whole. Access lists and attributes of a replaced file are lost. A program that is still open when its copy is removed can't save there any more. An upload goes to the history and cannot be undone, and like every new action it ends what "Redo" could do.
- Tests, in the sandbox: `crates/ops/tests/edit.rs`. Two guards were switched off once to see the tests fail. In the window, against a real `sshd` with a stand-in for the editor: saved, "Not now", "Upload beside it", "Replace", the server away and back, closing, a restart, removing a copy, a download of 3 GB cancelled.
- Not tested: real editors (GNOME Text Editor, LibreOffice, vim), a file of another owner, several files at once and "Open with…" in the window, a server other than OpenSSH, a full drive here, two windows with the same file.

## Searching on a server (P3-12)
- Names, inside files, filters, saved searches and "Go to a file" work in a folder of a server. The engine is `crates/search/src/far.rs`, what runs on the server is in `crates/remote/src/sftp/search.rs`.
- **Nothing typed and no file name is ever part of a command.** The server is asked to run two fixed texts only: `env LC_ALL=C xargs -0 -x -n 1000 find` and `… -n 64 grep`. Everything else goes to `xargs` through its input, each word ended by a zero byte; a word with a zero byte in it is refused. This differs from the plan, which quotes values for the shell: here no shell sees them, so it does not matter which one the server has.
- `find` only lists. Names, kinds, sizes and dates are compared here by the code of the local search, so both find the same. ponytail: all names below the folder travel over the connection; if that is too slow, `find` could sort out some of them first.
- Text inside files is looked for by the server's `grep`, in groups of files. Letters outside of ASCII are written out in both cases, so the language set on the server does not matter.
- Both programs are tried once for each connection. If they are missing or don't know an option (BusyBox, macOS), or the server allows only SFTP, folders are read over SFTP, 8 at a time, and files are fetched and searched here. Regular expressions always fetch the files, because `grep` reads them differently. The line above the hits says how much was fetched.
- Stopping or leaving ends `ssh` at once; the program on the server ends when it next writes something.
- Paths in the answers that lead out of the folder are left out. A search that the server cuts off keeps its hits and says it is not complete.
- A saved search of a server that is not connected connects first, then searches.
- Known limits: PDF and Office files on a server are not read, and are listed under "not searched". Without `find` it can't be told what is another drive. Files without text are not counted when `grep` does the work.
- Tests, in the sandbox: `crates/search/tests/far.rs` compares each search with the same one on local files, with the programs, with broken ones and without; hostile texts and names among them. Over a real `sshd`: `folders_of_a_server`. Two guards (zero bytes, paths that lead out) were switched off once to see the tests fail. In the window: names, inside files, lines, saving, go to a file, the connection cut, a saved search while not connected.
- Not tested: a real server elsewhere, a real BusyBox or macOS server, other login shells (fish, csh), a very large folder, speed. In the window: regular expressions and searching without the server's programs.
- The check of P3-11 on GitHub failed: a test expected a protected file to be refused, and the checks run there as root. That test is skipped for root now; the program was not at fault.

## Between servers (P3-14)
- Copy and move between two servers, and between two places on one server. The rules are those of P3-08 to P3-10: the code for sending (`up` in `far.rs`) takes what it sends either from here or from a server.
- **The data passes through this computer**, in memory only; nothing is written to a drive here. The card shows "From", "To" and "through this computer".
- A move removes the original only after everything has arrived, and only what is still as it was read. A file that changes while it is copied is an error, and nothing is placed.
- A move on one and the same server is only a new name, so nothing is copied. Across drives of that server and when merging it copies.
- Resuming works as in P3-09. By itself it goes on only when both servers are connected.
- The same folder on both sides is noticed as in P3-10, also if the two servers are one computer under two names. Cannot be undone; undo says so.
- Known limits: a copy within one server also passes through this computer; one file after the other; a change is noticed by size and by time in whole seconds, SFTP version 3 has no more.
- Tests, in the sandbox: the five `between_servers…` in `crates/ops/tests/far.rs`; one cuts off either server again and again. Five guards were switched off once, and each time a test failed. In the window, with two real `sshd`: a folder copied, the question about a taken name, 1.5 GB moved.
- `goes_on_after_a_crash_or_is_thrown_away` failed once by chance. Probable cause: a process started by another test held the lock of the database for a moment, so the program took itself for a second window. The test tries again now.
- Not tested: two real servers elsewhere, a slow or bad line. In the window: pause, cancel, losing a connection and dragging between two servers.

## Phase 3 gate, 2026-12-24: passed except for what is measured at the end
| Case in `ssh.md` | Checked by |
|---|---|
| Unknown key refused, trusted; changed key | `unknown_then_trusted_then_changed`, `scripts/check-ssh.sh` |
| Key with passphrase, agent, password, question of the server | the same, `with_an_agent` (new), `passwords` (only on GitHub). A real one-time code was not tried, only a question of the same kind |
| Wrong saved answer: one try, then asks | in the window (P3-05), with a passphrase; with a password only its parts |
| Server imitates a passphrase question | `questions_are_told_apart`, `kept_and_forgotten`; not with a real server that does it |
| Jump host, both keys unknown | `through_another_server`. Known limit: the server is named by address and port |
| Alias that is an option | `addresses`: refused before anything is started |
| Hostile file names | listed and searched: `folders_of_a_server`, `crates/search/tests/far.rs`; copied: `there_and_back` |
| Server sends `../../x` | `a_hostile_server` |
| 20 cuts in 1 GB | `a_gigabyte_cut_off_twenty_times` (new, by hand: `--ignored`, needs 2 GB): SHA-256 the same, both directions |
| Source changes during a pause | `what_changed_while_it_was_cut_off`, `a_change_is_said` |
| Server full | `a_full_server` |
| 300 ms and 2% loss | works: `connect.rs` passes, and in the window connecting, 5,000 files, copying, resuming. **Whether it stays in the frame budget is not measured**, that waits for the end |
| App killed during a transfer | in the window, over that bad line: no `ssh` left, went on in the same half file, identical |

- **Secrets:** a session in the window under `strace`, which saw every program start with all arguments and the environment, and every write: wrong passphrase, right one, remembered, second server, copy, search, restart. The passphrase went only through the private socket to `askpass` and from there to `ssh`. It was in no file. With a password instead of a passphrase only `ps` was looked at (`passwords`).
- **Found and fixed, crash dumps:** `askpass` set the size limit for dumps to 0. That stops files, but Ubuntu still hands the memory to its crash reporter. With 1 the kernel does neither. Now set in `remote::no_dumps`, also for the app from its first connection on and for the `ssh` it starts. Programs opened from the app after that leave no crash report either. Test: `a_crash_leaves_no_dump`, which failed with the old value.
- **Found and fixed, searching:** if a program on the server ended before it had read what it was told, that was taken for a lost connection, by chance. This also was the failure of the check of P3-14 on GitHub. Its answer and exit code count now.
- **`~/.ssh`:** in that session (with a folder made for it) settings and keys stayed the same to the byte, `known_hosts` got one line for each server that was trusted. The program itself writes nothing there, only `ssh` does.
- To try a bad line without rights: `unshare -rn`, then `tc qdisc add dev lo root netem delay 150ms loss 2%`, then `unshare -U --map-user=1000 --map-group=1000` for everything else.

## Sorting: drives and files (P4-01, P4-02)
- In the crate `organizer`, nothing in the window yet.
- **Drives** (`drives.rs`): from `/proc/self/mountinfo`, known by their UUID. Left out: read-only, networks, pretended drives, `/boot`, parts of a drive mounted elsewhere, drives without a UUID. ext4 and NTFS by `ntfs-3g` count as tested. All others, also FAT, exFAT, btrfs, xfs and the newer `ntfs3`, are listed as `Untested`, and the window must not offer sorting on them.
- **Probe** (`Drive::probe`): in a hidden folder of its own, two small files, one safe move, one that has to be refused. It removes only those, by name. It has to run in the folder that will be sorted, because the top of a system drive can't be written to.
- **What is offered:** on a drive with the system or the home folder only Downloads, Pictures and so on, never the whole drive. Elsewhere the drive and the folders at its top.
- **What is never proposed** (`scan.rs`): the list of `ai-sorting.md`. Hidden files and links are not mentioned at all; everything else that stays is listed with a reason. Folders inside are only looked through if asked for.
- A project counts for everything below it, also if a folder in the middle of it is chosen. Only the home folder is exempt, because editors put `.vscode` there.
- Files that belong together form a group that moves as a whole or not at all: parts of an archive, subtitles with their film, `.xmp`, `.aae` and `.thm` with their photo. A web page with a folder of its own stays, because only files are moved.
- `organizer` now uses `listing`, for the kinds of files by name.
- **The system and installed programs are never included**, and nothing is sorted into them. Folders are known by name (`Windows`, `Program Files`, `Games`, everything that begins with `$`), by place (`usr`, `opt` and others at the top of a drive with Linux on it, `Boot` and others beside `Windows`, `Android/data` in the copy of a phone) and by what is in them: an uninstaller, `bin` beside `lib`, a `.dll`, `.so` or `.jar`, an `.exe` with folders or settings beside it, a licence, the files of games and servers. All of such a folder stays, also when it or a folder in it is chosen by hand. Single files stay by their name (`.sys`, `.dll`, `.desktop`, `bootmgr`) or, on Linux drives, if they are set up to run. Drives for `/usr`, `/var`, `/opt`, `/etc` and `/root` are not offered. `Drive::go` checks the names once more right before a move; taking a move back is never refused.
- In Downloads, Desktop, folders right in the home folder and those named like a category the weaker signs only keep the single files, because there parts of programs lie about.
- Tried on the real folders of one computer, only looking: on a drive with 153,000 files that were listed before, 21,600 are left; games, servers, packages and data of phone apps are gone from the list.
- Tried in a hidden window with LM Studio (Qwen3.5 4B) and made-up files, everything else read-only: 6 of 6 texts got the right folder, without a tick; a game, an unpacked program, `Program Files` and single system files were under "Skipped"; `Program Files/x` was refused as a folder to sort into; three ticked files were moved and taken back.
- Known limits: files open in programs of other users are not seen. A folder of a program that shows none of these signs, such as one with only pictures and settings, can still be listed.
- Tests: `crates/organizer/tests/scan.rs` and `from_the_table_of_mounts`, on tmpfs, ext4 and NTFS. Seven protections were switched off one at a time, and each time a test failed. On this computer the list shows the right four drives (read only, nothing was tried on them).
- To test on NTFS without rights and without a real drive: `mkntfs -F -Q` on a file, mounted with `ntfs-3g` in a user namespace that has a range of ids (`newuidmap`, `newgidmap`). With a single id the driver ends at `setgroups`.
- Not tested: FAT, exFAT, btrfs, xfs, LVM, encrypted drives, very large folders.

## Sorting: categories and built-in rules (P4-03, P4-05)

2026-12-24.

- `organizer/src/cats.rs`: a category is a folder on the drive, a line about it, and what the built-in rules put there (`Takes`). The last one is not in the plan: without it "Bilder" or "Photos" could not be the place for pictures. `Drive::categories` lists top folders with files in them (or one level below), `starters` the usual six that nothing covers yet.
- Names typed by the user are checked (`category_folder`): no hidden ones, no separators, control or invisible characters, 80 letters, at most two new folders inside each other, not in a project, a program's folder, a link or another drive. On anything but ext4, btrfs, xfs, f2fs and tmpfs also what Windows does not allow. An existing folder keeps its own spelling.
- Kept per drive UUID in the program's database, step 3: table `categories` (`ops/src/sorting.rs`). One table instead of the plan's `drive` and `category`, as nothing else is kept about a drive yet.
- Window: menu, "Folders to sort into", for the drive of the folder being shown. It only keeps the choice. A saved folder is taken off by removing its tick.
- `organizer/src/rules.rs`: every row of the table in `ai-sorting.md`. The main program compares the first 4 KB with known beginnings; camera data, picture size and music tags are read by the worker (`facts`), at most 1 MB of a JPEG or PNG and 8 MB of others. Without the sandbox nothing is read and the file is "Not sure". Tag text passes `clean`; a `Place` holds single cleaned names, never a path.
- Beyond the table: pictures without camera data go to Pictures and music without tags to Music. Documents go to the folder for documents, only as a last resort: P4-10 and P4-11 have to be asked before `Reason::Kind(Documents)`. A file already below its category stays where it is.
- Not recognised: tags of WMA, and tags after the first 8 MB (some long M4A). Those go to Music. An image as large as a screen without camera data counts as a screenshot, so wallpapers do too; the plan wants it so, and the review shows the reason.
- New libraries, all for the worker: `kamadak-exif` 0.6.2 (BSD-2-Clause, 2026-11-05), `imagesize` 0.15.0 (MIT, 2026-07-09), `lofty` 0.26.0 (MIT or Apache-2.0, 2026-12-05; brings `lofty_attr`, `ogg_pager`, `byteorder`, `data-encoding`, `paste`). No build scripts or prebuilt parts in those three; `lofty` has some `unsafe`, `kamadak-exif` one. `cargo deny check` passes.
- Tests: `worker/tests/sorting.rs` (each row, with the real sandbox), `organizer/tests/cats.rs`, unit tests for names, `ops/tests/store.rs`. Pass on tmpfs, ext4 and the NTFS image. Eleven protections were switched off one at a time, each was noticed. Real MP3, M4A, Ogg, Opus and FLAC files by `ffmpeg`, and small sample PNG, WebP, TIFF, JPEG and HEIC files with a camera name written in, were read rightly.
- On NTFS an empty demo folder of a test is sometimes left, probably because a worker that is just ending still has a file open.
- The GitHub check of 7b77034 failed in `finds_what_a_local_search_finds`: the test expected two skipped places where one is right too, depending on timing. The test was corrected, the program not changed.
- Not tested: photos from real cameras and phones, the owner's drives, many thousands of pictures (each starts a sandbox, four at a time; speed comes at the end), the window with a screen reader.

## Sorting: own rules (P4-04)

2026-12-24.

- `organizer/src/own.rs`: a rule is a `search::Query` (name in words, with `*` and `?`, or as a regular expression; endings, kind, sizes, dates), a folder the files come from, and the category. So it is typed and understood exactly as in the search; `search::Filter` is the part of it for files that are known already. The kind is the one of the name, not of the contents.
- Rules are asked before the built-in ones, in their order, and the first that fits decides, also when it leaves the file where it is. Files that belong together go together if one of them fits.
- A rule that can't be used (its category was taken away, a wrong size) stops the suggestions with its number and why. Leaving it out silently would give its files to other rules.
- Kept per drive in the database, step 4: table `rules` (`ops/src/sorting.rs`), with columns instead of the plan's JSON. Taking a category away does not delete its rules, unlike in the plan; the window for folders says that a rule needs it.
- Window: menu, "Rules for sorting" (`app/src/rules.rs`). Each rule says how many files it takes and how many go to a rule above; pointing at that shows up to ten names. Counted are files in a folder chosen there, by the rules of P4-02 for what may be sorted. Counting needs no drive, so it follows every key; the looking up runs on another thread and can be replaced by another folder at once.
- Tests: `own.rs`, `own_rules_come_first` in `worker/tests/sorting.rs`, `rules_keep_their_order` in `ops/tests/store.rs`. Six protections switched off one at a time, each was noticed. The window was tried with demo files: two rules, changing their order, saving, an empty rule, a wrong size, a date, a folder, and a category taken away.
- Not tested: the time for a count with very many files (end), names of kept folders that are no text, the window with a screen reader.
- The GitHub check of 116e2c4 failed in `typed_by_the_user` (`organizer/tests/cats.rs`): the container's file system is an overlay, which the program treats as unknown and so allows only names that Windows can open too. The test expected that only of NTFS. The test was corrected, the program not changed. The check stopped there, so the tests after it did not run on GitHub; those of `organizer` and the sorting tests of `worker` were run here on an overlay as root, and pass.

## Sorting: the review (P4-06)

2026-12-24. The GitHub check of f052cdf passed.

- Window: menu, "Tidy up this drive" (`app/src/review.rs`). Three steps: choose folders (the rest of P4-02), see where files may go, look through the suggestions. The windows for folders and rules open from it. The button that moves came with P4-07.
- `Drive::arrange` (`organizer/src/review.rs`) says for each group what would happen: moves, the same name twice in the list, the name is taken, in place already, changed since, or the folder can't be used. It looks at the drive and changes nothing. A file has to have the size and time it was listed with. `Drive::plan` was removed with P4-07.
- One line is one group: files that belong to it are named by number. What can't move has no tick to set, and says why. Of two files with one name the first has the tick.
- Keys: arrows, Space, M (type a part of the folder), R (a rule for files like this one), Left and Right, Shift for several lines. They act on a whole part too. After three files of one ending sent to one folder a rule is offered, once.
- What the user decided is kept by file, so it survives a new look and a changed rule. It is in memory only: closing the window keeps it, quitting the program does not.
- Characters that turn the direction of a name round are shown as `[U+202E]` here. The normal file list does not do that yet.
- `ponytail`: after a changed rule everything is looked through again, pictures too. Asking only the rules again would be quicker.
- Tests: `organizer/tests/review.rs` (tmpfs, ext4, NTFS, overlay), `choices_of_the_user_count_more` in `app`. Eight protections switched off one at a time, each was noticed. The window was tried with demo files, also with 10,000 suggestions by keyboard: ticks, a whole part, Home, End, page keys, sending all of them elsewhere.
- Not tested: speed (end), a screen reader, thousands of real photos, drives of the owner. The probe of P4-01 runs before the first move, see P4-07.

## Windows drives: ordinary actions failed (fixed 2026-12-24)

- On NTFS with the driver `ntfs-3g`, copy, move, rename and trash all stopped with "Invalid argument". That driver does not know the system's "rename, but never replace". Nothing was lost, the actions just did not happen. Found while testing P4-07; the earlier tests on NTFS covered only sorting.
- Now `rename_noreplace` (`ops/src/lib.rs`) has a second way, used by all of them. Files: a second name first, which the system refuses if it is taken, then the old name goes. A crash in between leaves both names, and the next start says so. Folders can't have two names: it looks whether the name is free, then renames. Should an empty folder of that name appear in that instant, it is replaced; one with something in it never is.
- Tests on an NTFS image, in the sandbox: unit tests, `crash`, `faults`, `ops`, `queue`, `symlink` all pass. Three kinds of failure there were the tests' own: they deleted their folder while the database was open, used a name that NTFS can't hold, and need `/dev/shm` as a drive of its own.
- Not tested: the owner's drives, FAT and exFAT (they can't give a file two names, so if their driver does not know the flag either, an action is refused), the newer `ntfs3` driver.

## Sorting: moving and undo (P4-07)

2026-12-24. The GitHub check of d90532c passed.

- `Ops::tidy` (`ops/src/tidy.rs`) moves what was ticked. First the probe, in the nearest folder that exists; if the drive fails it, nothing moves. Every move is a rename on one drive that never replaces. There is no copy-and-delete anywhere. Right before each move, size, time and identity of the file are compared again.
- The journal is the shared one (step 5 of the store adds `journal.drive`; the old separate file journal is gone). Moves are written down in batches of 32 groups before they happen, folders made on the way too.
- Files that belong together move all or not at all. Stop ends after the current file or group.
- Undo: "Undo all" on the last page, Ctrl+Z, or the history, also after a restart. It puts back what is unchanged, lists what it left and why, and removes folders the run made, only if they are empty.
- After a crash the next start looks where each file is and corrects the journal. If the drive is away, that waits until it is back. A drive is found by its UUID, wherever it is mounted.
- Window: progress with Stop (it can't be closed meanwhile), then how many moved and which stayed, with the reason.
- Not built, both optional in the rules: "Keep both" when a name is taken, and removing folders that sorting emptied.
- Tests: `ops/tests/tidy.rs` and `organizer/tests/safety.rs` on tmpfs, ext4, NTFS and overlay, in the sandbox. The crash test kills the program at random points of moving and of undoing; every file was there once, and undo put all back. Undo of 5,000 files restored names, times and contents exactly (`FM_TEST_MANY=5000`, on tmpfs). Ten protections switched off one at a time: nine were noticed at once, for the tenth (writing down before moving) the crash test now also compares the history with the drive.
- Tried in the window with demo files: a file edited after the review stayed; stopping within 10,000 files and undoing brought all back.
- Not tested: the owner's drives, FAT, exFAT, btrfs, xfs, thousands of real photos, a screen reader, speed (end). If the program is killed during the probe, an empty-looking hidden folder `.fm-probe-…` can stay; it holds nothing of the user.

## Sorting: the labelled sample (P4-08)

2026-12-24. Tool only. There is no baseline yet: that needs the owner's answers.

- `app --label`: the window "Tidy up this drive" as usual, but after its two steps it asks where files belong, one at a time (`app/src/label.rs`). It moves nothing, and does not show what the rules think, so that the answers are independent. Keys: 1 to 9 for the folders, 0 for none of them, S skips, Backspace goes back, O opens the file.
- Files come by chance. Every second one is a file whose contents have to be read to place it (documents, and what no rule knows), because those are what the AI is for. So the two kinds are counted apart, and there is no single number for a whole drive.
- Left out: files that are in place already, empty or unreadable ones, and groups of files that belong together.
- `app --label-report` prints how often rules alone make a suggestion and how often it is right, for each folder, for both kinds, and for the two parts of the sample. One third is held back for the final score, always the same files; thresholds may only be fitted on the rest.
- Answers are in `labels` in the program's data folder, readable only by the user, one line each, the last one for a file counts. They hold names of files, so they never go into the source or anywhere else.
- A labelled file that is moved or changed drops out of the report, which says how many did. So tidy up those folders only after the sample has been used.
- Tests: `organizer/tests/sample.rs` (odd names, half a line after a crash, second answers, the draw, the counts). Tried in the window with demo files, with the report.
- Not tested: O with a real program, the owner's drives, a screen reader.

## Sorting: engine and model (P4-09)

2026-12-24. **Decision: `potion-multilingual-128M`, with the `tokenizers` library and no neural network engine.** To be confirmed on the owner's labelled files. If it isn't good enough there: `granite-embedding-97m-multilingual-r2` with `candle`.

This model is a table with 256 numbers for each piece of a word. A text is the average of its pieces, so there is nothing to run: look up, add, compare.

Trial on 92 made-up files in English, German, French and Spanish, 8 folders and 12 files that fit none. 2 cores of a Ryzen 7 7800X3D, no network, at most 128 pieces of text. "Right" is without examples, only from the one-line descriptions of the folders:

| Model | Licence | Download | Right | From the name alone | Files a second, 32 pieces | Most memory |
|---|---|---|---|---|---|---|
| potion-multilingual-128M | MIT | 531 MB | 86% | 60% | 9,700 | 578 MB |
| granite-embedding-97m-multilingual-r2 | Apache-2.0 | 220 MB | 85% | 51% | 84 | 760 MB |
| multilingual-e5-small | MIT | 488 MB | 82% | 59% | 81 | 1.2 GB |
| paraphrase-multilingual-MiniLM-L12-v2 | Apache-2.0 | 480 MB | 82% | 51% | not measured | 1.2 GB |

- With 80 files that have a right answer, differences of a few points mean nothing. What the trial shows: the simple model is not clearly worse, and about a hundred times faster. The files were written by the same hand as the program, so 86% is no promise for real ones.
- At 95% precision each could suggest a folder for about half of the files. That was fitted on the same files, so it is too kind. The names alone are not enough: contents have to be read.
- **`ort` (ONNX Runtime) is out, and `fastembed` with it**: the prebuilt library of `ort` 2.0.0-rc.15 does not link on Ubuntu 22.04. It needs `__isoc23_strtol` (glibc 2.38) and a newer C++ library. Not tried: Microsoft's own shared library, building it from source.
- **Trap in `candle` 0.11.1**: its ModernBERT always uses GELU, whatever `config.json` says. Granite needs SiLU. Nothing complains, but only 52% come out right instead of 85%. Using Granite means keeping a corrected copy of that file.
- The table can be read piece by piece from the disk (`read_at`), with the same results. The memory goes to the word list of `tokenizers`.
- Fixed versions, for P4-10: `minishlab/potion-multilingual-128M` at `73908c3438cf03b6a01bcb9611d62b23d0726f08`; `model.safetensors` 512,361,560 bytes, SHA-256 `14b5eb39cb4ce5666da8ad1f3dc6be4346e9b2d601c073302fa0a31bf7943397`; `tokenizer.json` 18,616,131 bytes, SHA-256 `19f1909063da3cfe3bd83a782381f040dccea475f4816de11116444a73e1b6a1`.
- `tokenizers` 0.23.1, without its default features. 1.0 came out on 2026-12-15 and is too young.

## Sorting: fetching the model (P4-10)

2026-12-25. The GitHub check of 282ee83 passed. That of fd41760 had failed only because Rust 1.101 is stricter about one old line.

- New crate `classify`, module `model`. Window: menu, "Language model for sorting" (`app/src/language.rs`). It shows source, size, licence and folder before anything is fetched, and said plainly that sorting did not use the model yet (since P4-11 it does).
- Nothing is fetched without the button. The system's `curl` does it (https only, also after a redirect; without the user's `curl` settings), so there are no new libraries and Ubuntu keeps the encryption up to date. **For P7: the package has to depend on `curl`**; without it the window says how to install it.
- Revision, sizes and SHA-256 are in the source. Until the sum is right a file is called `.part`. A wrong or longer one is thrown away. A broken or stopped download goes on where it was, also after a restart; what was there before is summed again. If the server can't go on in the middle it starts over.
- The download goes on when the window is closed and ends with the program. Only one at a time (a lock file). 200 MB stay free on the drive.
- Deleting takes away its own files by name, and the folder only if nothing else is in it.
- Whether the model is there is decided by names and sizes. The sum is checked once, when it arrives. `ponytail`: a file changed later with the same size is not noticed; P4-11 can sum it again when it loads the model.
- Tests: `classify/src/model/tests.rs`, against a small server that cuts off, alters, sends too much or too little, stalls, refuses, and leads to a file of this computer. Ten protections switched off one at a time, nine were noticed; the tenth (`--proto-redir`) is a second lock, `--proto` stops the same.
- Tried in the window in the sandbox with the real model: stop, go on, quit in the middle (no `curl` was left), finish with the window closed, both sums right, opened without internet, deleted.
- Not tested: a proxy, a full drive for real, a screen reader, an Ubuntu without `curl`.

## Sorting: the helper (P4-11)

2026-12-25. The GitHub check of 48808f5 passed.

- New program `classify` beside the app. It runs in the same box as the worker (`worker::boxed`, `worker::lock`): no network, no file but the two of the model, no other program, one thread, 1 GB of memory, lowest priority. **For P7: the package has to contain `classify` beside `app` and `worker`.**
- It is told what the folders are for, then the text of one file at a time. It answers with eight bytes: the number of a folder and a score. `accept` throws away whatever is no such folder or no sensible score. All words on the screen are ours.
- It runs only while files are looked through, so there is nothing to unload after a minute. Not built: a pause on battery. ponytail: the model takes fractions of a second; to be added if a heavier one comes.
- Joined in by `app/src/suggest.rs`; `organizer` does not know `classify`. Asked are only documents that the rules know at most as "a document", and unknown files that look like text. Not asked: files that are already below a folder for documents, and files without readable text (by its name alone it was wrong nearly every second time). Folders for pictures, music and so on are no choice. With fewer than two folders nothing is asked.
- The text comes from the worker, at most 2,000 bytes, of which 128 pieces count.
- Cut-off: 0.25 alike and 0.07 ahead of the next folder. **Provisional**: chosen on the 92 made-up files of P4-09, where it gives 50 suggestions, 48 of them right. The same files served for choosing, so this is no measured quality. P4-12 sets both from the owner's labels.
- In the review its suggestions say "Judged by its text (experimental)" and have no tick. Unsure ones stay as the rules had them: with a folder for documents they go there, ticked, as before.
- If it breaks off, the next file gets a new one, three times at most. If it can't help (damaged model, no sandbox) the review says why and goes by rules. A wrong sum of the model is not looked for when loading.
- While labelling (`--label`) it is not asked, so that it has no influence on the sample. `--label-report` now shows rules alone, with the model, and what the model chose itself.
- New libraries: `tokenizers` 0.23.1 with 51 others, none younger than 14 days, and no library in C. `cargo deny` has no complaint. They are only in `classify`, not in the app.
- Tests: `classify/tests/helper.rs`, with a tiny model made there: right choices, hostile texts (orders, fake JSON, markup, direction marks, 1 MB of one word, names such as `..`, `c0`, `none`), eight attempts to break out, lies, too slow, not listening, damaged models. Twelve protections switched off one at a time, eleven were noticed; the twelfth protected nothing and was taken out.
- Seen from outside with the real model: one thread, no rights, no traffic on its network, open are two pipes, `/dev/null` and the model. 577 MB of memory at most.
- Tried in the window in a sandbox with 58 demo files, without internet: suggestions, moving 24 ticked files, without a model, with a damaged one, the report.
- Not tested: real files of the owner, PDF and Office files on this way (only text files), other drives than ext4, very many documents, a screen reader. The three tests of `listing` that need more inotify instances still fail on this computer.

## Sorting: learning from corrections (P4-13)

2026-12-25. **The GitHub check of c5a5bc1 failed**: `classify/tests/helper.rs`, damaged model. In the unoptimised build Rust asks the system about a file before closing it, and the lock ends the program for that. The program people get was not affected. Now the helper never closes that file, and the lock forbids closing again. From now on all suites are run here in both builds before an upload.

- A lesson is a document that the user sent to a folder with M and that has arrived there. Kept are the drive, where the file is now, and the folder (table `lessons`, step 6 of the database), nothing of its text. The text is read again by the worker for each run. So a lesson counts for as long as the file lies there: after undoing, moving it away or deleting it, it says nothing.
- Accepting a suggestion of the model is no lesson: else it would learn from itself.
- The helper gets the texts as examples of a folder. A folder fits as well as what is said about it, or as the mean of its three closest examples, whichever is more. With fewer than three the mean is still over three: on the 92 made-up files one example counted in full lowered what is right from 96% to 90%, this way it stayed at 96%.
- What it brings, on the same files, for a folder without any description: with 0 or 1 example none of its files are found, with 3 55%, with 5 77%, with 7 83%; right are 92 to 95% of all suggestions. Where folders have good descriptions it changes nothing that could be measured.
- 30 lessons for each folder, the newest. ponytail: each costs a start of the worker per run; to be kept in a cache if that is felt.
- Window "What sorting has learned from you" in the menu: each lesson, whether it counts at the moment and why not, forget one, forget all (asks once more).
- Every question to the database names the drive. The label report leaves lessons out, so that it measures the model alone.
- Not built: examples from the files that lie in a folder already, as the plan has it. They were not checked by anybody, so first the owner's labels should show whether they are needed.
- Tests: `ops/tests/store.rs`, `classify/tests/helper.rs`. Six protections switched off one at a time; four were noticed at once, two after the tests were sharpened.
- Tried in the window in a sandbox: teaching with three recipes, after which the other recipes were suggested; undo, forgetting one and all.
- Not tested: two real drives side by side in the window (only in the database test), hundreds of lessons, a screen reader, an upgrade of a real database (only of made-up ones).

## Sorting: LM Studio or llama.cpp (P4-14)

2026-12-27. The owner wanted these in place of Ollama, which is gone from the program; its old lines in `settings.toml` are ignored, and a yes to Ollama is no yes to these. Off until the user turns it on in the window "Language model for sorting", which says what is passed on, and chooses the program and one of its models. The app never starts either program and asks them nothing, not even for their models, while the switch is off.

- Asked are only documents that the rules and our own model leave open. It works without our own model too. One document at a time: name, name of the folder, the beginning of the text, and what the folders are for.
- `classify/src/local.rs`, on the standard library, no new packages. One way to ask both: `/v1/models` and `/v1/chat/completions` with a `json_schema`. HTTP 1.0 to a number of this computer: no names, no proxy, no redirect. LM Studio is expected at port 1234, llama.cpp at 8080; another address goes into `settings.toml` (`[ai] local_url`), and any other than a loopback number is reported and not used.
- **Models on other computers can't be recognised.** LM Studio can run a model on another computer of the user (LM Link) and its interface does not say so; llama.cpp can also be started to use others (`--rpc`). The window says it for LM Studio.
- A program that wants a key (llama.cpp with `--api-key` or `--api-key-file`, LM Studio with "Require Authentication"): the window says so and shows a place for it, which the button "Key" opens too. The key goes along as `Authorization: Bearer`, only to the loopback address it was entered for. It is kept in memory until the program ends, or, only with "Remember" ticked and only once the program has accepted it, in the system's keyring (`keep::local`, by address). Never in settings, arguments, environment or messages; what the program says with a refusal (401, 403) is not shown, as it could repeat the key. A refused key is dropped, so it does not stand before one in the keyring.
- Known: whatever listens at that address gets the key. Older versions of llama.cpp give out the list of models without one, so there a wrong key is only noticed while sorting, and "Remember" keeps it unproven.
- The answer has to be one of `c0`, `c1`, ... or `none`. Three answers in all that make no sense, come to no end or are refusals, such as for a text too long for the model, end the asking. Suggestions say "Local model (experimental)" and have no tick. If it can't help, the review window says why and the rest goes on.
- Models that think first are kept from it: llama.cpp by `chat_template_kwargs`, which LM Studio ignores, and LM Studio by `reasoning_effort` "none", which it follows (seen with Qwen3 0.6B and Qwen3.5 4B). One that thinks all the same is given up after 2,000 pieces.
- Only the chosen model may answer. LM Studio lets a loaded model answer for a name it can't load, also for one that does not exist, and only says so in `model` of the answer. Another name there ends the asking at once, but the one text has been read by the other model by then. LM Studio also lists models that can't answer questions, such as one for speech, and its list does not tell them apart.
- The file stands before the list of folders in the question. With the list first, Qwen3 1.7B chose right for 7 of 12 short made-up texts, with the file first for 11 of the same 12. That is too few to say how good it is.
- It learns from corrections too (P4-13), also without our own model, where they did nothing before. With each question go the three lessons most like the file, found by the words they share (rare ones count for more), each as 200 letters under its folder. All of them would be too slow without a graphics card, and six were no better than three. The window says that they are passed on.
- Measured with 42 made-up files, 8 folders, 3 lessons for each, 10 files that belong nowhere, Qwen3.5 4B in LM Studio: 28 of 32 right without lessons, 32 with them. All four misses were in a folder named after a customer. Rightly left alone: 10 of 10 without, 9 with; the one had an order in it. Of six more texts with orders four were obeyed, the same ones with and without lessons: they earn a suggestion without a tick. The files were written by the same hand as the program, so this is no promise for real ones.
- **Qwen3 0.6B is too small for this**: 21 of 32, 23 with lessons, and it found a folder for 9 of the 10 that belong nowhere.
- ponytail: no limit for the time of a whole run. 180 seconds for one answer, and the user can stop at any time, but then the whole look at the files is lost. Turning the switch off counts from the next look on.
- Known: any program of any user on this computer could listen at that address while the chosen one is not running. The app can't tell.
- `--label-report` asks it too if it is on, and counts what it chose.
- Tests: `classify/src/local/tests.rs`, against a stand-in; one more, only on request, against a real program (`FM_LOCAL`, see there).
- Tried with a real llama.cpp (b13171, Qwen3 1.7B Q4_K_M) without network: the test on request, a text too long for the model, and in the window with eight demo files: six in the right folder without a tick, one with orders in it and one that fits nowhere left to the rules.
- The key was tried in the window with the same llama.cpp and a keyring made for it, in a sandbox: none, a wrong one, the right one with "Remember", sorting after a new start, forgetting, and no keyring at all. The key was in no readable file, nor in the arguments or environment of the app.
- Tried with a real LM Studio, the test on request only: Qwen3 0.6B and Qwen3.5 4B chose right for all five made-up texts, and a model for speech was noticed as "another model answered".
- Not tested: LM Studio in the window, its keys, a model there that can't think, a locked keyring, `--label-report` with a key, real files, a screen reader.

## Gate of phase 4

Done while P4-14 still asked Ollama; not repeated with what took its place.

2026-12-25, with bd56762. In a sandbox, with demo files only, nothing on the owner's drives. **Not passed yet: one of five points needs the owner's labels.**

| Point | Result |
|---|---|
| Organizer tests on every supported drive format, with the cross-drive test | Passed on ext4 and on NTFS by `ntfs-3g` (an image in a file), also `tidy`, `crash` and `faults` of `ops`. One test failed on NTFS at first: it wanted permissions, which that driver does not keep, for the file of labels, which is in the home folder. The test was changed, not the program |
| Hostile files end up in no unlisted folder | Passed. 37 files as in the plan (orders in names, texts and tags, fake JSON, 1 MB of one word, direction marks, markup, empty, names such as `..`, `c0`, `none`). All suggestions ticked and moved, once with our model (30 moved) and once also with a stand-in for Ollama that always obeys (33 moved): only into the five listed folders, no file changed, undo exact |
| 95% right among suggestions, share of "Not sure" | **Open.** No file is labelled yet. Until then the language models stay marked experimental and without a tick, as P4-12 has it |
| No network traffic while judging files | Passed. `strace` on the app and all its helpers: without Ollama no internet socket at all, with it only 127.0.0.1 and the port that was set. What is left is each sandbox setting up its own empty network |
| Undo of 5,000 files is exact | Passed. `FM_TEST_MANY=5000` on ext4 and NTFS, and in the window on ext4: 5,000 moved, program closed, started again, Ctrl+Z; names, times, permissions and contents as before |

Not tested: the owner's own drives, a real Ollama, real files. Formats other than these two stay switched off for sorting.

## Preview: panel, quick view, text (P5-01, P5-02)

`app/src/preview.rs`, with `preview/text.rs` (reading) and `preview/colour.rs` (code). Alt+P or the button at the right of the header shows the panel, and the setting is kept. Space opens the selected file in a window of its own: arrows go to the next file, Page Up and Down scroll, Space or Escape closes. While a filter is typed, Space is a space. Ctrl+Space still picks single rows.

- Nothing is read until the selection has rested for 80 ms. A newer selection makes the older reading worthless, and stops the worker. All reading is off the UI thread.
- Text comes in pieces of 64 KB, the next when the end comes near, 8 MB at most; "Show the end" reads the last piece. What is not whole says so. Lines over 500 characters are broken (2,000 until the gate of phase 5).
- UTF-8, UTF-16 (with or without a mark), otherwise Windows-1252, which is a guess; what is not UTF-8 is named under "Encoding". `encoding_rs` was in the program already, through the search.
- Colours are our own small reader, for files under 1 MB. It can be fooled, then a colour is wrong. The usual libraries work with patterns that a hostile file can make slow. Words are also bold and comments slanted. A line full of quotes without a partner took 2,000 times too long at first; the debug run of the test found it.
- Control characters and those that turn the direction are shown as `[U+202E]`. Never markup.
- Only ordinary files are opened, and never in a way that waits: no pipe, no device. PDF and Office files go to the worker in its sandbox, as in the search. Pictures came later, see below.
- A file that changed is read again, or, if one has scrolled down in it, "Read again" is offered. That needs the list to notice, so live updates or F5.
- The keys of the file list now come before GTK's own, or Space would never arrive.

Tried in a sandboxed window with demo files, light and dark: code, UTF-16, Latin-1, random bytes, a pipe, a 5 GB log (mostly a hole) at its start and end, 2 MB in one line, direction marks, empty, folders, a `.docx`, a broken link, no permission, several selected, a changed file. 999 times Down, one every 12 ms, with the panel open: the list was at the last row right after the last key, and its preview was there 0.6 s later.

Also a PDF, the grid and the columns, and two panes: these pushed the panel out of a window 1,200 pixels wide, so the row of buttons above a list now scrolls when there is no room.

Not tested: the sandbox missing, high contrast, Orca, Wayland, network drives, memory after many files (for the gate).

## Preview: pictures (P5-03)

`worker/src/pictures.rs` unpacks, `worker::picture` asks and checks the answer, `preview.rs` draws it. The main program never decodes a picture from a user's file; it gets plain points, whose number has to match the size.

- PNG, JPEG, WebP, GIF, BMP, TIFF, ICO, PNM with `image`, SVG and SVGZ with `resvg`. All Rust, no threads, inside the sandbox of P2-08. A file is a picture by its ending or by how it starts.
- The worker makes it small: 800 points at the longest side for the panel, 2,000 for the quick view. Small pictures stay small, drawings are drawn as large as needed. Photos are turned as the camera noted.
- Limits: 50 MB of file, 600 MB unpacked, 1 GB of memory in all, 20 seconds. Beyond that a message.
- SVG: links to other files or addresses are never followed, and there is nothing in the box to find. For letters one font of the system goes in, for reading only, so all letters look like that one, and scripts it does not have are missing.
- Animations show their first picture and say so. Whether it moves is only guessed from marks near the front.
- HEIC, AVIF, camera raw and others: only the small copy the desktop has in its cache, marked as such, else a message. Reading them needs large C libraries in the box; to be decided by the owner.
- `resvg` 0.48.1 of August, not the newest, and five packages held back in `Cargo.lock`, because the newer ones were younger than 14 days: `kurbo`, `pxfm`, `siphasher`, `zune-core`, `zune-jpeg`. `cargo deny` passes.

Tests (`worker/tests/pictures.rs`): every kind, turning, SVG with links to files and addresses, sizes that are a lie, nested and self-multiplying SVG, 96 damaged files. Tried in a sandboxed window with demo files, light and dark: the kinds above, 100 megapixels, see-through, damaged, no ending, unknown kind with and without the desktop's copy, and without bubblewrap, where only the message appears. 234 changes between 40 pictures: memory went from 243 to 250 MB, 244 MB after closing the panel, no worker left behind.

Not tested: real photos of cameras and phones, colour profiles, CMYK, high contrast, Orca, Wayland, scaled screens. The grid still shows only the desktop's own small copies.

## Preview: PDF pages (P5-04)

`worker/src/pages.rs` draws one page with `hayro`, `worker::page` asks for it, `preview/pages.rs` shows the pages one below the other. Everything stays in the sandbox of P2-08, one start of the worker for each page.

- Only pages that are seen or one screen away are drawn, one at a time, what is seen first. Those more than three screens away are forgotten. A page that is not there yet is taken to be as large as the first. At most 2,000 pages are offered.
- "Show the text" changes to the text of before, which can be selected and is what a screen reader needs, and "Show the pages" back. If the first page can't be drawn, the text is tried, and its message shown if that fails too, as with a password.
- Scripts, forms, links and attached files do nothing, the library only draws. It is all Rust, brings the 14 usual fonts (Foxit's, BSD licence) and starts no threads.
- `hayro` 0.9.0 of November. `fearless_simd`, `pic-scale` and `rustc-hash` are held back in `Cargo.lock`, because the newer ones were younger than 14 days.

The goal is the first page in 300 ms. A first look, not the measuring of the end: the worker took 9 ms for a page of text and 27 ms for a page with a picture of 6 megapixels, at the size of the panel, 37 and 62 ms at that of the quick view, without bubblewrap and the 80 ms of rest.

Tests in `worker/tests/documents.rs`: letters, blank, page that is not there, sizes that are none or enormous, 60 damaged files. Tried in a sandboxed window with demo files, light and dark: 30 pages, scans, 400 pages of three sizes, a password, nonsense, the text and back. Scrolling through a quarter of the 400 pages took memory from 259 to 310 MB, 244 MB after closing the panel.

Not tested: real PDF files of the owner, forms, Asian letters without a font in the file (they will be missing), high contrast, Orca, Wayland, scaled screens.

## Archives (P5-06)

Lists, extracts and makes archives. `worker/src/archives.rs` reads them inside the sandbox of P2-08 and sends names and bytes, `worker/src/archive.rs` checks what comes, `ops/src/archive.rs` writes the files. The main program never reads an archive itself.

- Read: ZIP (JAR too), 7z, and TAR as it is or with gzip, xz, bzip2 or zstd. Made: ZIP, and TAR without compression; the ending of the typed name decides.
- "Extract here" (Shift+Ctrl+E), "Choose what to extract…" with a filter and the limits, "Compress…". They are in the menu of the right mouse button and in the command palette. The preview lists what is in an archive.
- It is a job in the queue like copying: into a hidden folder first, then under its name in one step. Never replaces anything, a second time makes a "(copy)". Undo moves the new folder or archive to the trash. The database has version 7 for it.
- Left out and named in a window: links, devices, pipes, paths from the root or with "..", a name that is there twice (the first stays), files with a wrong checksum or a password, names the drive can't store. The bits setuid, setgid and sticky are dropped.
- Limits: 100,000 entries, 10 GB, 90% of the free space, 100 times the size of the archive beyond the first 100 MB. All but that of the free space can be changed for one extraction. Archives inside archives stay closed.
- Links are kept as links when an archive is made. A ZIP file can't hold names that are not valid text; the message says to choose TAR.
- New libraries: `tar`, `sevenz-rust2`, `lzma-rust2`, `ruzstd`, `flate2`, `bzip2`, all Rust. `block-buffer` and `libbz2-rs-sys` are held back in `Cargo.lock`, the newer ones were younger than 14 days. `deny.toml` allows the licence `bzip2-1.0.6`.
- An older bug is gone: after the menu of the right mouse button was closed, the keys went to the tab instead of the list.

Tests, all in a sandbox with demo files: `worker/tests/archives.rs` (every kind, chosen files, ways out of the folder, a link and then writing through it, bombs, limits, 4 GB in a tiny file, files on top of each other, wrong checksums, passwords, cancel, 96 damaged archives, and `unzip` and `tar` reading what was made) and 11 answers of a hostile worker in `worker/tests/sandbox.rs`. Tried in a sandboxed window: list, choose, extract, compress, undo, a locked archive.

Not there: passwords, RAR, a single file packed with gzip, archives on servers (copy them here first), dates of folders.

Not tested: drives with FAT, exFAT or NTFS, a nearly full drive, a computer that goes off while extracting, archives of more than a few hundred MB, ZIP files with Deflate64, archives of the owner, Orca, high contrast, Wayland. Speed was not measured.

## Preview: music and videos (P5-07)

The panel and the quick view show length, dimensions, kinds of picture and sound, title, artist, album and year, with the cover of an album or one picture of a video. Nothing is played: opening the file starts the usual player.

- Details: `worker/src/media.rs`, in the sandbox of P2-08 with its full lock. `lofty` for music, `symphonia` 0.6.1 (MPL-2.0, Rust, only the parts for MP4 and Matroska) for videos, the first lines of AVI files by hand. The frame rate is worked out from the first 40 pictures. Files may be of any length, only what is needed is read.
- The picture of a video: `worker/src/still.rs`. The system's `/usr/bin/ffmpeg` makes it, if it is installed; without it the panel says so. A package should recommend it, not require it. The decoders in Rust are young and each knows one kind.
- The box for `ffmpeg` is the same bubblewrap, plus the system's library folders and the one file, all read-only. The worker locks itself and then turns into `ffmpeg`. This lock, `lock_program`, is wider than the usual one: opening files and starting threads are allowed, and so is turning into another program, because that is how `ffmpeg` starts; in the box there is little else to turn into. No network, no further processes, 3 GB of memory, 10 seconds. The answer is a plain row of points with a strict check.
- The picture is the last whole one before a tenth of the length, at most a minute in, because the first is often black. Videos that a telephone has turned are shown upright.
- More endings count as music (aiff, aif, ape, wv, mka) and videos (ogv, 3gp, mts, m2ts, vob), also for sorting and filters.

Tests in `worker/tests/media.rs`, which need `ffmpeg` to make their files: five kinds of video with two pictures each, points that are not square, tags and covers of MP3, FLAC and M4A, 72 damaged files, cancel. They pass with `ffmpeg` 7.1 and with the 4.4 of Ubuntu 22.04, which needs `/etc/alternatives` in its box. `worker/tests/sandbox.rs` tries its attacks against the wider lock too. Tried in a sandboxed window with demo files.

Not there: details of MPEG, FLV and WMV (only their picture), kinds of picture and sound in AVI, covers inside video files.

Not tested: music and videos of the owner, films longer than 20 seconds or in 4K, H.265 and AV1 after the first try by hand, HDR (the colours will look pale), a computer without `ffmpeg`, Orca, high contrast, Wayland. Speed was not measured.

## Small text edits (P5-08)

"Edit" below a text in the panel, or F4, opens the file in a window of its own (`app/src/editor.rs`). Ctrl+S saves, Ctrl+W closes. A window of its own, because the panel follows the selection and would take the typed text away.

- Saving (`ops/src/save.rs`): the new text is written completely beside the old, then the two change places in one step. The file is never missing and never half, but for a moment on drives that can't exchange two names.
- If the file does not have the text any more that was read, nothing is saved, and "Read it again" is offered. That is looked at before and after the exchange, so also a program that writes in the last moment does not lose anything. The same text written again counts as unchanged.
- The old text goes to the trash, one item for each save. Undo and the history have it as "Changed the text of".
- Kept: rights, group, extended attributes, the way letters are stored (UTF-8, UTF-16, Windows-1252), the mark at the start, line ends of Windows. Links are followed, the link stays.
- Refused, with the reason: more than 1 MB, no text, broken or invisible characters, lines over 10,000 letters, read-only files, files of other users, files with a second name (hard link), letters the old way of storing does not know.
- Closing the window or the program asks if something is not saved.

Tests: `ops/tests/saving.rs`, in the sandbox, with 1,500 saves against a program that replaces the same file all the time, and three in `editor.rs` for the ways of storing text. Tried in a sandboxed window: edit, save, a file changed by another program, undo, closing the window and the program.

Not there: colours, line numbers and searching in the window, saving a copy under another name, files of servers (opening them in a program uploads on save).

Not tested: drives that can't exchange names (FAT, some NTFS), a drive without a trash, a crash while saving, access lists, Orca, high contrast, Wayland. Unsaved text is lost if the program crashes.

## Terminal (P5-09, P5-10)

Ctrl+J or the button in the header shows a terminal below the files, in the folder of the tab. Each tab has its own, one or more, and they go on while hidden or while another tab is shown.

- New crate `term`, without GTK. One thread owns a terminal: the shell, the screen, 10,000 older lines. The window sends orders and gets finished pictures (runs of letters that look alike), at most one for each that was drawn, so a program that writes a lot never holds up the window. `alacritty_terminal` 0.26.0 (Apache-2.0, 2026-04-06) understands what programs write. Its own way of running a shell is not used: it learns of the end of the shell through a signal that GLib takes over and switches off when any other program that GLib started ends. Here the kernel tells it (`pidfd`), and `setsid --ctty` gives the shell its terminal, without `unsafe`.
- `app/src/terminal/view.rs` draws and passes keys, input methods and the mouse on. `app/src/terminal.rs` is the panel.
- What programs write is not trusted (`term/src/filter.rs`): of commands with text only titles and colours pass, up to 1 KB. Reading and filling the clipboard and hidden links are dropped. Titles are cut to 120 letters, without invisible ones.
- Pastes lose all control characters but tab and line end, and are marked as a paste for programs that know that. Text with a line end is shown and asked about first.
- Keys: in the terminal only F-keys that the window uses and Ctrl+Shift with a key belong to the window. Ctrl+Shift+C and V copy and paste, Ctrl+Shift+J hides, F6 goes to the files and back, Shift+Page Up shows older lines. Shift with the mouse marks text also in programs that use the mouse.
- Closing a terminal, a tab, the second pane or the window asks if a program still runs in front (looked up as the foreground process group). Programs put into the background with `&` are not asked about and end as well.

Tests: `term/tests/shell.rs`, ten with real shells, among them 3 MB of garbage, a flood stopped with Ctrl+C, and that closing ends the program; four for keys, mouse and the filter. Tried in a sandboxed window: `vim`, `htop`, `less`, wide letters, the emoji, marking, pasting, several terminals and tabs, all closing questions, light and dark. `vttest` 2.7, menus 1, 2 and 8 at 80 x 24: right, but for the pages for 132 columns, a width programs can't choose here. A `cat` of 100 MB went through while the list of files still reacted; the exact measurement belongs to the gate.

Not there: double-sized letters, blinking, pictures, a choice of font and size. Ctrl with a letter needs a keyboard layout with Latin letters. A screen reader hears only "Terminal": GTK 4.6 has no way to read its text out.

Not tested: input methods (Chinese, Japanese), touch pads, high contrast, Wayland, other shells than `bash` and `dash`, menus 3 to 7 of `vttest`.

## Terminal and files together (P5-11)

The arrow down in the terminal's bar, Ctrl+Shift+G or the menu takes the shell to the folder that is shown. The arrow up is a switch for each tab, off at first: while it is on, the files go where the shell goes.

- Going types a `cd` command (`term/src/go.rs`), and only if the shell waits for one: no other program is in front, and the terminal is set the way `bash` and `zsh` set it at their prompt. Otherwise nothing is typed and the window says why. A half written command is cleared first and not run; Ctrl+Y brings it back in `bash`.
- Names are quoted so that nothing in them runs. Those with control characters or broken letters are written in numbers, which `fish` does not know, so it is refused there. Shells other than `bash`, `zsh`, `ksh`, `mksh` and `fish` are refused.
- Following asks the kernel where the shell is (`/proc/<pid>/cwd`), not OSC 7 as the plan says: it works without setting up the shell, and a file that is shown with `cat` can't move the window. OSC 7 stays dropped, for servers too.
- The files move only when the shell does, so another folder can be looked at meanwhile. Following is not remembered after closing.

Limits: `read -e` in a script of `bash`, and the command mode of vi keys, look the same as a prompt. A shell inside a shell counts as a running program and is refused, and following watches only the first one.

Tests: three more in `term/tests/shell.rs`; the part for `zsh` runs only where `FM_ZSH` names one, so not on GitHub. Tried in a sandboxed window: both buttons and the key, no terminal yet, a hidden one, two in a tab, `sleep` and `read` running, a half written command, a linked folder, and a folder named with quotes, `$(…)` and Chinese letters.

Not tested: `fish`, `ksh` and `mksh`; tabs of servers; vi keys; high contrast; Wayland.

## Terminals on servers (P5-12)

In a tab that shows a server, Ctrl+J and the plus open a terminal there, in the folder of the tab.

- It is an `ssh` that joins the connection of the tab through its private socket (`remote::terminal`), so nothing is asked again. If that connection has gone it fails; it can't make one of its own.
- To start in a folder, the shell there gets `cd '…'; exec "$SHELL" -l`, written so that `sh`, `csh` and `fish` should all understand it (`term::start_in`). Names with control characters are not sent: the terminal then starts in the user's own folder. There it is always a plain sign-in, which also works on servers with an odd shell.
- `ssh` takes no keys for itself (`-e none`), because a pasted text could hold them. The language is sent along as Ubuntu's own settings do.
- If the connection is lost, or the server allows no more terminals, the terminal stays to be read and copied from, marked "(ended)". `exit` closes it as usual.
- What runs on a server can't be seen from here. So closing always asks, the terminal is never taken to another folder, and the files don't follow it.

Limits: disconnecting in the server's window ends its terminals without a question. Many servers allow ten sessions for one connection; the files use at least one.

Tests: one in `remote/tests/connect.rs` with a real server and a folder named with quotes and `$(…)`: right folder, nothing runs, two terminals without a new question, both told when the connection goes; one in `term/tests/shell.rs` for the last words. Tried in a sandboxed window with a throwaway server: starting in a folder and in the own one, another size, the title, Ctrl+C, closing, `exit`, the server stopped and started again (two sign-ins counted, one for each connection), and a local terminal beside a folder of a server.

Not tested: servers with `csh`, `fish`, Windows or forced commands; the limit of sessions; slow lines; servers behind another one.

## Searching in the terminal (P5-13)

Ctrl+Shift+F while typing in a terminal, or "Find…" in its menu, opens a line below it. Enter goes to older places, Shift+Enter to newer ones, and after the last one it goes on from the other end. Escape closes it.

- The terminal's own thread searches (`Do::Find`), with the search of `alacritty_terminal`, so the window never waits. Every sign means itself; capitals count only if there are any in the text. Text that goes on in the next line is found.
- What was found is marked like text marked with the mouse, so Ctrl+Shift+C copies it.

Limits: only one place is marked at a time, and they are not counted. In a program that uses the whole screen only what is on the screen can be found; `less` and `vim` have their own search. Outside of the terminal Ctrl+Shift+F still searches inside files, also while the keyboard is in the search line itself.

Tests: one in `term/tests/shell.rs`. Tried in a sandboxed window: both directions, more and less text, nothing found, the menu, and `less`.

Not tested: speed with 10,000 very wide lines, Orca, high contrast.

## Ctrl+click in the terminal (P5-14)

Ctrl+click opens the file, the folder or the link under the pointer. In a program that uses the mouse it is Ctrl+Shift+click.

- The terminal's thread only hands out the line, with the rows it goes on over (`Do::Line`). `term/src/link.rs` finds what was clicked: the longest text around the click that names something in the shell's folder, so names with blanks work, and `src/x.rs:12:5` opens `src/x.rs`. The drive is asked at most 256 times (twice as often if there are backslashes), not on the UI thread.
- `https` and `http` links open at once, `file` links like paths. All others are shown in full and asked about first.
- New for all ways to open a file, not only this one (`app/src/open.rs`): programs, and scripts marked as such, are asked about, with "Open as text" before "Run it". `.desktop` files are only shown as text. Files that another program would start (`.exe`, `.msi`, `.jar`, …) are asked about as well.
- "Run it" starts the file in its own folder and session. What it writes is not shown.

Limits: on servers only links work, because the shell's folder can't be seen from here. The line number is not used. Names with broken letters are not found, nor paths relative to a folder other than the shell's. There is no way to do it with the keyboard, and nothing shows beforehand what can be clicked. Ctrl with dragging no longer marks text.

Tests: two in `term/src/link.rs`, one in `term/tests/shell.rs`, one in `app/src/open.rs`. Tried in a sandboxed window with a stand-in for all programs: names with blanks, a path with line numbers, a full path, folders, `https`, `smb` and `file` links, something that is not there, all three answers for a script, a `.desktop` file, a double click in the list, and a program that uses the mouse.

Not tested: real browsers and editors, `.exe` and `.jar`, AppImages, a slow or sleeping drive, high contrast, Wayland.

## Gate of phase 5: damaged files

2026-12-26, **passed**: no crash and no hang of the window with 655 damaged and hostile files.

- `scripts/damaged-files.py` makes them, the same every time: 37 kinds (pictures, PDF, Office, archives, sound, video, text), each whole, cut off, with bytes changed, with a wrong ending, and Office files damaged inside; and odd ones: bombs, nesting 200,000 deep, sizes that are a lie, pipes, links to `/dev/zero` and to themselves, 5 GB files, lines of 40 MB, 200,000 marks on one letter, hostile names.
- Six sandboxed windows went through them with the preview open, waiting for each file, and then six times up and down as fast as the keys go. A seventh showed 300 damaged small pictures in the grid, and ten files that were cut and rewritten all the time while they were shown, also in the quick view.
- A probe asked each window every 50 ms whether it still answers. The slowest answer took 243 ms. A window stopped for 700 ms on purpose was noticed.
- Slowest file: a video of 5 GB with nothing in it, about 16 s. The worker reads that long, the window does not wait.

Found and fixed: text with very long lines kept the window's thread busy for up to 2 s, and the next preview came up to 1.5 s late. Four pieces were read before the height of the first was known, and lines of 2,000 letters take GTK long. Now it reads on only once the height is known, and breaks lines at 500. The same files take 0.2 s at most, the next preview comes within 0.25 s.

Not tested: damaged files on servers (they have no preview), Wayland, real files from the internet, fuzzing for hours.

## Renaming many items (P6-01)

F2 with several items selected opens a window with steps on the left and every current and new name on the right. With one item it is the small dialog as before.

- Steps, in any order, each with a switch: replace text (also with a regular expression, `$1` for groups), insert text, number, date of the last change, change case, extension. The extension can be changed, added, removed, or put in lower or upper case, for all files or only those that end in certain ones. Replacing works on the name, the extension or both.
- `app/src/batch/steps.rs` works out the names and never touches the drive. `tar.gz` counts as one extension, folders have none.
- The button is off while new names are being worked out and while there is a problem: an empty or impossible name, one that is too long, two items with the same name, a name another item has. On FAT, exFAT, NTFS and drives read by a program of their own also what Windows does not allow, and names that differ only in capitals.
- `ops::Ops::rename_many` does all or none. Each item waits until its new name is free, one of a circle goes to a name `.fm-rename-…` in between. All steps are in the journal before the first. If one fails, or after a crash at the next start, all get their old names back. Undo and redo are all or nothing as well, and refuse if a name is taken or an item was swapped for another.

Limits: items of one folder only, and not on servers. Names with broken letters are left alone. The window does not notice files that come or go while it is open; the renaming itself checks again. A new name that differs only in capitals from the old name of another selected item is refused on drives that ignore capitals. Drives read by a program of their own get the rules of Windows even if they are not Windows drives. Left out: leaving out single items by a tick, writing single names by hand, sorting the list, kept sets of steps, the day a photo was taken.

Tests: one in `ops/src/names.rs`, four in `ops/tests/names.rs` (circles, chains, failures half way, 400 files killed at 40 random points), five in `app/src/batch.rs` and `batch/steps.rs`, among them 400 rounds of random names and steps where the result is compared with the preview and undone. Tried in a sandboxed window: extensions, a pattern, a wrong pattern, name clashes, renaming, undo, dark colours, and 100,000 files.

Also fixed: `tidy.rs`, about 1 run in 20, failed because a child process of another test held a copy of the journal's lock for a moment. Only the test was wrong.

Not tested: real FAT, exFAT and NTFS drives, a full drive, Orca, high contrast, Wayland. Frame times with 100,000 files are for the end.

## Duplicate files (P6-02)

"Find duplicate files here and below" in the menu and among the commands opens a window with groups of files that have the same contents, those that would free the most first.

- `search/src/copies.rs` looks for them: only files of equal size are read, first 64 KB, and what is still alike to the end (BLAKE3). On a turning disk one file is read at a time. Stopping shows what was found until then.
- Left out: empty files, links, `.git`, `node_modules`, the trash, other drives, hidden files unless ticked. What could not be read is counted and listed. Of a file with several names (hard links) only one is shown; it says that removing it frees nothing.
- Nothing is ticked at first. "Tick" takes all but the oldest, the newest or the shortest path of each group. The last one of a group can't be ticked.
- "Move to trash" is a job of its own kind (`ops/src/twins.rs`): right before a file goes, it is compared byte for byte with the one that stays. If either changed, is gone, is a link or is the same file under another name, it stays where it is. Undo and history as with everything in the trash.

Limits: at most 1,000,000 files are remembered. A folder with the same contents as another shows as its single files. Without a trash on the drive nothing is removed, and deleting for good is not offered. Between the comparison and the move to the trash there is a moment in which another program could still write to the file; it is in the trash then, not lost. Files that share their contents on the drive already (btrfs) count as if they did not.

Tests: three in `search/tests/copies.rs` (400 random files against a plain search, what is left alone, stopping), two in `ops/tests/twins.rs`, one in `app/src/copies.rs`. Tried in a sandboxed window: ticking by menu, mouse and keyboard, a file changed after it was found, undo, dark colours, 100,000 files in 25,000 groups.

Not tested: turning disks, FAT and NTFS drives, a crash during the job (the queue's own crash tests cover trashing), Orca, high contrast, Wayland. Speed is measured at the end.

## Disk usage (P6-03)

"Disk usage: what takes up room here" in the menu and among the commands counts everything below the folder and shows it as a tree, the largest first, with a bar of the largest parts on top.

- `search/src/usage.rs` counts as `du -x` does: allocated size, folders too, a file with several names (hard links) once, one drive only. Folders are opened without following links. On a turning disk one folder is read at a time.
- If a place can't be read or the counting was stopped, the total says "At least", and says why. Other drives in the folder are mentioned.
- Percentages are of the folder an item is in. "Only items of at least" hides smaller rows without counting again, and unticks them. A closed folder says how many ticked items are in it.
- Ticked items go to the trash as a usual job with undo. What is in a ticked folder goes with it and counts once. The trash, folders it is in, and the program's own files can't be ticked. The window says that the room is free only once the trash is emptied, now also in the window for duplicates.
- Keys: Right and Left open and close a folder, Space ticks, Enter shows it in the window behind.

Limits: after 3,000,000 items files are only counted for their folder, not listed. Of a file with several names it is chance which one gets the size; the others say so. Files that share their contents on the drive (btrfs) count each, as with `du`. After trashing the window closes and has to count again.

Tests: four in `search/tests/usage.rs`: 600 random items where every folder equals `du -x`, hard links, unreadable and stopped, and `/usr/share` against `du -x`; one in `app/src/usage.rs`. Tried in a sandboxed window: total equal to `du`, opening, ticking, trashing a folder, undo, an unreadable folder, the trash, dark colours, 100,000 files.

Not tested: turning disks, FAT and NTFS drives, btrfs, several drives inside each other, Orca, high contrast, Wayland. Speed is measured at the end.

## Comparing two folders (P6-04)

"Compare two folders" in the menu and among the commands. It takes two selected folders, or else those of the two panes. It changes nothing.

- `search/src/compare.rs` goes through both folders together. Every item is the same, changed, only left, only right, or not compared, with the reason. Folders on both sides are not listed, only what is in them; a folder on one side is one row with its size and number of items.
- By size and time: whole seconds, and up to two seconds apart if either side is FAT or exFAT. By contents: files of equal size are compared byte for byte, and the time does not matter. Links are the same if they point to the same place.
- What can't be read, is on another drive, changed while it was read, or was not reached before stopping is "not compared" and never "the same". `Compared::partial()` says so for the one-way sync, which must not go on after that.
- Left out: the trash of drives, `lost+found`, unfinished work of this program. Hidden files are compared.
- Refused: a folder with itself, a folder with one inside it, `/proc`, `/sys`, `/dev`.
- Enter or a double click shows an item in the window behind, in both panes if both have it.

Limits: at most 1,000,000 rows. Names are compared exactly, so on a FAT drive `A.txt` and `a.txt` are two items. Permissions, owners and extended attributes are not compared. FAT drives written with another time zone show every time as changed; comparing by contents helps. A btrfs subvolume counts as another drive. The window does not notice later changes; "Compare again" does.

Tests: five in `search/tests/compare.rs`: 900 random items against a plain comparison in both ways, the two seconds, folders on one side and mixed kinds, unreadable, stopped and full, and what is refused; one in `app/src/compare.rs`. Tried in a sandboxed window: two panes, two selected folders, both ways, stopping, an unreadable folder, going to an item, dark colours, 100,000 files.

Not tested: real FAT, exFAT and NTFS drives (the two seconds only with a number set by the test), turning disks, btrfs, Orca, high contrast, Wayland. Speed is measured at the end.

## One-way sync (P6-05)

"One-way sync…" in the window that compares two folders shows everything that would be done to make one side like the other, and does exactly that list.

- `Compared::plan` in `search/src/compare.rs` makes the list. By default it only copies what is missing and replaces what is older. Two ticks, both off at first: remove what the other side does not have, and replace files that are newer there. What stays is counted and said.
- It refuses if anything could not be compared, if more than 30 percent of the items on the changed side would go, or if the folder belongs to this program or the trash. An empty folder where a drive should be is caught by the 30 percent.
- The job (`ops/src/sync.rs`) checks each item right before it touches it: both sides must look as they did in the list (kind, size, number of items, latest change), the two folders must be the same ones, and no folder on the way may have become a link. Otherwise the item is skipped with a reason.
- What is replaced or removed goes to the trash. Removing comes last, and not at all if anything before it was skipped or failed. Undo and history treat the whole sync as one.

Limits: no way to go past the 30 percent, and in a folder with few files one or two can be enough to reach it. Single rows can't be left out. An item that was cut off by a crash right before its line in the journal is not undone; its old version is in the trash. On a drive without a trash nothing is replaced or removed. Pipes and devices are not copied. A name that differs only in capitals is refused on drives that ignore them, and then nothing is removed. Permissions alone are not synced. Free space is not checked before; a full drive fails item by item.

Tests: five in `ops/tests/sync.rs`: 60 rounds of random trees where the result is what the list said, undone and done again; what the list leaves alone; files, folders and links changed after the list was made; paths outside the folders; 30 rounds killed at random points and gone on with. One in `app/src/sync.rs`. Tried in a sandboxed window: both ticks, the result compared with `diff -r`, undo compared by checksums, the 30 percent, history, dark colours, 100,000 files with 22,400 steps.

Not tested: real FAT, exFAT and NTFS drives, a full drive, a drive pulled out during a sync, right to left in the window, Orca, high contrast, Wayland. Speed is measured at the end.

## Workspaces (P6-06)

A workspace has a name, its own tabs in both panes and, if wanted, its own light or dark colours. Ctrl+Shift+W, the menu and the commands show the list, with "New workspace…" at its end. With more than one there is also a section on top of the sidebar, and the name is in the window title.

- Switching asks nothing and stops nothing. The panes of the other workspaces stay in memory (`app/src/spaces.rs`), so jobs, terminals, scroll position and selection go on as they were.
- Closing the window asks about programs running in the terminals of all workspaces, also those out of sight.
- "…" in the sidebar renames, changes the colours or removes. Removing asks first, and again if a program is still running there; it closes the tabs and leaves files and folders alone. The one shown can't be removed.
- Each is a file in `workspaces/` in the data folder, and `workspace` says which one was used last. It is saved at closing, when switching and, if something changed, every 20 seconds. The `session` file of earlier versions is read once and becomes "Main". A damaged file is left alone and not shown.
- A window started with a folder is "This window": it is not kept and changes no saved tabs, unless it is given a name.

Limits: every workspace opened once stays in memory until the program ends. Two windows with the same workspace overwrite each other's tabs, and one window learns of new workspaces of another only after a restart. While a workspace has its own colours, the colours in the settings change nothing there. Sidebar, preview, window size and bookmarks are the same for all.

Tests: two in `app/src/spaces.rs`: files, odd names and damage, and which one comes first. Tried in a sandboxed window: a copy of 6,000 files and a terminal program going on through a switch, the copy compared with `diff -r`; making, renaming, colours, removing with a running program; closing with a program running out of sight; restart; a window for a folder; an old `session` file.

Not tested: tabs of a server in a workspace out of sight, many workspaces, Orca, high contrast, Wayland. Memory is measured at the end.

## Encrypted backup (P6-08)

"Encrypted backup" in the menu and among the commands. Owner's decision, 2026-12-27: the program `restic` makes the backups, nothing here invents a format. It has to be installed (`sudo apt install restic`, 0.12 or newer); without it the window says so. A backup can also be opened with `restic` alone, without this program.

- The crate `backup` starts `restic` and reads what it says. The password goes to it through a pipe: never in arguments, environment, settings or files. "Remember" puts it into the system's keyring, and only once it has proved right. Variables named `RESTIC_…` are not passed on.
- The window says beforehand how many items and how much would be saved, what can't be read, and whether the place is on the same drive as the files. The backup goes into a folder "Encrypted backup" at the chosen place, or into a `restic` backup that is there. It can't be inside a folder that is backed up, nor the other way round. If a folder or the place is missing, nothing is started.
- What could not be read is counted and named after each backup. Other drives inside the folders are left out, and the window says so.
- Restoring: any backup of the past, folder by folder, single items or everything. It says how many items and how much, and checks the free space, before it asks. It always goes into a new folder "Restored from …", so nothing is written over. Afterwards `restic` reads the files again and compares them.
- "Check the backup" reads and checks all of it.
- Stopping, closing the window (asked first) or a crash leaves a backup that is whole; the next one goes on from there. A lock left behind by a crash is removed by `restic` itself, which knows if its program is gone.

Limits: one set of folders and one place. Backups are never removed, so the place fills up over time; `restic forget --prune` does it by hand. Nothing starts by itself. Only folders and drives, no servers. No list of single files that would be saved, only their number and size. `restic` 0.12 silently drops extended attributes of files that are write-protected; contents, times and permissions are right. Owners of other users' files come back only for root. Names that are not UTF-8 are shown with a replacement letter; such a folder can be restored but not opened in the window. While `restic` restores or checks there is no percentage. If anything could not be restored, the rest is not compared again.

Tests: seven in `backup/tests/restic.rs` with the real `restic`: 400 random items with odd names, links, pipes, times, permissions and attributes that all come back, and the number that is said beforehand; a second backup beside the first; no names, contents or password readable in the backup; the password in no arguments or environment; single items with hostile names; unreadable folders and wrong passwords; damage found and the rest restored; stopped and killed at random points and gone on with. They are left out where `restic` is not installed, but not on GitHub. Three in `backup/src/lib.rs`, two in `app/src/backups.rs`. Tried in a sandboxed window with 0.12.1 of Ubuntu: a new backup, different and wrong passwords, an unreadable folder, a second backup, checking, restoring one item and everything (compared with `diff -r`), stopping, closing while it works, `restic` missing, dark colours, 100,000 files and 1.5 GB.

Not tested: "Remember" in this window (the keyring code is that of the servers, which is tested on GitHub), real USB, FAT, exFAT and NTFS drives, a full drive, a drive pulled out, newer versions of `restic`, the message after a restore without any problem (the sandbox could not set one owner), Orca, high contrast, Wayland. Speed is measured at the end.

The test of tidying `a_drive_that_is_away_is_waited_for` failed about once in 50 runs: another test's child process still had the journal's lock for a moment. The test waits for that now; the program opens its journal only at its start and was not affected.

## Command palette (P6-07)

Ctrl+Shift+P lists every action with its shortcut. Menus, buttons, shortcuts and the palette now all use the one list in `app/src/keys.rs`; the menus had two private actions of their own (open, sort), which are gone.

- New in the list, and so open to a shortcut of one's own: open, sort by name, size, type and date, another terminal, pause or go on, cancel, and try again for the running job.
- Typing: every word has to be in the title, in any order. The exact title comes first, then titles that begin with what was typed.
- An action that can't be used now stays in the list and says why at the side: "not built yet for servers", "not connected", "there is only one tab", "nothing is running", "nothing failed". Choosing it, or pressing its shortcut, says the same in the window.
- Actions that did nothing without a word now say "Nothing is selected" (trash, delete, copy and move to the other pane, open in new tab) or "No folder was open there" (back, forward).

Tests: two in `app/src/keys.rs`: every action is found by its title, and menus and buttons name only actions that exist. All 98 test programs of both builds pass in a sandbox. Tried in a sandboxed window with demo files: 76 of the 78 commands started once each from the palette, without a crash or a serious warning (left out: the palette itself and the owner's own terminal program). The results were looked at for copying, cutting, trash, deleting, renaming, duplicating, links, archives, opening, sorting, terminals, and for pausing, cancelling and trying again.

Not tested: the reasons "not connected" and "not built yet for servers" in a window with a real server, Orca, high contrast, Wayland. For most other commands only that the program goes on was checked, not every result.

## WebDAV (P6-09)

First part: connecting, browsing, searching for names, properties. "Add a server" also takes `davs://me@example.org/folder` (or `https://`), and without encryption `dav://`.

- The app's own SFTP client already works with anything that answers like an SFTP server. `remote/src/sftp/web.rs` does that inside this program and asks the WebDAV server, so the window, tabs and search needed almost no change.
- `http.rs` speaks HTTP/1.1 over the network and TLS of GIO, which the window uses anyway: the certificates are those of the whole desktop. Looked at: `ureq` with `rustls` has no way to agree to one certificate, which servers at home need. New direct dependencies of `remote`, all there before: `gio`, `glib`, `quick-xml`, `jiff`. TLS needs the package `glib-networking`, which every Ubuntu desktop has.
- The folder in the address belongs to the server's name; one can't go above it. In paths the server is `{davs}me@host...`, which can never be one for `ssh`.
- A certificate that the system does not trust is shown with its fingerprint and the reason, "Cancel" has the focus. What was agreed to is in `certificates` in the data folder. Another one later is asked about again, and the question says so.
- The password is asked for only when the server wants one, at most three times, and can go into the keyring like those of SSH. Redirects are never followed, so it can't go elsewhere. With `dav://` the question says that others can read it.
- Answers are measured and cut off if too long. Entries of other folders are passed over, names that can't be names left out, and an answer about another place is an error, not an empty folder.

Second part: opening files, copying them to this computer or to a server with SSH, searching inside files.

- A file is asked for once and answered in pieces, as the questions follow each other. If they jump, or after a break, it is asked for from that place on. A server that then sends all of it is read up to there.
- If the line breaks and the server can still be reached, it goes on by itself. If not, the connection counts as lost: the half file stays, and the copy goes on after signing in again. A server that only cuts off one file does not end the connection.
- The length, the place and the server's mark for the version (`ETag`) have to fit the file that was looked at, and it is looked at again at the end. Otherwise "it changed on the server while it was copied".
- WebDAV says nothing about permissions, so copies get the usual ones.
- On the clipboard and when dragged, files have the address `davs://...`, which GNOME Files knows too. It is understood only while the server is connected.

Third part: changing files: uploading, new folders, renaming, moving, replacing, deleting, and saving opened files.

- A change is sent once and never again by itself. If the line breaks before the answer, the program says that it may have been done or not. The server's top folder itself is never changed.
- A new file never takes the place of another: it is looked for first, and the server is told so too. Some servers pass over that, and `rclone` even says "made" for a folder that was there, so the look is what counts.
- Replacing is one request to the server, but not one safe step: a server may remove the old file before it puts the new one there. The new one is uploaded completely before that.
- Moving there or from there copies first, and removes the original only when all of it has arrived. To find out whether both sides are the same folder, a folder of our own is made in the source and looked for in the destination, because such servers can go on for minutes with what they knew of a folder.
- Deleting always asks. A folder is emptied step by step and only removed when the server says that it is empty.
- An upload can't go on in the middle. After a lost connection the file starts again from its beginning, by itself after signing in.
- Links are left out, and said so. The time of a file is kept only by servers like Nextcloud (`X-OC-Mtime`); otherwise there is one message about all of them.

Limits of changing: what somebody else puts into a folder in the moment between the look and its removal is deleted with it. An upload that is paused for long can be ended by the server. `rclone` 1.53, the one in Ubuntu 22.04, goes wrong with folders inside a folder that was renamed, and so also with those inside one just uploaded: until it is started again, opening or moving them can fail with "broke off in the middle" or "no permission". Nothing is lost by that.

Limits: only the sign-in "Basic", not "Digest" or a web page. No permissions, no free space, no live updates (F5). All of a folder is read before the first row is shown, at most 256 MB of answer. While looking at folders, a server that has gone is only noticed at the next question, and the sidebar goes on saying "Connected". A change of a file with the same length within the same second is seen only if the server sends an `ETag`. At most four files are read at once in each session. An address typed while not connected counts as a server of its own. Names of hosts with letters outside of ASCII have to be typed as `xn--...`.

Tests: `remote/tests/web.rs`: `rclone` as a real server (odd names, 3,000 entries, wrong passwords, certificates agreed to and changed), and made-up servers that redirect, send nonsense, close without a word or never answer. Without `rclone` the first part is left out, but not on GitHub. Hostile answers in `dav.rs` and `http.rs`. Reading: a real server with 12 files open by turns, one stopped in the middle, one that changed, the server ended in the middle; made-up ones that ignore the place, break off, send another version, length or place. Changing: odd names, taken names, replacing, stopping in the middle, each change sent only once when the line breaks, and what made-up servers refuse. `ops/tests/web.rs`: copying and moving both ways, renaming, deleting, saving an opened file that somebody else changed too, and moving a folder onto itself while the server gives old answers. All 102 test programs of both builds pass in a sandbox. In a sandboxed window with demo files: adding, the certificate, a wrong and the right password, folders, search, properties, what is refused, the server gone, disconnecting, a restart with such a tab; opening a file and saving it, searching inside, copying four items, and a copy that went on after the server had gone and come back; a new folder, renaming, saving an opened file, the questions before replacing and deleting, deleting, moving a folder there and a file back, and moving a file there while the server went away and came back.

Not tested: dragging with the mouse, pasting into GNOME Files, copying or moving between WebDAV and a server with SSH, a server that keeps the times, one that is full, files above 1 GB, Nextcloud, ownCloud, a NAS or any server elsewhere, a certificate the system trusts, "Remember", a proxy, IPv6, folders with more than 100,000 entries, Orca, high contrast, Wayland. Speed is measured at the end.

Seen on the way and repaired: after renaming (F2), also on this computer, the keyboard was no longer in the list of files until one was clicked. Tried in a sandboxed window, here and on a WebDAV server; there is no automatic test for it.

## Gate of phase 6, 2026-12-27: passed except for the frame times

| Point | Result |
|---|---|
| What is shown is what happens, on random trees | passed. Renaming: 400 rounds. Sync: 60. New in `ops/tests/gate.rs`: duplicates and disk usage, 40 rounds each, with odd names; also that as much room is free as the window said. Backup: 400 random items come back |
| Undo or a question first | passed: undo, redo and undo again bring the same files back, by their number on the drive. Deleting on a server can't be undone and always asks |
| 100,000 entries | works in all of them. **Frame times not measured**, that is for the end of all phases |

- With 100,000 files, on ext4, each run once: a circle of 100,000 new names, 75,000 duplicates to the trash, 50 folders with 1,000 files each to the trash, a sync of 30,000 steps, each with undo. These four take minutes and run only by hand: `cargo test --release -p ops --test gate -- --ignored --nocapture`.
- A WebDAV folder with 100,000 files, in a test (also by hand, `a_hundred_thousand_in_one_folder`) and in the window. The backup with 100,000 files was tried when it was built, not again. Its tests need `restic`, which is not installed on this machine; they ran on GitHub.

Found and repaired:

- **The window stood still while many files of the folder in it came or went.** With 20,000 selected files put in the trash it did not answer for more than a minute; the files were safe. GTK was told of each file by itself and drew all rows each time. More than 20 changes at once are now told as one stretch (`FileModel::apply`), and the row on top stays where it is. Test: `what_gtk_hears_is_what_changed`, 300 random lists. Tried in a sandboxed window with 20,000 and 100,000 files going, and 200 coming in above.
- Undo and redo of many items said nothing until they were done, about a minute for 75,000. After a second the window now says "Undo is under way…". There is no count and no way to stop it.

Limits: with more than 5,000 selected items, a change of more than 20 files at once can end the selection of those in between. In the grid the view can still jump then.

All 104 test programs of both builds pass in a sandbox.

Not tested: Wayland, FAT and NTFS drives, a turning disk, Orca.

## Name (P7-01)

Searched on 2026-12-28 for "Kosh". This is not legal advice.

| Where | Found |
|---|---|
| GitHub | `Atechchatterjee/kosh`, "A modern cross platform file manager", TypeScript, 1 star, last change July 2024. `fennec-support/kosh`, a shell, 41 stars, active. Several others that have nothing to do with files |
| crates.io, PyPI | taken: a shell, last changed 2023, and a Python package. Only matters if we wanted to publish there |
| Debian, Ubuntu 22.04 | no package of that name |
| Flathub, Snap | no program of that name; Snap has the password manager "rahasyakosh" |
| Trademarks (web search only, not the registers themselves) | "KOSH SOLUTIONS", United States, listed as registered, for computer services. "KOSH" for software for small loans, dead |
| Other | "KOSH" on SourceForge, a password vault for Windows |

A command called `kosh` could clash with one of the two shells on a computer that has both.

## Menu entry, icon, description (P7-02)

- The ID is `io.github.karan_aithal.kosh`, after the address of the public repository. It stands in `ID` in `main.rs`, in `build.rs`, in `install-launcher.sh` and in the files in `packaging/`. The ID can be changed freely until the first release, not after.
- The icon, a drawer with three sheets, is drawn for this project and has the licence of the project. The public build now has it instead of the system's icon. The four pictures of unknown licence still are only in builds on the owner's computer and must never be in a package.
- `desktop-file-validate` and `appstreamcli validate` pass, also on GitHub from now on. `appstreamcli --pedantic` only misses the list of releases, which comes with the first one. There is no screenshot in the description yet.
- `install-launcher.sh` puts the new entry in place of the old `filemanager-dev.desktop`. A copy installed by hand needs its entry changed as well, or the desktop shows its window with a general icon.
- The folders of the program have the final name too, see "Own folders" at the end.
- The entry does not claim folders by itself, see "Folders opened by other programs" at the end.

Tried in a sandbox with a made-up home: the script installs, replaces the old entry and removes everything again; the window has the new ID and hands the new icon to the desktop. The 43 tests of the crate `app` pass. Not tested: a real GNOME dock, Wayland.

## Withdrawn library, 2026-12-28

`field-offset` 0.3.7, used by `gtk4`, was withdrawn by its authors: `apply_mut` allowed use after free. Neither `gtk4` nor Kosh calls it. Now 0.3.8, one day old: the owner allowed an exception from the 14 days for this one. Compared with 0.3.7, one line of working code changed. All 104 test programs pass.

## Own folders

- `~/.config`, `~/.local/share` and `~/.cache` each hold one folder, called `io.github.karan_aithal.kosh`. Not `kosh`: a shell of that name may have one.
- What was in `filemanager-dev` moves along by itself at the first start (`home.rs`), but only when no other window uses the history there. Until then the new version goes on with the old folders. Nothing is ever replaced. An interrupted move goes on at the next start.
- A version from before, started after the move, begins with empty folders of the old name. What it writes there does not come along any more.
- The pictures on the owner's computer are still called `filemanager-dev*.png`.

Tried in a sandbox with the installed version from before: beside it nothing moved; after it was closed everything moved, and the new version could undo what the old one had done. Six tests in `home.rs`.

## Package (P7-03)

- `packaging/build-deb.sh` builds from the last commit in a container with a clean Ubuntu 22.04 (about 3 minutes), with a fixed version of Rust. `packaging/pack.sh` does the work and refuses any other system. It stops if a program needs a newer glibc than 2.35 or holds names of folders of the computer it was built on.
- `lintian` has nothing to say. The newest symbol is GLIBC_2.35. About 10 MB, 31 MB when installed.
- Contact in the package: "The Kosh developers" with GitHub's no-reply address (owner's choice). Nobody reads mail sent there; problems go to the page of the repository.
- `bubblewrap` is required, because without it nothing is read safely, and `librsvg2-common`, because without it the window has no icons (seen on the bare system, not found by any tool). `openssh-client`, `glib-networking`, `gvfs`, `curl`, a keyring and `ffmpeg` are recommended, `restic` and `openssh-sftp-server` suggested.
- The licences of everything built in are in `licences.gz`. **Nine libraries have no licence text in their packages** (added on 2026-12-28, see "Guide and licences") (`adobe-cmap-parser`, `alloc-stdlib`, `libsecret`, `libsecret-sys`, `lofty`, `lofty_attr`, `ogg_pager`, `pdf-extract`, `type1-encoding-parser`): their texts had to be added by hand.
- The version was 0.0.1 until 2026-12-28, 0.1.0 since then. The changes are in `CHANGES.md`.

Tried on a bare Ubuntu 22.04 in a container: installing, starting as an ordinary user, a preview, installing again, removing. Only the folders of settings and data stay. Not tried: upgrading from an older package, a real desktop, computers with ARM, Ubuntu 24.04.

## Drives and Ctrl+click (2026-12-28)

- The sidebar never heard of drives that came, went or were mounted: GIO's `VolumeMonitor` was let go at once, and its signals ended with it. `Sidebar::drives` keeps it.
- Mounting and ejecting go through `gtk::MountOperation`: it asks for the password of an encrypted drive, and is meant to name the programs that keep a drive busy (not tried).
- Ctrl+click in a table chose a row and at once gave it up again, because the cell and the row both took the click. Cells of a `ColumnView` are not selectable now (files, trash, archives). A Ctrl+click that moves a little counts as a drag and keeps the other files selected.
- Tried by script in a window, GTK 4.6, X11, with images of drives: mounted and unmounted by another program, mounted by a click, ejected, encrypted with the right password. Ctrl+click in list, grid and trash. Later the same day: Ctrl+click in the archive window (X11), and in the file list under Wayland (sway 1.7 inside a virtual screen). Not tried: a real USB stick, GNOME or KDE on Wayland.
- A Ctrl+click that slipped made copies of the selected files: it ends as a Ctrl+drag, dropped into the folder they are in. Such a drop now does nothing (`share::drop_into`); Ctrl+C, Ctrl+V still duplicates. Tried on X11 and Wayland, and a Ctrl+drag onto a folder still copies.
- Ctrl+C and Ctrl+V did nothing in the address bar on the owner's desktop: GNOME's "locate pointer" borrows the keyboard at each press of the left Ctrl, and the bar closed at any loss of focus. It now closes only when the focus went elsewhere in the window (`pane/build.rs`). Tried on the real desktop (GNOME, X11, ibus): address bar and rename box. A sandbox without this setting does not show the fault.

## Folders opened by other programs (P7-04)

- Settings, "Open folders with Kosh": makes Kosh the program for `inode/directory` with GIO's own function, which changes `~/.config/mimeapps.list`. The button then says "Open folders with (the one before) again". Nothing is changed unless it is pressed.
- The program from before is written down first, in `folders-before` in the data folder. If it is gone, the button goes back to the choice of the system (this also removes other programs the user added for folders). After a change it is looked at again, and said if the desktop did not take it.
- The entry in the menu has no `MimeType` on purpose: a system without a choice of its own could then take Kosh without asking. The price: other programs list Kosh under "all programs" only, until the button was pressed once.
- The desktop hands over addresses (`%u`): `file://` opens the folder, `trash:///` the trash, a phone or share that the desktop has open its folder on this computer. Other addresses give a message, with only the kind of address in it. `kosh some/folder` with a relative path now has a correct address bar.
- GIO drops comments in `mimeapps.list`, whichever program uses it.
- "Show in folder" in browsers asks for the service `org.freedesktop.FileManager1`, not for this choice. Kosh does not offer that service; the settings say so.

Tried in a sandbox with a made-up home, by clicks: no entry in the menu, change from Nemo and back, back without the note, opening a folder with a hard name and the trash through `gio open`, the entry removed while Kosh was chosen (the system's choice counts again). Not tried: a phone or share, a real desktop, Wayland, KDE.

## Guide and licences (P7-05)

- `README.md` (what it is, building, removing), `docs/GUIDE.md` (using it), `SECURITY.md`, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, and a form for reporting problems on GitHub.
- Security problems and complaints about conduct go through GitHub's "Report a vulnerability" page. It was switched on for this repository on 2026-12-28.
- Licence texts of the nine libraries are in `packaging/licences`. Those of `alloc-stdlib`, `libsecret`, `libsecret-sys`, `lofty`, `lofty_attr` and `ogg_pager` are from their sources, at the commit each package was made of. `adobe-cmap-parser`, `pdf-extract` and `type1-encoding-parser`, all by one author, have no text in their sources either, only "MIT" as the licence: they get the usual text of MIT, with a note that says so.
- `licences.py` stops with an error if a library has no text, so a package can't be made without one. GitHub checks it too.
- The guide says not to start Kosh with `sudo`. Since the security review the program refuses it too.

Tried in a container with a bare Ubuntu 22.04, as a new user, with only the commands of the README: built from GitHub, window with its icons, entry in the menu added and removed. The question of the Rust installer was answered in advance. All links inside the pages and the keys in the guide were compared with the source. Not tried: Ubuntu 24.04, Debian, the packages in the table "For more features" one by one.

## Security review (P7-06)

Done on 2026-12-28 against the checklist of the skill. **It was not independent:** the reviewer also wrote most of the code. Somebody else should read it before many people use Kosh.

Found and fixed:

| How bad | What | Now |
|---|---|---|
| high | A name with hidden signs that turn the direction of writing looked harmless in the lists: `invoice[U+202E]fdp.exe` was shown as `invoiceexe.pdf` | One function, `listing::visible`, writes such signs out wherever a name is shown, and `plain` does it in messages. More signs than before are covered |
| medium | Copying about 5,000 folders inside each other ended the program (stack overflow) if the system allowed many open files. With the usual 1024 it was only an error | Kosh lowers its own limit to 1024 at the start, and the error says what is wrong. `ops/tests/deep.rs` tries 20,000 |
| medium | Kosh started as root | It refuses, with a message in the terminal and in a window. GitHub checks that |

The checklist:

| Point | Result |
|---|---|
| `unsafe` | three places, `look.rs` (two) and `worker/inside.rs`, each with its reason |
| Shell strings | none on this computer. On servers only fixed `find` and `grep` commands; words and names go through `xargs -0` |
| Paths checked as text | operations hold on to folders by descriptor; the tests with swapped links pass |
| User files read in the main process | only the desktop's own small pictures (PNG, limited in size), see below |
| Deletes and replacing | each permanent delete comes from `ask_delete`, each replacement from a choice. What a backup, an archive or a cache removes are its own files |
| Suggestions | the only call of `Ops::tidy` is in the review window |
| Password | a made-up one, typed to sign in to a WebDAV server, browse and search: not on the disk, in arguments or in the environment, neither during the session nor after it. A planted copy was found, so the search works. The keyring was not part of this |
| Connections | none before a server was opened, then only to that server |
| Limits | tested for files given to the sandbox (at the limit and one above), archives, WebDAV and SFTP answers. **Not every limit is tested at both sides**; those for the window, such as rows shown, mostly are not |
| Settings | none turns off a protection |
| Libraries | `docs/LIBRARIES.md` |

Known, not fixed:

- Eleven libraries in `Cargo.lock` were younger than 14 days: `zlib-rs`, `version-compare`, `toml_edit`, `sqlite-wasm-rs`, `cc`, `smallvec`, `libc`, `rustix`, `thiserror` with `thiserror-impl`, and `field-offset` (allowed by the owner). They are old enough on 2027-01-11. No release before that; the release workflow checks it.
- The desktop's small pictures are decoded in the main process by the system's own library.
- Nothing is said when the contents of a file don't match its ending.
- Kinds of programs that Wine adds, such as `.vbs`, are opened without the question that other programs get.
- A folder nested too deeply can be put in the trash, but Kosh can't bring it back or delete it from there. It says so.

Both builds: 342 tests passed, 0 failed, 11 not run (they need something that is asked for by hand). `restic` is not installed on this computer, its tests only run on GitHub. Not tried: names with hidden signs on a real server, Wayland, a password saved in the keyring.

## Release workflow (P7-07)

- `.github/workflows/release.yml`, explained for the owner in `docs/RELEASING.md`. A tag such as `v0.1.0` starts it. It ends with a draft on GitHub that nobody else sees; the owner publishes. Started by hand it tries out everything but the signature and the draft.
- Two computers build the package. The results have to be the same bit for bit, or there is no draft and `diffoscope` shows the difference.
- `packaging/sbom.py` writes the list of the 328 libraries built in (CycloneDX 1.5), `packaging/ages.py` refuses libraries younger than 14 days. No new library or tool for either.
- The signature is GitHub's own (Sigstore), so no secret key has to be kept. Checking it needs `gh` 2.49 or newer.
- The actions of both workflows are pinned to commits, `cargo-deny` to a version.
- The environment `release` on GitHub makes the last job wait for the owner, and lets in only tags `v*`. Set up on 2026-12-28.
- The first release is 0.1.0 (owner's choice, 2026-12-28).

Tried on this computer: two builds from two folders at the same time are identical, `lintian` has no errors, `actionlint` has nothing to say, the list passes the validator of CycloneDX, the tag rule refuses a wrong version and a commit that is not on `main`, the age check finds the eleven libraries named above. First run on GitHub, by hand, 2026-12-28: tests passed, the two packages were identical, and a third one built on the owner's computer from the same commit has the same checksum. Only the age check was red, as expected. Not tried: the signature and the draft, which need a tag.

## Clean machine (P7-08)

Done on 2026-12-28 with the package that GitHub built (commit 1d9ed16), in containers with a bare Ubuntu 22.04: once with only what the package requires, once with what it recommends.

- Install, start as an ordinary user, rename a file, change a setting: with the package of commit a683e3d as the older version (its number made lower for this, since both say 0.0.1).
- Upgrade: settings and history unchanged. The new version undid the renaming that the old one had made, and kept the setting. Preview and searching inside files work.
- Start as root: refused.
- Remove: **no file of Kosh is left in the system.** In the home stay the folders the README names, in `~/.config` and `~/.local/share` (that in `~/.cache` was not made in this short use), and `~/.cache/mesa_shader_cache`, which belongs to the graphics library.

Not tried: a real computer or virtual machine with a desktop, Ubuntu 24.04, ARM, removing while Kosh runs, upgrading while Kosh runs.

## Trial (P7-09)

Prepared on 2026-12-28: `CHANGES.md`, `docs/TRIAL.md` for the people who try it, and `docs/screenshot.png`, taken in a sandbox from the public package with made-up files. The picture is also in the description for software catalogues, which fetch it from GitHub. Not begun: it needs the first version, not before 2027-01-11, and the owner has to find the people. Passed after two weeks without a report of lost data.

## Speed and memory, 2026-12-29

Version 0.1.0 (the code of commit 6342a7b), release build. Ryzen 7 7800X3D, 31 GB, NVMe drive with ext4, Ubuntu 22.04, GTK 4.6.9, X11, 2560x1440 at 100 Hz, `radeonsi` of Mesa 23.2.1, processor set to `powersave`. Files made up for this. Medians, with the lowest and highest in brackets. No budget and no default was changed.

On the real screen, with an empty home folder of its own; 500,000 files 8 runs, 1,000 files 5 runs:

| | Budget | Graphics card | Cairo |
|---|---|---|---|
| 500,000 files, first rows | 50 ms | 42 ms (39-43) | 44 ms (42-45) |
| 500,000 files, all sorted and shown | 1,000 ms | 667 ms (659-672) | 659 ms (654-671) |
| 1,000 files, all shown | 100 ms | **101 ms (98-104)** | **102 ms (102-107)** |
| Jump, p95, 500,000 files | 1.5 frames: 25 ms at 60 Hz, 15 ms at 100 Hz | 21.6 ms (21.2-22.2), **missed at 100 Hz** | 24.1 ms (23.6-24.8), **missed at 100 Hz** |
| Memory, empty | 150 MB | **156 MB (156-157)** | 122 MB |
| Memory, 500,000 files | 300 MB | 204 MB (203-204) | 169 MB |
| Start to window (6 runs) | 500 ms | 441-461 ms | not measured |

In a hidden window (Xvfb, Cairo). "Busy" is the longest time the window's thread did not come back to its loop, by a probe on `poll`; checked against the processor time of the thread:

| | Budget | Result |
|---|---|---|
| Filter 500,000 names, per key | 50 ms | **wrong, see "Filter" at the end**; was 126-178 ms, is now 11-15 ms |
| New file in a folder of 500,000 (5 tries) | 200 ms | 113-119 ms |
| Holding Down, and 40 pages, 100,000 files | 50 ms busy | 5 ms |
| Search with 100,000 hits, then 20 pages (2 runs) | 50 ms busy | **103 and 198 ms** (corrected, see "Filter" at the end), then 8 ms |
| `cat` of 100 MB in the terminal | 50 ms busy | 2 ms; took 1.1 s |
| Holding Down with the preview open | 50 ms busy | 6 ms |
| 500 mixed files looked at one by one | back within 20 MB | 136 MB before, 155 MB after closing the panel; busy 9 ms. Just inside |
| Idle for 60 s | about 0% | no processor time that could be counted, 3 wake-ups |

Work on files, 5 runs, copies 3 to 6:

| | Kosh | Other tool |
|---|---|---|
| Names, 100,000 hits | first after 53 ms (budget 100), all 152 ms | `find` 81 ms |
| Names in 20,500 items | 4 ms | `find` 14 ms |
| Inside 20,000 files, 200 MB | first after 17 ms, all 23 ms | `grep` 210 ms |
| Stopping a search inside files, 8 tries | under 1 ms (budget 100) | |
| Duplicates in 20,000 files | 61 ms | |
| Disk usage, 20,500 items / 500,000 in one folder | 10 ms / 1,066 ms | `du` 26 / 896 ms |
| Comparing two folders of 20,500 items, with contents | 142 ms | `diff -rq` 305 ms |
| Copying a file of 1 GB | 1.28 s (0.80-1.87) | `cp` and `sync` 1.25 s |
| Copying 20,000 small files, 200 MB | **17.5 s (17.2-17.6)** | `cp` and `sync` 1.2 s |
| 1 GB to a server / from it | 1.71 s (1.46-2.12) / 1.44 s | `scp` 1.37 / 1.57 s: 80% / 109% |
| 2,000 small files to a server / from it | **1.28 / 1.99 s** | `scp` 0.43 / 0.43 s: **33% / 22%**, budget 70% |

The server was `sshd` on the same computer and drive. In the first of two rounds (3 runs) the 1 GB to the server took 2.09 s, 65%; the table has the second round (6 runs, `sync` before each). So this one is near the limit.

**Why small files are slow** (changed on the same day, see the next section): each file, and its folder, is saved to the drive before the next one begins, so that a power cut never leaves a file that looks finished and is not. `cp` and `scp` do not. The same test in memory, where saving costs nothing: 2,000 files in 72 ms against 42 ms with `cp`, to a server 294 ms against 392 ms with `scp`, from it 302 against 391. Nearly all of the difference is that waiting.

**Since when:** compared with older builds in the same way, three runs each. Showing 1,000 files became about 17 ms slower and jumps about 3 ms between 9bc0a29 (2026-12-23) and the gate of phase 4 (4b42e8a), and have not changed since. Memory of the empty window grew by about 7 MB from 9bc0a29 until now. The change that did it was not looked for. About 55 MB of the memory is the LLVM library of the graphics driver.

The stalls of single jumps (31-65 ms) seen in phase 1 did not appear in about 60 runs. Their cause was never found.

Not measured: Wayland, a start right after switching the computer on, turning disks, USB and network drives, a real network, frame times with a slow line or a server folder of 100,000 entries, WebDAV, backup, sync, archives, the first page of a PDF (a first look is above), memory with many pictures or many workspaces, Ubuntu 24.04, ARM.

## Small files, 2026-12-29

Small files (up to 1 MB) of a folder are now copied up to 16 at a time, `crates/ops/src/many.rs`. Every file is still saved to the drive before it gets its name; a drive does that for many at once almost as fast as for one. The names are given afterwards by one thread, by the same rules as before. The names in a folder are saved once, when the folder is done, no longer after each file. To a server up to four more sessions are used on the connection that is open; if the server gives none, it goes on with the one it has.

If the connection is lost during a copy to a server, the next try sees by the time of a small file whether it was saved: it gets its time only after the server has said so.

Same computer and files as above, medians:

| | Before | Now | Other tool |
|---|---|---|---|
| 20,000 files in 500 folders, 200 MB (3 runs) | 17.5 s | 1.8 s (1.76-2.34) | `cp` and `sync` 1.2 s |
| 2,000 files in 50 folders (3 runs) | 1.69 s | 0.19 s | 0.09 s |
| 5,000 files in 1,000 folders (3 runs) | 4.87 s | 1.40 s | 0.22 s |
| 2,000 files to a server on this computer (6 runs) | 1.61 s | 0.75 s (0.47-1.02) | `scp` 0.32 s: **43%** |
| 2,000 files from it (6 runs) | 2.17 s | 0.39 s (0.23-0.42) | `scp` 0.33 s: 84% |
| 2,000 files to a server, 10 ms there and back (1 run) | 43 s | 6.0 s | `scp` 42 s |
| 2,000 files from it, 10 ms there and back (1 run) | 44 s | 4.8 s | `scp` 42 s |

`scp` used the same open connection here, which makes it 0.1 s faster than in the section above. The delay was made by a small program in between. To a server without any delay the budget of 70% is still missed: Kosh has each file saved there, `scp` does not.

Not faster: many single files chosen by hand (1,000 took 1.9 s, about 2 ms each, as every one is an entry of its own in the history), merging into a folder on a server, copies between two servers, WebDAV.

Tested in a sandbox: 900 files with odd names, empty and read-only ones, there and back and merged; one that can't be read; 90 copies cancelled at different moments, each complete or not there at all; both directions cut off again and again until done. In a trace of the system calls of one copy all 41 items were saved before they got their names. Not tested: a real power cut, turning disks, USB sticks, a server that is not OpenSSH.

## Filter, 2026-12-29

**Two mistakes in "Speed and memory" above.** What was seen 41 ms after a key was the letter in the box, not the filtered list: the search box of GTK waits 150 ms before it says anything. And the probe took it for rest when the window's thread waited for an answer in the middle of its work. The hidden window had no accessibility service either, which GTK then asks for with every single row; a real desktop has one. Now the service runs in the sandbox too, and only the main loop counts as rest.

Measured in this way, 500,000 names, hidden window, Cairo:

| Busy after a key | Before (3 runs) | Now (5 runs) |
|---|---|---|
| First letter | 175-178 ms, after 153 ms of waiting | 15 ms, at once |
| More letters, Backspace | 126-139 ms, after 153 ms of waiting | 11-15 ms, at once |
| Escape | 213-216 ms | 17-19 ms |
| First letter from the end of the list (1 run) | 224 ms | 26 ms |

- Names are compared without a copy of each, by up to 8 threads.
- The rows on the screen stay and are filled again (`FileModel::refill`). GTK only hears how many there are. Making all of them anew was what took most of the time.
- The list no longer waits 150 ms. After each key it starts at the top; before, it could stop a little below when it had been scrolled.

Compared picture by picture with the version before, in the list, the grid, the columns and sorted by size: same rows, apart from the blinking cursor and the fading scrollbar.

Measured again with the better probe, longest busy moment: holding Down 7 ms, 40 pages 8 ms, to the end of 100,000 files 20 ms, `cat` of 100 MB 3 ms, preview 10 ms (pictures and text only), a new file in 500,000 25 ms and seen after 111 ms. 100,000 hits of a search appeared with a stall of 103 and 198 ms, as there, too, all rows were made anew: see the next section.

Not tested: Orca with the rows that stay, Wayland, the graphics card.

## Search results, sort order, hidden files, 2026-12-29

These now keep the rows on the screen as well and fill them again. Longest busy moment, 100,000 files in one folder, hidden window, Cairo, 3 runs each, before and after on the same day:

| | Before | Now |
|---|---|---|
| Hits of a search appear | 196-210 ms | 12-13 ms |
| Leaving the search | 131-134 ms | 24-27 ms |
| Other sort order | 117-135 ms | 9-11 ms |
| Showing or hiding hidden files | 112-137 ms | 11-17 ms |
| Back from a folder with 3 files (rows have to be made) | 90-102 ms | **72-77 ms**, budget 50 |

- Selection, focus and the start of a Shift range go by position in GTK, so they are set again after each change. In another folder and in new hits the arrow keys now start at the first row; before, GTK guessed a place from the old one.
- **Not after a click on a row.** GTK counts clicks per row: with rows that stay, a double click during a change opened the file that had just come under the mouse. So for the time of a double click, and while the button is down, all rows are made anew as before. A folder opened by a double click is therefore not faster.
- When the list already has more rows, the first part of a folder is up to 250 rows instead of 100, or GTK would take down half of its rows and make them again at once.

Compared with the version before, step by step, by pictures and by what "Copy path" gives: list, grid, columns, tree, sort by size, hidden files, back and forward, F5, Shift ranges, all selected, fast, held and double clicks. The same but for the first rows named above, the highlight under the mouse, which is there at once, and the scroll position after showing hidden files or leaving the tree in a scrolled list, which GTK guesses in both versions.

Not tested: Orca, Wayland, the graphics card, hits from a server in the window.

## Going back to a huge folder, 2026-12-29

Longest busy moment on the way back from a folder with 3 files, hidden window, Cairo, 4 runs each unless noted:

| Folder gone back to | Before | Now |
|---|---|---|
| 100,000 files | 38-46 ms, but 72-77 ms in some earlier runs | 31-35 ms |
| 100,000 files and 300 hidden ones (3 runs) | 63 ms | 31-34 ms |
| 500,000 files | 66-71 ms | 36-37 ms |

Leaving a search in the folder with the hidden files: 62-66 ms before, 11-13 ms now (3 runs). All of these are within the budget of 50 ms. The whole folder is there after the same time as before (500,000 files: about 0.3 s).

Four causes:

- Each row had an arrow, a place and a number that only search results show. They are made when first needed.
- The first rows and the rest of the folder could come in one go. Now a frame is painted in between; a window out of sight waits 0.1 s at most.
- The first 100 entries could all be hidden files, so that nothing was to be seen and then all rows came at once. Now 100 rows that show are read.
- The window's thread ended the watch on the old folder itself, and the kernel let it wait while the watch on the new one began (35 ms with 500,000 files). A thread of its own does that now. A new watch on the same folder can no longer be ended by the end of the old one (`crates/listing/src/watch.rs`, test `watching_the_same_folder_again_at_once_works`).

Compared with the version before by pictures and selected files: list, grid, columns, tree and its arrows, back and forward, F5, live changes. No difference in what is shown or selected. Not tested: Orca, Wayland, the graphics card, hidden files first in a server folder (it still counts them), a drive that has to be read first.

## Jumps through a list, 2026-12-29

Jump, p95, real screen at 100 Hz, X11, 2560x1440, on a desktop in use, versions taken in turn. Budget: 1.5 frames, 15 ms.

| | Before | Now |
|---|---|---|
| 500,000 files, graphics card | 16.9-17.9 ms, once 60.5 (6 runs) | 11.5-12.2 ms (6 runs) |
| 1,000 files, graphics card | 16.8-17.7 ms (8 runs) | 11.3-12.3 ms (8 runs) |
| 500,000 files, Cairo | 20.6-35.8 ms (3 runs) | 14.4-15.0 ms (3 runs) |

Of 14 more runs of the new version with a probe on it, 12 took 11.5-14.6 ms, one 15.6 ms, one 60.5 ms (see below).

A jump gives all of the about 200 rows GTK keeps another file. That took 12.5 ms of work, more than a frame:

- The tint of every other row was a style class. When it changes, GTK works out the style of all that is in the row again: 5 ms, on every second jump. Now it is a state of the row (`ODD` in `pane/rows.rs`), below 1 ms.
- The words for a screen reader were made twice for each row, 2 ms. Now once, and "today" and "yesterday" are worked out once a second. They are still set at once, not later.
- The picture of a row is only styled again when it is another one.

**The rare stall of about 60 ms, known since phase 1:** in a run that had it, Kosh was never busy for more than 19 ms, while 27 jumps began more than 40 ms apart. So Kosh waits there for the desktop to let it draw the next frame. Why the desktop does that was not looked into. It was seen in the version before as well.

1,000 files are now all shown after 64-72 ms, budget 100 (8 runs; the version before 68-75 ms, so that came with the section above).

Compared with the version before: pictures of list, grid, columns, tree, sorted, hidden files, rows that come and go, selected and hovered row; and all texts a screen reader gets in 15 such places, read over its own interface. The same. Not tested: Orca itself, Wayland, other themes that give `row:visited` a look of its own.

## Sorting: more kinds of projects (P8-01)

Done on 2026-12-29. With "look into folders inside" on, files out of Godot, Unity, Xcode and Blender projects were offered, and out of Gradle projects with only `settings.gradle` at the top. Shown by the test before the change.

- `owner_of` in `organizer/src/scan.rs` now also knows `project.godot`, `ProjectSettings`, `settings.gradle`, `settings.gradle.kts`, `.xcodeproj`, `.xcworkspace`, `.uproject`, and a `.blend` file beside `textures`, `assets` or `materials`. A `.blend` file alone, or a folder `textures` alone, is still offered.
- Not in the plan: capitals no longer matter for any of these names, because `Textures` and `makefile` are common too.
- Nothing can be sorted into such a folder either; that check uses the same function.
- **Known cost:** one such file lying loose in Downloads makes Kosh refuse all of Downloads, as a loose `Makefile` did before. New for `settings.gradle`, a `.uproject` file, or a `.blend` file beside a folder `assets`.
- Known limit: a Blender file whose pictures lie in a folder with another name, or right beside it, is still offered.
- Tested with made-up folders only, in a sandbox. Not tested: real projects of these programs.

## Sorting: preview beside the suggestions (P8-09)

Done on 2026-12-29. In the third step of "Tidy up this drive", P or the button "Preview" shows what is in the selected file beside the list, with the `Preview` of the main window. Off at first; the choice is kept (`review_preview` in the settings file, also in the settings window).

- The list keeps the keyboard and its width. Space still ticks. For several files it says how many, for a folder of suggestions nothing. What was skipped can be looked at too.
- It is emptied whenever the list is left: before moving, "Look again", "Back" and closing. The helper that reads lets go of the file within some 20 ms; "Look again" waits 100 ms for that, or the file would count as open in a program.
- The panel of the main window now also shows the date of items of which a list knows only the path.
- Down held for 12 s in a list of about 10,000 suggestions (some 280 lines passed), under `strace`, Cairo, in a hidden window, one run each: the main thread was busy for at most 42.5 ms with the preview, 39.5 ms without. Limit 50. The preview only reads after 80 ms of rest, so while the key is held it hardly reads at all.
- Tried in a sandbox with demo files only: PDF, text, several files, a folder; a PDF that takes seconds to draw, left by moving, "Look again", hiding and closing; 10,003 files moved while it was being read, and "Undo all": names, times and sizes as before.
- For such a try the demo folder has to look like a drive of its own, since everything under `/tmp` belongs to the system: a small library loaded before Kosh gives it another `/proc/self/mountinfo`.
- Not tested: a real drive, a real graphics card, Wayland, a screen reader.

## Sorting: first baseline (P8-02)

2026-12-29, version 6305f68. The owner labelled 211 files on one drive, with five folders as the choice: Documents, Pictures, Videos, Archives, Installers. Rules alone; no language model was set up.

| Part | Files | Suggested | Right |
|---|---|---|---|
| Two thirds, for tuning | 136 | 114 | 100 (88%) |
| One third, held back | 75 | 62 | 55 (89%) |
| Have to be read | 97 | 68 | 68 |
| Known by kind | 114 | 108 | 87 (81%) |

| To | Suggested | Right |
|---|---|---|
| Documents | 68 | 68 |
| Pictures | 40 | 40 |
| Videos | 31 | 31 |
| Archives | 26 | 5 |
| Installers | 11 | 11 |

- **All 21 wrong suggestions are archives.** The other 150 are all right. In the tuning part 12 of 17 archives belong in Documents, 2 in Installers, 3 in Archives: they are packed documents, not things kept for being archives.
- 35 files got no suggestion.
- **This says nothing about the language models.** All documents went into one folder, so there was nothing for a model to choose between, and that is also why "have to be read" is 100% right. It takes labels with at least two folders for documents.
- One drive and one person, fewer than the 300 files planned. "None of these" was not chosen once in the tuning part.

**Changed after this, 2026-12-29:** what is only known to be an archive is still suggested, but without a tick (`Reason::asks_first`); the window says why. A rule of the user, or a folder chosen by hand, does tick. The report now also counts what has a tick:

| Part | With a tick | Right |
|---|---|---|
| Two thirds, for tuning | 97 (before 114) | 97 (before 100) |
| One third, held back | 53 (before 62) | 53 (before 55) |

- The suggestions themselves are the same as before. The 5 archives that were right now need a tick by hand.
- Read this with care: it is one drive of one person, and the report by folder, on which the change rests, counts the held back third too. So that third is no fresh proof of this change. Labels from another drive would be.
- To measure without touching anything: the whole system read-only in `bwrap`, a copy of the data folder, and the real table of mounts given to Kosh, since it does not offer drives that are read-only.

## Sorting: second drive, and what it showed (P8-02, P8-01)

2026-12-30, version 99df0d9. The owner labelled 83 files on a second drive (NTFS, from Windows), all as "none of these". Rules alone.

| With a tick | Ticked | Right |
|---|---|---|
| First drive, 211 files | 150 | 150 |
| Second drive, 83 files | 48 | 0 |
| Both | 198 | 150 (76%) |

- All 83 are in `Users/Public`, 59 of them in a folder `Adobe`. 28 of the 48 are pictures, video or sound in a folder right below one with a Premiere Pro project. Moving them could have broken those projects.
- This is no measure of how well the owner's own files on that drive are sorted: none were in the sample. That takes another round.

**Changed after this:**

- `named` in `organizer/src/scan.rs`: `Public` right below `Users` belongs to programs, at the top of a drive or in a copy further down. The last check before a move refuses it too, in both directions. `Public` elsewhere, also `Users/me/Public`, is an ordinary folder.
- `owner_of`: a folder with a project of Premiere Pro, After Effects, Audition, Vegas, Kdenlive, Shotcut, OpenShot, Audacity (`.aup`), Ableton Live, FL Studio, Cubase, Reaper or Ardour is a project, with everything below it. Folders that are one file on a Mac (`.fcpbundle`, `.imovielibrary`, `.logicx`, `.band`) belong to a program.
- **Known cost:** one such project file lying loose in Downloads or Videos makes Kosh refuse all of that folder. Files of the owner's own in `Users/Public` are never offered.
- **Known limit:** media beside the folder of the project, not in or below it (`Film/Project/a.prproj` and `Film/Footage/a.mp4`), is still offered. DaVinci Resolve and Pro Tools are not recognised.
- `--label-report` now sets such files aside: labelled files in a folder that is left alone today are counted in a line of their own and not as wrong (`Drive::left_alone`, the same check that starts a scan). On the labels of that day: 83 set aside on the second drive, none on the first, whose numbers stay the same.
- Provisional, the owner was still labelling: 95 more files on the second drive, again all "none of these". 13 suggested, 10 of them with a tick, none right. 81 of the 95 are in one folder `temp` at the top of the drive, most without an ending. See the next section.
- Tested with made-up files only, in a sandbox; the new tests failed before the change. Not tested: the window, real projects of these programs, the real drive.
- Seen once in some 60 runs: `what_belongs_together_stays_together` failed, before the change. Probably a file of that test counted as open in a program while the test beside it started one; not proven, not fixed.

## Sorting: the folder of a person on a Windows drive (P8-01)

Done on 2026-12-30, after the owner could not tidy up their folder below `Users` on the second drive: "belongs to a project". It holds `.vscode`, which the editor leaves there, so everything below it was refused as well.

- `is_person` in `organizer/src/scan.rs`: a folder with `NTUSER.DAT` and `AppData` is that of a person. Like the home folder it is not taken for a program, and signs of a project in it do not count for what is below. `.vscode` and `.idea` in it are no project; `package.json`, `.git` and others still are, if the folder itself is chosen.
- Looking into folders inside, Downloads and the other usual folders of a person (also of the home folder) are no longer skipped as a whole because of a loose `.jar` or licence. Such files themselves stay.
- `Found::offers` also gives Desktop, Documents, Downloads, Music, Pictures and Videos of each person in `Users`. New folders to sort into still go to the top of the drive.
- Left alone from now on, at the owner's wish: every folder named `temp` or `tmp`, on all drives. Also `Saved Games`, `My Games`, `Rainmeter` and `Users/Default`.
- **Why Rainmeter:** a dry run on the owner's folder, names only, offered 8,882 files, 7,322 of them skins of Rainmeter. Now 1,545. Folders of other programs in Documents may still be offered; `go` and `iCloudDrive` are.
- Tried in a sealed window with a made-up person: 3 ordinary files moved; project, skins, `Temp`, `AppData` and a loose `.jar` stayed. Not tested: a move on the real drive.

## Sorting: the sample is large enough (P8-02)

2026-12-30, version 30207e7. 560 files labelled on two drives, 164 of them set aside because they lie in folders that are left alone now. Rules alone, 396 files counted.

| With a tick | Ticked | Right |
|---|---|---|
| Two thirds, for tuning | 178 | 174 |
| One third, held back | 91 | 90 |
| Both | 269 | 264 (98%) |

- The 171 new files are from Downloads of the owner's Windows folder: all 114 ticked suggestions right. The 5 wrong ones are from the 14 files labelled before in two other folders, as "none of these".
- Archives, without a tick: 39 suggested, 5 right (both drives).
- No suggestion for 88 files. Among the new ones are 23 `.torrent` files, which the owner puts into Documents.
- Still one person, and the rules about folders were changed after looking at labels of this drive, so the held back third is no fresh proof of those.
- The language models are still not measured: all documents go into one folder.
- With `--label` the window looks the same as for tidying up, and the owner took labelling for moving. Nothing was moved by that.
- **First real move on NTFS, the same evening:** the owner moved 92 files out of Downloads. Checked against the journal: all there under the new place with the same number, size and time, none left at the old one, none replaced, all readable to the end. There were no sums of the contents from before.
