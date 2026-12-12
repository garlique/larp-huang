//! The draw census (`LARP_DRAW_STAT=1`): what a frame's draws and dispatches are
//! made of, and what the layer spends on each one, in the shipped build.
//!
//! It exists for one question, which is the question every fork's players hit
//! when they raise the title's object-distance / visibility density: the frame
//! rate falls, the card is not the limit, and nothing in the log says what the
//! CPU is doing more of. More distant detail means more *draws* - smaller, more
//! numerous, each with its own vertex buffers, pipeline and tables - and every
//! one of them walks this layer's recording path: [`crate::draw::State`]'s
//! prepare, which is the bind (pipeline, root signature, descriptor tables), the
//! input buffers (the vertex slots and the index buffer, with the copies behind
//! them) and the targets' use. Whether a draw pays for that again or finds it
//! already standing is most of the cost difference between a thousand draws of
//! one mesh and ten thousand of ten thousand - and until now only a diagnostics
//! build could say which of the two was happening.
//!
//! So this counts, per recording thread and merged into one line per window:
//!
//! - the calls the title recorded, by kind, with what they carried: instances
//!   per draw, groups per mesh dispatch, argument slots per `ExecuteIndirect`
//!   (and those dropped because their signature changes root arguments);
//! - what the layer spent per draw, split into the three parts above, how often
//!   a draw's inputs had to be set again instead of standing, and how often the
//!   bound pipeline changed under it;
//! - which pipelines the window's preparation CPU went to, named, heaviest first;
//! - and beside them the two numbers that say whether our own work is the limit:
//!   host submissions, and what the deferred translation threads ran
//!   ([`crate::list::thin`], `LARP_DEFER_LISTS`).
//!
//! Counters are per thread in padded atomic shards, the shape [`crate::draw`]
//! already uses for its draw counters: a shared line pulled by every one of the
//! two to four thousand draws a frame is exactly what this must not become. With
//! the switch off, every entry point here is one read of a cached bool and no
//! clock is taken.
//!
//! Not measured here, and read beside it instead: the title's own CPU time and
//! what the layer answers per call, and the card's time by render phase - both
//! `LARP_CARD_TIMES`.

use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D12::D3D12_COMPARISON_FUNC;
use windows::Win32::Graphics::Dxgi::Common::*;

/// How deep the census goes: 0 off, 1 the per-draw parts, 2 the parts of the
/// bind as well (`LARP_DRAW_STAT=1`, `=2`).
fn level() -> u8 {
    static LEVEL: OnceLock<u8> = OnceLock::new();
    *LEVEL.get_or_init(|| {
        let asked = match std::env::var("LARP_DRAW_STAT") {
            Ok(v) => v,
            Err(_) => return 0,
        };
        let t = asked.trim();
        match t {
            "" | "0" | "off" | "false" | "no" => 0,
            "2" => 2,
            "1" | "on" | "true" | "yes" => 1,
            // A word nobody meant is the census on at its plain level, and said
            // once: the other switches of this layer behave the same way.
            _ => {
                tracing::warn!(value = t, "draw census: LARP_DRAW_STAT wants 0, 1 or 2; running at 1");
                1
            }
        }
    })
}

/// Whether the census runs at all in this run (`LARP_DRAW_STAT`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = level() > 0;
        if on {
            tracing::info!(
                level = level(),
                every_s = every().as_secs(),
                "draw census: on - the calls the title records with what they carry, our own preparation of a draw by its three \
                 parts, which pipelines that CPU went to, and what our deferred threads ran \
                 (LARP_DRAW_STAT=2 splits the bind too; LARP_DRAW_STAT_EVERY for the window)"
            );
        }
        on
    })
}

/// Whether [`BindParts`] is worth taking clocks for (`LARP_DRAW_STAT=2`).
fn deep() -> bool {
    level() > 1
}

/// The window the census reports over, in seconds (`LARP_DRAW_STAT_EVERY`, 1 to
/// 600). Ten seconds is long enough for a window to hold a hundred thousand draws
/// and short enough that flipping one of the title's settings shows up in the run
/// that flipped it.
fn every() -> Duration {
    static EVERY: OnceLock<Duration> = OnceLock::new();
    *EVERY.get_or_init(|| {
        let secs = std::env::var("LARP_DRAW_STAT_EVERY")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_EVERY_SECS)
            .clamp(1, 600);
        Duration::from_secs(secs)
    })
}

const DEFAULT_EVERY_SECS: u64 = 10;

/// One call the title recorded. The point of the split is the payload carried
/// beside each kind: it is what the title's density settings actually grow.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// `Draw(...)`: payload is instances.
    Draw = 0,
    /// `DrawIndexed(...)`: payload is instances.
    DrawIndexed = 1,
    /// `Dispatch(...)` and `DispatchX(...)`: no payload.
    Dispatch = 2,
    /// `DispatchMesh(...)` and `DispatchMeshX(...)`: payload is groups.
    Mesh = 3,
    /// `ExecuteIndirect(...)`: payload is the maximum argument count.
    Indirect = 4,
}

/// The kinds, in the order [`Kind`] numbers them: what a window's totals are read
/// with, so a kind added to that one has to be named here as well.
const KINDS: [(&str, Kind); 5] = [
    ("draw", Kind::Draw),
    ("indexed", Kind::DrawIndexed),
    ("dispatch", Kind::Dispatch),
    ("mesh", Kind::Mesh),
    ("indirect", Kind::Indirect),
];

/// Which part of [`crate::draw::State`]'s prepare a lap of [`Timing`] belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// [`crate::draw::State::bind`]: the pipeline, its root signature and tables.
    Bind,
    /// [`crate::draw::State::input_buffers`]: the vertex slots and index buffer.
    Inputs,
    /// The targets' use, and whatever is left over in the prepare.
    Targets,
}

/// One recording thread's counters. `align(128)` so two threads do not share a
/// line; nothing here is read except when a window closes.
#[repr(align(128))]
struct Shard {
    calls: [AtomicU64; 5],
    /// Instances, instances, nothing, groups, argument slots - by [`Kind`].
    payload: [AtomicU64; 5],
    /// `ExecuteIndirect` calls this layer dropped for their signature.
    indirect_dropped: AtomicU64,
    /// A prepare that ended with the draw bound, and one that did not.
    prepared: AtomicU64,
    failed: AtomicU64,
    /// The three parts of a prepare, in nanoseconds.
    bind_ns: AtomicU64,
    input_ns: AtomicU64,
    target_ns: AtomicU64,
    /// Inside the bind, when `LARP_DRAW_STAT=2`: its five blocks, the binds that
    /// were timed and the stages they walked.
    pre_ns: AtomicU64,
    tables_ns: AtomicU64,
    /// Inside the tables block, at level 2: the per-call work `stage_lists` does
    /// before it looks at a single table, and the calls that did it.
    seen_ns: AtomicU64,
    fills: AtomicU64,
    /// Binds whose tables rest on nothing that moved since the previous bind of
    /// this state counted as standing, and those that did not: the ceiling of a
    /// tables memo, measured without skipping any work.
    memo_stood: AtomicU64,
    memo_moved: AtomicU64,
    /// Every recorded call this shard saw: only the count of it is read, to say
    /// how many threads the recording is spread over.
    calls_seen: AtomicU64,
    /// The anisotropy ratio this layer declared for each console immediate sampler,
    /// by ratio: 1, 2, 4, 8, 16, and any other value (which would be a bug). What
    /// the title asks its vegetation passes to filter at is part of what they cost.
    aniso: [AtomicU64; 6],
    /// The title's shading-rate calls seen at this layer's door, whether or not
    /// they were answered: `RSSetShadingRate`, and `RSSetShadingRateImage` with an
    /// image behind it. With `LARP_VRS` off every one of them is dropped, and what
    /// is dropped is full-rate shading of whatever the title asked to shade
    /// cheaper - so the count is what that default costs.
    indirect_total: AtomicU64,
    indirect_mergeable: AtomicU64,
    indirect_counted: AtomicU64,
    rate_calls: AtomicU64,
    rate_images: AtomicU64,
    memory_ns: AtomicU64,
    user_ns: AtomicU64,
    sets_ns: AtomicU64,
    binds: AtomicU64,
    stages: AtomicU64,
    /// A draw's vertex and index buffers: set again, or still as recorded.
    input_rebound: AtomicU64,
    input_stood: AtomicU64,
    /// The prepare before this one, on this thread, had the same pipeline bound,
    /// or another: the churn a density switch brings.
    same_pipeline: AtomicU64,
    changed_pipeline: AtomicU64,
    /// This thread's pipelines of the window: address, binds, preparation ns.
    pipes: [Pipe; PIPE_SLOTS],
    /// Binds that found [`Shard::pipes`] full: unnamed in the report, but not
    /// lost from the totals.
    pipes_full: AtomicU64,
}

/// One pipeline's share of a window, by the address of its host pipeline: stable
/// for the run, and named only when a window closes.
struct Pipe {
    at: AtomicUsize,
    binds: AtomicU64,
    ns: AtomicU64,
}

/// How many pipelines one thread's window is followed separately. Past them the
/// binds go to [`Shard::pipes_full`]; a recording thread touching more distinct
/// pipelines than this is itself part of the answer.
const PIPE_SLOTS: usize = 32;

/// The shards. A power of two, and the count is small on purpose: these are per
/// *recording* thread, and the title records on a handful.
const SHARDS: usize = 16;

#[allow(clippy::declare_interior_mutable_const)]
static SHARD: [Shard; SHARDS] = [const {
    Shard {
        calls: [const { AtomicU64::new(0) }; 5],
        payload: [const { AtomicU64::new(0) }; 5],
        indirect_dropped: AtomicU64::new(0),
        prepared: AtomicU64::new(0),
        failed: AtomicU64::new(0),
        bind_ns: AtomicU64::new(0),
        input_ns: AtomicU64::new(0),
        target_ns: AtomicU64::new(0),
        pre_ns: AtomicU64::new(0),
        tables_ns: AtomicU64::new(0),
        seen_ns: AtomicU64::new(0),
        fills: AtomicU64::new(0),
        memo_stood: AtomicU64::new(0),
        memo_moved: AtomicU64::new(0),
        calls_seen: AtomicU64::new(0),
        aniso: [const { AtomicU64::new(0) }; 6],
        indirect_total: AtomicU64::new(0),
        indirect_mergeable: AtomicU64::new(0),
        indirect_counted: AtomicU64::new(0),
        rate_calls: AtomicU64::new(0),
        rate_images: AtomicU64::new(0),
        memory_ns: AtomicU64::new(0),
        user_ns: AtomicU64::new(0),
        sets_ns: AtomicU64::new(0),
        binds: AtomicU64::new(0),
        stages: AtomicU64::new(0),
        input_rebound: AtomicU64::new(0),
        input_stood: AtomicU64::new(0),
        same_pipeline: AtomicU64::new(0),
        changed_pipeline: AtomicU64::new(0),
        pipes: [const {
            Pipe { at: AtomicUsize::new(0), binds: AtomicU64::new(0), ns: AtomicU64::new(0) }
        }; PIPE_SLOTS],
        pipes_full: AtomicU64::new(0),
    }
}; SHARDS];

/// One indirect execution asked and answered: whether it could have joined the
/// run of the one before it, and whether it named a count of its own.
///
/// ~10,000 indirect calls a frame carry one record each. If a large share of them
/// are contiguous records under the same pipeline, then a host call per run rather
/// than per record is the per-draw cost that comes back - and per-draw cost is the
/// only kind left standing now that resolution changes proved the frame is not
/// pixel-bound. Counted because the two attempts at the other theories cost two
/// runs each: the merge ceiling gets measured before a coalescer is built.
#[derive(Clone, Copy)]
pub(crate) struct IndirectRun {
    /// Could have joined the previous call.
    pub mergeable: bool,
    /// Named a count the GPU reads.
    pub counted: bool,
}

/// See [`IndirectRun`].
#[inline]
pub(crate) fn indirect_run(mergeable: bool, counted: bool) {
    if !on() {
        return;
    }
    let s = my();
    s.indirect_total.fetch_add(1, Relaxed);
    if mergeable {
        s.indirect_mergeable.fetch_add(1, Relaxed);
    }
    if counted {
        s.indirect_counted.fetch_add(1, Relaxed);
    }
}


/// This thread's shard, taken once: asking which one it is on every draw would be
/// a shared line of its own.
fn my() -> &'static Shard {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static IDX: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
    }
    let idx = IDX.with(|c| {
        let mut v = c.get();
        if v == usize::MAX {
            v = NEXT.fetch_add(1, Relaxed) % SHARDS;
            c.set(v);
        }
        v
    });
    &SHARD[idx]
}

/// One counter of every shard, added up **and emptied**: what a window reports is
/// the sum, and emptying is what makes the next window its own.
fn take<F: Fn(&Shard) -> &AtomicU64>(one: F) -> u64 {
    SHARD.iter().map(|s| one(s).swap(0, Relaxed)).sum()
}

// The pipeline this thread prepared with last, for the churn count. Per thread
// rather than per list: a thread records one list at a time, and the number is
// read as "did the layer keep what it had bound", not as a property of a list.
thread_local! {
    static LAST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The host pipelines seen this run, by address, named the first time a window
/// reports one: the line carries a name without holding a pointer that could
/// outlive the pipeline.
fn names() -> &'static Mutex<std::collections::HashMap<usize, String>> {
    static NAMES: OnceLock<Mutex<std::collections::HashMap<usize, String>>> = OnceLock::new();
    NAMES.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// A call the title recorded, with what it carried: instances, mesh groups or
/// indirect argument slots (0 where the call names none).
#[inline]
pub(crate) fn call(kind: Kind, payload: u64) {
    if !on() {
        return;
    }
    let s = my();
    s.calls[kind as usize].fetch_add(1, Relaxed);
    s.payload[kind as usize].fetch_add(payload, Relaxed);
    s.calls_seen.fetch_add(1, Relaxed);
}

/// An `ExecuteIndirect` this layer dropped because its signature changes root
/// arguments. Counted among the calls as well, so the halves of the line add up.
#[inline]
pub(crate) fn indirect_dropped() {
    if !on() {
        return;
    }
    my().indirect_dropped.fetch_add(1, Relaxed);
}

/// Whether a draw found its vertex and index buffers as the state had left them,
/// or had them set again from the title's memory - with the shadow lookups, the
/// views and the copies' refreshes that going again costs.
#[inline]
pub(crate) fn inputs(stood: bool) {
    if !on() {
        return;
    }
    let s = my();
    if stood {
        s.input_stood.fetch_add(1, Relaxed);
    } else {
        s.input_rebound.fetch_add(1, Relaxed);
    }
}

/// One [`crate::draw::State`] prepare, timed part by part.
///
/// [`Timing::start`] before the bind, hand it on with [`Timing::after_bind`] and
/// [`Timing::after_inputs`], and close it with [`Timing::finish`], naming the part
/// that was running when the prepare ended - a prepare that fails in the bind has
/// its time put in the bind, not in what never ran. While the census is off this
/// is one `Option` holding `None`, and every method returns without taking a clock.
pub(crate) struct Timing(Option<(Instant, u64, u64, u64)>);

impl Timing {
    #[inline]
    pub(crate) fn start() -> Timing {
        Timing(on().then(|| (Instant::now(), 0, 0, 0)))
    }

    /// Attributes the time since the last lap to the part that just ran, and
    /// restarts the clock.
    fn split(&mut self, part: Part) {
        let Some((began, bind, input, target)) = self.0.as_mut() else {
            return;
        };
        let took = began.elapsed().as_nanos() as u64;
        match part {
            Part::Bind => *bind += took,
            Part::Inputs => *input += took,
            Part::Targets => *target += took,
        }
        *began = Instant::now();
    }

    #[inline]
    pub(crate) fn after_bind(mut self) -> Timing {
        self.split(Part::Bind);
        self
    }

    #[inline]
    pub(crate) fn after_inputs(mut self) -> Timing {
        self.split(Part::Inputs);
        self
    }

    /// A prepare that gave up before it knew a pipeline: counted as a failure, with
    /// nothing to attribute to a program.
    #[inline]
    pub(crate) fn drop_census(self, part: Part) {
        self.finish(part, false, 0, "");
    }

    /// Closes the part that was running, and counts the prepare: whether it ended
    /// with a draw bound, and which pipeline that draw had. `pipeline` is 0 where
    /// the prepare never got as far as one.
    pub(crate) fn finish(mut self, part: Part, ok: bool, pipeline: usize, name: &str) {
        self.split(part);
        let Some((_, bind, input, target)) = self.0 else {
            return;
        };
        let s = my();
        s.bind_ns.fetch_add(bind, Relaxed);
        s.input_ns.fetch_add(input, Relaxed);
        s.target_ns.fetch_add(target, Relaxed);
        if ok {
            s.prepared.fetch_add(1, Relaxed);
        } else {
            s.failed.fetch_add(1, Relaxed);
        }
        if pipeline == 0 {
            return;
        }
        let last = LAST.with(|c| {
            let was = c.get();
            c.set(pipeline);
            was
        });
        if last == pipeline {
            s.same_pipeline.fetch_add(1, Relaxed);
        } else {
            s.changed_pipeline.fetch_add(1, Relaxed);
            remember(pipeline, name);
        }
        count_bind(s, pipeline, bind + input + target);
    }
}

/// Adds a bind to its pipeline's row, taking a free slot for a pipeline new to
/// this thread's window.
fn count_bind(s: &Shard, pipeline: usize, ns: u64) {
    for p in s.pipes.iter() {
        let at = p.at.load(Relaxed);
        if at == pipeline {
            p.binds.fetch_add(1, Relaxed);
            p.ns.fetch_add(ns, Relaxed);
            return;
        }
        if at == 0 {
            // Ours to take: this thread is the only writer of its own shard.
            p.at.store(pipeline, Relaxed);
            p.binds.fetch_add(1, Relaxed);
            p.ns.fetch_add(ns, Relaxed);
            return;
        }
    }
    s.pipes_full.fetch_add(1, Relaxed);
}

/// Remembers a pipeline's name for the report, the once.
fn remember(pipeline: usize, name: &str) {
    let mut names = names().lock().unwrap_or_else(|e| e.into_inner());
    if !names.contains_key(&pipeline) {
        names.insert(pipeline, name.to_owned());
    }
}

/// The present, from where the frames are counted anyway: closes a window when
/// its interval has passed.
pub(crate) fn present(frame: u64) {
    if !on() {
        return;
    }
    static LAST_REPORT: OnceLock<Mutex<Instant>> = OnceLock::new();
    let last = LAST_REPORT.get_or_init(|| Mutex::new(Instant::now()));
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if !due(last.elapsed(), every(), frame) {
        return;
    }
    let secs = last.elapsed().as_secs_f64();
    *last = Instant::now();
    drop(last);
    report(frame, secs);
}

/// Whether this present closes a window: its interval has passed, and there is at
/// least one frame in it. A run parked at its menu is not a window.
fn due(elapsed: Duration, every: Duration, frame: u64) -> bool {
    elapsed >= every && frame > 0
}

/// Merges the shards into the window's lines. `secs` is the window's own length,
/// for the frame rate the same line has to be read against.
fn report(frame: u64, secs: f64) {
    // The window's own frames: the present's running count, less where the last
    // window left it.
    static SEEN: AtomicU64 = AtomicU64::new(0);
    static SUB_SEEN: AtomicU64 = AtomicU64::new(0);
    let seen = SEEN.swap(frame, Relaxed);
    let frames = frame.saturating_sub(seen).max(1) as f64;
    let per = |count: u64| count as f64 / frames;
    let ms = |ns: u64| ns as f64 / 1e6 / frames;

    let calls: Vec<String> = KINDS
        .iter()
        .map(|(name, kind)| format!("{name} {:.0}", per(take(|s| &s.calls[*kind as usize]))))
        .collect();
    let carried: Vec<String> = KINDS
        .iter()
        .map(|(name, kind)| format!("{name} {:.0}", per(take(|s| &s.payload[*kind as usize]))))
        .collect();
    let (started, finished) = crate::host::submissions();
    let sub_seen = SUB_SEEN.swap(started, Relaxed);
    let (chunks, ran, work_us, threads) = crate::list::thin_work();
    let (rebound, stood) = (take(|s| &s.input_rebound), take(|s| &s.input_stood));
    let (same, changed) = (take(|s| &s.same_pipeline), take(|s| &s.changed_pipeline));
    let (memo_stood, memo_moved) = (take(|s| &s.memo_stood), take(|s| &s.memo_moved));
    // Declared immediate samplers by anisotropy ratio: 1, 2, 4, 8, 16, other.
    // Read once each: `take` empties the counter, and a second read of the same
    // one silently returns 0 - which is how the merge ceiling first came out as
    // 10500%.
    let (indirect_total, indirect_mergeable, indirect_counted) = (
        take(|s| &s.indirect_total),
        take(|s| &s.indirect_mergeable),
        take(|s| &s.indirect_counted),
    );
    let aniso_each: Vec<String> = (0..6).map(|k| take(|s| &s.aniso[k]).to_string()).collect();
    // Frames per second over the window, so the census and the frame rate in the
    // same log read against each other without a second report.
    let fps = if secs > 0.0 { frames / secs } else { 0.0 };
    // How many shards recorded anything at all, and the busiest one's share: what
    // says whether the recording is spread over the machine or sits on one or two
    // of the title's threads. Shards are handed out per thread and two threads can
    // share one, so this is a floor on the thread count, never a ceiling.
    let each: Vec<u64> = SHARD.iter().map(|s| s.calls_seen.swap(0, Relaxed)).collect();
    let busy = each.iter().filter(|&&n| n > 0).count();
    let all: u64 = each.iter().sum();
    let busiest_pct = if all == 0 {
        0.0
    } else {
        *each.iter().max().unwrap_or(&0) as f64 * 100.0 / all as f64
    };

    tracing::info!(
        frames = frames as u64,
        fps = fps,
        rec_threads_at_least = busy,
        rec_busiest_pct = busiest_pct,
        tables_key_stood_pct = percent(memo_stood, memo_stood + memo_moved),
        rate_calls = per(take(|s| &s.rate_calls)),
        rate_images = per(take(|s| &s.rate_images)),
        vrs_answered = crate::vrs::active(),
        indirect_calls = per(indirect_total),
        indirect_could_merge_pct = percent(indirect_mergeable, indirect_total),
        indirect_own_count_pct = percent(indirect_counted, indirect_total),
        aniso_1_2_4_8_16_bad = %aniso_each.join("/"),
        calls = %calls.join(", "),
        carried = %carried.join(", "),
        indirect_dropped = per(take(|s| &s.indirect_dropped)),
        prepared = per(take(|s| &s.prepared)),
        failed = per(take(|s| &s.failed)),
        bind_ms = ms(take(|s| &s.bind_ns)),
        inputs_ms = ms(take(|s| &s.input_ns)),
        targets_ms = ms(take(|s| &s.target_ns)),
        inputs_set_again_pct = percent(rebound, stood + rebound),
        pipeline_changed_pct = percent(changed, same + changed),
        fps = fps,
        submits = per(started - sub_seen),
        submits_still_running = (started - finished) as f64 / frames,
        deferred_calls = per(ran),
        deferred_chunks = per(chunks),
        deferred_ms = work_us as f64 / 1e3 / frames,
        deferred_workers = threads,
        "draw census (LARP_DRAW_STAT), per frame over this window: the calls the title recorded and what each kind carried \
         (instances, mesh groups, indirect argument slots); our own preparation of a draw in ms per frame by its three parts; \
         how often a draw's inputs were set again rather than standing, and how often the bound pipeline changed; our \
         submissions; and what LARP_DEFER_LISTS' threads ran"
    );

    // The third line is the inside of the bind, and it is only there for
    // LARP_DRAW_STAT=2: five more clocks per draw is not free on a frame that
    // makes ten thousand of them.
    if deep() {
        // Each counter is read once: a window's reading empties it, and the two
        // lines below divide the same nanoseconds by binds and by fills.
        let (binds, stages) = (take(|s| &s.binds), take(|s| &s.stages));
        let (pre, tables, memory, user, sets) = (
            take(|s| &s.pre_ns),
            take(|s| &s.tables_ns),
            take(|s| &s.memory_ns),
            take(|s| &s.user_ns),
            take(|s| &s.sets_ns),
        );
        let (seen, fills) = (take(|s| &s.seen_ns), take(|s| &s.fills));
        if binds > 0 {
            let per_bind = |ns: u64| ns as f64 / binds as f64 / 1e3;
            tracing::info!(
                binds = per(binds),
                stages_per_bind = stages as f64 / binds as f64,
                pre_ms = ms(pre),
                tables_ms = ms(tables),
                memory_ms = ms(memory),
                user_ms = ms(user),
                sets_ms = ms(sets),
                pre_us = per_bind(pre),
                tables_us = per_bind(tables),
                memory_us = per_bind(memory),
                user_us = per_bind(user),
                sets_us = per_bind(sets),
                "draw census: inside the bind (LARP_DRAW_STAT=2), per frame in ms and per bind in us - the heaps, root \
                 signature and pipeline state (pre), the stages' descriptor tables (tables), their title memory by address \
                 (memory), their user data (user) and their root views set one at a time (sets)"
            );
        }
        if fills > 0 {
            let per_fill = |ns: u64| ns as f64 / fills as f64 / 1e3;
            tracing::info!(
                fills = per(fills),
                tables_us_per_fill = per_fill(tables),
                seen_us_per_fill = per_fill(seen),
                rest_us_per_fill = per_fill(tables - seen.min(tables)),
                tables_ms = ms(tables),
                seen_ms = ms(seen),
                seen_pct = percent(seen, tables),
                "draw census: inside the tables block (LARP_DRAW_STAT=2) - the counts a call's lists stand under, paid once \
                 per call (seen), against the whole tables block (tables): what is left is paid per table, which is the \
                 title's own unit of work, and decides whether the fix is to hoist the per-call block or to memoize"
            );
        }
    }

    let top = heaviest();
    if !top.is_empty() {
        let named: Vec<String> = {
            let names = names().lock().unwrap_or_else(|e| e.into_inner());
            let states = states().lock().unwrap_or_else(|e| e.into_inner());
            let tgt = targets().lock().unwrap_or_else(|e| e.into_inner());
            top.iter()
                .map(|(at, binds, ns)| {
                    // The pipeline's own depth and blend state beside its cost: the
                    // pair that says whether a pass is paying for pixels it could
                    // have had the rasteriser throw away.
                    let name = names.get(at).cloned().unwrap_or_else(|| "an unnamed pipeline".to_owned());
                    let state = states
                        .get(&name)
                        .map(|&code| format!(" [{}]", state_text(code)))
                        .unwrap_or_default();
                    let state = match tgt.get(&name) {
                        Some(t) => format!("{state} [{t}]"),
                        None => state,
                    };
                    format!(
                        "{}: {:.2} ms, {:.0} binds{}",
                        name,
                        *ns as f64 / 1e6 / frames,
                        *binds as f64 / frames,
                        state
                    )
                })
                .collect()
        };
        tracing::info!(
            binds_untracked = per(take(|s| &s.pipes_full)),
            "draw census: where this window's draw-preparation CPU went, heaviest first ({} of {} pipelines followed per thread named): {}",
            top.len(),
            PIPE_SLOTS,
            named.join("; "),
        );
    }
}

/// One of the parts of [`crate::draw::State::bind`] that [`BindParts`] times.
#[repr(usize)]
pub(crate) enum BindPart {
    /// The heaps, the root signature and the pipeline state, before any stage.
    Pre,
    /// A stage's descriptor tables: [`crate::draw::State::table_lists`] or its
    /// sampler tables.
    Tables,
    /// A stage's title memory by address: [`crate::draw::State::memory_ready`].
    Memory,
    /// A stage's user data: the root constants the title's program reads.
    User,
    /// A stage's root views: the CBVs, SRVs and UAVs set one at a time.
    Sets,
}

/// The inside of one [`crate::draw::State::bind`], timed by its parts
/// (`LARP_DRAW_STAT=2`).
///
/// [`BindParts::lap`] is placed just after each block, so the small glue between
/// two blocks rides along with the one that follows it. It writes its buckets when
/// it is dropped, which is why the many `return false` paths inside the bind need
/// nothing of their own: a bind that gave up halfway is still counted for the
/// ground it covered, and the totals add to the bind's own time.
pub(crate) struct BindParts(Option<BindTimed>);

/// What a live level-2 bind carries: the clock, the five blocks' nanoseconds in
/// the order [`BindPart`] declares them, and the stages walked.
struct BindTimed {
    began: Instant,
    parts: [u64; 5],
    stages: u64,
}

impl BindParts {
    /// Built at the head of every bind. Below level 2 nothing is kept and no
    /// clock is taken, so the cost of the census being off is one read.
    #[inline]
    pub(crate) fn start() -> BindParts {
        BindParts(deep().then(|| BindTimed { began: Instant::now(), parts: [0; 5], stages: 0 }))
    }

    /// One stage of the pipeline begun.
    #[inline]
    pub(crate) fn stage(&mut self) {
        if let Some(t) = self.0.as_mut() {
            t.stages += 1;
        }
    }

    /// Closes the block that just ran.
    #[inline]
    pub(crate) fn lap(&mut self, part: BindPart) {
        let Some(t) = self.0.as_mut() else {
            return;
        };
        t.parts[part as usize] += t.began.elapsed().as_nanos() as u64;
        t.began = Instant::now();
    }
}

impl Drop for BindParts {
    fn drop(&mut self) {
        let Some(t) = self.0.as_mut() else {
            return;
        };
        // Whatever ran after the last lap is the root views' block: the last one in
        // the stage body, and the one the bind ends inside.
        t.parts[BindPart::Sets as usize] += t.began.elapsed().as_nanos() as u64;
        let s = my();
        s.pre_ns.fetch_add(t.parts[BindPart::Pre as usize], Relaxed);
        s.tables_ns.fetch_add(t.parts[BindPart::Tables as usize], Relaxed);
        s.memory_ns.fetch_add(t.parts[BindPart::Memory as usize], Relaxed);
        s.user_ns.fetch_add(t.parts[BindPart::User as usize], Relaxed);
        s.sets_ns.fetch_add(t.parts[BindPart::Sets as usize], Relaxed);
        s.binds.fetch_add(1, Relaxed);
        s.stages.fetch_add(t.stages, Relaxed);
    }
}

/// One [`crate::draw::State::stage_lists`] call, timed at the one block it runs
/// per call rather than per table: the counts its lists then stand under
/// (`LARP_DRAW_STAT=2`).
///
/// It is a guard, not a lap: the block it wraps is `let now = { .. }`, and the
/// rest of the tables block is [`BindPart::Tables`] minus [`Shard::seen_ns`]. What
/// this decides is whether a dense frame pays for the table machinery per
/// *descriptor table* - which is the title's unit of work, and eighteen thousand
/// of them a frame is the title working normally - or per *bind*, which is ours,
/// and is what a fix can hoist.
pub(crate) struct SeenTime(Option<Instant>);

impl SeenTime {
    #[inline]
    pub(crate) fn start() -> SeenTime {
        SeenTime(deep().then(Instant::now))
    }
}

impl Drop for SeenTime {
    fn drop(&mut self) {
        let Some(began) = self.0 else {
            return;
        };
        let s = my();
        s.seen_ns.fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
        s.fills.fetch_add(1, Relaxed);
    }
}

/// A console immediate sampler was declared on the host at this anisotropy ratio.
/// Declared once per root signature, so this counts signatures rather than draws -
/// which is what says whether the title filters its distant foliage at 8:1 or 16:1.
#[inline]
pub(crate) fn aniso(ratio: u32) {
    if !on() {
        return;
    }
    let at = match ratio {
        0 | 1 => 0,
        2 => 1,
        4 => 2,
        8 => 3,
        16 => 4,
        _ => 5,
    };
    my().aniso[at].fetch_add(1, Relaxed);
}

/// The title asked for a shading rate (`RSSetShadingRate`), or bound a rate image
/// (`RSSetShadingRateImage`, with `bound` saying an image was named rather than
/// cleared). Counted before this layer decides whether to answer it, so the log
/// says what dropping it (`LARP_VRS` off) is throwing away.
#[inline]
pub(crate) fn shading_rate(bound: bool) {
    if !on() {
        return;
    }
    let s = my();
    s.rate_calls.fetch_add(1, Relaxed);
    if bound {
        s.rate_images.fetch_add(1, Relaxed);
    }
}

/// The depth, blend and target state a graphics pipeline was made with, keyed by
/// the name the frame report uses (`[vertex …, pixel …]`), for the census's
/// top-pipeline line.
///
/// This exists because the one question every measurement of the visibility-4 frame
/// turned on - can the hardware reject a covered pixel before shading it? - is
/// answered by three bits of a pipeline description, and the only place we had them
/// recorded was a `trace!` line that a run taking its pipelines from disk never
/// reaches. So they are folded into one number here, where a report can print them,
/// and the number is built by [`crate::pipeline::host`] from the description it is
/// about to hand the driver: what is reported is what the driver was told.
pub(crate) fn pso_state(name: &str, code: u64) {
    if !on() {
        return;
    }
    states().lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_owned(), code);
}

fn states() -> &'static Mutex<std::collections::HashMap<String, u64>> {
    static STATES: OnceLock<Mutex<std::collections::HashMap<String, u64>>> = OnceLock::new();
    STATES.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Bit layout of the code [`pso_state`] stores; [`state_text`] reads it back.
pub(crate) const STATE_DEPTH_ENABLE: u64 = 1 << 0;
/// `D3D12_DEPTH_WRITE_MASK_ALL`: the pass writes depth, so later, farther draws can
/// be rejected before they shade.
pub(crate) const STATE_DEPTH_WRITE: u64 = 1 << 1;
pub(crate) const STATE_STENCIL: u64 = 1 << 2;
pub(crate) const STATE_DEPTH_BOUNDS: u64 = 1 << 3;
/// The render target's blend reads what is already in it: hardware cannot then
/// reject a covered pixel early.
pub(crate) const STATE_BLEND_READS_RT: u64 = 1 << 4;
pub(crate) const STATE_ALPHA_TO_COVERAGE: u64 = 1 << 5;
/// No depth target bound at all: nothing to reject against.
pub(crate) const STATE_NO_DSV: u64 = 1 << 6;
/// Any colour target written at all.
pub(crate) const STATE_RT_WRITTEN: u64 = 1 << 7;

/// [`state_code`]'s three depth-function bits.
pub(crate) fn state_depth_func(code: u64) -> u64 {
    code >> 8 & 7
}

/// `D3D12_COMPARISON_FUNC_ALWAYS` and `NEVER`: the two functions that make the
/// depth test accept every pixel or none of them, and so tell the rasteriser
/// nothing it could use to skip work. A pass with either is paying for every
/// pixel it covers, however deep the pile.
pub(crate) fn state_func_rejects_nothing(code: u64) -> bool {
    matches!(state_depth_func(code), 0 | 7)
}

/// [`state_depth_func`]'s value as the name the driver was given.
pub(crate) fn state_depth_func_name(code: u64) -> &'static str {
    match state_depth_func(code) {
        0 => "NEVER",
        1 => "LESS",
        2 => "EQUAL",
        3 => "LESS_EQUAL",
        4 => "GREATER",
        5 => "NOT_EQUAL",
        6 => "GREATER_EQUAL",
        _ => "ALWAYS",
    }
}

/// The code [`pso_state`] stores, from the parts of a pipeline description that
/// decide early rejection. Split out so a test can hold every combination.
pub(crate) fn state_code(
    depth_enable: bool,
    depth_write_all: bool,
    depth_func: u32,
    stencil: bool,
    depth_bounds: bool,
    blend_reads_rt: bool,
    alpha_to_coverage: bool,
    no_dsv: bool,
    rt_written: bool,
) -> u64 {
    let mut code = 0u64;
    for (bit, on) in [
        (STATE_DEPTH_ENABLE, depth_enable),
        (STATE_DEPTH_WRITE, depth_write_all),
        (STATE_STENCIL, stencil),
        (STATE_DEPTH_BOUNDS, depth_bounds),
        (STATE_BLEND_READS_RT, blend_reads_rt),
        (STATE_ALPHA_TO_COVERAGE, alpha_to_coverage),
        (STATE_NO_DSV, no_dsv),
        (STATE_RT_WRITTEN, rt_written),
    ] {
        if on {
            code |= bit;
        }
    }
    code | (u64::from(depth_func & 7) << 8)
}

/// [`state_code`] as the words a person reads, and a verdict on the only thing it is
/// there to say: whether a covered pixel can be rejected before it is shaded.
pub(crate) fn state_text(code: u64) -> String {
    let mut out = String::new();
    for (bit, text) in [
        (STATE_DEPTH_ENABLE, "depth-test"),
        (STATE_DEPTH_WRITE, "depth-write"),
        (STATE_STENCIL, "stencil"),
        (STATE_DEPTH_BOUNDS, "depth-bounds"),
        (STATE_BLEND_READS_RT, "blend-reads-RT"),
        (STATE_ALPHA_TO_COVERAGE, "alpha-to-coverage"),
        (STATE_NO_DSV, "NO-DEPTH-TARGET"),
        (STATE_RT_WRITTEN, "writes-colour"),
    ] {
        if code & bit != 0 {
            out.push_str(text);
            out.push(' ');
        }
    }
    let early_z = code & STATE_NO_DSV == 0
        && code & STATE_DEPTH_ENABLE != 0
        && code & STATE_BLEND_READS_RT == 0
        && !state_func_rejects_nothing(code);
    // The depth function the driver was actually given, spelled out: `ALWAYS` and
    // `NEVER` accept everything or nothing, so a test enabled with one of those
    // tells the rasteriser nothing it could use to skip a pixel.
    out.push_str(&format!(
        "depth-func {}{} | early rejection {}",
        state_depth_func_name(code),
        if state_func_rejects_nothing(code) { " (accepts everything)" } else { "" },
        if early_z { "possible" } else { "NOT possible" }
    ));
    out
}

/// The render targets and depth format a pipeline writes, and the depth function
/// actually in the description being handed to the driver, keyed by the name the
/// frame report uses.
///
/// The cost of the visibility-4 frame's hot programs has been attributed to two
/// things it was not, both because I reasoned about the pipeline instead of reading
/// it. What has never been in the log is the boring arithmetic: those passes cover a
/// 2560x1440 frame and write three render targets, so at RGBA16F one pass moves
/// ~178 MB - ~0.18 ms of pure stores on a 4090 - and ~113 passes a frame is the 12
/// to 24 ms the frame report measures, with no overdraw and no slow shader in the
/// story. That is a question about formats and target counts, so they are reported,
/// with the effective depth function beside them: no more arguing about whether the
/// two remap attempts reached the PSO, because the PSO's own description says so.
pub(crate) fn pso_targets(name: &str, rt: &[DXGI_FORMAT; 8], dsv: DXGI_FORMAT, func: i32) {
    if !on() {
        return;
    }
    let bound: Vec<DXGI_FORMAT> = rt.iter().copied().filter(|f| *f != DXGI_FORMAT(0)).collect();
    let bytes: u32 = bound.iter().map(|f| rt_bytes(*f)).sum();
    let parts: Vec<String> = bound.iter().map(|f| format!("{:?} ({} B)", f, rt_bytes(*f))).collect();
    targets().lock().unwrap_or_else(|e| e.into_inner()).insert(
        name.to_owned(),
        format!(
            "{} rt [{}] = {bytes} B/px, dsv {:?} ({} B), effective depth func {:?}",
            bound.len(),
            parts.join(", "),
            dsv,
            rt_bytes(dsv),
            D3D12_COMPARISON_FUNC(func)
        ),
    );
}

fn targets() -> &'static Mutex<std::collections::HashMap<String, String>> {
    static T: OnceLock<Mutex<std::collections::HashMap<String, String>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Bytes per pixel of the formats this layer binds. Unlisted formats report 0, which
/// reads as "unknown" in the log rather than quietly wrong: a bandwidth total that
/// might be mistaken is worse than one that admits it is.
fn rt_bytes(f: DXGI_FORMAT) -> u32 {
    match f {
        DXGI_FORMAT_R32G32B32A32_FLOAT => 16,
        DXGI_FORMAT_R16G16B16A16_FLOAT
        | DXGI_FORMAT_R16G16B16A16_UNORM
        | DXGI_FORMAT_R16G16B16A16_SNORM
        | DXGI_FORMAT_R32G32_FLOAT
        | DXGI_FORMAT_R32G32_UINT
        | DXGI_FORMAT_R32G32_SINT
        | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => 8,
        DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
        | DXGI_FORMAT_R8G8B8A8_UINT
        | DXGI_FORMAT_R8G8B8A8_SNORM
        | DXGI_FORMAT_R8G8B8A8_SINT
        | DXGI_FORMAT_B8G8R8A8_UNORM
        | DXGI_FORMAT_R10G10B10A2_UNORM
        | DXGI_FORMAT_R10G10B10A2_UINT
        | DXGI_FORMAT_R11G11B10_FLOAT
        | DXGI_FORMAT_R16G16_FLOAT
        | DXGI_FORMAT_R16G16_UNORM
        | DXGI_FORMAT_R16G16_SNORM
        | DXGI_FORMAT_R32_FLOAT
        | DXGI_FORMAT_R32_UINT
        | DXGI_FORMAT_R32_SINT
        | DXGI_FORMAT_D32_FLOAT
        | DXGI_FORMAT_D24_UNORM_S8_UINT => 4,
        DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_D16_UNORM => 2,
        DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_R8_UINT | DXGI_FORMAT_R8_SNORM | DXGI_FORMAT_R8_SINT => 1,
        _ => 0,
    }
}

/// A bind's tables key, from [`crate::draw::State`]: nothing about this state's
/// tables moved since the last bind on it, or it did.
///
/// Counted, never acted on. The number is the size of the win a tables memo could
/// buy - a bind whose key repeats is one whose whole tables block would not have
/// to be walked again - and buying it without measuring first would mean changing
/// the descriptor path on the strength of a guess about what repeats.
#[inline]
pub(crate) fn memo(stood: bool) {
    if !on() {
        return;
    }
    let s = my();
    if stood {
        s.memo_stood.fetch_add(1, Relaxed);
    } else {
        s.memo_moved.fetch_add(1, Relaxed);
    }
}

/// Of `of`, the share `part` is.
fn percent(part: u64, of: u64) -> f64 {
    if of == 0 { 0.0 } else { part as f64 * 100.0 / of as f64 }
}

/// The window's heaviest pipelines, emptied from the shards as they are read: by
/// the nanoseconds of preparation they took, ties broken by binds.
fn heaviest() -> Vec<(usize, u64, u64)> {
    let mut all: std::collections::HashMap<usize, (u64, u64)> = std::collections::HashMap::new();
    for s in SHARD.iter() {
        for p in s.pipes.iter() {
            let at = p.at.swap(0, Relaxed);
            if at == 0 {
                continue;
            }
            let (binds, ns) = (p.binds.swap(0, Relaxed), p.ns.swap(0, Relaxed));
            let row = all.entry(at).or_insert((0, 0));
            row.0 += binds;
            row.1 += ns;
        }
    }
    let mut v: Vec<(usize, u64, u64)> = all.into_iter().map(|(at, (b, n))| (at, b, n)).collect();
    v.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.cmp(&a.1)));
    v.truncate(TOP);
    v
}

/// How many pipelines the line names.
const TOP: usize = 6;

#[cfg(test)]
mod tests {
    use super::*;

    /// The shards are why this is cheap enough to leave on in a shipped build, and
    /// their sum is what a window reports: counts made on whichever shard each
    /// thread landed on have to arrive whole, or the census would tell a player
    /// their draws went missing.
    #[test]
    fn what_threads_count_reaches_the_sum_a_window_reads() {
        const THREADS: usize = 8;
        const EACH: usize = 2_000;
        let before = take(|s| &s.prepared);
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..EACH {
                        my().prepared.fetch_add(1, Relaxed);
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        let after = take(|s| &s.prepared);
        assert!(
            after - before >= (THREADS * EACH) as u64,
            "every thread's counts reach the sum: {before} + {} -> {after}",
            THREADS * EACH
        );
        assert_eq!(take(|s| &s.prepared), 0, "and reading a window empties it");
    }

    /// A density setting is felt as a change in what a *pipeline* costs the CPU, so
    /// the window has to name the expensive one first, whichever order the threads
    /// filled their slots in.
    /// The two tests below write pipeline rows into the shared shards and read them
    /// back through [`heaviest`], which empties everything it reads: run beside each
    /// other, one consumes the other's window. They take turns instead (a test that
    /// reads process-wide state is isolated, not hoped away).
    static PIPES: Mutex<()> = Mutex::new(());

    #[test]
    fn the_heaviest_pipeline_is_named_first() {
        let _pipes = PIPES.lock().unwrap_or_else(|e| e.into_inner());
        let s = my();
        let free: Vec<usize> = s
            .pipes
            .iter()
            .enumerate()
            .filter(|(_, p)| p.at.load(Relaxed) == 0)
            .map(|(i, _)| i)
            .take(3)
            .collect();
        assert!(free.len() >= 3, "three free slots in a thread's window");
        let plan = [(0x3333usize, 3u64, 900u64), (0x1111usize, 5u64, 100u64), (0x2222usize, 4u64, 400u64)];
        for (slot, (at, binds, ns)) in free.iter().zip(plan) {
            let p = &s.pipes[*slot];
            p.at.store(at, Relaxed);
            p.binds.store(binds, Relaxed);
            p.ns.store(ns, Relaxed);
        }
        let got: Vec<usize> = heaviest().iter().map(|(at, _, _)| *at).take(3).collect();
        assert_eq!(got, vec![0x3333, 0x2222, 0x1111], "ordered by the nanoseconds, not by binds");
    }

    /// A window is its interval, and it has frames in it: the switch stays on
    /// through a load and a menu, and those must not print a page of zeros.
    /// The counters a window reports are read ONCE, because reading one empties
    /// it: a second read is not stale, it is silently zero, and a percentage
    /// computed against a zero denominator clamped to 1 reports the numerator as
    /// a percentage. This pins the merge fields to that rule.
    #[test]
    fn every_counter_a_window_reports_is_read_once() {
        let src = include_str!("drawstat.rs");
        let from = src.find("fn report(").expect("report() exists");
        let to = src[from..]
            .find("/// Of `of`, the share `part` is.")
            .map(|at| from + at)
            .expect("the helper after report() exists");
        let body = src[from..to]
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<String>();
        for counter in ["indirect_total", "indirect_mergeable", "indirect_counted", "rate_calls"] {
            assert!(
                body.matches(&format!("take(|s| &s.{counter})")).count() <= 1,
                "{counter} is taken more than once inside report(): the second read is 0"
            );
        }
    }

    #[test]
    fn a_window_is_its_interval_and_has_frames_in_it() {
        let ten = Duration::from_secs(10);
        assert!(!due(Duration::from_secs(9), ten, 500), "short of its interval: no line");
        assert!(due(ten, ten, 500), "at it: the line");
        assert!(!due(Duration::from_secs(60), ten, 0), "and no frames, no line");
    }

    /// A 4090's store bandwidth is the ceiling this whole question turns on, so the
    /// byte counts have to be right: the three targets of the vegetation pass are
    /// reported as bytes per pixel, and an unknown format has to show up as 0 rather
    /// than as a plausible-looking wrong number.
    #[test]
    fn the_byte_counts_are_the_formats_they_claim() {
        assert_eq!(rt_bytes(DXGI_FORMAT_R32G32B32A32_FLOAT), 16);
        assert_eq!(rt_bytes(DXGI_FORMAT_R16G16B16A16_FLOAT), 8);
        assert_eq!(rt_bytes(DXGI_FORMAT_R8G8B8A8_UNORM), 4);
        assert_eq!(rt_bytes(DXGI_FORMAT_D32_FLOAT), 4);
        assert_eq!(rt_bytes(DXGI_FORMAT_D32_FLOAT_S8X24_UINT), 8);
        assert_eq!(rt_bytes(DXGI_FORMAT(0)), 0, "unknown: not counted, not guessed");
        // The pass the frame report owns: three RGBA16F targets over a 2560x1440
        // frame, which is what one draw of it stores.
        let per_px = 3 * rt_bytes(DXGI_FORMAT_R16G16B16A16_FLOAT);
        let mb = per_px as f64 * 2560.0 * 1440.0 / 1e6;
        assert!(mb > 80.0 && mb < 90.0, "three RGBA16F targets at 1440p: {mb:.0} MB a pass");
    }

    /// The whole reason the state is reported: a pass with a depth target, the depth
    /// test on, writing depth and not reading the render target can have its covered
    /// pixels thrown away by the rasteriser; anything else pays for them in the shader.
    #[test]
    fn the_state_says_whether_a_covered_pixel_can_be_thrown_away() {
        let good = state_code(true, true, 3, false, false, false, false, false, true);
        assert!(state_text(good).contains("early rejection possible"), "{}", state_text(good));
        assert_eq!(state_depth_func_name(good), "LESS_EQUAL");
        for (bad, why) in [
            (state_code(true, true, 1, false, false, false, false, true, true), "no depth target"),
            (state_code(false, false, 3, false, false, false, false, false, true), "depth test off"),
            (state_code(true, true, 3, false, false, true, false, false, true), "blend reads the target"),
            // The one the visibility-4 frame actually showed on every hot pipeline:
            // a test that is enabled and writes depth, but accepts every pixel.
            (state_code(true, true, 7, false, false, false, false, false, true), "function ALWAYS"),
            (state_code(true, true, 0, false, false, false, false, false, true), "function NEVER"),
        ] {
            assert!(state_text(bad).contains("NOT possible"), "{why}: {}", state_text(bad));
        }
        assert!(state_text(state_code(true, true, 7, false, false, false, false, false, true)).contains("accepts everything"));
        assert!(state_text(state_code(true, false, 1, false, false, false, false, false, true)).contains("depth-test"));
        assert!(!state_text(state_code(true, false, 1, false, false, false, false, false, true)).contains("depth-write"));
    }

    /// Level 2 opens the bind and nothing below it does: the deeper clocks are
    /// five more per draw on a frame that already makes ten thousand of them, so
    /// they must cost nothing until someone asks for them.
    #[test]
    fn only_level_two_opens_the_bind() {
        let before = take(|s| &s.binds);
        {
            let mut p = BindParts::start();
            p.stage();
            for part in [BindPart::Pre, BindPart::Tables, BindPart::Memory, BindPart::User, BindPart::Sets] {
                p.lap(part);
            }
        }
        let after = take(|s| &s.binds);
        if level() > 1 {
            assert_eq!(after - before, 1, "a level-2 bind is counted once, on its drop");
        } else {
            assert_eq!(after, before, "off or at level 1: the bind is never opened");
        }
    }

    /// The three parts are read as "inputs are most of a draw", so a lap may put
    /// its time in one part only - and with the switch off, which is how the suite
    /// runs, the same calls must move nothing at all.
    #[test]
    fn a_prepare_is_timed_into_its_three_parts_once_each() {
        let (b0, i0, t0) = (take(|s| &s.bind_ns), take(|s| &s.input_ns), take(|s| &s.target_ns));
        let timing = Timing::start();
        if !on() {
            timing.after_bind().after_inputs().finish(Part::Targets, true, 0x1234, "a pipeline");
            let (b1, i1, t1) = (take(|s| &s.bind_ns), take(|s| &s.input_ns), take(|s| &s.target_ns));
            assert_eq!((b1, i1, t1), (b0, i0, t0), "off: a timed prepare records nothing");
            return;
        }
        std::thread::sleep(Duration::from_millis(4));
        let timing = timing.after_bind();
        std::thread::sleep(Duration::from_millis(4));
        let timing = timing.after_inputs();
        std::thread::sleep(Duration::from_millis(4));
        timing.finish(Part::Targets, true, 0x1234, "a pipeline");
        let (b1, i1, t1) = (take(|s| &s.bind_ns), take(|s| &s.input_ns), take(|s| &s.target_ns));
        let (b, i, t) = (b1 - b0, i1 - i0, t1 - t0);
        assert!(b >= 3_000_000 && i >= 3_000_000 && t >= 3_000_000, "three sleeps, three parts: {b}, {i}, {t}");
        assert!(b + i + t < 30_000_000, "and none of them counted twice: {b} + {i} + {t}");
    }

    /// The title's dense passes are recorded by more than one thread: a pipeline's
    /// row has to say what it cost the run, not what one thread saw of it.
    #[test]
    fn one_pipeline_across_threads_is_one_row() {
        let _pipes = PIPES.lock().unwrap_or_else(|e| e.into_inner());
        let one = 0x5555usize;
        let a = std::thread::spawn(move || {
            count_bind(my(), one, 100);
            count_bind(my(), one, 50);
        });
        let b = std::thread::spawn(move || count_bind(my(), one, 25));
        a.join().unwrap();
        b.join().unwrap();
        let row = heaviest().into_iter().find(|(at, _, _)| *at == one);
        let Some((_, binds, ns)) = row else { panic!("the pipeline is in the window") };
        assert_eq!((binds, ns), (3, 175), "its threads' binds and nanoseconds add into one row");
    }
}
