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
        "list calls: workers started to translate the streams the title records"
    );
}

fn worker() {
    // Below the title's recording threads for the whole run: these threads exist to
    // take work off them, not to compete with them for a core.
    crate::pipeline::set_own_below_normal();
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
