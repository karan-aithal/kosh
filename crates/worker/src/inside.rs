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
    if lock().is_err() {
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

/// From here on: no opening of files, no network, no other programs or processes, no new code
/// in memory. Each layer holds by itself, also when bubblewrap around it should have a hole.
#[allow(unsafe_code)]
fn lock() -> Result<(), Box<dyn std::error::Error>> {
    // SAFETY: takes three numbers. Nothing in this program owns a descriptor above 2 yet; what
    // is there was left open by the program that started it.
    if unsafe { libc::syscall(libc::SYS_close_range, 3, libc::c_uint::MAX, 0) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    // No rule follows, so nothing at all can be opened. Kernels without Landlock do without:
    // the filter below does not let `open` through either.
    Ruleset::default()
        .handle_access(AccessFs::from_all(ABI::V1))?
        .create()?
        .restrict_self()?;
    let seconds = super::MOST_TIME.as_secs();
    for (what, most) in [
        (Resource::As, MOST_MEMORY),
        (Resource::Cpu, seconds),
        (Resource::Core, 0),
        (Resource::Fsize, 0),
        (Resource::Nofile, 3),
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
    apply_filter(&filter()?)?;
    Ok(())
}

/// The calls that reading, computing and answering need. Any other ends the program at once.
fn filter() -> Result<BpfProgram, seccompiler::BackendError> {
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
