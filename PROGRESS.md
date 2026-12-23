# Progress

## Current phase: 0 (done locally, CI unverified) — waiting for owner go-ahead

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
- Project at /home/xlr8/filemanager. Product name undecided.
