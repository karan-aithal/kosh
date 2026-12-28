# Libraries

What Kosh uses directly, from crates.io, as looked up on 2026-12-28. With everything those need in turn, `Cargo.lock` names 382. None of them was withdrawn on that day. `cargo deny` checks licences and known faults at every change on GitHub.

"Newest" may be newer than what is used: Kosh takes nothing that is younger than 14 days.

| Library | Used (released) | Newest (released) | Licence | Owners on crates.io | Used by |
|---|---|---|---|---|---|
| `alacritty_terminal` | 0.26.0 (2026-04-06) | 0.26.0 (2026-04-06) | Apache-2.0 | Christian Duerr, Publishers | term |
| `blake3` | 1.8.9 (2026-12-01) | 1.8.9 (2026-12-01) | CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception | Jack O'Connor | search |
| `bzip2` | 0.6.1 (2025-10-16) | 0.6.1 (2025-10-16) | MIT OR Apache-2.0 | Alex Crichton, bjorn3, Folkert de Vries | worker |
| `encoding_rs` | 0.8.44 (2026-10-30) | 0.8.44 (2026-10-30) | (Apache-2.0 OR MIT) AND BSD-3-Clause | Henri Sivonen | app |
| `flate2` | 1.1.11 (2026-11-06) | 1.2.0 (2026-12-27) | MIT OR Apache-2.0 | rust-lang-owner | worker |
| `futures-channel` | 0.3.34 (2026-08-11) | 0.3.34 (2026-08-11) | MIT OR Apache-2.0 | rust-lang-owner | app |
| `futures-util` | 0.3.34 (2026-08-11) | 0.3.34 (2026-08-11) | MIT OR Apache-2.0 | rust-lang-owner | app |
| `gio` | 0.22.11 (2026-11-14) | 0.22.11 (2026-11-14) | MIT | Guillaume Gomez, Sebastian Dröge, Bilal Elmoussaoui, crates.io | remote |
| `glib` | 0.22.11 (2026-11-14) | 0.22.11 (2026-11-14) | MIT | Guillaume Gomez, Sebastian Dröge, Bilal Elmoussaoui, crates.io | remote |
| `globset` | 0.4.22 (2026-11-22) | 0.4.22 (2026-11-22) | Unlicense OR MIT | Andrew Gallant | remote |
| `grep-matcher` | 0.1.10 (2026-11-22) | 0.1.10 (2026-11-22) | Unlicense OR MIT | Andrew Gallant | search |
| `grep-regex` | 0.1.15 (2026-11-22) | 0.1.15 (2026-11-22) | Unlicense OR MIT | Andrew Gallant | search |
| `grep-searcher` | 0.1.18 (2026-11-22) | 0.1.18 (2026-11-22) | Unlicense OR MIT | Andrew Gallant | search |
| `gtk4` | 0.11.5 (2026-09-20) | 0.11.5 (2026-09-20) | MIT | Guillaume Gomez, Sebastian Dröge, Bilal Elmoussaoui, crates.io | app |
| `hayro` | 0.9.0 (2026-11-02) | 0.10.0 (2026-12-07) | Apache-2.0 OR MIT | Laurenz Stampfl | worker |
| `ignore` | 0.4.35 (2026-11-22) | 0.4.35 (2026-11-22) | Unlicense OR MIT | Andrew Gallant | search |
| `image` | 0.25.10 (2026-03-10) | 0.25.10 (2026-03-10) | MIT OR Apache-2.0 | theotherphil, fintelia, Aurelia Molzer, Publish | worker |
| `imagesize` | 0.15.0 (2026-07-09) | 0.15.0 (2026-07-09) | MIT | Amy | worker |
| `jiff` | 1.1.1 (2026-12-09) | 1.1.1 (2026-12-09) | Unlicense OR MIT | Andrew Gallant | backup, ops, remote, search |
| `kamadak-exif` | 0.6.2 (2026-11-05) | 0.6.2 (2026-11-05) | BSD-2-Clause | KAMADA Ken'ichi | worker |
| `landlock` | 0.4.8 (2026-11-20) | 0.4.8 (2026-11-20) | MIT OR Apache-2.0 | Mickaël Salaün | worker |
| `libc` | 0.2.192 (2026-12-20) | 0.2.192 (2026-12-20) | MIT OR Apache-2.0 | rust-lang-owner | worker |
| `libsecret` | 0.9.0 (2026-03-17) | 0.9.0 (2026-03-17) | MIT | Bilal Elmoussaoui, Maximiliano | app |
| `lofty` | 0.26.0 (2026-12-05) | 0.26.0 (2026-12-05) | MIT OR Apache-2.0 | Alex | worker |
| `lzma-rust2` | 0.26.1 (2026-12-11) | 0.27.0 (2026-12-20) | Apache-2.0 | Nils Hasenbanck | worker |
| `pdf-extract` | 0.12.1 (2026-09-16) | 0.12.1 (2026-09-16) | MIT | Jeff Muizelaar | worker |
| `quick-xml` | 0.42.0 (2026-08-22) | 0.43.0 (2026-12-20) | MIT | Johann Tuffe, Mingun, Daniel Alley | remote, worker |
| `regex` | 1.13.2 (2026-11-18) | 1.13.2 (2026-11-18) | MIT OR Apache-2.0 | rust-lang-owner | app, search |
| `resvg` | 0.48.1 (2026-08-02) | 0.51.0 (2026-12-07) | Apache-2.0 OR MIT | Bruce Mitchener, Yevhenii Reizner, Kaur Kuut, Nico Burns, Laurenz Stampfl | worker |
| `rusqlite` | 0.44.0 (2026-12-10) | 0.44.0 (2026-12-10) | MIT | Thom Chiovoloni, gwenn | ops |
| `rustix` | 1.1.7 (2026-12-22) | 1.1.7 (2026-12-22) | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | Dan Gohman | app, backup, classify, listing, ops, organizer, remote, search, term, worker |
| `ruzstd` | 0.9.1 (2026-10-11) | 0.9.1 (2026-10-11) | MIT | Moritz Borcherding | worker |
| `seccompiler` | 0.5.0 (2025-03-07) | 0.5.0 (2025-03-07) | Apache-2.0 OR BSD-3-Clause | Andreea Florescu, petreeftime, Alin Dima, gatekeepers | worker |
| `serde_json` | 1.0.157 (2026-12-07) | 1.0.157 (2026-12-07) | MIT OR Apache-2.0 | David Tolnay, publish | backup, classify |
| `sevenz-rust2` | 0.27.0 (2026-11-26) | 0.30.0 (2026-12-22) | Apache-2.0 | Nils Hasenbanck | worker |
| `sha2` | 0.10.9 (2025-04-30) | 0.11.3 (2026-11-30) | MIT OR Apache-2.0 | Tony Arcieri, Artyom Pavlov, hashes | classify |
| `symphonia` | 0.6.1 (2026-08-13) | 0.6.1 (2026-08-13) | MPL-2.0 | Philip Deljanov | worker |
| `tar` | 0.4.46 (2026-05-18) | 0.4.47 (2026-12-14) | MIT OR Apache-2.0 | Colin Walters | ops, worker |
| `tokenizers` | 0.23.1 (2026-04-27) | 1.0.1 (2026-12-24) | Apache-2.0 | Daniël de Kok, Arthur, Simon Brandeis | classify |
| `toml_edit` | 0.25.22+spec-1.1.0 (2026-12-17) | 0.25.22+spec-1.1.0 (2026-12-17) | MIT OR Apache-2.0 | Ed Page, ordian, Maintainers | app |
| `unicode-normalization` | 0.1.26 (2026-10-16) | 0.1.26 (2026-10-16) | (MIT OR Apache-2.0) AND Unicode-3.0 | Huon Wilson, Simon Sapin, Manish Goregaokar, Riad S. Wahby, Sujay Jayakar | listing, search |
| `zeroize` | 1.9.2 (2026-11-17) | 1.9.2 (2026-11-17) | Apache-2.0 OR MIT | Tony Arcieri, utils | app, backup, classify, remote |
| `zip` | 9.9.0 (2026-11-28) | 9.10.1 (2026-12-22) | MIT | Plecra, Chris Hennick | ops, worker |
