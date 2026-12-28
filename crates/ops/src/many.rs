//! Small files several at a time. Each is still saved for good before it gets its name, but a
//! drive does that for many at once almost as fast as for one, and a server far away is not
//! waited for file by file. Names are given afterwards, by one thread and in order.
use crate::*;
use remote::Sftp;

/// Up to this size a file is a small one.
const SMALL: u64 = 1 << 20;
/// So many wait for their names at most.
pub(crate) const MOST: usize = 256;
/// So many files are worked on at the same time.
const HANDS: usize = 16;
/// More sessions with a server for sending, as each saves one file after the other. A server
/// usually allows ten for all: browsing, copying, searching and terminals.
const SESSIONS: usize = 4;

pub(crate) fn is_small(size: u64) -> bool {
    size <= SMALL
}

/// What a thread needs of `Ctx` to know if it is to wait or to end.
#[derive(Clone, Copy)]
pub(crate) struct Halt<'a> {
    pub cancel: &'a AtomicBool,
    pub pause: &'a AtomicBool,
}

impl Halt<'_> {
    pub(crate) fn check(&self) -> io::Result<()> {
        wait_while_paused(self.pause, self.cancel);
        match self.cancel.load(Ordering::Relaxed) {
            true => Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")),
            false => Ok(()),
        }
    }
}

/// Does `work` for all of them. It is told the number of its thread too. After an error no new
/// ones are begun, but those under way are waited for. The results are in the order of `all`, and
/// end where nothing was begun any more, so an error is always among them.
pub(crate) fn at_once<T: Sync, R: Send>(
    all: &[T],
    work: impl Fn(usize, &T) -> io::Result<R> + Sync,
) -> Vec<io::Result<R>> {
    let (next, failed) = (AtomicU64::new(0), AtomicBool::new(false));
    let hand = |k: usize| {
        let mut done = vec![];
        while !failed.load(Ordering::Relaxed) {
            let i = next.fetch_add(1, Ordering::Relaxed) as usize;
            let Some(one) = all.get(i) else { break };
            let r = work(k, one);
            if r.is_err() {
                failed.store(true, Ordering::Relaxed);
            }
            done.push((i, r));
        }
        done
    };
    let mut done = std::thread::scope(|s| {
        let hand = &hand;
        // If the system gives no more threads, this one does it alone.
        let others: Vec<_> = (1..HANDS.min(all.len()))
            .map_while(|k| {
                let b = std::thread::Builder::new().name("small files".into());
                b.spawn_scoped(s, move || hand(k)).ok()
            })
            .collect();
        let mut done = hand(0);
        for o in others {
            match o.join() {
                Ok(d) => done.extend(d),
                Err(e) => std::panic::resume_unwind(e),
            }
        }
        done
    });
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

/// More sessions with the server of `files`. Without any it goes on with the one there is.
pub(crate) fn sessions(files: &Sftp) -> Vec<Sftp> {
    let one = |_: usize, _: &()| Ok(files.another().ok());
    at_once(&[(); SESSIONS], one)
        .into_iter()
        .filter_map(|r| r.ok().flatten())
        .collect()
}

#[test]
fn in_order_and_an_error_is_seen() {
    let all: Vec<u32> = (0..1000).collect();
    let r = at_once(&all, |_, n| Ok(n * 2));
    assert!(r
        .iter()
        .zip(&all)
        .all(|(r, n)| r.as_ref().ok() == Some(&(n * 2))));
    assert_eq!(r.len(), 1000);
    let r = at_once(&all, |_, &n| match n {
        500 => Err(msg("no")),
        n => Ok(n),
    });
    assert!(r.len() < 1000 && r.iter().filter(|r| r.is_err()).count() == 1);
    assert!(r[..500].iter().all(Result::is_ok) && r[500].is_err());
    assert!(at_once(&[0u8; 0], |_, _| Ok(())).is_empty());
}
