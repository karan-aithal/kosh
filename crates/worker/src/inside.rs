//! The side of the worker itself.
use landlock::{Access, AccessFs, Ruleset, RulesetAttr, ABI};
use rustix::process::{setrlimit, Resource, Rlimit};
use seccompiler::{
    apply_filter, BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition,
    SeccompFilter, SeccompRule,
};
use std::{
    collections::BTreeMap,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
};

/// Bytes of memory. A document that unpacks to more ends the worker, not the computer.
const MOST_MEMORY: u64 = 1 << 30;
/// Bytes of an explanation.
pub(crate) const MOST_REASON: u32 = 4096;

/// What was read, and whether there was more; or why it was not read.
pub type Answer = Result<(Vec<u8>, bool), String>;

/// Gives up all rights, reads the file that is the input, at most `most` bytes of it, and answers.
/// Returns the exit code.
pub fn serve(most: u64, job: impl FnOnce(Vec<u8>) -> Answer) -> u8 {
    behind_lock(super::MOST_TIME.as_secs(), |out| {
        let mut file = vec![];
        io::stdin()
            .lock()
            .take(most.min(super::MOST_INPUT))
            .read_to_end(&mut file)?;
        reply(out, job(file))
    })
}

/// As `serve`, but the input stays where it is, however long it is, and the job says itself what
/// goes back. `seconds`: of computing.
pub fn serve_open(seconds: u64, job: impl FnOnce(Input, &mut dyn Write) -> io::Result<()>) -> u8 {
    // Later it can't be asked any more.
    let Ok(facts) = rustix::fs::fstat(io::stdin()) else {
        return 3;
    };
    let input = Input {
        at: 0,
        len: facts.st_size as u64,
        furthest: Arc::default(),
    };
    behind_lock(seconds, |out| job(input, out))
}

fn behind_lock(seconds: u64, job: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> u8 {
    // Without a word: then the other side knows that nothing was read.
    let limits = Limits {
        memory: MOST_MEMORY,
        seconds,
        kept: 0,
    };
    if lock(&limits).is_err() {
        return 3;
    }
    // The usual message about a panic asks for the number of the thread, which the filter forbids.
    // Without it a job can catch a panic and go on.
    std::panic::set_hook(Box::new(|_| {}));
    let mut out = io::stdout().lock();
    let run = out.write_all(b"R").and_then(|()| out.flush());
    u8::from(run.and_then(|()| job(&mut out)).is_err())
}

/// The only answer of a job, or its last.
pub fn reply(out: &mut dyn Write, answer: Answer) -> io::Result<()> {
    match answer {
        Ok((answer, cut)) => frame(out, u8::from(cut), &[&answer]),
        Err(why) => {
            let end = why.floor_char_boundary(MOST_REASON as usize);
            frame(out, 2, &[&why.as_bytes()[..end]])
        }
    }
}

/// A kind, a length, and so many bytes.
pub fn frame(out: &mut dyn Write, kind: u8, parts: &[&[u8]]) -> io::Result<()> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let len = u32::try_from(len).map_err(io::Error::other)?;
    let mut head = [kind, 0, 0, 0, 0];
    head[1..].copy_from_slice(&len.to_le_bytes());
    out.write_all(&head)?;
    for p in parts {
        out.write_all(p)?;
    }
    out.flush()
}

/// The file that is the input, to be read from any place.
#[derive(Clone)]
pub struct Input {
    at: u64,
    len: u64,
    furthest: Arc<AtomicU64>,
}

impl Input {
    /// How far into the file anything was read, also after it was given away.
    pub fn furthest(&self) -> Arc<AtomicU64> {
        self.furthest.clone()
    }

    pub fn size(&self) -> u64 {
        self.len
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = rustix::io::pread(io::stdin(), buf, self.at)?;
        self.at += n as u64;
        self.furthest.fetch_max(self.at, Relaxed);
        Ok(n)
    }
}

impl Seek for Input {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// What a program in its box may use.
pub struct Limits {
    /// Bytes.
    pub memory: u64,
    /// Of computing, altogether.
    pub seconds: u64,
    /// So many files, opened directly after `close_from(3)`, stay open and can be read.
    pub kept: u32,
}

/// Closes this descriptor and all above it. Only for what was left open by the program that
/// started this one: nothing here may own them.
#[allow(unsafe_code)]
pub fn close_from(first: u32) -> io::Result<()> {
    // SAFETY: takes three numbers. The caller sees to it that no value owns one of them.
    match unsafe { libc::syscall(libc::SYS_close_range, first, libc::c_uint::MAX, 0) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// From here on: no opening of files, no network, no other programs or processes, no new code
/// in memory. Each layer holds by itself, also when bubblewrap around it should have a hole.
pub fn lock(limits: &Limits) -> Result<(), Box<dyn std::error::Error>> {
    let first = 3 + limits.kept;
    close_from(first)?;
    // No rule follows, so nothing at all can be opened. Kernels without Landlock do without:
    // the filter below does not let `open` through either.
    Ruleset::default()
        .handle_access(AccessFs::from_all(ABI::V1))?
        .create()?
        .restrict_self()?;
    restrict(limits, first.into())?;
    rustix::thread::set_no_new_privs(true)?;
    apply_filter(&filter()?)?;
    Ok(())
}

const FREE: [i64; 18] = [
    libc::SYS_read,
    libc::SYS_readv,
    libc::SYS_pread64,
    libc::SYS_write,
    libc::SYS_writev,
    libc::SYS_brk,
    libc::SYS_munmap,
    libc::SYS_mremap,
    libc::SYS_madvise,
    libc::SYS_futex,
    libc::SYS_getrandom,
    libc::SYS_clock_gettime,
    libc::SYS_sigaltstack,
    libc::SYS_rt_sigreturn,
    libc::SYS_rt_sigaction,
    libc::SYS_rt_sigprocmask,
    libc::SYS_exit,
    libc::SYS_exit_group,
];

fn restrict(limits: &Limits, files: u64) -> io::Result<()> {
    for (what, most) in [
        (Resource::As, limits.memory),
        (Resource::Cpu, limits.seconds),
        (Resource::Core, 0),
        (Resource::Fsize, 0),
        (Resource::Nofile, files),
    ] {
        let most = Some(most);
        setrlimit(
            what,
            Rlimit {
                current: most,
                maximum: most,
            },
        )?;
    }
    Ok(())
}

/// For a program of the system that takes the place of this one. It has to open the libraries it
/// is made of and to start threads, so this lock is wider than that of `lock`: what there is to
/// open is up to bubblewrap. No network, no other processes, nothing about the kernel. What it
/// may not do fails, as on an old kernel, and does not end it: other versions ask for other things.
pub fn lock_program(limits: &Limits) -> Result<(), Box<dyn std::error::Error>> {
    close_from(3)?;
    restrict(limits, 64)?;
    rustix::thread::set_no_new_privs(true)?;
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = FREE.map(|c| (c, vec![])).into();
    for call in [
        libc::SYS_mmap,
        libc::SYS_mprotect,
        libc::SYS_execve,
        libc::SYS_openat,
        libc::SYS_close,
        libc::SYS_fstat,
        libc::SYS_newfstatat,
        libc::SYS_statx,
        libc::SYS_faccessat,
        libc::SYS_readlinkat,
        libc::SYS_lseek,
        libc::SYS_fcntl,
        libc::SYS_dup,
        libc::SYS_ppoll,
        libc::SYS_set_tid_address,
        libc::SYS_set_robust_list,
        libc::SYS_rseq,
        libc::SYS_prlimit64,
        libc::SYS_getrusage,
        libc::SYS_sched_getaffinity,
        libc::SYS_sched_yield,
        libc::SYS_clock_nanosleep,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_uname,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_arch_prctl,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_access,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_poll,
    ] {
        rules.insert(call, vec![]);
    }
    // Threads, not processes. `clone3` can't be looked into; without it `clone` is used.
    let thread = libc::CLONE_THREAD as u64;
    let thread = SeccompCondition::new(
        0,
        SeccompCmpArgLen::Dword,
        SeccompCmpOp::MaskedEq(thread),
        thread,
    )?;
    rules.insert(libc::SYS_clone, vec![SeccompRule::new(vec![thread])?]);
    let other = SeccompAction::Errno(libc::ENOSYS as u32);
    let arch = std::env::consts::ARCH.try_into()?;
    let filter: BpfProgram =
        SeccompFilter::new(rules, other, SeccompAction::Allow, arch)?.try_into()?;
    apply_filter(&filter)?;
    Ok(())
}

/// The calls that reading, computing and answering need. Any other ends the program at once.
/// Closing a file is not among them.
fn filter() -> Result<BpfProgram, seccompiler::BackendError> {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = FREE.map(|c| (c, vec![])).into();
    // Memory yes, but none that can be run as a program.
    for call in [libc::SYS_mmap, libc::SYS_mprotect] {
        let exec = SeccompCmpOp::MaskedEq(libc::PROT_EXEC as u64);
        let no_code = SeccompCondition::new(2, SeccompCmpArgLen::Dword, exec, 0)?;
        rules.insert(call, vec![SeccompRule::new(vec![no_code])?]);
    }
    let other = SeccompAction::KillProcess;
    let arch = std::env::consts::ARCH.try_into()?;
    SeccompFilter::new(rules, other, SeccompAction::Allow, arch)?.try_into()
}
