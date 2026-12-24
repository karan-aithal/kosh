//! The side of the worker itself.
use landlock::{Access, AccessFs, Ruleset, RulesetAttr, ABI};
use rustix::process::{setrlimit, Resource, Rlimit};
use seccompiler::{
    apply_filter, BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition,
    SeccompFilter, SeccompRule,
};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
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
    // Without a word: then the other side knows that nothing was read.
    let limits = Limits {
        memory: MOST_MEMORY,
        seconds: super::MOST_TIME.as_secs(),
        kept: 0,
    };
    if lock(&limits).is_err() {
        return 3;
    }
    // The usual message about a panic asks for the number of the thread, which the filter forbids.
    // Without it a job can catch a panic and go on.
    std::panic::set_hook(Box::new(|_| {}));
    let run = || -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(b"R")?;
        out.flush()?;
        let mut file = vec![];
        io::stdin()
            .lock()
            .take(most.min(super::MOST_INPUT))
            .read_to_end(&mut file)?;
        let (kind, answer) = match job(file) {
            Ok((answer, cut)) => (u8::from(cut), answer),
            Err(why) => {
                let end = why.floor_char_boundary(MOST_REASON as usize);
                (2, why.as_bytes()[..end].to_vec())
            }
        };
        let len = u32::try_from(answer.len()).map_err(io::Error::other)?;
        out.write_all(&[kind])?;
        out.write_all(&len.to_le_bytes())?;
        out.write_all(&answer)?;
        out.flush()
    };
    u8::from(run().is_err())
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
    for (what, most) in [
        (Resource::As, limits.memory),
        (Resource::Cpu, limits.seconds),
        (Resource::Core, 0),
        (Resource::Fsize, 0),
        (Resource::Nofile, first.into()),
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
    rustix::thread::set_no_new_privs(true)?;
    apply_filter(&filter(limits.kept > 0)?)?;
    Ok(())
}

/// The calls that reading, computing and answering need. Any other ends the program at once.
/// `files`: also reading from the middle of a file that stays open. Closing it is forbidden.
fn filter(files: bool) -> Result<BpfProgram, seccompiler::BackendError> {
    let free = [
        libc::SYS_read,
        libc::SYS_readv,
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
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = free.map(|c| (c, vec![])).into();
    if files {
        rules.insert(libc::SYS_pread64, vec![]);
    }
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
