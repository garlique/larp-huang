//! The threads that run what [`super::thin`] wrote down.
//!
//! A small fixed pool, started on the first deferred call of the run, pulling
//! tokens of `(title list, its stream)` off one queue. One list is claimed by one
//! worker at a time ([`super::thin::Stream::claim`]), so a list's calls reach its
//! host list in the title's order while different lists are translated beside each
//! other - which is the whole of the parallelism here, and the shape the title's
//! own recording already has (six workers handing phases to one submitter).
//!
//! A token holds the stream by `Arc`, so a stream outlives the list object it was
//! made for; the list pointer it carries is alive for as long as a chunk of its
//! calls is unwalked, which [`super::list::List`]'s release makes true by settling
//! its stream first. A worker that finds a claim it cannot take (another worker is
//! on that list, or the title's thread took the calls itself) puts the token away
//! and goes to the next one.

use std::sync::atomic::{
    AtomicBool, AtomicU64, AtomicUsize,
    Ordering::{Acquire, AcqRel, Relaxed, Release},
};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use super::List;
use super::thin::{Call, Stream};

/// How many threads of ours translate list calls (`LARP_THIN_THREADS`, 6 by
/// default): the number of recording threads the title itself runs, so a run never
/// has fewer threads making progress than it had before. Fewer is a legitimate A/B
/// answer - if the streams are not the bottleneck, four workers cost less than six -
/// and more is there for a machine with cores the title is not using.
fn workers() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        std::env::var(crate::harvest::THIN_THREADS)
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| (1..=32).contains(n))
            .unwrap_or(DEFAULT_WORKERS)
    })
}

/// The title's own count of recording threads in the runs this was measured on.
const DEFAULT_WORKERS: usize = 6;

/// Where a translate worker puts itself relative to the title
/// (`LARP_THIN_PRIORITY`): below it (this fork's choice), in the same lane as
/// it, or above it with the power throttle refused (the lane the other fork
/// runs these threads in).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane {
    Below,
    Normal,
    Above,
}

/// `LARP_THIN_PRIORITY`, read once. Unset is [`Lane::Below`], which is what this
/// fork has always done and why: the work these threads do is work that would
/// otherwise have happened on a title thread, so taking a core from the title's
/// frame is not a win. The named words are the other fork's, so a launcher
/// carried over from there asks for the same lane it meant: `normal` and
/// `above` mean what they mean there, and only the *absence* of the variable
/// differs.
fn lane() -> Lane {
    static L: std::sync::OnceLock<Lane> = std::sync::OnceLock::new();
    *L.get_or_init(|| {
        let said = crate::harvest::word(crate::harvest::THIN_PRIORITY);
        let lane = parse_lane(said.as_deref());
        tracing::info!(
            lane = match lane {
                Lane::Below => "below the title",
                Lane::Normal => "with the title",
                Lane::Above => "above the title, unthrottled",
            },
            "list calls: where the translate workers stand"
        );
        lane
    })
}

/// The words of `LARP_THIN_PRIORITY`. Anything else is the default, said.
fn parse_lane(said: Option<&str>) -> Lane {
    match said {
        None | Some("below") | Some("0") | Some("off") | Some("false") | Some("no") => Lane::Below,
        Some("normal") => Lane::Normal,
        Some("above") | Some("1") | Some("on") | Some("true") | Some("yes") => Lane::Above,
        Some(other) => {
            tracing::warn!(
                value = other,
                "LARP_THIN_PRIORITY: not below, normal or above; the workers stay below the title"
            );
            Lane::Below
        }
    }
}

/// `LARP_THIN_CORES=1`: have each worker claim the processors the layer's frame
/// threads are placed on (`LARP_CORES=fast`, `larp_hle`'s placement module)
/// instead of leaving them on every processor the process was started with.
/// Unset, they stay where they were: below the title and free to be moved.
fn placed() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::harvest::on(crate::harvest::THIN_CORES, false))
}

struct Token {
    /// The title's list object, for the run: it holds the host list and the state.
    list: *const List,
    stream: Arc<Stream>,
}

// SAFETY: a token is handed from the thread that recorded a call to a worker that
// runs it; the list it names is kept alive by the rule in this module's text
// (its release settles the stream first), and the stream itself is held here.
unsafe impl Send for Token {}

struct Queue {
    tokens: Mutex<VecDeque<Token>>,
    some: Condvar,
}

use std::collections::VecDeque;

static QUEUE: OnceLock<Queue> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Tokens taken, calls run, and the microseconds the workers spent: the report's
/// evidence that the pool did the work rather than the title's threads.
static CLAIMED: AtomicU64 = AtomicU64::new(0);
static RAN: AtomicU64 = AtomicU64::new(0);
static WORK_US: AtomicU64 = AtomicU64::new(0);
static THREADS: AtomicUsize = AtomicUsize::new(0);

fn queue() -> &'static Queue {
    QUEUE.get_or_init(|| Queue {
        tokens: Mutex::new(VecDeque::new()),
        some: Condvar::new(),
    })
}

/// Puts a list's stream on the pool's queue. Called by the title's thread after it
/// writes a call down.
pub(crate) fn submit(list: *const List, stream: &Arc<Stream>) {
    start_once();
    let q = queue();
    {
        let mut held = q.tokens.lock().unwrap_or_else(|e| e.into_inner());
        if held.iter().any(|t| std::ptr::eq(t.list, list)) {
            return; // a worker already has this list's stream; one token is enough
        }
        held.push_back(Token { list, stream: Arc::clone(stream) });
    }
    q.some.notify_one();
}

fn start_once() {
    if RUNNING.swap(true, Relaxed) {
        return;
    }
    for i in 0..workers() {
        let built = std::thread::Builder::new()
            .name(format!("larp-thin-{i}"))
            .spawn(worker);
        match built {
            Ok(_) => {
                THREADS.fetch_add(1, Relaxed);
            }
            Err(e) => {
                tracing::warn!(
                    worker = i,
                    error = %e,
                    "list calls: a translate worker did not start (the title's threads run the streams themselves)"
                );
            }
        }
    }
    STARTED.store(true, Release);
    tracing::info!(
        workers = THREADS.load(Relaxed),
        cores = if placed() { "placed with the frame threads" } else { "the process's" },
        "list calls: workers started to translate the streams the title records"
    );
}

fn worker() {
    // Below the title's recording threads for the whole run: these threads exist to
    // take work off them, not to compete with them for a core. `LARP_THIN_PRIORITY`
    // moves them, for the A/B of that choice against the other fork's lane.
    match lane() {
        Lane::Below => crate::pipeline::set_own_below_normal(),
        Lane::Normal => crate::pipeline::set_own_normal(),
        Lane::Above => {
            crate::pipeline::keep_unthrottled();
            crate::pipeline::set_own_above_normal();
        }
    }
    // (Asks for the frame threads' processors before it runs anything of its own,
    // which is the rule `larp_hle`'s placement module states for a new thread.)
    if placed() {
        crate::host::frame_thread();
    }
    let q = queue();
    loop {
        let token = {
            let mut held = q.tokens.lock().unwrap_or_else(|e| e.into_inner());
            while held.is_empty() {
                held = q
                    .some
                    .wait_timeout(held, std::time::Duration::from_millis(500))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            held.pop_front()
        };
        let Some(token) = token else { continue };
        let Some(chunk) = token.stream.claim() else { continue };
        let began = std::time::Instant::now();
        let len = chunk.len();
        CLAIMED.fetch_add(1, Relaxed);
        chunk.run_with(|call| run_at(token.list, call));
        WORK_US.fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        RAN.fetch_add(len as u64, Relaxed);
        if token.stream.pending() > 0 {
            submit(token.list, &token.stream);
        }
    }
}

/// Runs one written-down call against the list it was recorded on.
pub(crate) fn run_at(list: *const List, call: &Call) {
    List::run_thin(list.cast(), call);
}

/// What the pool did since the last time this was asked: chunks taken, calls run
/// and the microseconds spent in them, with the number of workers alive.
pub(crate) fn worked_since_line() -> (u64, u64, u64, usize) {
    (
        CLAIMED.swap(0, AcqRel),
        RAN.swap(0, AcqRel),
        WORK_US.swap(0, AcqRel),
        THREADS.load(Relaxed),
    )
}

/// Whether the pool is up: false before the first deferred call, and a title thread
/// that finds it down runs the calls itself.
pub(crate) fn up() -> bool {
    STARTED.load(Acquire)
}

#[cfg(test)]
mod lane_tests {
    use super::{Lane, parse_lane};

    /// Unset and the off words leave the workers below the title, which is what
    /// this fork has always run. The two named lanes are the other fork's words
    /// and mean there what they mean here, so a launcher carried over from that
    /// build asks for the lane it meant; only the *absence* of the variable
    /// differs between the two, and it differs on purpose.
    #[test]
    fn the_lane_reads_the_other_forks_words_and_its_own_default() {
        for below in [None, Some("below"), Some("0"), Some("off"), Some("false"), Some("no")] {
            assert_eq!(parse_lane(below), Lane::Below, "{below:?}");
        }
        assert_eq!(parse_lane(Some("normal")), Lane::Normal);
        for above in [Some("above"), Some("1"), Some("on"), Some("true"), Some("yes")] {
            assert_eq!(parse_lane(above), Lane::Above, "{above:?}");
        }
        // A word that is none of theirs is the default, not a guess.
        for nonsense in [Some("boost"), Some("realtime"), Some("-1") ] {
            assert_eq!(parse_lane(nonsense), Lane::Below, "{nonsense:?} is not a lane");
        }
    }
}
