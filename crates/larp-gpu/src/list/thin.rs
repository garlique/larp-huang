//! List calls that only write down their arguments (`LARP_DEFER_LISTS`); what
//! they mean is worked out by threads of ours, beside the title's.
//!
//! Why: the title's render workers spend most of their time inside our
//! translation of its list calls - drawing is a handful of words from the title
//! and a descriptor table, a root-argument span and a barrier check from us - and
//! the title's submitting thread hands a phase of work to those workers and waits
//! for all of them. On the console a list call writes a few words into the list's
//! memory and the card reads them when the list runs. So here: a call the layer
//! can delay appends its arguments to a per-list stream, and a thread of ours runs
//! the stream, call by call and in order, against the same host list the call
//! would have used. The title goes on recording meanwhile; the waits come at the
//! points where something can no longer be reordered.
//!
//! # what may be written down, and what may not
//!
//! Only calls whose arguments are *values* go in the stream: a draw's counts, a
//! dispatch's group counts, a root constant's number. A call that takes a pointer
//! - a barrier's descriptors, a viewport array, a render-target handle array, an
//! indirect argument buffer - cannot: the title owns that memory and may rewrite
//! or free it before our thread reads it, and copying what it points at is a
//! per-call cost this stage does not take. Those calls therefore run inline, and
//! running inline means first waiting for everything written down before them
//! ([`before_inline`]) - which is the rule that keeps the stream honest: the host
//! list sees the calls in the order the title made them.
//!
//! # the ordering rule, in one paragraph
//!
//! Each list has a recorded count and a done count. A worker takes a chunk from
//! the front of a list's stream - one list to one worker at a time, [`Claim`] -
//! and runs it under the list's own state lock, so a chunk is atomic against an
//! inline call. A title thread about to run a call inline waits until done has
//! caught up with recorded, and if a worker has not taken the rest yet, the waiting
//! thread takes it itself: nobody ever waits for work that no one has promised to
//! do, which is the only way this can deadlock. A list's `Close`, its reset, and
//! the points where the layer cuts a list at a wait ([`crate::list`]) all go
//! through the same wait, so nothing written down can survive into the next part.
//!
//! # default
//!
//! Off. `LARP_DEFER_LISTS=1` runs the streams on our threads; `=0`, unset, runs
//! every call inline exactly as before. The first A/B is a single scene's CPU
//! frame-prep and 1 % low, and the feature earns its keep only if the numbers move.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::{AcqRel, Acquire, Relaxed, Release}};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// A call waiting to be run: its arguments are values, or copies of what the
/// title's pointers held at the moment it made the call.
///
/// A call that takes a pointer may only be written down when everything behind
/// that pointer is copied here, at the title's own moment: the title owns that
/// memory and may rewrite or free it before our thread gets to the call. The two
/// vertex-and-index calls are exactly that case, and they are the two after the
/// draws by number of calls in a frame, so they come first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Call {
    Draw {
        vertices: u32,
        instances: u32,
        first: u32,
        first_instance: u32,
    },
    DrawIndexed {
        indices: u32,
        instances: u32,
        first: u32,
        base: i32,
        first_instance: u32,
    },
    Dispatch {
        x: u32,
        y: u32,
        z: u32,
        threads: bool,
    },
    DispatchMesh {
        x: u32,
    },
    /// `IASetIndexBuffer`: the view, or `None` for the null one the title
    /// passes to unbind.
    IndexBuffer {
        view: Option<crate::draw::IndexView>,
    },
    /// `IASetVertexBuffers`: the slot to start at, and a copy of each view the
    /// title named. Empty means the null array, which clears the slots.
    VertexBuffers {
        start: u32,
        count: u32,
        views: Box<[crate::draw::VertexView]>,
    },
    /// `RSSetViewports`, with the title's array copied.
    Viewports {
        viewports: Box<[windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT]>,
    },
    /// `RSSetScissorRects`, with the title's array copied.
    Scissors { rects: Box<[windows::Win32::Foundation::RECT]> },
    /// `OMSetBlendFactor`, with the four floats copied, or `None` for the null
    /// pointer the title passes to leave the factor as it is.
    BlendFactor { factor: Option<[f32; 4]> },
    /// `OMSetStencilRef`.
    StencilRef { reference: u32 },
    /// `RSSetDepthBounds`.
    DepthBounds { min: f32, max: f32 },
    /// `IASetPrimitiveTopology`.
    Topology { topology: u32 },
    /// `SetPipelineState`, as the handle the title named. The draw state has
    /// always kept that handle and resolved it at the draw, so writing the call
    /// down changes nothing about how long the title's pipeline object has to
    /// live - and the `crate::pipeline::bound` note, which is what starts a
    /// pipeline compiling, still happens at the call.
    SetPipeline { pipeline: usize },
    /// `SetGraphicsRoot32BitConstant(s)` and the compute pair: the slot, where in
    /// it the values land, and a copy of the values. The most numerous calls a
    /// frame makes after the draws.
    Constants {
        compute: bool,
        slot: u32,
        offset: u32,
        values: Box<[u32]>,
    },
    /// `SetGraphicsRootDescriptorTable` and the compute pair: the handle is a
    /// number the state keeps, and what it names is read when a draw emits, as it
    /// always has been.
    Table {
        compute: bool,
        slot: u32,
        handle: u64,
    },
    /// `RSSetShadingRate`, with the two combiners copied out of the title's
    /// pointer (or `None`, which leaves them as they are).
    ShadingRate {
        base_rate: u32,
        combiners: Option<[u32; 2]>,
    },
    /// The title's quad sample mask.
    QuadMask { mask: u64 },
    /// A root constant buffer, shader resource or unordered access view bind: the
    /// slot, the address the title named, and the size the engine's own setter had
    /// stored for it - read at the bind, as the inline path reads it, because it is
    /// the title's binding moment that decides it and not the draw that uses it.
    RootView {
        compute: bool,
        slot: u32,
        address: u64,
        size: u64,
    },
}

mod adapt;

/// `LARP_DEFER_LISTS=auto`: written down either way, with [`adapt`] deciding each
/// second whether our threads or the title's translate what is handed over.
static AUTO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether our threads translate now: always true unless the switch is `auto`.
static DEFERRING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static ADAPT: std::sync::Mutex<Option<adapt::Adapt>> = std::sync::Mutex::new(None);

/// Whether list calls are written down at all: `1` (our threads translate them),
/// `auto` (they are written down either way, and [`adapt`] decides who translates -
/// see its text for why the choice is not made by running calls inline instead), or
/// off, which is what every run of this layer has done until the switch was asked for.
pub(crate) fn deferred() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = crate::harvest::word("LARP_DEFER_LISTS");
        let auto = asked
            .as_deref()
            .is_some_and(|said| matches!(said.trim().to_ascii_lowercase().as_str(), "auto"));
        let on = auto || crate::harvest::on("LARP_DEFER_LISTS", false);
        AUTO.store(auto, std::sync::atomic::Ordering::Relaxed);
        tracing::info!(
            on,
            auto,
            "list calls: {} written down for our threads to translate (LARP_DEFER_LISTS=1 to defer, auto to try both ways and keep the faster, 0 for every call inline)",
            if on { "are" } else { "are not" }
        );
        on
    })
}

/// Whether a chunk handed over goes to our pool now, or to the title's thread that
/// wrote it down. With the switch on (`1`) this is always true; with `auto` it is what
/// [`adapt`] decided at the end of the last window.
pub(crate) fn deferring() -> bool {
    DEFERRING.load(std::sync::atomic::Ordering::Relaxed)
}

/// A frame the title presented (`crate::host`'s meter): with `auto`, this tells
/// [`adapt`], which may switch who translates from the next call on.
pub(crate) fn frame(now: std::time::Instant) {
    if !AUTO.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut held = ADAPT.lock().unwrap_or_else(|e| e.into_inner());
    let adapt = held.get_or_insert_with(|| {
        tracing::info!("deferred lists (auto): trying our threads and the title's own in turn (LARP_DEFER_LISTS=auto)");
        adapt::Adapt::new(now)
    });
    let verdict = adapt.frame(now, crate::draw::drawn());
    DEFERRING.store(adapt.defer(), std::sync::atomic::Ordering::Relaxed);
    if let Some(v) = verdict {
        tracing::info!(
            ours = v.defer,
            pairs = v.pairs,
            ours_better_in = v.wins,
            score_ours_over_titles = format_args!("{:.3}", v.ratio),
            "deferred lists (auto): {} translate for the next {} s",
            if v.defer { "our threads" } else { "the title's own threads" },
            adapt::HOLD.as_secs()
        );
    }
}

/// Whether the pool of translate threads is up: false until the first deferred call
/// starts it, and while it is down the title's own thread runs every call, which is
/// what every run of this layer has always done.
pub(crate) fn up() -> bool {
    super::thin_pool::up()
}

impl Call {
    /// The title objects this call carries a pointer to, and which therefore have
    /// to be referenced for as long as the call waits: [`Stream::record`] takes the
    /// references, [`Chunk::run_with`] gives them back, and nothing else touches
    /// them - which is the point, since an entry point that had to remember would
    /// be one entry point that could forget.
    ///
    /// A pointer that only names a number the draw state keeps (a descriptor
    /// handle, a GPU address) is not one of these: there is no reference count on
    /// the other side of it to hold.
    pub(crate) fn pinned(&self) -> Vec<usize> {
        match self {
            Call::SetPipeline { pipeline } => vec![*pipeline],
            _ => Vec::new(),
        }
    }
}

/// How many recorded calls a worker takes at a time: enough that the state lock is
/// taken far less often than the calls, few enough that one long list cannot starve
/// the others behind it in the queue.
pub(crate) const CHUNK: usize = 32;

/// One list's stream. Held by the title's list object; the queue and the counts are
/// the whole of the protocol between the title's thread and ours.
pub(crate) struct Stream {
    /// The title's list object these calls belong to, so a stream can be worked on
    /// by a worker or by a waiting title thread without either being told.
    list: AtomicUsize,
    /// Whether a recorded call is handed to the pool: false on a stream made for a
    /// test, where the calls must stay where they were put for the assertions to be
    /// about the protocol rather than about a race with the workers.
    pooled: AtomicBool,
    /// The calls recorded and not yet run, in the title's order.
    calls: Mutex<Vec<Call>>,
    /// Set while a worker is running a chunk of this list: one worker at a time,
    /// so the stream stays in order.
    running: AtomicBool,
    /// Calls recorded, and calls run. `done == recorded` means the stream is empty.
    recorded: AtomicU64,
    done: AtomicU64,
    /// Woken when a worker finishes a chunk, by the thread waiting for the stream
    /// to catch up with the title.
    settled: Condvar,
    settled_lock: Mutex<()>,
    /// How many times a title thread waited for this stream, and the sum of the
    /// waits: the number that says whether writing calls down saved anything on
    /// this list or only moved the wait.
    waits: AtomicU64,
    waited_us: AtomicU64,
}

impl Stream {
    pub(crate) fn new(list: *const super::List) -> Stream {
        Stream {
            list: AtomicUsize::new(list as usize),
            pooled: AtomicBool::new(true),
            calls: Mutex::new(Vec::new()),
            running: AtomicBool::new(false),
            recorded: AtomicU64::new(0),
            done: AtomicU64::new(0),
            settled: Condvar::new(),
            settled_lock: Mutex::new(()),
            waits: AtomicU64::new(0),
            waited_us: AtomicU64::new(0),
        }
    }

    /// The calls recorded and not yet run.
    pub(crate) fn pending(&self) -> u64 {
        self.recorded.load(Relaxed).saturating_sub(self.done.load(Acquire))
    }

    /// Whether a stream holding `held` calls may take another: past the backlog the
    /// title runs the call itself, so a list whose worker is behind cannot grow the
    /// queue without bound.
    fn accepts_more(held: usize, limit: u64) -> bool {
        (held as u64) < limit
    }

    /// Writes `call` down. Returns whether it was taken: `false` says the caller
    /// must run the call itself, which is what a full stream means (a list whose
    /// worker is far behind stops growing rather than eating memory all run).
    pub(crate) fn record(self: &Arc<Self>, call: Call) -> bool {
        let mut held = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        if !Stream::accepts_more(held.len(), backlog_limit()) {
            return false;
        }
        // (Read before the call is moved into the stream: a call that carries one
        // of the title's objects is referenced here, under the lock and before the
        // count publishes it, because a worker that claims the chunk the moment it
        // is published must never be able to give back a reference nobody has
        // taken yet.)
        let pinned = call.pinned();
        held.push(call);
        for object in pinned {
            crate::pipeline::pin(object as *const crate::object::Object);
        }
        self.recorded.fetch_add(1, Release);
        let pooled = self.pooled.load(Relaxed);
        drop(held);
        if pooled {
            super::thin_pool::submit(self.list.load(Relaxed) as *const super::List, self);
        }
        true
    }

    /// Claims up to [`CHUNK`] calls from the front, marking the stream running.
    /// `None` when another worker holds it or nothing is waiting.
    pub(crate) fn claim(self: &Arc<Self>) -> Option<Chunk> {
        if self.running.compare_exchange(false, true, AcqRel, Relaxed).is_err() {
            return None;
        }
        let mut held = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_empty() {
            drop(held);
            self.finish();
            return None;
        }
        let take = held.len().min(CHUNK);
        let calls: Vec<Call> = held.drain(..take).collect();
        drop(held);
        Some(Chunk { stream: Arc::clone(self), calls })
    }


    fn finish(&self) {
        self.running.store(false, Release);
    }

    /// Whether everything written down has been run.
    pub(crate) fn is_settled(&self) -> bool {
        self.done.load(Acquire) >= self.recorded.load(Acquire)
    }

    /// Waits until everything written down so far has been run: the stream may
    /// still be growing behind us (the title is the only writer, and it is the one
    /// waiting), so this is about what was written down at the call.
    pub(crate) fn settle(self: &Arc<Self>) {
        let upto = self.recorded.load(Acquire);
        let began = std::time::Instant::now();
        let mut waited = false;
        while self.done.load(Acquire) < upto {
            waited = true;
            // (Take a chunk ourselves if no worker has: a waiting thread that only
            // waits, while every worker is busy behind us, is a deadlock.)
            if let Some(chunk) = self.claim() {
                let list = self.list.load(Relaxed) as *const super::List;
                let n = chunk.len() as u64;
                chunk.run_with(|call| super::thin_pool::run_at(list, call));
                let _ = n; // (run_with counted the calls and woke the waiters)
                continue;
            }
            let guard = self.settled_lock.lock().unwrap_or_else(|e| e.into_inner());
            if self.done.load(Acquire) < upto {
                // (A short wait, not an indefinite one: a worker that dies holding
                // the claim must not hang the title's thread, and the claim is
                // retaken by us on the next turn.)
                let _ = self
                    .settled
                    .wait_timeout(guard, std::time::Duration::from_millis(2));
            }
        }
        if waited {
            self.waits.fetch_add(1, Relaxed);
            self.waited_us.fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        }
    }

    /// The stream's report line, when anything went through it.
    pub(crate) fn report(&self) -> (u64, u64, u64, u64) {
        (
            self.recorded.load(Relaxed),
            self.waits.load(Relaxed),
            self.waited_us.load(Relaxed),
            self.calls.lock().map(|h| h.len() as u64).unwrap_or(0),
        )
    }
}

/// A claimed chunk: the calls, and the stream they came from.
pub struct Chunk {
    stream: Arc<Stream>,
    pub(crate) calls: Vec<Call>,
}

impl Chunk {
    pub(crate) fn len(&self) -> usize {
        self.calls.len()
    }
}

impl Chunk {
    /// Runs the calls in order against `run`, then settles the stream. A `run`
    /// that panics still releases the claim, so a list is never left claimed.
    pub(crate) fn run_with(self, mut run: impl FnMut(&Call)) {
        let mut ran = 0;
        struct ReleaseClaim<'b>(&'b Arc<Stream>);
        impl Drop for ReleaseClaim<'_> {
            fn drop(&mut self) {
                self.0.finish();
            }
        }
        let _release = ReleaseClaim(&self.stream);
        for call in &self.calls {
            run(call);
            // (The reference `record` took, given back once the call has been run,
            // through the object's own release: if the title let go in the meantime
            // this is the reference that ends it, which is what would have happened
            // had it released after the call rather than before it.)
            for object in call.pinned() {
                crate::pipeline::unpin(object as *const crate::object::Object);
            }
            ran += 1;
        }
        self.stream.done.fetch_add(ran, Release);
        let _guard = self.stream.settled_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.stream.settled.notify_all();
    }
}

/// How many calls one list may have waiting: past this the title runs the call
/// itself, so a list whose worker is behind cannot grow the queue without bound.
fn backlog_limit() -> u64 {
    static LIMIT: OnceLock<u64> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        std::env::var("LARP_DEFER_BACKLOG")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|n| (1..=1_000_000).contains(n))
            .unwrap_or(4096)
    })
}

/// What [`Chunk`] and the waiting thread agree the counts mean: this is the whole
/// protocol, so it is what the tests hold.
#[derive(Default, Debug)]
pub(crate) struct Sequencer {
    pub(crate) recorded: u64,
    pub(crate) done: u64,
}

impl Sequencer {
    fn pending(&self) -> u64 {
        self.recorded.saturating_sub(self.done)
    }
    fn settled(&self) -> bool {
        self.done >= self.recorded
    }
}

#[cfg(test)]
mod tests {
    use super::{Sequencer, Stream, Call, CHUNK, backlog_limit};
    use crate::harvest::decide;

    /// `LARP_DEFER_LISTS` as the shared reader decides it: unset runs inline,
    /// which is the behaviour every run of this layer has had, and a word nobody
    /// meant is on with a warning - as every other switch here reads one.
    fn parse_defer(value: Option<&str>) -> bool {
        decide(value, false, false)
    }

    /// A stream that does not hand its calls to the pool: what the protocol
    /// assertions below are about.
    fn unpooled() -> Stream {
        let stream = Stream::new(std::ptr::null());
        stream.pooled.store(false, Relaxed);
        stream
    }
    use std::sync::atomic::Ordering::Relaxed;
    use std::sync::Arc;

    /// Nothing is written down unless it is asked for, and the asking is the only
    /// way a run changes: unset, empty and a typo all keep every call inline,
    /// which is the behaviour every run of this layer has always had.
    #[test]
    fn calls_are_written_down_only_when_asked_for() {
        assert!(!parse_defer(None), "unset: inline");
        assert!(!parse_defer(Some("")), "empty, as every switch reads it");
        assert!(!parse_defer(Some("0")));
        assert!(parse_defer(Some("maybe")), "a word nobody meant is on, with a warning");
        assert!(parse_defer(Some(" 1 ")), "cmd keeps the space");
        assert!(parse_defer(Some("ON")));
        assert!(parse_defer(Some("yes")));
    }

    /// A drawn call is a value: the same call written down and run again is the
    /// same call, so the stream may not change what the title asked for.
    #[test]
    fn a_written_down_call_is_the_call_the_title_made() {
        let stream = Arc::new(unpooled());
        let calls = [
            Call::Draw { vertices: 3, instances: 1, first: 0, first_instance: 0 },
            Call::DrawIndexed { indices: 6, instances: 2, first: 12, base: -3, first_instance: 1 },
            Call::Dispatch { x: 8, y: 1, z: 1, threads: true },
            Call::DispatchMesh { x: 64 },
            // (The copied ones: what the title's pointers held at this moment, not
            // what they hold when the call runs.)
            Call::IndexBuffer { view: Some(crate::draw::IndexView::at(0x1234, 6, 1)) },
            Call::IndexBuffer { view: None },
            Call::VertexBuffers {
                start: 1,
                count: 2,
                views: vec![
                    crate::draw::VertexView::at(0x2000, 4, 12),
                    crate::draw::VertexView::at(0x3000, 8, 20),
                ]
                .into_boxed_slice(),
            },
            // (The null array: no views, but the slots it names are cleared.)
            Call::VertexBuffers { start: 0, count: 3, views: Box::new([]), },
            Call::Viewports {
                viewports: vec![windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: 1920.0,
                    Height: 1080.0,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                }]
                .into_boxed_slice(),
            },
            Call::Scissors {
                rects: vec![windows::Win32::Foundation::RECT {
                    left: 0,
                    top: 0,
                    right: 1280,
                    bottom: 720,
                }]
                .into_boxed_slice(),
            },
            Call::BlendFactor { factor: Some([1.0, 0.5, 0.25, 0.0]) },
            Call::BlendFactor { factor: None },
            Call::StencilRef { reference: 7 },
            Call::DepthBounds { min: 0.25, max: 1.0 },
            Call::Topology { topology: 3 },
            // (`SetPipelineState` sits out the round trip on purpose: accepting a
            // call that carries one of the title's objects takes a reference to it,
            // and a made-up address cannot support that - the test found this out by
            // dereferencing one. What it carries, and what does not, is
            // `only_a_call_with_an_object_in_it_holds_a_reference`.)
            Call::Constants {
                compute: false,
                slot: 2,
                offset: 1,
                values: vec![7, 8, 9].into_boxed_slice(),
            },
            Call::Constants {
                compute: true,
                slot: 0,
                offset: 0,
                values: Box::new([1]),
            },
            Call::Table {
                compute: false,
                slot: 3,
                handle: 0x7fff_0000,
            },
            Call::ShadingRate {
                base_rate: 0x18,
                combiners: Some([1, 2]),
            },
            Call::ShadingRate {
                base_rate: 0,
                combiners: None,
            },
            Call::QuadMask { mask: 0xffff_ffff_ffff_ffff },
            Call::RootView {
                compute: false,
                slot: 1,
                address: 0x8000,
                size: 256,
            },
            Call::RootView {
                compute: true,
                slot: 0,
                address: 0,
                size: 0,
            },
        ];
        for call in &calls {
            assert!(stream.record(call.clone()), "recorded");
        }
        assert_eq!(stream.recorded.load(Relaxed), calls.len() as u64);
        assert_eq!(stream.pending(), calls.len() as u64, "nothing run yet");

        let chunk = stream.claim().expect("a worker can take the front");
        let mut seen = Vec::new();
        chunk.run_with(|call| seen.push(call.clone()));
        assert_eq!(seen, calls.to_vec(), "in the title's order, unchanged");
        assert_eq!(stream.done.load(Relaxed), calls.len() as u64, "and counted as run");
        assert!(stream.is_settled(), "the stream is empty");
    }

    /// Which calls carry an object that can be freed out from under the replay, and
    /// which only carry numbers. Pinning the latter would hold nothing and hide the
    /// case that matters.
    #[test]
    fn only_a_call_with_an_object_in_it_holds_a_reference() {
        assert_eq!(Call::SetPipeline { pipeline: 0x1234 }.pinned(), vec![0x1234usize]);
        assert!(Call::Table { compute: false, slot: 1, handle: 0x9000 }.pinned().is_empty());
        assert!(
            Call::RootView { compute: false, slot: 1, address: 0x8000, size: 16 }.pinned().is_empty()
        );
        assert!(
            Call::Draw { vertices: 3, instances: 1, first: 0, first_instance: 0 }.pinned().is_empty()
        );
        assert!(
            Call::IndexBuffer { view: None }.pinned().is_empty(),
            "a copied view is bytes, not a reference"
        );
    }

    /// One list, one worker: a second claim of the same stream takes the rest only
    /// after the first lets go, which is what keeps the calls in order.
    #[test]
    fn one_list_is_run_by_one_worker_at_a_time() {
        let stream = Arc::new(unpooled());
        for _ in 0..(CHUNK as u64 * 3) {
            stream.record(Call::DispatchMesh { x: 1 });
        }
        let first = stream.claim().expect("the front");
        assert_eq!(first.len(), CHUNK, "a chunk, not the whole stream");
        assert!(stream.claim().is_none(), "a second worker is turned away while one runs");
        let mut n = 0;
        first.run_with(|_| n += 1);
        assert_eq!(n, CHUNK);
        let second = stream.claim().expect("the claim was released");
        assert_eq!(second.len(), CHUNK, "and the next chunk is the next calls");
        second.run_with(|_| {});
        let third = stream.claim().expect("still more");
        assert_eq!(third.len(), CHUNK);
        third.run_with(|_| {});
        assert!(stream.claim().is_none(), "the stream is empty now");
    }

    /// A stream that is asked to hold more than its backlog stops taking calls: the
    /// title runs the call itself. Growing without bound while a worker is behind
    /// The rule that keeps a waiting thread from waiting on work nobody promised:
    /// `settle` takes the next chunk itself when no worker has claimed the stream,
    /// and a second caller waiting on the same stream finds the calls gone rather
    /// than spinning. No pool is running in this test at all - an unpooled stream is
    /// the worst case, and the worst case is the one that would deadlock.
    #[test]
    fn a_waiting_thread_takes_the_calls_nobody_claimed() {
        let stream = Arc::new(unpooled());
        for i in 0..(CHUNK as u64 + 5) {
            assert!(stream.record(Call::DispatchMesh { x: i as u32 }));
        }
        assert_eq!(stream.pending(), CHUNK as u64 + 5, "nothing claimed yet");

        // (Nobody else is going to run them: the waiter runs them, all of them.)
        stream.settle();
        assert_eq!(stream.pending(), 0, "the waiter drained the stream itself");
        assert!(stream.is_settled());

        // (And settling an empty stream is a no-op, not a wait: the second caller
        // above would otherwise hang here.)
        stream.settle();
        assert_eq!(stream.done.load(Relaxed), CHUNK as u64 + 5, "nothing extra ran");

        // (Calls written down after a settle are a new debt: the next settle pays
        // them too, so the wait is never satisfied by work from before it asked.)
        assert!(stream.record(Call::DispatchMesh { x: 99 }));
        stream.settle();
        assert_eq!(stream.done.load(Relaxed), CHUNK as u64 + 6);
    }

    /// would turn a stall into an out-of-memory, and the point is a shorter wait.
    #[test]
    fn a_stream_that_falls_behind_refuses_more_calls() {
        let stream = Arc::new(unpooled());
        let limit = backlog_limit() as usize;
        for i in 0..limit {
            assert!(stream.record(Call::DispatchMesh { x: i as u32 }), "{i} still fits");
        }
        assert!(!stream.record(Call::DispatchMesh { x: 0 }), "past the backlog the title runs it");
        assert_eq!(stream.report().0, limit as u64, "and the refused call was not written down");
    }

    /// The counts are the whole protocol: a waiting thread waits for what was
    /// written down when it asked, takes work itself if nobody has it, and never
    /// waits for a call recorded after it started.
    #[test]
    fn a_waiting_thread_never_waits_for_work_nobody_promised() {
        let mut s = Sequencer::default();
        assert!(s.settled(), "nothing recorded, nothing to wait for");
        s.recorded += 5;
        assert!(!s.settled() && s.pending() == 5);
        s.done += 5;
        assert!(s.settled() && s.pending() == 0);
        // A claim is released even when nothing ran, so a wait cannot outlive it.
        let stream = Arc::new(unpooled());
        assert!(stream.claim().is_none(), "an empty stream gives no claim to hold");
        assert!(!Stream::accepts_more(4096, 4096), "a full backlog takes nothing");
        assert!(Stream::accepts_more(4095, 4096), "one place left takes one call");
        assert!(!stream.running.load(Relaxed), "and leaves it free for the next call");
        // The claim released by a panic too: a list left claimed hangs the title.
        stream.record(Call::DispatchMesh { x: 1 });
    }

    /// A settled stream is idle: waits and microseconds are counted only where a
    /// title thread actually stopped, because the report's point is to say whether
    /// the deferring bought anything on this list.
    #[test]
    fn a_wait_is_counted_only_where_someone_stopped() {
        let stream = Arc::new(unpooled());
        stream.record(Call::Draw { vertices: 3, instances: 1, first: 0, first_instance: 0 });
        let chunk = stream.claim().expect("the call");
        chunk.run_with(|_| {});
        stream.settle();
        let (recorded, waits, waited_us, left) = stream.report();
        assert_eq!((recorded, left), (1, 0), "one call, none left");
        assert_eq!((waits, waited_us), (0, 0), "nothing had to wait");
    }
}
