//! Gate: killing the process at random points during 200 copies and moves loses no file.
//! The test re-runs itself as the worker (env CRASH_WORK) and SIGKILLs it.
use ops::{Ops, Policy, TrashCfg};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
    time::Duration,
};

const N: usize = 200;

fn content(i: usize) -> Vec<u8> {
    let len = if i.is_multiple_of(10) {
        4 << 20
    } else {
        1000 + i
    };
    (0..len).map(|k| (k * 31 + i) as u8).collect()
}
fn name(i: usize) -> String {
    format!("f{i:03}")
}
fn open(work: &Path) -> (Ops, Vec<String>) {
    Ops::open(
        &work.join("j.db"),
        TrashCfg {
            home: work.join("trash"),
            uid: 1,
        },
    )
    .unwrap()
}

/// Runs inside the child: even files are copied, odd files moved. Safe to re-run.
#[test]
fn crash_worker() {
    let Some(work) = std::env::var_os("CRASH_WORK").map(PathBuf::from) else {
        return;
    };
    let (mut ops, _) = open(&work);
    let no = AtomicBool::new(false);
    for i in 0..N {
        let src = work.join("src").join(name(i));
        if !src.exists() {
            continue; // moved before the last crash
        }
        let dir = work.join(if i % 2 == 0 { "copies" } else { "moves" });
        let _ = if i % 2 == 0 {
            ops.copy(&src, &dir, Policy::Skip, &no)
        } else {
            ops.mv(&src, &dir, Policy::Skip, &no)
        };
    }
}

fn reset(work: &Path) {
    let _ = fs::remove_dir_all(work);
    for d in ["src", "copies", "moves"] {
        fs::create_dir_all(work.join(d)).unwrap();
    }
    for i in 0..N {
        fs::write(work.join("src").join(name(i)), content(i)).unwrap();
    }
}

fn check(work: &Path, round: u64, finished: bool) {
    for i in 0..N {
        let s = work.join("src").join(name(i));
        let d = work
            .join(if i % 2 == 0 { "copies" } else { "moves" })
            .join(name(i));
        let want = content(i);
        let at_src = s.exists() && fs::read(&s).unwrap() == want;
        let at_dst = d.exists() && fs::read(&d).unwrap() == want;
        assert!(
            at_src || at_dst,
            "round {round}: {} lost or damaged",
            name(i)
        );
        if d.exists() {
            assert!(at_dst, "round {round}: partial {}", name(i));
        }
        if finished {
            assert!(at_dst, "round {round}: {} not done after resume", name(i));
        }
    }
    for d in ["copies", "moves"] {
        let junk = fs::read_dir(work.join(d))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".fm-tmp"))
            .count();
        assert_eq!(junk, 0, "round {round}: staging left in {d}");
    }
}

#[test]
fn killing_at_random_points_loses_nothing() {
    if std::env::var_os("CRASH_WORK").is_some() {
        return;
    }
    let (mut kills, mut caught) = (0, 0);
    // Where a kill lands is luck, above all on a busy machine: too few in the middle of an
    // operation prove little, so then there are more, at other points.
    for _ in 0..3 {
        // Independent workers, each with its own folder and its own time measurement.
        caught += std::thread::scope(|s| {
            let hs: Vec<_> = (0..WORKERS)
                .map(|w| s.spawn(move || rounds(w, kills)))
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).sum::<usize>()
        });
        kills += all_rounds();
        if caught >= 10 {
            break;
        }
    }
    eprintln!("{kills} kills, {caught} operations caught mid-flight; no file lost");
    assert!(caught >= 10, "kills rarely landed mid-operation: weak test");
}

/// The gate wants 100: `CRASH_ROUNDS=100`.
fn all_rounds() -> u64 {
    let n = std::env::var("CRASH_ROUNDS").ok();
    n.and_then(|n| n.parse().ok()).unwrap_or(30)
}
const WORKERS: u64 = 5;

/// `all_rounds` rounds after the first `done`, shared among the workers.
fn rounds(worker: u64, done: u64) -> usize {
    let work = std::env::temp_dir().join(format!("ops-crash-{}-{worker}", std::process::id()));
    let exe = std::env::current_exe().unwrap();
    let run = |kill_after: Option<Duration>| {
        let mut c = Command::new(&exe)
            .args(["--exact", "crash_worker", "--test-threads=1"])
            .env("CRASH_WORK", &work)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        match kill_after {
            Some(d) => {
                std::thread::sleep(d);
                let _ = c.kill();
                let _ = c.wait();
            }
            None => assert!(c.wait().unwrap().success()),
        }
    };
    // How long does a whole run take? Kill points are spread across that.
    reset(&work);
    let t = std::time::Instant::now();
    run(None);
    let full = t.elapsed();
    check(&work, 0, true);

    let mut interrupted = 0;
    for round in (done + 1..=done + all_rounds()).filter(|r| r % WORKERS == worker) {
        reset(&work);
        let frac = ((round * 2654435761) % 1000) as f64 / 1000.0;
        run(Some(full.mul_f64(0.05 + 0.9 * frac)));
        let (ops, notes) = open(&work); // recovery, as on the next app start
        interrupted += notes.len();
        drop(ops);
        check(&work, round, false);
        run(None); // resume: everything must finish correctly
        check(&work, round, true);
    }
    fs::remove_dir_all(work).unwrap();
    interrupted
}
