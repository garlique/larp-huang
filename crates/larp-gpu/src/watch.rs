//! Which title memory the title wrote since a host copy took it (decision
//! 0007, "Copies of title memory"). The runtime reserves title GPU memory
//! with write watching (`larp-hle` xmem), so the kernel keeps a dirty bit
//! per 4 KiB page; asking for a range's written pages also clears them. Host
//! copies of the same memory can overlap (nested buffers, textures in
//! buffers), so what one asks is kept here for the others: a journal of
//! each page's last write, numbered by the asking.
//!
//! Physical-page views (xmem's sections) cannot be write-watched. There a
//! copy leaves each 64 KiB block it took read-only, and our vectored handler
//! takes the first write to it: it notes the block as written and gives the
//! write access back. The runtime tells us when it maps or unmaps views
//! ([`title_memory_remapped`]), which resets their protection. Blocks found
//! wholly uncommitted are skipped while they remain so; one query can
//! confirm a whole region, including ordinary reservations between views.
//!
//! A system call writing into a guarded block fails (none is known to).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

/// The unit tracked and copied: 64 KiB, the console's page (the kernel's
/// 4 KiB pages fold into it). Finer units made the checks of the world's
/// big buffers cost more than the copies they saved.
pub(crate) const PAGE: usize = 64 << 10;
/// The kernel's page, the unit of its answers.
const KERNEL_PAGE: usize = 4096;

/// Whether a refresh of a stale write-watched page may copy only the 4 KiB
/// sub-pages the kernel named (`LARP_DIRTY_4K=0` copies whole pages, which is what
/// this did before the masks existed; on by default, and on with the harvest).
///
/// The kernel reports at 4 KiB and we track at 64 KiB, because tracking at 4 KiB
/// costs the journal more than the copies save. Keeping the bits beside the page
/// note costs nothing extra at all - the answer is already in hand - and it lets a
/// copy that holds the page take the 8 KiB the title touched instead of the 64 KiB
/// it happened to live in.
pub(crate) fn dirty4k() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::harvest::on("LARP_DIRTY_4K", true))
}

/// Which 4 KiB of a tracked page one entry of `GetWriteWatch`'s answer names.
///
/// The step is the widest thing the kernel can say about an address, and for memory
/// committed the way the title's is it reports one entry per 64 KiB - as wide as the
/// page we track at. Such an entry means *somewhere in this page*, not *at the 4 KiB
/// the reported address happens to fall in*, and the difference is not conservative
/// in the right direction: naming one sub-page of a coarse report tells a copy to
/// bring 4 KiB of a page whose other 60 KiB the title overwrote, and the picture keeps
/// the bytes the refresh was supposed to carry. So a report at least as wide as a
/// tracked page names all of it, which is what [`promote_sub_whole`] says when there
/// are no bits to be had at all.
#[inline]
fn page_bits(at: usize, whole: bool) -> u16 {
    if whole {
        u16::MAX
    } else {
        1 << ((at % PAGE) / KERNEL_PAGE)
    }
}

// ---------------------------------------------------------------------------
// The asking counter, and the journal's sixty-four pieces
// ---------------------------------------------------------------------------

/// The number every note in the journal is stamped with: one per asking of the
/// kernel, of the guards, or of our own write into title memory.
///
/// Global, and not a field of the journal, because the journal is sixty-four pieces
/// now: a note made in one has to mean something next to a note made in another, and
/// two threads asking about different stripes would otherwise have to agree on a
/// number through the very locks the sharding exists to avoid sharing.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The number of the asking that starts now. `AcqRel`: the writes the asking is
/// about to see are ordered before it, and the note it stamps is ordered after.
fn next_asked() -> u64 {
    ASKED.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1
}

/// A stripe of title memory, in bytes: 64 MiB, which is both the granularity
/// Windows answers a write question at for memory committed as the title's is and the
/// stripe [`crate::watch`]'s guard locks are already cut along.
const WW_STRIPE_SHIFT: usize = 26;
/// The same stripe, in tracked pages: 64 MiB of them, 1024 pages.
const JOURNAL_PAGE_STRIPE_SHIFT: usize = WW_STRIPE_SHIFT - 16;
/// How many pieces the journal and the kernel's question are cut into. Sixty-four
/// stripes round-robin over the address space, so two allocations the title happens
/// to have laid out 64 MiB apart do not share a lock either.
const SHARDS: usize = 64;

/// Serialises `GetWriteWatch(WRITE_WATCH_FLAG_RESET)` with the recording of the
/// pages it cleared, per stripe: two threads asking about the same pages cannot
/// otherwise both be told about a write and both reset it, one of them recording
/// nothing. Per stripe, and not once for the process, because asking the kernel is
/// the slowest thing that happens on this path - thirty to seventy microseconds for a
/// range whatever its size, and it used to be done under the whole journal's lock.
static WRITE_WATCH_LOCKS: [Mutex<()>; SHARDS] = [const { Mutex::new(()) }; SHARDS];
/// The journal: page number to the asking that last found it written, striped along
/// the address like [`WRITE_WATCH_LOCKS`].
static JOURNALS: [RwLock<crate::shadow::WrittenPages>; SHARDS] =
    [const { RwLock::new(crate::shadow::WrittenPages::new()) }; SHARDS];
/// With [`dirty4k`]: `(asking, asking before it, 4 KiB bits)` per tracked page, for
/// the writes the kernel reported. Striped with the journal, and a lock of its own
/// beside it: the bits are read on the way past a stale page, which is a narrower
/// question than the page list the copy was built from.
static SUB_JOURNALS: [RwLock<BTreeMap<usize, (u64, u64, u16)>>; SHARDS] =
    [const { RwLock::new(BTreeMap::new()) }; SHARDS];
/// Notes of guarded writes in flight: counted from the moment [`guard`] has decided
/// what a view's blocks owe the journal until those pages are recorded in it, per
/// journal shard. A read of a range with one in flight may not trust what the journal
/// says of it, and waits ([`wait_pending_journal_notes`]).
static PENDING_JOURNAL_NOTES: [AtomicUsize; SHARDS] = [const { AtomicUsize::new(0) }; SHARDS];

/// Per-block write epochs, and what a refresh may skip because of them
/// (`LARP_LIGHT_REFRESH`, on; `LARP_EPOCH_SHIFT` for the block size).
///
/// A standing copy - a shadow of a title buffer refreshed at every submission - asks
/// the same question about the same span over and over: has anything in these bytes
/// been written since I last took them? Asking that through the journal means a range
/// scan per refresh, and with the tens of thousands of standing shadows of a city the
/// scan is the work, not the copy. `REGION_EPOCHS` answers it instead from one counter
/// per block of address space: a counter moves when a page of that block is noted
/// written, when the memory is remapped, and when the guards are opened or closed over
/// it - the ways bytes become new without the journal having said so. A matching hash
/// is proof rather than a hint, and the refresh returns without walking a page.
///
/// The proof is only as good as the bumps, so the early answer is taken only where the
/// asking that stands covers the range - nothing is claimed clean about bytes nobody
/// has asked the kernel about since the copy took them - and a hash that does not match
/// falls back to the journal range itself, the older and slower truth.
///
/// Their `LARP_LIGHT_REFRESH` also answers for guarded physical-page views, whose
/// writes reach us as faults rather than notes, and to be sound there it keeps a
/// `PUBLISHED` bitmap of blocks the guards have vouched for. That half is not here: it
/// rests on reading the guards under a shared lock, and this tree's guards are one
/// mutex - a change of its own to make first. Write-watched memory is where the
/// standing shadows are.
const REGION_BUCKETS: usize = 1 << 20;
static REGION_EPOCHS: [AtomicU64; REGION_BUCKETS] = [const { AtomicU64::new(1) }; REGION_BUCKETS];

/// The block of address space one epoch counts: 64 KiB, or a coarser setting up to
/// 1 GiB for a title whose buffers are few and huge.
fn region_shift() -> usize {
    static SHIFT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SHIFT.get_or_init(|| {
        std::env::var("LARP_EPOCH_SHIFT")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .map_or(16, |s| s.clamp(16, 30))
    })
}

/// Whether epochs are consulted at all: `LARP_LIGHT_REFRESH=0` asks every span the
/// slow way, which is also how the two are compared on one run of one title.
fn light_refresh() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::harvest::on("LARP_LIGHT_REFRESH", true))
}

/// Marks the blocks `start..end` covers newly unknown. A range wider than the whole
/// table bumps every counter, which is the honest answer for a remap of gigabytes:
/// all of it is unknown now, not only the part the title touched.
fn bump_region_epochs(start: usize, end: usize) {
    if start >= end {
        return;
    }
    let shift = region_shift();
    let first = start >> shift;
    let last = (end - 1) >> shift;
    if last - first + 1 >= REGION_BUCKETS {
        for slot in &REGION_EPOCHS {
            slot.fetch_add(1, Ordering::Release);
        }
        return;
    }
    for r in first..=last {
        REGION_EPOCHS[r & (REGION_BUCKETS - 1)].fetch_add(1, Ordering::Release);
    }
}

/// The hash of the epochs of the blocks `[start, end)` covers: equal at two times
/// only if no block of the range was marked between them.
fn region_epoch(start: usize, end: usize) -> u64 {
    if start >= end {
        return 0;
    }
    let shift = region_shift();
    let first = start >> shift;
    let last = (end - 1) >> shift;
    let mut hash = 0u64;
    if last - first + 1 >= REGION_BUCKETS {
        for slot in &REGION_EPOCHS {
            hash = hash.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(slot.load(Ordering::Acquire));
        }
        return hash;
    }
    for r in first..=last {
        hash = hash
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(REGION_EPOCHS[r & (REGION_BUCKETS - 1)].load(Ordering::Acquire));
    }
    hash
}

/// Since the last line: the spans an epoch settled without a journal walk, the ones
/// that had to fall back to one, and the spans a fallback refused.
static LIGHT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// [`LIGHT`], taken.
pub(crate) fn light_stats() -> [u64; 3] {
    [0, 1, 2].map(|i| LIGHT[i].swap(0, Ordering::Relaxed))
}

/// Whether `[start, end)` is known unchanged since a copy asked about it at
/// `last_asked`. The asking that stands must cover the range; then either the epochs
/// match the `clean_epoch` the caller recorded when it last found this span clean, or
/// the journal holds no note of these pages newer than `last_asked`. The range's epoch
/// as it stands is returned, to record against the next ask.
pub(crate) fn clean_since(start: usize, end: usize, last_asked: u64, clean_epoch: Option<u64>) -> Option<u64> {
    if !light_refresh() || start >= end {
        return None;
    }
    covered_by(start / PAGE, end.div_ceil(PAGE))?;
    let ep = region_epoch(start, end);
    if clean_epoch == Some(ep) {
        LIGHT[0].fetch_add(1, Ordering::Relaxed);
        return Some(ep);
    }
    match shard_spans(start / PAGE, end.div_ceil(PAGE))
        .into_iter()
        .any(|(shard, lo, hi)| journal_shard_read(shard).range(lo..hi).any(|(_, &w)| w > last_asked))
    {
        true => {
            LIGHT[2].fetch_add(1, Ordering::Relaxed);
            None
        }
        false => {
            LIGHT[1].fetch_add(1, Ordering::Relaxed);
            Some(ep)
        }
    }
}

/// Which piece of the journal `page` lives in.
#[inline]
fn journal_shard(page: usize) -> usize {
    (page >> JOURNAL_PAGE_STRIPE_SHIFT) & (SHARDS - 1)
}

/// The pieces covering pages `[first, last)`, each with the part of the range that
/// lies in it, in page order. Empty for an empty range.
fn shard_spans(first: usize, last: usize) -> Vec<(usize, usize, usize)> {
    if first >= last {
        return Vec::new();
    }
    let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    (s0..=s1)
        .map(|stripe| {
            (
                stripe & (SHARDS - 1),
                first.max(stripe << JOURNAL_PAGE_STRIPE_SHIFT),
                last.min((stripe + 1) << JOURNAL_PAGE_STRIPE_SHIFT),
            )
        })
        .collect()
}

/// Backoff for a wait on another thread's note. Bounded, and with a yield after a
/// few dozen turns: on a machine with more threads than cores the thread being waited
/// for may simply not be running, and a `spin_loop` that never gives the processor up
/// turns a two-microsecond wait into a scheduler quantum.
#[inline]
fn bounded_spin(spins: &mut u32) {
    let n = *spins;
    *spins = n.wrapping_add(1);
    if n < 64 {
        std::hint::spin_loop();
    } else if n < 1024 {
        std::thread::yield_now();
    } else {
        std::thread::sleep(std::time::Duration::from_micros(50));
    }
}

/// One piece of the journal, shared lock taken; the wait counted with the journal's
/// other locks, and the piece named for [`crate::stall`] so a stall report says which
/// stripe somebody is holding.
fn journal_shard_read(shard: usize) -> std::sync::RwLockReadGuard<'static, crate::shadow::WrittenPages> {
    let lock = &JOURNALS[shard];
    let g = match lock.try_read() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let started = std::time::Instant::now();
            let _noted = crate::stall::doing(crate::stall::Doing::JournalLock, shard as u64);
            let g = lock.read().unwrap_or_else(|e| e.into_inner());
            let us = started.elapsed().as_micros() as u64;
            LOCK_WAITS[1].fetch_add(us, std::sync::atomic::Ordering::Relaxed);
            if us >= 100 {
                LOCK_WAITS[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            g
        }
    };
    crate::stall::took(1);
    g
}

/// One piece of the journal, exclusive lock taken. See [`journal_shard_read`].
fn journal_shard_write(shard: usize) -> std::sync::RwLockWriteGuard<'static, crate::shadow::WrittenPages> {
    let lock = &JOURNALS[shard];
    let g = match lock.try_write() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let started = std::time::Instant::now();
            let _noted = crate::stall::doing(crate::stall::Doing::JournalLock, shard as u64);
            let g = lock.write().unwrap_or_else(|e| e.into_inner());
            let us = started.elapsed().as_micros() as u64;
            LOCK_WAITS[1].fetch_add(us, std::sync::atomic::Ordering::Relaxed);
            if us >= 100 {
                LOCK_WAITS[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            g
        }
    };
    crate::stall::took(1);
    g
}

/// A stripe's lock held for the duration: nothing reads the guards, the tuple is the
/// waiting, which is why the compiler is told to stop calling the fields unread.
#[allow(dead_code)]
/// The kernel's question about `[start, end)` of title memory, and the recording of
/// its answer, may not interleave with another thread's over the same pages: this
/// holds every stripe the range touches, in address order, so two threads whose
/// ranges overlap cannot take the same two locks in opposite orders.
enum WwGuard {
    One(std::sync::MutexGuard<'static, ()>),
    Many(Vec<std::sync::MutexGuard<'static, ()>>),
}

/// The stripes `[start, end)` touches, deduplicated; every stripe there are when the
/// range is wider than the whole round of sixty-four.
fn ww_shards(start: usize, end: usize) -> Vec<usize> {
    if start >= end {
        return vec![(start >> WW_STRIPE_SHIFT) & (SHARDS - 1)];
    }
    let first = start >> WW_STRIPE_SHIFT;
    let last = (end - 1) >> WW_STRIPE_SHIFT;
    if last - first + 1 >= SHARDS {
        return (0..SHARDS).collect();
    }
    (first..=last).map(|s| s & (SHARDS - 1)).collect()
}

fn lock_write_watch(start: usize, end: usize) -> WwGuard {
    let shards = ww_shards(start, end);
    if shards.len() == 1 {
        return WwGuard::One(WRITE_WATCH_LOCKS[shards[0]].lock().unwrap_or_else(|e| e.into_inner()));
    }
    WwGuard::Many(shards.into_iter().map(|s| WRITE_WATCH_LOCKS[s].lock().unwrap_or_else(|e| e.into_inner())).collect())
}

/// A note owed the journal by [`guard`], claimed for the shards of the pages it will
/// record before the guards' lock is let go: from there until the record lands, a read
/// of those pages is not entitled to believe the journal.
struct PendingNote(Vec<usize>);

impl PendingNote {
    /// Claims the shards of `pages`. `None` when there is nothing to note, which is
    /// the common answer: a guard that found every block clean records nothing.
    fn acquire_for_pages(pages: &[usize]) -> Option<PendingNote> {
        if pages.is_empty() {
            return None;
        }
        let mut shards: Vec<usize> = pages.iter().map(|&p| journal_shard(p)).collect();
        shards.sort_unstable();
        shards.dedup();
        for &shard in &shards {
            PENDING_JOURNAL_NOTES[shard].fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        Some(Self(shards))
    }
}

impl Drop for PendingNote {
    fn drop(&mut self) {
        for &shard in &self.0 {
            PENDING_JOURNAL_NOTES[shard].fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// Whether no note is in flight over pages `[first, last)`.
fn pending_journal_notes_zero(first: usize, last: usize) -> bool {
    if first >= last {
        return true;
    }
    let s0 = first >> JOURNAL_PAGE_STRIPE_SHIFT;
    let s1 = (last - 1) >> JOURNAL_PAGE_STRIPE_SHIFT;
    if s1 - s0 + 1 >= SHARDS {
        return PENDING_JOURNAL_NOTES.iter().all(|n| n.load(std::sync::atomic::Ordering::SeqCst) == 0);
    }
    (s0..=s1).all(|s| PENDING_JOURNAL_NOTES[s & (SHARDS - 1)].load(std::sync::atomic::Ordering::SeqCst) == 0)
}

/// Waits until no note is in flight over pages `[first, last)`. The guard that made
/// a note has already decided what the journal is going to say about those pages, and
/// a read that answered itself before the note landed would report a write it was
/// already owed - which is not a race that sorts itself out on the next refresh,
/// because nothing writes the page again to make the next refresh look.
fn wait_pending_journal_notes(first: usize, last: usize) {
    let mut spins = 0u32;
    while !pending_journal_notes_zero(first, last) {
        bounded_spin(&mut spins);
    }
}

// ---------------------------------------------------------------------------
// The asking that stands for a submission
// ---------------------------------------------------------------------------

/// Ranges of one submission closer than this are asked about together: walking the
/// pages between them costs less than another kernel call (a call that resets written
/// pages costs 30-70 microseconds whatever the range).
const AHEAD_GAP: usize = (8 << 20) / PAGE;
/// The most one asking covers (its answer needs 8 bytes per 4 KiB page).
const AHEAD_MAX: usize = (1 << 30) / PAGE;

/// What has been asked about ahead of the refreshes that read the answer, and the
/// asking they read it from.
///
/// Its own lock, apart from the journal: it is one small vector that every thread
/// refreshing a copy wants to look at, and the journal is the pages, which those same
/// threads mostly do not want to write. They were one lock, and the look at this
/// vector was what made the journal's lock exclusive on the read path.
struct Ahead {
    /// Sorted, non-overlapping `[first, last)` page runs.
    ranges: Vec<(usize, usize)>,
    /// The asking that `ranges` stands for: higher than every note the runs' asking
    /// put in the journal, which is what lets a caller compare a page's note with the
    /// number [`writes_into`] hands it.
    asked: u64,
    /// The asking stands for a whole submission ([`ask_once`]): no other ahead
    /// asking is made, and `ranges` stays, until [`ask_once_end`].
    kept: bool,
}

static AHEAD: RwLock<Ahead> = RwLock::new(Ahead {
    ranges: Vec::new(),
    asked: 0,
    kept: false,
});

/// Mirrors `Ahead::ranges` being non-empty, so a refresh that would only learn "not
/// covered" does not take the lock at all.
static AHEAD_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Mirrors `Ahead::kept` so callers can skip redundant `ask_ahead` /
/// `ask_ahead_done` work without acquiring `GUARDS` or `AHEAD`.
static KEPT: AtomicBool = AtomicBool::new(false);

/// Whether a submission-wide `ask_once` is currently active.
pub(crate) fn kept() -> bool {
    KEPT.load(Ordering::Acquire)
}

fn set_ahead_active(ranges: &[(usize, usize)]) {
    AHEAD_ACTIVE.store(!ranges.is_empty(), Ordering::Release);
}

// ---------------------------------------------------------------------------
// The kernel's answer buffer, one per thread
// ---------------------------------------------------------------------------

/// The most a thread's answer buffer keeps its room for: entries, so 64 KiB of them
/// at eight bytes. A range needing more is 1 GiB at the step the kernel answers at.
const FOUND_RETAIN: usize = 16_384;
/// Asks in a row that fit in the room already held before the buffer gives its
/// excess back: a world whose first wide ask is its widest should not shrink every
/// ask after it, and a submission that went wide once should not stay wide forever.
const FOUND_STALE_ASKS: u32 = 256;
/// A buffer longer than the widest range this module asks about has been asked about
/// something it should not have been: cut back rather than stay enormous.
const FOUND_MAX: usize = AHEAD_MAX * (PAGE / KERNEL_PAGE);

thread_local! {
    /// This thread's answer buffer, and how many asks in a row have fitted in the
    /// room it holds.
    ///
    /// Per thread because the ask is made by the thread that needs the answer, and
    /// because the journal's lock no longer covers it: one buffer shared by the
    /// process would have needed a lock of its own held across the kernel call, which
    /// is precisely the serialization the sharding exists to remove.
    static FOUND: std::cell::RefCell<(Vec<usize>, u32)> =
        const { std::cell::RefCell::new((Vec::new(), 0)) };
}

/// Gives the answer buffer its excess back, on the policy of [`FOUND_STALE_ASKS`].
fn trim_found(found: &mut Vec<usize>, stale: &mut u32) {
    if found.capacity() > FOUND_RETAIN {
        *stale += 1;
        if *stale >= FOUND_STALE_ASKS {
            found.truncate(FOUND_RETAIN);
            found.shrink_to(FOUND_RETAIN);
            *stale = 0;
        }
    } else {
        *stale = 0;
    }
    if found.len() > FOUND_MAX {
        found.truncate(FOUND_RETAIN);
        found.shrink_to(FOUND_RETAIN);
    }
}

// ---------------------------------------------------------------------------
// Sub-page bits, and the journal's records
// ---------------------------------------------------------------------------

/// Adds `mask` to `page`'s sub entry when it belongs to the same asking, and opens
/// a new entry naming the asking it displaces when it does not.
fn record_sub_entry(
    sub: &mut BTreeMap<usize, (u64, u64, u16)>,
    page: usize,
    now: u64,
    before: u64,
    mask: u16,
) {
    if before == now {
        if let Some(entry) = sub.get_mut(&page)
            && entry.0 == now
        {
            entry.2 |= mask;
        }
    } else {
        sub.insert(page, (now, before, mask));
    }
}

/// Says that `page` holds no usable bits any more: its entry stays (so the copier
/// keeps asking about it) but names every sub-page, which is what the copier reads
/// as "take the whole page".
fn promote_sub_whole(
    sub: &mut BTreeMap<usize, (u64, u64, u16)>,
    page: usize,
    now: u64,
    before: u64,
) {
    if let Some(entry) = sub.get_mut(&page) {
        let prev = if entry.0 == now { entry.1 } else { before };
        *entry = (now, prev, u16::MAX);
    }
}

/// Notes `pages` (page, and the 4 KiB of it named) as written at `now`, into one
/// journal and its own sub journal: the work of a shard, with no lock and no stripe
/// arithmetic in it, which is what lets a test hold a journal of its own.
///
/// `kernel_sub` says the bits came from the kernel and are the page's own. A whole
/// page from the guards has no bits to keep, and its entry is made to say "all of it"
/// instead, so that a bit left from an earlier, finer asking can never cut a copy that
/// the guards only vouch for as a page.
fn record_pages(
    written: &mut crate::shadow::WrittenPages,
    sub: &mut BTreeMap<usize, (u64, u64, u16)>,
    pages: &[(usize, u16)],
    now: u64,
    kernel_sub: bool,
) {
    let d4k = dirty4k();
    for &(page, mask) in pages {
        // (The block this page belongs to is now known-written, for every span whose
        // epoch hash counts that block - marked before the note exists, so no refresh
        // can read the old hash and the new note in that order.)
        bump_region_epochs(page * PAGE, (page + 1) * PAGE);
        let before = written.insert(page, now).unwrap_or(0);
        if !kernel_sub {
            // (A whole page the guards caught a write in. With bits on, the entry
            // says so by naming every sub-page; with bits off there is no reason to
            // open an entry that speaks of a thing no copy reads, but one already
            // open is made to say "all of it" rather than be left naming a quarter
            // of the page to a copier that no longer believes the bits.)
            if d4k {
                record_sub_entry(sub, page, now, before, u16::MAX);
            } else if sub.contains_key(&page) {
                promote_sub_whole(sub, page, now, before);
            }
            continue;
        }
        if d4k {
            record_sub_entry(sub, page, now, before, mask);
        } else if sub.contains_key(&page) {
            // (Bits off: a page's bits are meaningless to the copier, and an entry
            // still open from when they were not has to stop saying otherwise.)
            promote_sub_whole(sub, page, now, before);
        }
    }
}

/// Notes `pages` in the shards they live in. The answer is in page order, so one
/// stripe's two locks are taken, used, and let go before the next stripe's are
/// touched: no thread holds two shards at once, and no order of shards has to be a
/// rule anywhere but here.
fn journal_record(pages: &[(usize, u16)], now: u64, kernel_sub: bool) {
    let mut i = 0;
    while i < pages.len() {
        let stripe = pages[i].0 >> JOURNAL_PAGE_STRIPE_SHIFT;
        let shard = stripe & (SHARDS - 1);
        let start = i;
        while i < pages.len() && (pages[i].0 >> JOURNAL_PAGE_STRIPE_SHIFT) == stripe {
            i += 1;
        }
        let run = &pages[start..i];
        let mut j = journal_shard_write(shard);
        let mut sub = SUB_JOURNALS[shard].write().unwrap_or_else(|e| e.into_inner());
        record_pages(&mut j, &mut sub, run, now, kernel_sub);
    }
}

/// Notes every page of `[first, last)` as written at `now`: our own write into title
/// memory, which the kernel will not report because it was reset, and the guards do
/// not see because it is not a view.
fn journal_record_range(first: usize, last: usize, now: u64) {
    let d4k = dirty4k();
    bump_region_epochs(first * PAGE, last * PAGE);
    for (shard, lo, hi) in shard_spans(first, last) {
        let mut prevs: Vec<(usize, u64)> = Vec::new();
        {
            let mut j = journal_shard_write(shard);
            for page in lo..hi {
                let before = j.insert(page, now).unwrap_or(0);
                if d4k {
                    prevs.push((page, before));
                }
            }
        }
        if !prevs.is_empty() {
            let mut sub = SUB_JOURNALS[shard].write().unwrap_or_else(|e| e.into_inner());
            for (page, before) in prevs {
                promote_sub_whole(&mut sub, page, now, before);
            }
        }
    }
}

/// What the journal says about pages `[first, last)`: the ones written since tracking
/// began, with the asking that last found each written, in page order; `marks`, when
/// given, gets the per-2 MiB chunk marks covering the same pages
/// (`crate::shadow::cold_skip`).
fn journal_read_range_marked(first: usize, last: usize, mut marks: Option<&mut Vec<(usize, u64)>>) -> Vec<(usize, u64)> {
    let mut out = Vec::new();
    for (shard, lo, hi) in shard_spans(first, last) {
        let j = journal_shard_read(shard);
        j.extend_noted(lo, hi, marks.as_deref_mut(), &mut out);
    }
    out
}

/// The bits of pages `[first, last)` out of one sub journal, in page order: what
/// [`sub_range`] answers for the shards, with no lock in it.
fn extend_subs(sub: &BTreeMap<usize, (u64, u64, u16)>, first: usize, last: usize, subs: &mut Vec<(usize, u64, u64, u16)>) {
    subs.extend(sub.range(first..last).map(|(&p, &(a, b, m))| (p, a, b, m)));
}

/// The 4 KiB bits the sub journals hold for pages `[first, last)`, in page order.
fn sub_range(first: usize, last: usize, subs: Option<&mut Vec<(usize, u64, u64, u16)>>) {
    let Some(subs) = subs else { return };
    if !dirty4k() {
        return;
    }
    for (shard, lo, hi) in shard_spans(first, last) {
        let sub = SUB_JOURNALS[shard].read().unwrap_or_else(|e| e.into_inner());
        extend_subs(&sub, lo, hi, subs);
    }
}

// ---------------------------------------------------------------------------
// Asking the kernel
// ---------------------------------------------------------------------------

/// The distance between two entries of `GetWriteWatch`'s answer, as the kernel
/// last reported it: 0 until it has answered once. Windows answers at the
/// allocation granularity for memory committed as the title's is (64 KiB),
/// sixteen times the 4 KiB of the kernel's own page, so sizing the answer by the
/// smaller of the two reserves sixteen entries for every one the kernel can
/// write - two megabytes of buffer, zeroed per ask, for a 64 MiB range, on the
/// path every title buffer copy ends on.
static GRANULARITY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What `GetWriteWatch` says it reports one entry per, as this process last
/// heard: 0 until it has answered once.
fn reported() -> usize {
    GRANULARITY.load(std::sync::atomic::Ordering::Relaxed)
}

/// What the kernel just said about the step of its own answer, remembered for
/// the next ask.
fn remember_granularity(granularity: u32) {
    if granularity != 0 {
        GRANULARITY.store(granularity as usize, std::sync::atomic::Ordering::Relaxed);
    }
}

/// How many entries the answer must hold for pages `[first, last)` at a step of
/// `step` bytes (`0`: never heard of one, take the kernel's page), and whether
/// that came from a report - which is the only way it can be too small, and
/// [`ask_sized`] asks once more without it.
fn room_for(first: usize, last: usize, step: usize) -> (usize, bool) {
    let (step, by_report) = match step {
        0 => (KERNEL_PAGE, false),
        g => (g.max(KERNEL_PAGE), true),
    };
    (((last - first) * PAGE + step - 1) / step, by_report)
}

/// Asks the kernel to watch pages `[first, last)`, with `found` for the answer and
/// `stale` for how many asks in a row have fitted in the room it holds: sized by what
/// the kernel last reported, and given its excess back either way, which is the
/// buffer's own business and not the caller's.
///
/// Returns whether the ask failed.
///
/// One retry is the whole safety of the smaller buffer: if the answer needed
/// more room than a reported step promised, the report was wrong for this range,
/// so the report is forgotten and the ask is made again with the room every ask
/// got before any report was believed. A second failure is the old failure - the
/// caller falls back to the guards, exactly as it did before the buffer was
/// ever sized by a report.
fn ask_sized(
    first: usize,
    last: usize,
    found: &mut Vec<usize>,
    stale: &mut u32,
    mut ask: impl FnMut(&mut Vec<usize>, &mut usize, &mut u32) -> bool,
) -> Option<(usize, u32)> {
    let (room, by_report) = room_for(first, last, reported());
    let mut count = room;
    found.resize(count.max(found.len()), 0);
    let mut granularity = 0u32;
    if !ask(found, &mut count, &mut granularity) {
        remember_granularity(granularity);
        trim_found(found, stale);
        return Some((count, granularity));
    }
    if !by_report {
        // (Nothing was believed about the step, so nothing was wrong about it: one
        // ask, and the guards.)
        trim_found(found, stale);
        return None;
    }
    GRANULARITY.store(0, std::sync::atomic::Ordering::Relaxed);
    count = room_for(first, last, 0).0;
    found.resize(count.max(found.len()), 0);
    let failed = ask(found, &mut count, &mut granularity);
    trim_found(found, stale);
    if failed {
        return None;
    }
    // (Wider room, same report: the step it names now is one this buffer did hold,
    // so the next ask may use it.)
    remember_granularity(granularity);
    Some((count, granularity))
}

/// Pages `[first, last)` of title memory, as the kernel last saw them written: the
/// pages, with the 4 KiB of each it named. `None` if the memory is not write-watched
/// (a view of the heap's, which the guards answer for instead), which is also when
/// the kernel's reset does not happen.
///
/// [`WRITE_WATCH_LOCKS`] is held across the call by every caller: the reset is half
/// of what makes the answer complete.
fn query_write_watch(first: usize, last: usize, site: u8) -> Option<Vec<(usize, u16)>> {
    use windows_sys::Win32::System::Memory::GetWriteWatch;
    const WRITE_WATCH_FLAG_RESET: u32 = 1;
    if first >= last {
        return Some(Vec::new());
    }
    #[cfg(feature = "diagnostics")]
    let started = std::time::Instant::now();
    let pages = FOUND.with(|cell| {
        let (found, stale) = &mut *cell.borrow_mut();
        let asked = ask_sized(first, last, found, stale, |found, count, granularity| {
            crate::vmcalls::timed(
                || unsafe {
                    crate::record_stats::watch();
                    GetWriteWatch(
                        WRITE_WATCH_FLAG_RESET,
                        (first * PAGE) as *const _,
                        (last - first) * PAGE,
                        found.as_mut_ptr().cast(),
                        count,
                        granularity,
                    )
                },
                |r| if *r == 0 { crate::vmcalls::Vm::Watch } else { crate::vmcalls::Vm::WatchFailed },
            ) != 0
        });
        #[cfg(feature = "diagnostics")]
        calls::note(site, first, last, asked.is_none());
        #[cfg(not(feature = "diagnostics"))]
        let _ = site;
        let (count, granularity) = asked?;
        Some(pages_of_answer(&found[..count], granularity as usize))
    })?;
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        add(C::Watches, 1);
        add(C::WatchUs, started.elapsed().as_micros() as u64);
        slow(started.elapsed().as_micros() as u64);
    }
    Some(pages)
}

/// What a kernel answer says was written: the pages it names, with the 4 KiB of each,
/// from `found[..count]` (ascending addresses, as the kernel gives them) reported at
/// `granularity` bytes apart.
///
/// The step is part of the answer rather than a detail of it: see [`page_bits`].
fn pages_of_answer(found: &[usize], granularity: usize) -> Vec<(usize, u16)> {
    let whole = granularity >= PAGE;
    let mut pages: Vec<(usize, u16)> = Vec::with_capacity(found.len());
    for &at in found {
        let page = at / PAGE;
        let bit = page_bits(at, whole);
        match pages.last_mut() {
            Some((prev, mask)) if *prev == page => *mask |= bit,
            _ => pages.push((page, bit)),
        }
    }
    pages
}

/// Asks the kernel about pages `[first, last)` and notes what it reports. False (and
/// nothing reset) if the range is not write-watched memory of one reservation: the
/// caller's ranges then get asked about in halves, or fall back to the guards.
fn ask_kernel(first: usize, last: usize) -> bool {
    let _zone = larp_tracy::zone!("write watch: GetWriteWatch over the asked run");
    let ww = lock_write_watch(first * PAGE, last * PAGE);
    let Some(pages) = query_write_watch(first, last, 0) else {
        return false;
    };
    if !pages.is_empty() {
        // (The number is taken with the stripes held, so that the order the asking
        // numbers were assigned in is the order the resets happened in: an asking
        // numbered after this one cannot have reset pages this one was told about.)
        let now = next_asked();
        journal_record(&pages, now, true);
    }
    drop(ww);
    true
}

/// One kernel asking for `pieces` (page ranges in order); by halves if it fails, as a
/// run across two reservations or into memory that is not write-watched does. A piece
/// alone is left to [`writes_into`]. The runs it covered are added to `covered`.
fn ask_run(pieces: &[(usize, usize)], covered: &mut Vec<(usize, usize)>) {
    if pieces.len() < 2 {
        return;
    }
    let first = pieces[0].0;
    let last = pieces.iter().map(|p| p.1).max().unwrap_or(first);
    if ask_kernel(first, last) {
        covered.push((first, last));
        return;
    }
    let (a, b) = pieces.split_at(pieces.len() / 2);
    ask_run(a, covered);
    ask_run(b, covered);
}

// ---------------------------------------------------------------------------
// The askings a caller starts
// ---------------------------------------------------------------------------

/// Asks the kernel about many ranges `(start, end)` at once, before the
/// [`writes_into`]s of each: ranges close together are one asking, and `writes_into`
/// then answers from the journal until [`ask_ahead_done`]. The world's submissions
/// refresh thousands of host copies (6,664 askings a frame, 456 ms, in one run).
/// Ranges that are not write-watched, or lie alone, are left to [`writes_into`].
pub(crate) fn ask_ahead(ranges: &[(usize, usize)]) {
    if kept() {
        return;
    }
    let _zone = larp_tracy::zone!("write watch: ask ahead");
    let Some(covered) = ask_ahead_ranges(ranges, false) else {
        return;
    };
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    // The submission's one asking stands ([`ask_once`]): what it does not hold is
    // left to `writes_into`.
    if ahead.kept {
        return;
    }
    // (A number after every asking just made: what the journal holds for these runs
    // was noted at an asking below it, which is what makes the number something a
    // caller may compare a page's note against.)
    ahead.asked = next_asked();
    ahead.ranges = covered;
    set_ahead_active(&ahead.ranges);
    #[cfg(feature = "diagnostics")]
    calls::covering(&ahead.ranges, ranges);
}

/// The pieces of `ranges`, merged into the runs worth asking about together. `None`
/// when there was nothing to ask (no ranges, or fewer than two pieces with
/// `allow_singletons` off, which leaves a lone range to [`writes_into`]).
fn ask_ahead_ranges(ranges: &[(usize, usize)], allow_singletons: bool) -> Option<Vec<(usize, usize)>> {
    let mut pieces: Vec<(usize, usize)> = ranges
        .iter()
        .filter(|r| r.0 < r.1)
        .map(|&(start, end)| (start / PAGE, end.div_ceil(PAGE)))
        .collect();
    // Known views would fail the asking of every run they are in: left to
    // `writes_into`, which guards them.
    {
        let g = guards();
        let before = pieces.len();
        pieces.retain(|p| !known_view(&g, p.0));
        for _ in pieces.len()..before {
            crate::vmcalls::spared();
        }
    }
    if pieces.is_empty() || (!allow_singletons && pieces.len() < 2) {
        return None;
    }
    pieces.sort_unstable();
    let mut covered = Vec::new();
    let mut i = 0;
    while i < pieces.len() {
        let first = pieces[i].0;
        let mut last = pieces[i].1;
        let mut k = i + 1;
        while k < pieces.len()
            && pieces[k].0 <= last + AHEAD_GAP
            && last.max(pieces[k].1) - first <= AHEAD_MAX
        {
            last = last.max(pieces[k].1);
            k += 1;
        }
        if k - i >= 2 {
            ask_run(&pieces[i..k], &mut covered);
        }
        i = k;
    }
    normalize_ahead(&mut covered);
    if allow_singletons {
        // A failed batch can leave uncovered ranges when it splits down to
        // individual pieces. Asked once more here, for the submission, rather than
        // once per flush of every run it lies in.
        for &(first, last) in &pieces {
            if !ahead_covers(&covered, first, last) && ask_kernel(first, last) {
                insert_ahead_run(&mut covered, first, last);
            }
        }
    }
    Some(covered)
}

/// Sorts and merges overlapping or adjacent `[first, last)` page runs in `ahead` so
/// [`ahead_covers`] can answer queries by binary search. Merging is sound because
/// every run was asked about under one asking.
fn normalize_ahead(ahead: &mut Vec<(usize, usize)>) {
    ahead.sort_unstable();
    let mut write = 0usize;
    for read in 1..ahead.len() {
        let (start, end) = ahead[read];
        if start <= ahead[write].1 {
            ahead[write].1 = ahead[write].1.max(end);
        } else {
            write += 1;
            ahead[write] = (start, end);
        }
    }
    ahead.truncate(write + 1);
}

/// Inserts `[first, last)` into an already-normalized (sorted, disjoint, non-adjacent)
/// `ahead` vector, merging any overlapping or adjacent runs in place so
/// [`ahead_covers`] remains valid immediately after every insert.
fn insert_ahead_run(ahead: &mut Vec<(usize, usize)>, mut first: usize, mut last: usize) {
    if first >= last {
        return;
    }
    // First index whose end >= first (could overlap or touch on the left).
    let lo = ahead.partition_point(|&(_, b)| b < first);
    let mut hi = lo;
    while hi < ahead.len() && ahead[hi].0 <= last {
        first = first.min(ahead[hi].0);
        last = last.max(ahead[hi].1);
        hi += 1;
    }
    if lo == hi {
        ahead.insert(lo, (first, last));
    } else {
        ahead[lo] = (first, last);
        if hi > lo + 1 {
            ahead.drain(lo + 1..hi);
        }
    }
}

/// Whether the normalized (sorted, disjoint) page runs in `ahead` cover
/// `[first, last)`.
#[inline]
fn ahead_covers(ahead: &[(usize, usize)], first: usize, last: usize) -> bool {
    let i = ahead.partition_point(|&(a, _)| a <= first);
    i > 0 && first <= last && last <= ahead[i - 1].1
}

/// Whether the asking that stands covers `[first, last)`, and its number.
fn covered_by(first: usize, last: usize) -> Option<u64> {
    if !AHEAD_ACTIVE.load(Ordering::Acquire) || first >= last {
        return None;
    }
    let ahead = AHEAD.read().unwrap_or_else(|e| e.into_inner());
    ahead_covers(&ahead.ranges, first, last).then(|| ahead.asked)
}

/// Asks about the byte ranges in `ranges` that `covered` does not already cover,
/// skipping those `is_known_view` names (a view would fail every ask of the run it
/// lies in, and is left to [`writes_into`], which guards it), and merging each
/// successful ask into `covered` at once - so a range the union of earlier asks of the
/// same batch already holds costs no ask of its own. Returns the page pairs actually
/// asked, for [`calls::covering`].
///
/// This is the pass that asks once for the ranges a batch left alone because they lay
/// alone: [`ask_ahead`] hands those to [`writes_into`], which would otherwise ask
/// about each again at every one of a submission's flushes.
fn ask_uncovered(
    covered: &mut Vec<(usize, usize)>,
    ranges: &[(usize, usize)],
    mut is_known_view: impl FnMut(usize) -> bool,
    mut ask: impl FnMut(usize, usize) -> bool,
) -> Vec<(usize, usize)> {
    let mut added = Vec::new();
    for &(start, end) in ranges {
        if start >= end {
            continue;
        }
        let (first, last) = (start / PAGE, end.div_ceil(PAGE));
        if ahead_covers(covered, first, last) {
            continue;
        }
        if is_known_view(first) {
            continue;
        }
        if ask(first, last) {
            added.push((first, last));
            insert_ahead_run(covered, first, last);
        }
    }
    added
}

pub(crate) fn ask_once(ranges: &[(usize, usize)]) {
    let _zone = larp_tracy::zone!("write watch: one asking");
    ask_once_end();
    // The batch pass, exactly as a caller that asks per submission would. Its runs
    // stand in `AHEAD` for no asking yet, and are taken back here to be added to.
    ask_ahead(ranges);
    let mut covered = {
        let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut ahead.ranges)
    };
    let added = ask_uncovered(
        &mut covered,
        ranges,
        |first| {
            let g = guards();
            if known_view(&g, first) {
                crate::vmcalls::spared();
                true
            } else {
                false
            }
        },
        ask_kernel,
    );
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    ahead.ranges = covered;
    // (A number taken after every ask just made, so every note those asks left in the
    // journal is below it. A page whose note reaches this asking was written since the
    // asking that found it, which is what a refresh comparing a copy against this
    // number is looking for.)
    ahead.asked = next_asked();
    ahead.kept = !ahead.ranges.is_empty();
    KEPT.store(ahead.kept, Ordering::Release);
    set_ahead_active(&ahead.ranges);
    #[cfg(feature = "diagnostics")]
    if !added.is_empty() {
        calls::covering(&added, ranges);
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = added;
}

/// The submission's one asking stands no longer: its refreshes are done,
/// or title memory was written in a way the journal was not told.
pub(crate) fn ask_once_end() {
    if !kept() {
        return;
    }
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    if ahead.kept {
        ahead.kept = false;
        KEPT.store(false, Ordering::Release);
        ahead.ranges.clear();
        set_ahead_active(&ahead.ranges);
    }
}

/// The submission's refreshes are done: `writes_into` asks the kernel again.
pub(crate) fn ask_ahead_done() {
    if kept() || !AHEAD_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    if !ahead.kept {
        ahead.ranges.clear();
        set_ahead_active(&ahead.ranges);
    }
}

/// Since the last frame-rate line, of [`wrote`]: the calls, those that came
/// back without taking the journal's lock because no submission's one asking
/// stands (or wrote nothing), those that took the lock to find the asking had
/// ended meanwhile, and the pages stamped.
///
/// This is the path every title buffer copy ends on. The journal's shards are short
/// locks now, and the asking that stands is a separate one: whether the two are still
/// worth counting is what these four say, with [`LOCK_WAITS`]'s time for them.
pub(crate) static WROTE: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// We wrote title memory `[at, at + len)` while a submission's one asking
/// stands (the title's buffer copies, done at submission): its pages count
/// as written after that asking, so the refreshes that follow copy them.
pub(crate) fn wrote(at: usize, len: usize) {
    WROTE[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if !kept() || len == 0 {
        WROTE[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return;
    }
    let end = at.saturating_add(len);
    // Keep a manual note ordered against a kernel reset of the same pages: the
    // stripes come before the asking's lock, which is the order every other writer
    // on this path takes them in.
    let _ww = lock_write_watch(at, end);
    let mut ahead = AHEAD.write().unwrap_or_else(|e| e.into_inner());
    if !ahead.kept {
        WROTE[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return;
    }
    let now = next_asked();
    // The asking that stands moves with the note: a refresh reading these pages from
    // the asking is reading this write, and one that does not is told the number it
    // has to compare against.
    ahead.asked = now;
    let (first, last) = (at / PAGE, end.div_ceil(PAGE));
    journal_record_range(first, last, now);
    WROTE[3].fetch_add((last - first) as u64, std::sync::atomic::Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// The answers a refresh reads
// ---------------------------------------------------------------------------

/// Zero-allocation check of whether any page written in `[start, end)` matches
/// `pred`, from the journal, when the submission's ahead asking covers the range.
/// Returns `None` if the kernel would have to be asked.
pub(crate) fn asked_any(start: usize, end: usize, mut pred: impl FnMut(usize, u64) -> bool) -> Option<bool> {
    let (first, last) = (start / PAGE, end.div_ceil(PAGE));
    covered_by(first, last)?;
    for (shard, lo, hi) in shard_spans(first, last) {
        let j = journal_shard_read(shard);
        if j.range(lo..hi).any(|(&p, &w)| pred(p, w)) {
            return Some(true);
        }
    }
    Some(false)
}

/// The pages of `[start, end)` as last written: fills `out` (cleared first) with
/// `(page number, asking)` in page order and returns the number of the asking that
/// answer stands by, which is higher than any note in `out` unless the kernel or the
/// guards just made one. `marks` and `subs`, when given, collect the chunk marks and
/// the 4 KiB bits of the same pages.
///
/// `None` if the memory is neither write-watched nor view memory that the guards are
/// open on.
pub(crate) fn writes_into(
    start: usize,
    end: usize,
    out: &mut Vec<(usize, u64)>,
    marks: Option<&mut Vec<(usize, u64)>>,
    subs: Option<&mut Vec<(usize, u64, u64, u16)>>,
) -> Option<u64> {
    let _zone = larp_tracy::zone_fine!("write watch: writes in a range");
    out.clear();
    let (first, last) = (start / PAGE, end.div_ceil(PAGE));
    // The asking that stands, if it covers the range: the shards read, nothing asked,
    // and no lock shared with another thread's refresh beyond the shard of these
    // pages.
    if let Some(asked) = covered_by(first, last) {
        out.extend(journal_read_range_marked(first, last, marks));
        sub_range(first, last, subs);
        return Some(asked);
    }
    // A known view would fail the asking: the guards answer for it, and the question
    // is not asked to find out that it will fail.
    let view = {
        let g = guards();
        let view = known_view(&g, first);
        if view {
            crate::vmcalls::spared();
        }
        view
    };
    let ww = (!view).then(|| lock_write_watch(start, end));
    let pages = ww.as_ref().and_then(|_| query_write_watch(first, last, 1));
    #[cfg(feature = "diagnostics")]
    if !view {
        calls::covered(first, last, start, end);
    }
    let now = match pages {
        Some(pages) => {
            let now = next_asked();
            journal_record(&pages, now, true);
            drop(ww);
            now
        }
        None => {
            drop(ww);
            // View memory the guards are open on: what they caught, with the notes
            // claimed for it before the guards' lock is let go.
            let (guarded, note) = guard(start, end)?;
            let now = next_asked();
            if !guarded.is_empty() {
                let whole: Vec<(usize, u16)> = guarded.into_iter().map(|p| (p, u16::MAX)).collect();
                journal_record(&whole, now, false);
            }
            drop(note);
            // Somebody else's note over these pages may still be on its way in.
            wait_pending_journal_notes(first, last);
            now
        }
    };
    out.extend(journal_read_range_marked(first, last, marks));
    sub_range(first, last, subs);
    Some(now)
}

/// Whether the journal's pieces are held, for [`crate::stall`]: how many of them, and
/// which is the busiest thing about them.
fn journal_held_shards() -> usize {
    (0..SHARDS)
        .filter(|&s| matches!(JOURNALS[s].try_write(), Err(std::sync::TryLockError::WouldBlock)))
        .count()
}

/// Since the last frame line: the kernel askings that took a millisecond
/// or more, their microseconds, and the longest asking's. An asking walks
/// page tables, some ten microseconds for most ranges; in one run the 2,644
/// askings of a frame took 219 ms in the lines where the pass over the
/// heap's views ran long, 25-50 ms in the others. These numbers say
/// whether a few askings wait for something or all of them are slow.
#[cfg(feature = "diagnostics")]
static SLOW: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

#[cfg(feature = "diagnostics")]
fn slow(us: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    if us >= 1000 {
        SLOW[0].fetch_add(1, Relaxed);
        SLOW[1].fetch_add(us, Relaxed);
    }
    SLOW[2].fetch_max(us, Relaxed);
}

/// [`SLOW`], taken.
#[cfg(feature = "diagnostics")]
pub(crate) fn slow_asks() -> [u64; 3] {
    [0, 1, 2].map(|i| SLOW[i].swap(0, std::sync::atomic::Ordering::Relaxed))
}

/// Guarded blocks of view memory.
const BLOCK: usize = PAGE;

struct Guards {
    /// Blocks we made read-only.
    protected: BTreeSet<usize>,
    /// Of those, the ones not written since a copy took them.
    clean: BTreeSet<usize>,
    /// Blocks already copied as zeros. While they remain wholly uncommitted,
    /// the copy can skip hundreds of MB of failing kernel reads per world frame.
    absent: BTreeSet<usize>,
    /// Other addresses of guarded blocks' bytes, made read-only with them:
    /// alias block → the guarded blocks whose bytes it shows. The title
    /// maps some physical pages twice and writes them through the other
    /// address (Bink decodes its video planes 0x600000000 below the
    /// textures the GPU samples); guarding only the texture's address saw
    /// none of those writes, and the planes changed only at the hash every
    /// eighth frame (three decode slots shown in turn, two of them stale).
    alias: BTreeMap<usize, BTreeSet<usize>>,
    /// Guarded block → its alias blocks (the reverse of `alias`).
    alias_of: BTreeMap<usize, BTreeSet<usize>>,
    /// Blocks found to be view memory by a guarding,
    /// kept until the runtime maps or unmaps them ([`title_memory_remapped`]).
    views: BTreeSet<usize>,
    /// When each guarded block was last made read-only, kept only with
    /// [`hot`] on: a write fault soon after makes the block hot.
    guarded_at: BTreeMap<usize, std::time::Instant>,
    /// Hot blocks → until when they rest unguarded ([`hot`]).
    hot: BTreeMap<usize, std::time::Instant>,
}

/// Smoothed time between the title's presents in microseconds (`note_frame_us`), for
/// `LARP_GUARD_HOT=adaptive`.
static RECENT_FRAME_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(16_667);

/// Takes the time in microseconds between two of the title's presents, for
/// `LARP_GUARD_HOT=adaptive`.
pub(crate) fn note_frame_us(us: u64) {
    let sample = us.clamp(1_000, 250_000);
    let _ = RECENT_FRAME_US.fetch_update(
        std::sync::atomic::Ordering::Relaxed,
        std::sync::atomic::Ordering::Relaxed,
        |old| Some((old * 3 + sample) / 4),
    );
}

/// `LARP_GUARD_HOT=adaptive`: the rest is this many times the time between
/// the title's presents, from [`ADAPTIVE_MIN_MS`] to [`ADAPTIVE_MAX_MS`].
const ADAPTIVE_FRAMES: f64 = 1.75;
const ADAPTIVE_MIN_MS: f64 = 20.0;
const ADAPTIVE_MAX_MS: f64 = 200.0;

/// The adaptive rest in milliseconds for `frame_ms` between presents.
fn adaptive_hot_ms(frame_ms: f64) -> f64 {
    (frame_ms * ADAPTIVE_FRAMES).clamp(ADAPTIVE_MIN_MS, ADAPTIVE_MAX_MS)
}

#[derive(Debug, PartialEq)]
enum HotPolicy {
    Off,
    /// Never zero and at most 10 s ([`given_hot`] makes it).
    Fixed(std::time::Duration),
    Adaptive,
}

/// The rest under Wine when `LARP_GUARD_HOT` is unset: 20 ms.
const WINE_HOT: std::time::Duration = std::time::Duration::from_millis(20);

/// The policy `LARP_GUARD_HOT=<text>` asks for: `0` (or a time that rounds
/// to no nanoseconds) is off, a positive number of milliseconds is that
/// fixed time, capped at 10 s, and `adaptive` follows the time between the
/// title's presents. `None` for any other text, negative, infinite and
/// not-a-number values included, so that it keeps the default.
fn given_hot(text: &str) -> Option<HotPolicy> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("adaptive") {
        return Some(HotPolicy::Adaptive);
    }
    let ms = text
        .parse::<f64>()
        .ok()
        .filter(|ms| ms.is_finite() && *ms >= 0.0)?;
    let keep = std::time::Duration::from_secs_f64(ms.min(10_000.0) / 1000.0);
    Some(if keep.is_zero() {
        HotPolicy::Off
    } else {
        HotPolicy::Fixed(keep)
    })
}

/// The policy for `LARP_GUARD_HOT`'s value `text`: [`given_hot`]'s, else
/// [`WINE_HOT`] under Wine and off elsewhere.
fn hot_policy_for(text: Option<&str>, wine: bool) -> HotPolicy {
    match text.and_then(given_hot) {
        Some(policy) => policy,
        None if wine => HotPolicy::Fixed(WINE_HOT),
        None => HotPolicy::Off,
    }
}

fn hot_policy() -> &'static HotPolicy {
    static POLICY: OnceLock<HotPolicy> = OnceLock::new();
    POLICY.get_or_init(|| {
        let text = std::env::var("LARP_GUARD_HOT").ok();
        let policy = hot_policy_for(text.as_deref(), crate::host::on_wine());
        if let Some(text) = text
            .as_deref()
            .filter(|t| !t.trim().is_empty() && given_hot(t).is_none())
        {
            tracing::warn!(
                "LARP_GUARD_HOT: {text:?} is not 0, a positive number of milliseconds or adaptive, \
                 its default is kept"
            );
        }
        match &policy {
            HotPolicy::Off => tracing::info!(ms = 0.0, "guards: hot blocks rest unguarded"),
            HotPolicy::Fixed(keep) => {
                tracing::info!(
                    ms = keep.as_secs_f64() * 1000.0,
                    "guards: hot blocks rest unguarded"
                )
            }
            HotPolicy::Adaptive => tracing::info!(
                frames = ADAPTIVE_FRAMES,
                min_ms = ADAPTIVE_MIN_MS,
                max_ms = ADAPTIVE_MAX_MS,
                "guards: hot blocks rest unguarded, frames times the time between presents (adaptive)"
            ),
        }
        policy
    })
}

/// How long a block the title writes again soon after it was guarded is
/// left open (`LARP_GUARD_HOT=<ms>`; 20 under Wine unless set, off
/// elsewhere; `0`: off; `adaptive`: 1.75 times the time between the
/// title's presents, from 20 to 200 ms). Ported from the Darner fork
/// (`DARNER_GUARD_HOT`, commit de5c6f678): a write fault that opens a block
/// within that time of its guarding makes it rest that long unguarded.
/// Meanwhile every guarding of a range holding it reports it written (it is
/// not clean), so its copy takes it at every refresh: no write is missed,
/// with no fault and no change of protection. Under Wine both cost far more
/// than on Windows (a fault is a signal, and each protection change waits
/// for Wine's one lock over the address space); the prologue's streaming
/// makes thousands a second. Measured there (RTX 5070 Ti, Proton): frames
/// over 70 ms 331 -> 286 with 20 ms, the frame rate after it unchanged;
/// 50 ms cut as many but cost 1.4 fps.
fn hot() -> Option<std::time::Duration> {
    match hot_policy() {
        HotPolicy::Off => None,
        HotPolicy::Fixed(d) => Some(*d),
        HotPolicy::Adaptive => {
            let frame_ms =
                RECENT_FRAME_US.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0;
            Some(std::time::Duration::from_secs_f64(
                adaptive_hot_ms(frame_ms) / 1000.0,
            ))
        }
    }
}

static GUARDS: Mutex<Guards> = Mutex::new(Guards {
    protected: BTreeSet::new(),
    clean: BTreeSet::new(),
    absent: BTreeSet::new(),
    alias: BTreeMap::new(),
    alias_of: BTreeMap::new(),
    views: BTreeSet::new(),
    guarded_at: BTreeMap::new(),
    hot: BTreeMap::new(),
});

// The other addresses of a guarded block's bytes. The title shows some
// physical pages at more than one address and writes them through one the
// copy did not take (see [`Guards::alias`]); the runtime's own writes into
// physical pages are told at every address they show at (`larp-hle`
// xmem `written`), so only the title's threads' writes are in question.
// Every other address of a guarded block is made read-only too, and a
// write through one faults and marks the block written
// ([`protect_aliases`]): one more protection change per alias when the
// block is guarded, and per alias when it is written.

/// A page shown at more addresses than this is guarded at the address a
/// copy took alone (the fork larp-amd's bound, c6dc4d8c:
/// the title shows one page wherever it has nothing, at thousands of
/// addresses, and guarding all of them would be thousands of protection
/// changes for a page nothing writes).
pub(crate) const MANY_VIEWS: usize = 64;

/// Diagnostics, since the start: blocks found to have other views when
/// they were guarded (those views were made read-only), guarded blocks
/// noted written because a view of their bytes was mapped
/// ([`views_mapped`]), and pages left to one view because they have more
/// than [`MANY_VIEWS`].
pub(crate) static ALIASES: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// Whether block `block` is known view memory: memory found to be a view
/// stays known as one until the runtime changes its mapping.
///
/// Physical-page views cannot be write-watched, so every asking of the
/// kernel about one fails, and a failing asking costs as much as one that
/// answers: under Wine it waits for the lock over the process's memory map,
/// which the title's changes of mapping hold (about a millisecond each in
/// the world, `crate::vmcalls`). A texture in view memory was asked about
/// twice before its guards were looked at (`texture.rs`: `writes(.., false)`
/// then `writes(.., true)`), at every submission that samples it; a
/// submission's one asking split runs holding a view in halves until they
/// failed alone. So a range whose first block is a known view
/// goes straight to the guards (or is answered "not write-watched"), and is
/// left out of the askings ahead; nothing else changes: the guards decide
/// what was written, as they did after the failing askings.
///
/// What is known: blocks a guarding took as a view (by the guards' own
/// notes, or `is_view`), and blocks the guards hold read-only or absent.
/// What forgets: [`title_memory_remapped`] over the block. If a block known
/// as a view became write-watched memory without the runtime telling us, it
/// is guarded instead of watched: writes by the title's threads still fault
/// and are noted, and the kernel's are opened by [`kernel_write_begins`].
fn known_view(g: &Guards, block: usize) -> bool {
    g.views.contains(&block) || g.protected.contains(&block) || g.absent.contains(&block)
}

fn guards() -> std::sync::MutexGuard<'static, Guards> {
    locked(&GUARDS, 0)
}

/// Diagnostics, since the last frame-rate line: the time threads waited
/// for the guards' lock and for a piece of the journal (microseconds), and
/// the waits of 100 us or more. The journal's sixty-four pieces share these
/// two figures: what sharding bought is the wait going down in them.
pub(crate) static LOCK_WAITS: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// `lock`'s guard, the wait counted in [`LOCK_WAITS`] (`which`: 0 the
/// guards, 1 the journal) when it is not free at once.
fn locked<T>(lock: &'static Mutex<T>, which: usize) -> std::sync::MutexGuard<'static, T> {
    let g = match lock.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let started = std::time::Instant::now();
            let what = if which == 0 { crate::stall::Doing::GuardsLock } else { crate::stall::Doing::JournalLock };
            let _noted = crate::stall::doing(what, 0);
            let g = lock.lock().unwrap_or_else(|e| e.into_inner());
            let us = started.elapsed().as_micros() as u64;
            LOCK_WAITS[which].fetch_add(us, std::sync::atomic::Ordering::Relaxed);
            if us >= 100 {
                LOCK_WAITS[2 + which].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            g
        }
    };
    crate::stall::took(which);
    g
}

/// For [`crate::stall`]: whether the guards' lock and the journal's are
/// held now, and what can be seen without waiting (reads in place and
/// changes of mapping).
pub(crate) fn locks_state() -> (bool, bool, String) {
    let mut text = String::new();
    let guards_held = matches!(GUARDS.try_lock(), Err(std::sync::TryLockError::WouldBlock));
    let held = journal_held_shards();
    match SPANS.try_lock() {
        Ok(s) => {
            text += &format!(
                "reads in place {} (first {:x?}), changes of mapping {:x?}, threads waiting {}",
                s.reads.len(),
                s.reads.iter().take(6).collect::<Vec<_>>(),
                s.changes.iter().take(6).collect::<Vec<_>>(),
                s.waiting
            );
        }
        Err(_) => text += "the spans' lock held",
    }
    if held != 0 {
        text += &format!(", {} of {} journal pieces held", held, SHARDS);
    }
    (guards_held, held != 0, text)
}

/// First block in `[first, last)` absent from `set`, or `last` if every block
/// in `[first, last)` is present. Allocates nothing and stops at the first gap.
#[inline]
fn first_missing(set: &BTreeSet<usize>, first: usize, last: usize) -> usize {
    if first >= last {
        return last;
    }
    let mut expected = first;
    for &b in set.range(first..last) {
        if b != expected {
            break;
        }
        expected += 1;
    }
    expected
}

/// Maximal contiguous runs `[d_start, d_end)` of blocks in `[first, last)`
/// that are absent from `set`. Returns an empty `Vec` (zero heap allocation)
/// when every block in `[first, last)` is present.
fn missing_runs(set: &BTreeSet<usize>, first: usize, last: usize) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    if first >= last {
        return runs;
    }
    let mut expected = first;
    for &b in set.range(first..last) {
        if b > expected {
            runs.push((expected, b));
        }
        expected = b + 1;
    }
    if expected < last {
        runs.push((expected, last));
    }
    runs
}

/// For view memory: the pages of `[start, end)`'s blocks written since
/// they were last guarded (all of a block's pages), guarding them again
/// before the caller copies them. `None` if the memory is not a view.
/// What the guards answer for `[start, end)`: the pages of the blocks they found
/// written, and the [`PendingNote`] claiming the journal shards of exactly those
/// pages. The note is claimed here, with `GUARDS` still held, because the answer is
/// only complete while the blocks are marked: from here until the pages are recorded,
/// a read of them may not believe the journal ([`wait_pending_journal_notes`]).
fn guard(start: usize, end: usize) -> Option<(Vec<usize>, Option<PendingNote>)> {
    let _zone = larp_tracy::zone_fine!("guards: guard a range");
    // A range whose first block the guards hold already (read-only by our
    // hand, or noted absent) is a view: no question to Windows. The
    // question walks the page tables to the end of the pages that share the
    // first one's state, and a guarded view is one long run of read-only
    // pages: 0.6 ms for the title's 174 MB heap, 16 times a frame, and most
    // of the 68 ms a frame of "guards".
    let (first, last) = (start / BLOCK, end.div_ceil(BLOCK));
    let mut g = guards();
    let mut in_views = g.views.contains(&first);
    if !in_views && !g.protected.contains(&first) && !g.absent.contains(&first) {
        drop(g);
        if !is_view(start, end) {
            return None;
        }
        install();
        g = guards();
        in_views = g.views.contains(&first);
    } else if !HANDLER_INSTALLED.load(Ordering::Acquire) {
        // Never invoke AddVectoredExceptionHandler while holding GUARDS
        // (on_write acquires GUARDS inside RtlDispatchException).
        drop(g);
        install();
        g = guards();
        in_views = g.views.contains(&first);
    }
    if !in_views {
        g.views.extend(first..last);
    }
    let written = guard_view_locked(&mut g, first, last);
    // (Every block the answer reports is also a block the answer armed, opened or
    // noted: `guard_view_locked` extends `written` for each of them before it decides
    // which of the three it was, so the note covers the arms as well as the writes.)
    let note = PendingNote::acquire_for_pages(&written);
    Some((written, note))
}

/// [`guard`] for memory known to be a view, with `GUARDS` already held.
fn guard_view_locked(g: &mut Guards, first: usize, last: usize) -> Vec<usize> {
    let _zone = larp_tracy::zone_fine!("guards: guard a view");
    let mut written = Vec::new();
    // Nearly all blocks queried per frame (~150,000) are clean: extract only
    // the missing (dirty) runs in one sequential BTree leaf scan — zero heap
    // allocation when all blocks are clean, and O(dirty runs) space & work
    // instead of cloning every clean block when a few blocks are dirty.
    let dirty_runs = missing_runs(&g.clean, first, last);
    if dirty_runs.is_empty() {
        // Nothing written, mapped or new since the range was last taken.
        return written;
    }
    let mut uncommitted_until = first;
    for (d_start, d_end) in dirty_runs {
        let mut run: Option<usize> = None;
        for block in d_start..d_end {
            let mut open = true;
            if g.absent.contains(&block) {
                // Ordinary commits need no runtime mapping notification. Reuse
                // this asking's query for the following blocks in the same region.
                if block >= uncommitted_until {
                    uncommitted_until = uncommitted_end(block);
                }
                open = block >= uncommitted_until;
                if open {
                    g.absent.remove(&block);
                }
            }
            if open {
                written.extend(block * BLOCK / PAGE..(block + 1) * BLOCK / PAGE);
                if g.protected.contains(&block) {
                    // Written through the runtime, still read-only.
                    g.clean.insert(block);
                    // A view of its bytes mapped since ([`views_mapped`]) is
                    // guarded now (none changes if all are read-only already).
                    protect_aliases(g, block, block + 1);
                } else if !g.hot.is_empty() && still_hot(g, block) {
                    // Resting unguarded ([`hot`]): reported written above, not
                    // made read-only.
                } else {
                    run.get_or_insert(block);
                    continue;
                }
            }
            if let Some(from) = run.take() {
                protect(g, from, block);
            }
        }
        if let Some(from) = run.take() {
            protect(g, from, d_end);
        }
    }
    written
}

/// Whether `block` rests unguarded ([`hot`]) now; a rest that ended is
/// forgotten.
fn still_hot(g: &mut Guards, block: usize) -> bool {
    match g.hot.get(&block) {
        Some(&until) if std::time::Instant::now() < until => true,
        Some(_) => {
            g.hot.remove(&block);
            false
        }
        None => false,
    }
}

/// A title write fault opened `block` ([`install`]'s handler): if it was
/// guarded less than [`hot`]'s time ago, it rests unguarded that long.
fn faulted(g: &mut Guards, block: usize) {
    let Some(keep) = hot() else { return };
    // (A title write faulted on this block: the write happened, whatever the guards
    // go on to note about it, and the block's epoch moves now.)
    bump_region_epochs(block * BLOCK, (block + 1) * BLOCK);
    if let Some(at) = g.guarded_at.remove(&block) {
        let now = std::time::Instant::now();
        if now.duration_since(at) < keep {
            g.hot.insert(block, now + keep);
        }
    }
}

/// Whether `[start, end)` is view memory. The title's views lie in
/// placeholders, mapped and unmapped block by block as it streams, so a
/// range can begin in a block that is not mapped right now: the first
/// pages of the range that are there decide. A range with nothing there
/// counts as a view (its blocks are noted absent, and looked at again when
/// the runtime maps them).
///
/// Looking at the first address only took such a range for "not a view":
/// its copy was marked not watched for good and copied whole at every
/// refresh, around its unmapped pages (one run: 300 such ranges, 570 MB
/// copied a frame for them, 255 copies a frame reading around holes).
fn is_view(start: usize, end: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_MAPPED, MEMORY_BASIC_INFORMATION, VirtualQuery,
    };
    let mut at = start;
    loop {
        // SAFETY: plain data filled in by the query.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        let n = crate::vmcalls::timed(
            || unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) },
            |_| crate::vmcalls::Vm::Query,
        );
        if n == 0 {
            return false;
        }
        if info.Type == MEM_MAPPED {
            return true;
        }
        // Committed memory that is no view (the title's heaps, ours).
        if info.State == MEM_COMMIT {
            return false;
        }
        // A hole (a placeholder, or free): on to what follows it.
        let next = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if next <= at || next >= end {
            return true;
        }
        at = next;
    }
}

/// What a piece of a run to guard is, as the system tells it. In order: of
/// two that share a block, the later one here names the block.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Piece {
    /// Nothing committed there. [`protect_run`] notes it absent.
    Hole,
    /// A mapped view: ours to guard.
    View,
    /// Committed and no view: other memory's (a thread's stack, a heap).
    Other,
}

/// What a region with this state and type is to the guards.
fn piece_of(state: u32, kind: u32) -> Piece {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_MAPPED};
    if state != MEM_COMMIT {
        Piece::Hole
    } else if kind == MEM_MAPPED {
        Piece::View
    } else {
        Piece::Other
    }
}

/// Blocks `[from, to)` in runs of one kind, in order, from the system's
/// `regions` there (first byte, end, kind). Regions end on 4 KiB pages and
/// blocks are 64 KiB: a block two regions share is the kind that is later
/// in [`Piece`], so a block with any page of other memory in it is not
/// touched. Blocks no region names are holes.
fn block_runs(from: usize, to: usize, regions: &[(usize, usize, Piece)]) -> Vec<(usize, usize, Piece)> {
    let mut kinds = vec![Piece::Hole; to.saturating_sub(from)];
    for &(start, end, kind) in regions {
        let (a, b) = ((start / BLOCK).max(from), end.div_ceil(BLOCK).min(to));
        for block in a..b {
            kinds[block - from] = kinds[block - from].max(kind);
        }
    }
    let mut out: Vec<(usize, usize, Piece)> = Vec::new();
    for (i, &kind) in kinds.iter().enumerate() {
        match out.last_mut() {
            Some(last) if last.2 == kind => last.1 = from + i + 1,
            _ => out.push((from + i, from + i + 1, kind)),
        }
    }
    out
}

/// Blocks `[from, to)` in runs of one kind ([`block_runs`]): one question
/// to the system for each of its regions there. Where it gives no answer
/// the rest counts as other memory: left alone.
fn pieces(from: usize, to: usize) -> Vec<(usize, usize, Piece)> {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    let mut regions: Vec<(usize, usize, Piece)> = Vec::new();
    let (mut at, end) = (from * BLOCK, to * BLOCK);
    while at < end {
        // SAFETY: plain data filled in by the query.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        let n = crate::vmcalls::timed(
            || unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) },
            |_| crate::vmcalls::Vm::Query,
        );
        let next = (info.BaseAddress as usize).saturating_add(info.RegionSize).min(end);
        if n == 0 || next <= at {
            regions.push((at, end, Piece::Other));
            break;
        }
        regions.push((at, next, piece_of(info.State, info.Type)));
        at = next;
    }
    block_runs(from, to, &regions)
}

/// [`protect_run`] for the blocks of `[from, to)` that are a view or a
/// hole; committed memory that is no view is left as it is.
///
/// [`guard`] asks whether a range is a view once, about its first pages
/// that are there, and not at all of a range whose first block the guards
/// hold. Every block of the range is then made read-only where the call
/// succeeds, and it succeeds on a thread's stack or a heap as well. Such a
/// block is in no set of the guards', so each asking reports it written
/// and asks about it again.
fn protect_views(g: &mut Guards, from: usize, to: usize) {
    for (a, b, kind) in pieces(from, to) {
        if kind == Piece::Other {
            static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 4 {
                tracing::warn!(
                    "write watch: {:#x}..{:#x} is committed and no view, left unguarded (in a run to guard {:#x}..{:#x}; said 4 times)",
                    a * BLOCK,
                    b * BLOCK,
                    from * BLOCK,
                    to * BLOCK,
                );
            }
            continue;
        }
        protect_run(g, a, b);
    }
}

/// Makes blocks `[from, to)` read-only ([`protect_run`]). Under Wine the
/// system is asked first what is there ([`protect_views`]): an address the
/// title gave back can be another allocation's by the time its range is
/// guarded again (a thread's stack was seen there), and a read-only stack
/// ends the process at the thread's next push.
fn protect(g: &mut Guards, from: usize, to: usize) {
    if crate::host::on_wine() {
        protect_views(g, from, to);
    } else {
        protect_run(g, from, to);
    }
}

/// Makes blocks `[from, to)` read-only and notes them guarded and clean;
/// block by block if they span views, leaving out any that fail, and
/// noting those not committed (unmapped) absent.
fn protect_run(g: &mut Guards, from: usize, to: usize) {
    let _zone = larp_tracy::zone!("guards: protect blocks");
    // (These blocks are being made read-only, which is the guards' way of saying
    // "writes here will be reported from now on, and anything believed clean here is
    // being watched differently": their epochs move with them.)
    bump_region_epochs(from * BLOCK, to * BLOCK);
    use windows_sys::Win32::System::Memory::{PAGE_READONLY, VirtualProtect};
    let set = |from: usize, to: usize| {
        let mut old = 0;
        // SAFETY: title view memory; only its protection changes.
        crate::vmcalls::timed(
            || unsafe {
                VirtualProtect((from * BLOCK) as *const _, (to - from) * BLOCK, PAGE_READONLY, &mut old)
            },
            |_| crate::vmcalls::Vm::Protect,
        ) != 0
    };
    let now = hot().map(|_| std::time::Instant::now());
    let note = |g: &mut Guards, from: usize, to: usize| {
        g.protected.extend(from..to);
        g.clean.extend(from..to);
        if let Some(now) = now {
            g.guarded_at.extend((from..to).map(|b| (b, now)));
        }
    };
    if set(from, to) {
        note(g, from, to);
    } else {
        for block in from..to {
            if set(block, block + 1) {
                note(g, block, block + 1);
            } else if block < uncommitted_end(block) {
                g.absent.insert(block);
            }
        }
    }
    protect_aliases(g, from, to);
}

/// The runtime mapped a view at `[at, at + len)` of bytes that other views
/// show (`crate::titleviews::title_memory_view`): it is read-write, so a guarded
/// block at another address of the same bytes can be written through it
/// unseen. Such blocks are noted written (no protection changes: they stay
/// read-only, and their next check reports them and guards the new view).
pub(crate) fn views_mapped(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    // The guards' lock, then the views' (the order `protect_aliases`
    // takes them in). With no block noted clean there is none to note
    // written: a frame reset maps some 28,000 views, of 5 to 33 or more
    // blocks each, whose aliases are not looked up then.
    let mut g = guards();
    if g.clean.is_empty() {
        return;
    }
    let g = &mut *g;
    crate::titleviews::aliases_of_range(at, len, MANY_VIEWS, |a| {
        let block = a / BLOCK;
        if g.protected.contains(&block) && g.clean.remove(&block) {
            ALIASES[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
}

/// Whether every block of `[at, at + len)` is one we made read-only
/// ourselves ([`protect`]: a `VirtualProtect` to `PAGE_READONLY` that
/// succeeded, so all its pages were committed, and no guard page or other
/// protection of the title's is left on them) and that has not been
/// remapped since: [`title_memory_remapped`] takes a block off before the
/// runtime changes its mapping, under a [`title_memory_remapping`] that a
/// caller holding [`title_memory_reading_now`] over the range excludes.
/// Opening a block ([`open_into`]) takes it off before making it
/// read-write. So while the caller holds that reading, the bytes can be
/// read in place with no fault and no side effect (`crate::safecopy`).
///
/// What it assumes, as the guards do: the title changes the protection of
/// view memory only through the runtime (no protection call of the title's
/// on a guarded block: one would already break the guards).
///
/// Not if the guards' lock is held (by this thread, or another): the
/// caller reads through the kernel.
///
/// 0 if it is; else why not: 1 the guards'
/// lock is held, 2 some block is view memory the guards know but not
/// read-only by us now (open for writing, absent, an alias), 3 some block
/// is memory the guards do not keep (write-watched heaps, windows outside
/// title memory, anything else).
pub(crate) fn read_only_why(at: usize, len: usize) -> u8 {
    if len == 0 {
        return 3;
    }
    let (first, last) = (at / BLOCK, at.saturating_add(len).div_ceil(BLOCK));
    let g = match GUARDS.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return 1,
    };
    if first_missing(&g.protected, first, last) == last {
        return 0;
    }
    let known = |b: &usize| {
        g.protected.contains(b) || g.absent.contains(b) || g.views.contains(b) || g.alias.contains_key(b) || g.alias_of.contains_key(b)
    };
    if (first..last).all(|b| known(&b)) { 2 } else { 3 }
}

/// Sets one block's protection; true if it was set.
fn set_block(block: usize, protection: u32) -> bool {
    use windows_sys::Win32::System::Memory::VirtualProtect;
    let mut old = 0;
    // SAFETY: title view memory; only its protection changes.
    crate::vmcalls::timed(
        || unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, protection, &mut old) },
        |_| crate::vmcalls::Vm::Protect,
    ) != 0
}

/// Makes the other addresses of the guarded blocks among `[from, to)`
/// read-only too (see [`Guards::alias`]), so that a write through any of
/// them faults and marks the block written.
fn protect_aliases(g: &mut Guards, from: usize, to: usize) {
    use windows_sys::Win32::System::Memory::PAGE_READONLY;
    for block in from..to {
        if !g.protected.contains(&block) {
            continue;
        }
        let aliases = crate::titleviews::aliases_of_block(block * BLOCK);
        if aliases.len() >= MANY_VIEWS {
            ALIASES[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            continue;
        }
        if !aliases.is_empty() && !g.alias_of.contains_key(&block) {
            ALIASES[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        for alias in aliases {
            let a = alias / BLOCK;
            // Read-only already: guarded itself, or an alias of another.
            let read_only = g.protected.contains(&a) || g.alias.contains_key(&a);
            if !read_only && !set_block(a, PAGE_READONLY) {
                continue;
            }
            g.alias.entry(a).or_default().insert(block);
            g.alias_of.entry(block).or_default().insert(a);
        }
    }
}

/// Forgets the alias links of guarded block `block`, giving write access
/// back to aliases that guard nothing else (and are not guarded blocks).
/// The number of aliases whose protection changed.
fn release_aliases(g: &mut Guards, block: usize) -> usize {
    use windows_sys::Win32::System::Memory::PAGE_READWRITE;
    let mut opened = 0;
    for a in g.alias_of.remove(&block).unwrap_or_default() {
        let Some(shown) = g.alias.get_mut(&a) else { continue };
        shown.remove(&block);
        if shown.is_empty() {
            g.alias.remove(&a);
            if !g.protected.contains(&a) {
                opened += usize::from(set_block(a, PAGE_READWRITE));
            }
        }
    }
    opened
}

/// The end (exclusive) of the whole uncommitted blocks starting at `block`.
fn uncommitted_end(block: usize) -> usize {
    use windows_sys::Win32::System::Memory::{
        MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, VirtualQuery,
    };
    // SAFETY: plain data filled in by the query.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    let n = crate::vmcalls::timed(
        || unsafe { VirtualQuery((block * BLOCK) as *const _, &mut info, size_of_val(&info)) },
        |_| crate::vmcalls::Vm::Query,
    );
    if n != 0 && matches!(info.State, MEM_RESERVE | MEM_FREE) {
        (info.BaseAddress as usize).saturating_add(info.RegionSize) / BLOCK
    } else {
        block
    }
}

/// Gives write access back to the guarded blocks of `[start, end)` and
/// notes them written; true if any was guarded.
fn open(g: &mut Guards, start: usize, end: usize) -> bool {
    if start >= end || (g.protected.is_empty() && g.alias.is_empty()) {
        return false;
    }
    let (first, last) = (start / BLOCK, end.div_ceil(BLOCK));
    // Zero-allocation fast path for single-block writes (every VEH fault in
    // `on_write` and single-piece `writing`/`our_write`) when no aliases exist.
    if first + 1 == last && g.alias.is_empty() {
        if g.protected.remove(&first) {
            g.clean.remove(&first);
            set_block(first, windows_sys::Win32::System::Memory::PAGE_READWRITE);
            return true;
        }
        return false;
    }
    let mut to_open = Vec::new();
    let opened = open_into(g, start, end, &mut to_open);
    open_blocks(to_open);
    opened
}

/// Before our writes into title memory at `ranges` (address, length), all
/// their guarded blocks are given write access back together, one
/// protection change per run of adjoining blocks across all of them; the
/// `writing` of each that follows then finds nothing to open.
///
/// What shaders wrote goes back by 64 KiB piece (927 pieces a frame in
/// one run); opened piece by piece, each protection change waited for the lock
/// over the process's memory map that the title's changes of mapping hold
/// under Wine (`crate::vmcalls`). What it costs: a piece opened ahead whose
/// bytes turn out to need no write counts as written at its copy's next
/// refresh, which then copies it once more.
pub(crate) fn opening(ranges: impl Iterator<Item = (usize, usize)>) {
    // What shaders wrote goes back there: not final any longer
    // (`crate::finals`).
    let ranges: Vec<(usize, usize)> = ranges.collect();
    for &(at, len) in &ranges {
        crate::finals::written(at, len, true);
    }
    let ranges = ranges.into_iter();
    // The byte ranges whose guarded blocks are opened.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (at, len) in ranges {
        spans.push((at, at.saturating_add(len)));
    }
    let mut g = guards();
    // Every opening under one hold (a block taken off the guards here is
    // read-only until `open_blocks` below, and a write to it meanwhile must
    // find the lock held).
    let mut to_open = Vec::new();
    for (a, b) in spans {
        open_into(&mut g, a, b, &mut to_open);
    }
    open_blocks(to_open);
}

/// [`open`]'s notes; the blocks to give write access back to are put in
/// `to_open` if `later`, else opened here one by one.
fn open_into(g: &mut Guards, start: usize, end: usize, to_open: &mut Vec<usize>) -> bool {
    if start >= end || (g.protected.is_empty() && g.alias.is_empty()) {
        return false;
    }
    // (Being opened for writing is a write having happened, or a block ceasing to be
    // watched: either way a span that covered it is not known-clean any more.)
    bump_region_epochs(start, end);
    let (first, last) = (start / BLOCK, end.div_ceil(BLOCK));
    // Single-block fast path (e.g. 64 KiB pieces in `opening`) when `first` is
    // not itself an alias: avoids allocating `blocks` and `shown` `Vec`s.
    if first + 1 == last && (g.alias.is_empty() || !g.alias.contains_key(&first)) {
        if g.protected.remove(&first) {
            g.clean.remove(&first);
            to_open.push(first);
            let _ = release_aliases(g, first);
            return true;
        }
        return false;
    }
    let range = first..last;
    let blocks: Vec<usize> = g.protected.range(range.clone()).copied().collect();
    // Aliases in the range: the guarded blocks whose bytes they show are
    // written as well.
    let shown: Vec<usize> = if g.alias.is_empty() {
        Vec::new()
    } else {
        g.alias.range(range).flat_map(|(_, s)| s.iter().copied()).collect()
    };
    let mut opened = false;
    for block in blocks.into_iter().chain(shown) {
        if g.protected.remove(&block) {
            g.clean.remove(&block);
            // A block we made read-only.
            to_open.push(block);
            opened = true;
        }
        // Written: its aliases need no guard until it is guarded again.
        // Leaving them guarded for a write of ours at the block's own
        // address made the relay's protection changes fewer (one run: about
        // 7,000 a frame to 2,000-2,900) but their time did not fall: the
        // calls it saved were the cheap ones.
        opened |= release_aliases(g, block) > 0;
    }
    opened
}

/// Gives write access back to `to_open` (blocks [`open_into`] took off the
/// guards), one protection change per run of adjoining blocks.
fn open_blocks(mut to_open: Vec<usize>) {
    let _zone = larp_tracy::zone!("guards: open blocks");
    use windows_sys::Win32::System::Memory::PAGE_READWRITE;
    if !to_open.is_empty() {
        to_open.sort_unstable();
        to_open.dedup();
        let mut i = 0;
        while i < to_open.len() {
            let mut k = i + 1;
            while k < to_open.len() && to_open[k] == to_open[k - 1] + 1 {
                k += 1;
            }
            // One call for the run; block by block if it spans views and
            // fails (as `protect` does when it guards).
            if !set_blocks(to_open[i], to_open[k - 1] + 1, PAGE_READWRITE) {
                for &block in &to_open[i..k] {
                    set_block(block, PAGE_READWRITE);
                }
            }
            i = k;
        }
    }
}

/// Sets blocks `[from, to)`'s protection in one call; true if it was set.
fn set_blocks(from: usize, to: usize, protection: u32) -> bool {
    use windows_sys::Win32::System::Memory::VirtualProtect;
    let mut old = 0;
    // SAFETY: title view memory; only its protection changes.
    crate::vmcalls::timed(
        || unsafe { VirtualProtect((from * BLOCK) as *const _, (to - from) * BLOCK, protection, &mut old) },
        |_| crate::vmcalls::Vm::Protect,
    ) != 0
}

/// Before our own write into title memory `[at, at + len)` through the
/// kernel (which does not fault into our handler): opens its guarded blocks
/// ([`write_begins`]). The consumers are told ([`write_told`]) when what it
/// returns is dropped, so it is held until the bytes are in, whole or in
/// part.
#[must_use]
pub(crate) fn writing(at: usize, len: usize) -> Writing {
    write_begins(at, len);
    Writing(at, len)
}

/// Our write into title memory that [`writing`] opened: dropped once the
/// bytes are in.
pub(crate) struct Writing(usize, usize);

impl Drop for Writing {
    fn drop(&mut self) {
        write_told(self.0, self.1);
    }
}

/// What has to come before a write of ours into title memory `[at, at +
/// len)`: what is final there stops being so, and its guarded blocks are
/// opened. It tells no consumer of the bytes: [`write_told`] does, once they are
/// in.
fn write_begins(at: usize, len: usize) {
    // Not final any longer (`crate::finals`): the guards see this write.
    crate::finals::written(at, len, false);
    // The length is the title's (`fread`'s size times count, saturated).
    let end = at.saturating_add(len);
    let mut g = guards();
    open(&mut g, at, end);
    #[cfg(feature = "diagnostics")]
    unobserve(at, end);
}

/// A write of ours into title memory `[at, at + len)` is done (after
/// [`write_begins`]): the consumers that take the bytes at their own pace
/// are told. Each reads title memory when it acts, so told before the bytes
/// are in, one that acts meanwhile takes them half written and nothing
/// tells it again.
fn write_told(at: usize, len: usize) {
    // Textures of the title's events (`crate::texevents`) there: counted, and
    // uploaded again.
    crate::texevents::ours(at, len);
}

/// [`writing`] and then our own write `write` into title memory `[at, at +
/// len)` (`crate::host::write_mapped` of what shaders wrote), with the
/// guards' lock held from the opening until the bytes are in. `write` may
/// store only runs of the range (`crate::shadow`'s merge of what the card
/// changed): the range is what is told and opened, once.
///
/// Between the two another thread's guarding ([`guard`]: a refresh, the
/// submission's asking) could find the blocks just opened, report them
/// written, and make them read-only again, before our bytes went in.
/// Under Wine the write (a read of our own process into the title page,
/// which checks the page is writable first) then failed, piece by piece,
/// and what the shaders wrote never reached title memory; on Windows the
/// kernel's write goes through a read-only page and no guard sees it, so
/// the copies that took the block before it keep the old bytes. Either
/// way for good: the block stays clean.
pub(crate) fn our_write<R>(at: usize, len: usize, write: impl FnOnce() -> R) -> R {
    // What shaders wrote, put back: not final any longer
    // (`crate::finals`; a title copy done here was told so already).
    crate::finals::written(at, len, true);
    // Buffer objects of `crate::bufobj`'s class there leave it.
    crate::bufobj::layer_writes(at, len);
    // Textures of the title's events (`crate::texevents`) there: what the
    // card wrote through a view of the memory is in title memory only now,
    // so they are counted and uploaded again, as for [`writing`].
    crate::texevents::ours(at, len);
    let end = at.saturating_add(len);
    let mut g = guards();
    open(&mut g, at, end);
    #[cfg(feature = "diagnostics")]
    unobserve(at, end);
    let r = write();
    drop(g);
    // In the heap fed in the card's memory: the bytes go up to it too.
    crate::heapfeed::layer_wrote(at, len);
    r
}

/// Before the runtime writes title memory `[at, at + len)` (a file read into
/// it, a storage read and its decode into the destination): the guarded
/// blocks are opened and nothing is told yet. [`kernel_wrote`] follows when
/// the bytes are in.
pub fn kernel_write_begins(at: usize, len: usize) {
    write_begins(at, len);
}

/// After [`kernel_write_begins`]: the runtime's write into title memory
/// `[at, at + len)` is done, whole or in part.
pub fn kernel_wrote(at: usize, len: usize) {
    write_told(at, len);
}

// Reads of title memory in place and changes of its mapping keep apart
// where their bytes meet.
//
// The runtime does not change a mapping in one step. To unmap one page of
// a view it unmaps the whole view and maps what stays again
// (`xmem.rs` `unmap`), and a view it maps is a reservation until the next
// call commits it (`map`, then `commit`). For that moment pages the title
// never gave up are "reserved, never committed", and a thread reading
// them in place takes an access violation: two runs, in a read of
// a texture's memory that had asked whether it was all mapped and been
// told yes. Asking cannot help; not changing the mapping while such a read
// is under way does.
//
// Only where their bytes meet, not whatever memory each touches: with one
// lock over all of title memory each read in place waited for every
// change of mapping anywhere, and each change for the read under way.
// While the world streams in the title changes mappings 650-1,100 times a
// frame, many a page at a time (`XMemMapPhysicalPagesScatter` maps each
// page on its own). With the one lock the refreshes waited 203 ms of an 801
// ms frame for title memory to hold still; holding only the bytes touched,
// 0 ms of a 486 ms frame (medians, a pair of runs).

/// Reads of title memory in place under way, and changes of its mapping,
/// by the bytes they touch.
struct Spans {
    /// To tell them apart.
    next: u64,
    /// Reads under way: number, start and end.
    reads: Vec<(u64, usize, usize)>,
    /// Changes: number, start, end, and whether under way (else waiting for
    /// the reads over its bytes to end; no read begins over them meanwhile,
    /// so that one read after another cannot keep a change waiting).
    changes: Vec<(u64, usize, usize, bool)>,
    /// Threads waiting on [`SPANS_LEFT`].
    waiting: usize,
}

static SPANS: Mutex<Spans> = Mutex::new(Spans {
    next: 0,
    reads: Vec::new(),
    changes: Vec::new(),
    waiting: 0,
});

/// Told when a read or a change ends while a thread waits.
static SPANS_LEFT: std::sync::Condvar = std::sync::Condvar::new();

fn spans() -> std::sync::MutexGuard<'static, Spans> {
    SPANS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Waits until a read or a change ends (`what`: a read waiting, or a
/// change, at `at`, for [`crate::stall`]).
fn spans_wait(
    mut s: std::sync::MutexGuard<'static, Spans>,
    what: crate::stall::Doing,
    at: usize,
) -> std::sync::MutexGuard<'static, Spans> {
    let _noted = crate::stall::doing(what, at as u64);
    s.waiting += 1;
    let mut s = SPANS_LEFT.wait(s).unwrap_or_else(|e| e.into_inner());
    s.waiting -= 1;
    s
}

/// Whether `[a, b)` and `[c, d)` share a byte.
fn meet(a: usize, b: usize, c: usize, d: usize) -> bool {
    a < d && c < b
}

impl Spans {
    fn read(&mut self, at: usize, end: usize) -> Span {
        self.next += 1;
        self.reads.push((self.next, at, end));
        Span(self.next, false)
    }
}

/// A read's or a change's place in [`SPANS`] (its number, and whether a
/// change), given up when dropped.
struct Span(u64, bool);

impl Drop for Span {
    fn drop(&mut self) {
        let mut s = spans();
        if self.1 {
            s.changes.retain(|c| c.0 != self.0);
        } else if let Some(i) = s.reads.iter().position(|r| r.0 == self.0) {
            s.reads.swap_remove(i);
        }
        if s.waiting > 0 {
            SPANS_LEFT.notify_all();
        }
    }
}

/// Since the last frame-rate line: changes of title memory's mapping, the
/// microseconds they waited for reads in place, and those they were under
/// way.
pub(crate) static REMAPS: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// Since the last frame-rate line: views of title memory mapped and the
/// pages they show, views taken away and their pages, of those the views
/// taken away for a part of them only (the rest mapped again) and the
/// pages mapped again; then the faults of title threads in such a view's
/// gap, waited out and run again, and those that found the change ended
/// and the address mapped again ([`install_gap`]); then the views that
/// ended where the next page was of another section, where it was not at
/// the next place of the same section, and the pages mapped one by one
/// for lying over placeholders that could not be joined; then the views
/// taken away to be mapped again as part of a longer one.
pub(crate) static VIEW_CALLS: [std::sync::atomic::AtomicU64; 12] = [const { std::sync::atomic::AtomicU64::new(0) }; 12];
/// The lowest and the end of the highest address a change of mapping ever
/// held: a fault outside is not a gap's.
static CHANGED: [std::sync::atomic::AtomicUsize; 2] =
    [std::sync::atomic::AtomicUsize::new(usize::MAX), std::sync::atomic::AtomicUsize::new(0)];

/// Why a view of title memory ended short of the pages asked for
/// ([`title_memory_view_short`]).
#[derive(Clone, Copy)]
pub enum ViewShort {
    /// The next page is of another section (another allocation).
    Section,
    /// The next page is of the same section, not at the next place.
    Place,
    /// The pages lie over placeholders that could not be joined: mapped
    /// one by one.
    Placeholders,
    /// Not short: a neighbouring view was taken away and mapped again as
    /// part of this one.
    Joined,
}

/// A view of title memory ended short `n` times (or pages) for `why`.
pub fn title_memory_view_short(why: ViewShort, n: usize) {
    let i = match why {
        ViewShort::Section => 8,
        ViewShort::Place => 9,
        ViewShort::Placeholders => 10,
        ViewShort::Joined => 11,
    };
    VIEW_CALLS[i].fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
}
/// The runtime's views of title memory alive now.
pub(crate) static VIEWS_ALIVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The runtime mapped (`map`) or took away a view of `pages` pages of
/// title memory, and `alive` views are mapped now.
pub fn title_memory_view_call(map: bool, pages: usize, alive: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    let i = if map { 0 } else { 2 };
    VIEW_CALLS[i].fetch_add(1, Relaxed);
    VIEW_CALLS[i + 1].fetch_add(pages as u64, Relaxed);
    VIEWS_ALIVE.store(alive as u64, Relaxed);
}

/// The runtime took a view away for a part of it only and maps `again`
/// pages of it again where they were.
pub fn title_memory_view_cut(again: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    VIEW_CALLS[4].fetch_add(1, Relaxed);
    VIEW_CALLS[5].fetch_add(again as u64, Relaxed);
}

thread_local! {
    /// The changes of mapping this thread has under way or waits to make.
    static CHANGING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Windows cannot cut a mapped view: to change one page of a view of
/// several, the runtime takes the whole view away and maps the rest again
/// where it was, and for that moment the rest is not mapped either. On
/// the console those pages never stop being mapped. A thread that touches
/// one of them in the gap faults; this handler waits until the change over
/// the address has ended and has the instruction run again. The change may
/// have ended before the handler looks (the fault takes its time to get
/// here; one run died of a read whose page was mapped again by then):
/// an address inside what changes ever held that can be read, or written,
/// now is run again too. Anything else is not ours and goes on to the
/// next handler.
fn install_gap() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn on_gap(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let r = unsafe { &*(*info).ExceptionRecord };
        if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // (The thread that makes a change touches none of its bytes.)
        if CHANGING.get() != 0 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        use std::sync::atomic::Ordering::Relaxed;
        let (what, at) = (r.ExceptionInformation[0], r.ExceptionInformation[1]);
        const READ: usize = 0;
        const WRITE: usize = 1;
        if (what != READ && what != WRITE) || at < CHANGED[0].load(Relaxed) || at >= CHANGED[1].load(Relaxed) {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let held = |s: &Spans| s.changes.iter().any(|c| c.1 <= at && at < c.2);
        let mut s = spans();
        if held(&s) {
            while held(&s) {
                s = spans_wait(s, crate::stall::Doing::Handler, at);
            }
            drop(s);
            VIEW_CALLS[6].fetch_add(1, Relaxed);
            return EXCEPTION_CONTINUE_EXECUTION;
        }
        // Looked at under the spans' lock: no change begins meanwhile.
        let again = accessible(at, what == WRITE);
        drop(s);
        if again {
            VIEW_CALLS[7].fetch_add(1, Relaxed);
            EXCEPTION_CONTINUE_EXECUTION
        } else {
            EXCEPTION_CONTINUE_SEARCH
        }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: the handler only reads the spans and waits on them.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(on_gap));
    });
}

/// What the runtime holds while it changes what title memory shows
/// ([`title_memory_remapping`]).
pub struct Remapping {
    _held: Span,
    since: std::time::Instant,
}

impl Drop for Remapping {
    fn drop(&mut self) {
        REMAPS[2].fetch_add(self.since.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        CHANGING.set(CHANGING.get().saturating_sub(1));
    }
}

/// The runtime is about to map, unmap or move physical pages of title
/// memory `[at, at + len)`: until what it returns is dropped, no read of
/// those bytes in place is under way and none begins
/// ([`title_memory_reading`]). Taken around the whole change, the unmapping
/// and the mapping again, over all the bytes whose mapping it changes.
///
/// The caller (`larp_hle` `XMemMapPhysicalPages`) holds its mapping table
/// across this wait, so one change waiting for a reader holds up every
/// other mapping call; the time spent here shows as "ms of them waiting for
/// reads in place" in the mapping line of the frame report. The comment at
/// the call has the steps that lift it.
pub fn title_memory_remapping(at: usize, len: usize) -> Remapping {
    use std::sync::atomic::Ordering::Relaxed;
    install_gap();
    CHANGED[0].fetch_min(at, Relaxed);
    CHANGED[1].fetch_max(at.saturating_add(len), Relaxed);
    CHANGING.set(CHANGING.get() + 1);
    let started = std::time::Instant::now();
    let held = {
        let end = at.saturating_add(len);
        let mut s = spans();
        s.next += 1;
        let id = s.next;
        s.changes.push((id, at, end, false));
        while s.reads.iter().any(|r| meet(r.1, r.2, at, end))
            || s.changes.iter().any(|c| c.3 && meet(c.1, c.2, at, end))
        {
            s = spans_wait(s, crate::stall::Doing::ChangeWait, at);
        }
        if let Some(c) = s.changes.iter_mut().find(|c| c.0 == id) {
            c.3 = true;
        }
        Span(id, true)
    };
    REMAPS[0].fetch_add(1, Relaxed);
    REMAPS[1].fetch_add(started.elapsed().as_micros() as u64, Relaxed);
    Remapping {
        _held: held,
        since: std::time::Instant::now(),
    }
}

/// What a read of title memory in place holds ([`title_memory_reading`]).
pub struct Reading(#[allow(dead_code)] Span);

/// For reading title memory `[at, at + len)` in place: until what it
/// returns is dropped, the runtime changes no mapping of those bytes, so
/// memory found mapped stays mapped. Not to be taken twice by one thread,
/// nor held across anything that maps title memory.
pub fn title_memory_reading(at: usize, len: usize) -> Reading {
    let end = at.saturating_add(len);
    let mut s = spans();
    while s.changes.iter().any(|c| meet(c.1, c.2, at, end)) {
        s = spans_wait(s, crate::stall::Doing::ReadingWait, at);
    }
    Reading(s.read(at, end))
}

/// [`title_memory_reading`] if it can be had at once: `None` while the
/// runtime changes a mapping of those bytes (or waits to), for a caller
/// that has another way to read and would rather not wait.
pub fn title_memory_reading_now(at: usize, len: usize) -> Option<Reading> {
    let end = at.saturating_add(len);
    let mut s = spans();
    if s.changes.iter().any(|c| meet(c.1, c.2, at, end)) {
        return None;
    }
    Some(Reading(s.read(at, end)))
}

/// The runtime mapped or unmapped title memory `[at, at + len)`: what it
/// shows is new and read-write, so it is no longer guarded (nor known
/// unmapped).
pub fn title_memory_remapped(at: usize, len: usize) {
    // (Whatever was noted about these addresses speaks of bytes that are gone: the
    // epochs of the blocks they lay in move, so no span covering them is believed
    // clean on the strength of a hash taken before the remap.)
    bump_region_epochs(at, at.saturating_add(len));
    crate::finals::remapped(at, len);
    #[cfg(feature = "diagnostics")]
    let _counted = crate::vmcalls::remapped(len);
    unguarded(at, len);
}

/// The runtime takes the view over title memory `[at, at + len)` away and
/// maps the same pages again at the same addresses, as a part of another
/// view (Windows cannot cut a mapped view or make one longer: to change a
/// page beside these the runtime takes their view away whole). What the
/// bytes show does not change, for the title or for the card: no placed
/// texture arrives or goes. Only the protection is the new view's, read-write: the
/// guards there are given up, and the views the runtime told us of are
/// forgotten until it tells them again. Called before the view goes.
pub fn title_memory_view_again(at: usize, len: usize) {
    unguarded(at, len);
}

/// [`title_memory_remapped`] and [`title_memory_view_again`]: the views
/// told of `[at, at + len)` are forgotten and its guards given up.
fn unguarded(at: usize, len: usize) {
    // The views the runtime told us of there are no longer what it shows.
    crate::titleviews::views_gone(at, len);
    if len == 0 {
        return;
    }
    // (The views over these bytes are gone and others will take their place: any
    // span that believed them clean must ask again.)
    bump_region_epochs(at, at.saturating_add(len));
    let (first, last) = (at / BLOCK, at.saturating_add(len).div_ceil(BLOCK));
    let range = first..last;
    // Other bytes now, with their own protection.
    #[cfg(feature = "diagnostics")]
    if crate::writers::observing() {
        OBSERVED.lock().unwrap_or_else(|e| e.into_inner()).retain(|block, _| !range.contains(block));
    }
    let mut g = guards();
    // Single-block fast path (common for `XMemMapPhysicalPagesScatter`
    // single-page remaps): zero `Vec` allocations under `GUARDS`.
    if first + 1 == last {
        g.absent.remove(&first);
        g.views.remove(&first);
        if !g.hot.is_empty() {
            g.hot.remove(&first);
        }
        if !g.guarded_at.is_empty() {
            g.guarded_at.remove(&first);
        }
        if g.protected.remove(&first) {
            g.clean.remove(&first);
            let _opened = release_aliases(&mut g, first);
            #[cfg(feature = "diagnostics")]
            crate::vmcalls::aliases_released(_opened);
        }
        if !g.alias.is_empty()
            && let Some(shown) = g.alias.remove(&first)
        {
            for block in shown {
                if let Some(set) = g.alias_of.get_mut(&block) {
                    set.remove(&first);
                    if set.is_empty() {
                        g.alias_of.remove(&block);
                    }
                }
            }
        }
        return;
    }
    if !g.absent.is_empty() {
        let absent: Vec<usize> = g.absent.range(range.clone()).copied().collect();
        for block in absent {
            g.absent.remove(&block);
        }
    }
    if !g.views.is_empty() {
        let views: Vec<usize> = g.views.range(range.clone()).copied().collect();
        for block in views {
            g.views.remove(&block);
        }
    }
    if !g.hot.is_empty() || !g.guarded_at.is_empty() {
        let gone: Vec<usize> = g.hot.range(range.clone()).map(|(&b, _)| b).collect();
        for block in gone {
            g.hot.remove(&block);
        }
        let gone: Vec<usize> = g.guarded_at.range(range.clone()).map(|(&b, _)| b).collect();
        for block in gone {
            g.guarded_at.remove(&block);
        }
    }
    if !g.protected.is_empty() {
        let blocks: Vec<usize> = g.protected.range(range.clone()).copied().collect();
        for block in blocks {
            g.protected.remove(&block);
            g.clean.remove(&block);
            // Its aliases elsewhere still show the old pages, read-only by us.
            let _opened = release_aliases(&mut g, block);
            #[cfg(feature = "diagnostics")]
            crate::vmcalls::aliases_released(_opened);
        }
    }
    // Aliases mapped anew here are read-write and show other bytes now.
    if !g.alias.is_empty() {
        let aliases: Vec<usize> = g.alias.range(range).map(|(&a, _)| a).collect();
        for a in aliases {
            for block in g.alias.remove(&a).unwrap_or_default() {
                if let Some(set) = g.alias_of.get_mut(&block) {
                    set.remove(&a);
                    if set.is_empty() {
                        g.alias_of.remove(&block);
                    }
                }
            }
        }
    }
}

/// Whether [`install`] has registered the write-fault vectored handler.
static HANDLER_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Registers the handler that takes writes to guarded blocks, once, ahead
/// of the crash reporter's.
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH,
        EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn on_write(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let r = unsafe { &*(*info).ExceptionRecord };
        const WRITE: usize = 1;
        if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS
            || r.NumberParameters < 2
            || r.ExceptionInformation[0] != WRITE
        {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let at = r.ExceptionInformation[1];
        let _noted = crate::stall::doing(crate::stall::Doing::Handler, at as u64);
        // Held across both checks: another thread may have opened the block
        // since this one faulted, and a copy may have guarded it again since
        // (then it is ours again, not read-only for some other reason).
        let mut g = guards();
        // A block read-only only to name its writer ([`observe`]): it has
        // its protection back; a guard on it is still opened below. Under
        // the guards' lock, which `observe` holds while it makes blocks
        // read-only: asked before it, a thread that waited here for the lock
        // found the block made read-only again behind its answer, by a
        // refresh that followed another thread's write to the same block,
        // and passed the fault on as the title's own.
        #[cfg(feature = "diagnostics")]
        let observed = unobserve(at, at + 1);
        if open(&mut g, at, at + 1) {
            faulted(&mut g, at / BLOCK);
            // The writer log takes the locks of the title's events: not
            // under the guards'.
            drop(g);
            #[cfg(feature = "diagnostics")]
            crate::copystat::add(crate::copystat::C::GuardFaults, 1);
            #[cfg(feature = "diagnostics")]
            {
                *FAULTED.lock().unwrap_or_else(|e| e.into_inner()).entry(at / BLOCK).or_insert(0) += 1;
                // SAFETY: the system passes the faulting thread's context.
                crate::writers::fault(unsafe { (*info).ContextRecord }, at);
            }
            return EXCEPTION_CONTINUE_EXECUTION;
        }
        #[cfg(feature = "diagnostics")]
        if observed {
            drop(g);
            // SAFETY: the system passes the faulting thread's context.
            crate::writers::fault(unsafe { (*info).ContextRecord }, at);
            return EXCEPTION_CONTINUE_EXECUTION;
        }
        if writable(at) {
            EXCEPTION_CONTINUE_EXECUTION
        } else {
            EXCEPTION_CONTINUE_SEARCH
        }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: the handler only touches our guard state and protections.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(on_write));
        HANDLER_INSTALLED.store(true, Ordering::Release);
    });
}

/// Diagnostics, with `crate::writers::observing`: blocks of write-watched
/// memory made read-only after a refresh took them, with the protection
/// they had, only so that the first write to each is a fault whose writer
/// can be named. Nothing a copy holds depends on them.
#[cfg(feature = "diagnostics")]
static OBSERVED: Mutex<BTreeMap<usize, u32>> = Mutex::new(BTreeMap::new());

/// A refresh asked about title memory `[start, end)`: with
/// `crate::writers::observing`, its blocks that are not view memory (which
/// has its guards) are made read-only until their next write.
///
/// A write the kernel makes for the title into such a block fails, as into
/// a guarded one; the runtime's own are announced ([`writing`]), and one
/// that races a refresh on another thread can still find the block
/// read-only again.
#[cfg(feature = "diagnostics")]
pub(crate) fn observe(start: usize, end: usize) {
    use windows_sys::Win32::System::Memory::{PAGE_READONLY, PAGE_READWRITE, VirtualProtect};
    if !crate::writers::observing() || start >= end {
        return;
    }
    let g = guards();
    let mut observed = OBSERVED.lock().unwrap_or_else(|e| e.into_inner());
    for block in start / BLOCK..end.div_ceil(BLOCK) {
        if g.protected.contains(&block) || g.absent.contains(&block) || g.views.contains(&block) || observed.contains_key(&block) {
            continue;
        }
        let mut old = 0;
        // SAFETY: title memory; only its protection changes.
        if unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, PAGE_READONLY, &mut old) } == 0 {
            continue;
        }
        if old == PAGE_READWRITE {
            observed.insert(block, old);
        } else {
            // Not plain read-write memory: as it was.
            // SAFETY: as above.
            unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, old, &mut old) };
        }
    }
}

/// Gives the blocks of `[start, end)` made read-only by [`observe`] their
/// protection back; whether any was.
#[cfg(feature = "diagnostics")]
fn unobserve(start: usize, end: usize) -> bool {
    use windows_sys::Win32::System::Memory::VirtualProtect;
    if !crate::writers::observing() {
        return false;
    }
    let mut observed = OBSERVED.lock().unwrap_or_else(|e| e.into_inner());
    let blocks: Vec<(usize, u32)> = observed.range(start / BLOCK..end.div_ceil(BLOCK)).map(|(&b, &p)| (b, p)).collect();
    for &(block, protection) in &blocks {
        observed.remove(&block);
        let mut old = 0;
        // SAFETY: title memory; only its protection changes.
        unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, protection, &mut old) };
    }
    !blocks.is_empty()
}

/// Diagnostics: guard faults taken per block since the start.
#[cfg(feature = "diagnostics")]
static FAULTED: Mutex<std::collections::BTreeMap<usize, u64>> = Mutex::new(std::collections::BTreeMap::new());

/// Whether `at` is committed memory that can be read now, or written with
/// `write` (read-only memory is another handler's: a guard's).
fn accessible(at: usize, write: bool) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_READONLY, PAGE_READWRITE,
        VirtualQuery,
    };
    // SAFETY: plain data filled in by the query.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    let n = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
    let can = match info.Protect {
        PAGE_READWRITE | PAGE_EXECUTE_READWRITE => true,
        PAGE_READONLY | PAGE_EXECUTE_READ => !write,
        _ => false,
    };
    n != 0 && info.State == MEM_COMMIT && can
}

/// Whether `at` is committed read-write memory now.
fn writable(at: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualQuery,
    };
    // SAFETY: plain data filled in by the query.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    let n = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
    n != 0 && info.State == MEM_COMMIT && info.Protect == PAGE_READWRITE
}

/// Diagnostics: every call of the kernel's write watch by the page range it
/// asked about, so the calls a report counts are named: each range by the
/// host copies' spans asked in it and the creation each lies in.
#[cfg(feature = "diagnostics")]
pub(crate) mod calls {
    use std::collections::{BTreeSet, HashMap};
    use std::sync::Mutex;

    use super::PAGE;

    /// (site, first page, last page, failed) -> calls since the last report.
    static CALLS: Mutex<Option<HashMap<(u8, usize, usize, bool), u64>>> = Mutex::new(None);

    /// (first page, last page) -> the spans `(start, end)` of the host
    /// copies asked about in that range since the last report (at most
    /// [`SPANS`]), and whether others were left out.
    type Covered = HashMap<(usize, usize), (BTreeSet<(usize, usize)>, bool)>;
    static COVERED: Mutex<Option<Covered>> = Mutex::new(None);

    /// The spans kept per range.
    const SPANS: usize = 4;

    pub(super) fn note(site: u8, first: usize, last: usize, failed: bool) {
        let mut map = CALLS.lock().unwrap_or_else(|e| e.into_inner());
        *map.get_or_insert_with(HashMap::new).entry((site, first, last, failed)).or_insert(0) += 1;
    }

    /// A host copy's span `[start, end)` was asked about in the kernel call
    /// over pages `[first, last)`.
    pub(super) fn covered(first: usize, last: usize, start: usize, end: usize) {
        let mut map = COVERED.lock().unwrap_or_else(|e| e.into_inner());
        let (spans, more) = map.get_or_insert_with(HashMap::new).entry((first, last)).or_default();
        if spans.len() < SPANS || spans.contains(&(start, end)) {
            spans.insert((start, end));
        } else {
            *more = true;
        }
    }

    /// The spans `ranges` of an asking ahead, each under the page range of
    /// `ahead` (the kernel calls that asking made) that holds it.
    pub(super) fn covering(ahead: &[(usize, usize)], ranges: &[(usize, usize)]) {
        for &(start, end) in ranges {
            if start >= end {
                continue;
            }
            let (first, last) = (start / PAGE, end.div_ceil(PAGE));
            if let Some(&(a, b)) = ahead.iter().find(|&&(a, b)| a <= first && last <= b) {
                covered(a, b, start, end);
            }
        }
    }

    /// A span in words: its start and size, and the creation it lies in
    /// (`crate::bufobj::seen`: start, size, flags, what became of it, its
    /// creator), or none.
    fn span_words(start: usize, end: usize) -> String {
        let at = format!("{start:#x}+{:#x}", end - start);
        match crate::bufobj::seen::holding(start) {
            Some(d) if d.start == start && d.len == end - start => format!("{at}, the creation of {}", d.words()),
            Some(d) => format!("{at}, in the creation of {}", d.words()),
            None => format!("{at}, in no creation"),
        }
    }

    /// The ranges asked most since the last report, with where they lie and
    /// the copies asked about in them.
    pub(crate) fn report(frames: f64) {
        let Some(map) = CALLS.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let covered = COVERED.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
        let total: u64 = map.values().sum();
        let mut rows: Vec<_> = map.into_iter().collect();
        rows.sort_by_key(|&(k, n)| (std::cmp::Reverse(n), k));
        let distinct = rows.len();
        let words: Vec<String> = rows
            .iter()
            .take(16)
            .map(|&((site, first, last, failed), n)| {
                let (start, len) = (first * PAGE, (last - first) * PAGE);
                let copies = match covered.get(&(first, last)) {
                    Some((spans, more)) if !spans.is_empty() => format!(
                        "copies {}{}",
                        spans.iter().map(|&(a, b)| span_words(a, b)).collect::<Vec<_>>().join(" | "),
                        if *more { " | and others" } else { "" },
                    ),
                    _ => "no copy named".to_owned(),
                };
                format!(
                    "{:.2} a frame {start:#x}+{len:#x} {} ({}{}; {copies})",
                    n as f64 / frames,
                    if site == 0 { "in the submission's one asking" } else { "by a refresh alone" },
                    crate::regions::describe(crate::regions::base_of(start)),
                    if failed { ", refused by the kernel" } else { "" },
                )
            })
            .collect();
        tracing::debug!(
            "  write watch calls by the range asked, per frame {:.1} over {distinct} distinct ranges; the most asked: {}",
            total as f64 / frames,
            words.join("; "),
        );
    }
}

#[cfg(test)]
mod adaptive_hot_tests {
    #[test]
    fn adaptive_hot_window_scales_and_clamps_by_frame_time() {
        assert!((super::adaptive_hot_ms(5.0) - 20.0).abs() < 1e-6);
        assert!((super::adaptive_hot_ms(16.0) - 28.0).abs() < 1e-6);
        assert!((super::adaptive_hot_ms(33.3) - 58.275).abs() < 1e-6);
        assert!((super::adaptive_hot_ms(65.0) - 113.75).abs() < 1e-6);
        assert!((super::adaptive_hot_ms(150.0) - 200.0).abs() < 1e-6);
    }

    /// Unset under Wine, a block rests a fixed 20 ms; adaptive only
    /// when asked for.
    #[test]
    fn wine_rests_a_fixed_20_ms_unless_asked() {
        use super::{HotPolicy, hot_policy_for};
        use std::time::Duration;
        assert_eq!(
            hot_policy_for(None, true),
            HotPolicy::Fixed(Duration::from_millis(20))
        );
        assert_eq!(
            hot_policy_for(Some(" Adaptive "), true),
            HotPolicy::Adaptive
        );
        assert_eq!(hot_policy_for(Some("adaptive"), false), HotPolicy::Adaptive);
        assert_eq!(
            hot_policy_for(Some("adapt"), true),
            HotPolicy::Fixed(Duration::from_millis(20))
        );
    }

    /// Negative, infinite and not-a-number values keep the default, as any
    /// other text that is not a number does; `0` and a positive value apply.
    #[test]
    fn invalid_hot_values_keep_the_default() {
        use super::{HotPolicy, hot_policy_for};
        use std::time::Duration;
        let mut wrong = Vec::new();
        for text in [
            "NaN", "nan", "NAN", "inf", "-inf", "infinity", "1e400", "-1e400", "-1", "-0.5",
            "fast", "",
        ] {
            for (wine, default) in [
                (true, HotPolicy::Fixed(super::WINE_HOT)),
                (false, HotPolicy::Off),
            ] {
                let policy = hot_policy_for(Some(text), wine);
                if policy != default {
                    wrong.push((text, wine, policy));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "not the default (text, wine, policy): {wrong:?}"
        );
        assert_eq!(hot_policy_for(None, false), HotPolicy::Off);
        assert_eq!(hot_policy_for(Some("0"), true), HotPolicy::Off);
        assert_eq!(hot_policy_for(Some("-0"), true), HotPolicy::Off);
        assert_eq!(hot_policy_for(Some("0.0"), true), HotPolicy::Off);
        assert_eq!(hot_policy_for(Some("1e-7"), true), HotPolicy::Off);
        assert_eq!(
            hot_policy_for(Some("+500"), true),
            HotPolicy::Fixed(Duration::from_millis(500))
        );
        assert_eq!(
            hot_policy_for(Some(" 500 "), true),
            HotPolicy::Fixed(Duration::from_millis(500))
        );
        assert_eq!(
            hot_policy_for(Some("250"), false),
            HotPolicy::Fixed(Duration::from_millis(250))
        );
        assert_eq!(
            hot_policy_for(Some("1e9"), true),
            HotPolicy::Fixed(Duration::from_secs(10))
        );
    }
}

#[cfg(test)]
mod tests {
    /// A page's sub entry is what a refresh trusts to copy less than the whole
    /// page, so the three things it has to get right are pinned: bits of one asking
    /// collect into one entry, a newer asking replaces the entry and names the one
    /// it displaced, and an entry whose bits are meaningless says "all of it" rather
    /// than nothing.
    #[test]
    fn a_pages_sub_entry_collects_one_askings_bits_and_names_the_one_it_replaced() {
        let mut sub = BTreeMap::new();
        // (The first group of the page, at asking 5, which had last been noted at
        // asking 3.)
        record_sub_entry(&mut sub, 40, 5, 3, 0b0011);
        assert_eq!(sub[&40], (5, 3, 0b0011), "the entry names its asking and the one before");

        // (Another group of the same page in the same asking joins it.)
        record_sub_entry(&mut sub, 40, 5, 5, 0b1000);
        assert_eq!(sub[&40], (5, 3, 0b1011), "the same asking joins bits");

        // (A later asking starts a new entry and pushes the older asking down.)
        record_sub_entry(&mut sub, 40, 9, 5, 0b0100);
        assert_eq!(sub[&40], (9, 5, 0b0100), "a newer asking replaces, remembering the older");

        // (A page whose bits are no longer usable says so by naming every
        // sub-page, keeping the asking the bits were displaced from.)
        promote_sub_whole(&mut sub, 40, 12, 9);
        assert_eq!(sub[&40], (12, 9, u16::MAX), "whole, with the asking it displaces kept");
        // (An entry of the very same asking keeps its own predecessor rather than
        // the one the caller passes, which is the asking the bits belonged to.)
        let mut one = BTreeMap::new();
        record_sub_entry(&mut one, 7, 4, 0, 0b0001);
        promote_sub_whole(&mut one, 7, 4, 0);
        assert_eq!(one[&7], (4, 0, u16::MAX), "the same asking: the entry's own predecessor");
    }

    /// What the epoch hash is promised, and the only thing a refresh skip rests on:
    /// a hash over a range moves when a block inside it is marked, does not move when
    /// a block outside it is, and two ranges sharing no block are not confused for each
    /// other. A mark over more than the whole table moves every counter, so every
    /// hash moves - the remap-of-gigabytes case, where "nothing here is known" is the
    /// right answer rather than a missed one.
    #[test]
    fn an_epoch_hash_moves_for_the_blocks_it_covers_and_for_nobody_else() {
        let shift = region_shift();
        let block = |n: usize| n << shift;
        // (Blocks far from every other case: the table is one for the process, and
        // another test in this binary may be marking epochs of its own.)
        let inside = (block(100_000), block(100_000) + (1 << shift));
        let neighbour = (block(100_400), block(100_400) + (1 << shift));
        let (was_in, was_neighbour) = (region_epoch(inside.0, inside.1), region_epoch(neighbour.0, neighbour.1));

        bump_region_epochs(inside.0, inside.1);
        assert_ne!(region_epoch(inside.0, inside.1), was_in, "a mark inside the range moves its hash");
        assert_eq!(
            region_epoch(neighbour.0, neighbour.1), was_neighbour,
            "and leaves a neighbour's alone"
        );

        // A mark on the block between two ranges moves neither: the hash is of the
        // blocks the range covers, not of the address around it.
        let (a, b) = (block(200_000), block(200_002));
        let (was_a, was_b) = (
            region_epoch(a, a + (1 << shift)),
            region_epoch(b, b + (1 << shift)),
        );
        bump_region_epochs(a + (1 << shift), a + 2 * (1 << shift));
        assert_eq!(region_epoch(a, a + (1 << shift)), was_a, "the block between is not the range's");
        assert_eq!(region_epoch(b, b + (1 << shift)), was_b);
        // The hash is of the counters, not of the addresses, so two untouched blocks
        // hash the same - which costs nothing, because what a refresh compares is the
        // same range's hash at two times, and a mark anywhere in it moves that.
        assert_eq!(was_a, was_b, "equal content hashes equal");
        bump_region_epochs(a, a + (1 << shift));
        assert_ne!(
            region_epoch(a, a + (1 << shift)),
            region_epoch(b, b + (1 << shift)),
            "and once one of them is marked, they part"
        );

        let before = region_epoch(inside.0, inside.1);
        bump_region_epochs(0, REGION_BUCKETS << shift);
        assert_ne!(
            region_epoch(inside.0, inside.1), before,
            "a mark over the whole table moves every range's hash"
        );
    }

    /// The step is part of what an entry of the answer means. A report as wide as a
    /// tracked page - the common case, for memory committed the way the title's is -
    /// says *somewhere in this page*, and bits naming one 4 KiB of it would tell a
    /// refresh to carry 4 KiB of a page whose other 60 KiB the title overwrote: the
    /// stale bytes stay in the picture, which is the one thing the copy exists to
    /// prevent. A report at the kernel's own page may say one sub-page, and does.
    #[test]
    fn a_report_wider_than_a_tracked_page_names_all_of_it() {
        // (The two boundaries, said rather than assumed: only a step at least as wide
        // as a tracked page is treated as naming the whole of one.)
        assert_eq!(page_bits(PAGE * 3, true), u16::MAX, "a 64 KiB step: the whole page");
        assert_eq!(page_bits(PAGE * 7 + 9 * KERNEL_PAGE, true), u16::MAX, "wherever in it the entry points");
        assert_eq!(page_bits(PAGE * 7 + 5 * KERNEL_PAGE, false), 1 << 5, "a 4 KiB step: the sub-page it names");
        assert_eq!(page_bits(PAGE * 7, false), 1, "and the first of them");

        // (The whole path, which is what a refresh reads: a coarse answer leaves a
        // page note whose bits name every sub-page, so nothing downstream can cut the
        // copy to a quarter sixteenth of it.)
        let coarse = pages_of_answer(&[PAGE * 3, PAGE * 4 + 3 * KERNEL_PAGE], PAGE);
        assert_eq!(coarse, vec![(3, u16::MAX), (4, u16::MAX)], "a 64 KiB answer: two whole pages");
        let fine = pages_of_answer(&[PAGE * 3 + 2 * KERNEL_PAGE, PAGE * 3 + 9 * KERNEL_PAGE], KERNEL_PAGE);
        assert_eq!(fine, vec![(3, (1 << 2) | (1 << 9))], "a 4 KiB answer: one page, two of its sub-pages");

        // (And what a refresh ends up reading: the notes a coarse answer leaves name
        // every sub-page, so nothing downstream can cut the copy to a sixteenth.)
        let mut written = crate::shadow::WrittenPages::new();
        let mut sub = BTreeMap::new();
        record_pages(&mut written, &mut sub, &coarse, 11, true);
        assert_eq!(written.get(&3).copied(), Some(11), "both pages noted");
        assert_eq!(written.get(&4).copied(), Some(11), "at this asking");
        assert_eq!(sub[&3], (11, 0, u16::MAX), "the entry at the page's start");
        assert_eq!(sub[&4], (11, 0, u16::MAX), "and the one pointing inside the page");
        // (A whole page the guards vouched for, which is the other way a page gets
        // noted: with bits on its entry names every sub-page, whatever the answer of
        // some earlier, finer asking said.)
        let mut written = crate::shadow::WrittenPages::new();
        let mut sub = BTreeMap::new();
        record_pages(&mut written, &mut sub, &[(5, 1 << 3)], 12, true);
        record_pages(&mut written, &mut sub, &[(5, u16::MAX)], 13, false);
        if dirty4k() {
            assert_eq!(sub[&5], (13, 12, u16::MAX), "the guards' page: whole, and the asking it displaces kept");
        }
    }

    /// The answer's room, in entries: sixteen per console page while the kernel
    /// has never reported a step (what every ask reserved before any report was
    /// believed), one per console page at the allocation granularity it answers
    /// at for memory committed like the title's - and never finer than the
    /// kernel's own page, whatever a report claims.
    #[test]
    fn the_answer_is_sized_by_the_step_the_kernel_reports() {
        // (Pages, not bytes: 8 console pages of range.)
        let (worst, by_report) = room_for(0, 8, 0);
        assert_eq!(worst, 8 * PAGE / KERNEL_PAGE, "never heard of a step");
        assert!(!by_report, "and so nothing to be wrong about");
        let (one, by_report) = room_for(0, 8, PAGE);
        assert_eq!(one, 8, "one entry per console page at its own granularity");
        assert!(by_report, "a reported step can be too small, and is retried");
        assert_eq!(
            room_for(0, 8, KERNEL_PAGE).0,
            room_for(0, 8, 0).0,
            "the kernel's page is the worst case either way"
        );
        assert_eq!(
            room_for(0, 8, KERNEL_PAGE / 16).0,
            room_for(0, 8, 0).0,
            "a step finer than the kernel's page is not believed"
        );
        assert_eq!(room_for(0, 3, PAGE).0, 3, "three pages, three entries");
        assert_eq!(
            room_for(0, 3, PAGE * 4).0,
            1,
            "a range shorter than one step still holds one entry"
        );
    }

    /// The retry is what makes the smaller buffer safe. A report is only ever
    /// believed after an ask that named it, so: the first ask of a run is sized
    /// the way every ask used to be; the report it hands back sizes the next; and
    /// if that next one turns out to have needed more room, it is asked again
    /// wide - twice in total, never three times, and the second failure is the
    /// old failure that sends the caller to the guards.
    #[test]
    fn a_report_too_small_costs_one_wider_ask_and_nothing_else() {
        GRANULARITY.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut found: Vec<usize> = Vec::new();
        let mut stale = 0u32;
        let mut sized: Vec<usize> = Vec::new();

        // The first ask: worst-case room, and it reports the allocation
        // granularity, which every later ask is sized by.
        let asked = ask_sized(0, 8, &mut found, &mut stale, |_, c, g| {
            sized.push(*c);
            *g = PAGE as u32;
            false
        });
        let (count, step) = asked.expect("the wide ask answered");
        assert_eq!((count, step), (room_for(0, 8, 0).0, PAGE as u32), "the answer's size and step come back from the ask");
        assert_eq!(sized, vec![room_for(0, 8, 0).0], "the first ask is the wide one");
        assert_eq!(reported(), PAGE, "and its step is believed from now on");

        // The next ask is sized by that report, fails for want of room, and is
        // asked again wide - and answers.
        sized.clear();
        let asked = ask_sized(0, 8, &mut found, &mut stale, |_, c, g| {
            sized.push(*c);
            *g = PAGE as u32;
            sized.len() == 1 // the report-sized ask is the one out of room
        });
        assert!(asked.is_some(), "the retry answered");
        assert_eq!(
            sized,
            vec![room_for(0, 8, PAGE).0, room_for(0, 8, 0).0],
            "report-sized first, then the worst case; two asks, not three"
        );
        assert_eq!(reported(), PAGE, "and the step is believed again after it");

        // A failure with no report to blame is one ask, and the guards: exactly
        // what it was before the answer was ever sized by a step.
        GRANULARITY.store(0, std::sync::atomic::Ordering::Relaxed);
        sized.clear();
        let asked = ask_sized(0, 8, &mut found, &mut stale, |_, c, _g| {
            sized.push(*c);
            true
        });
        assert!(asked.is_none(), "still a failure");
        assert_eq!(sized.len(), 1, "asked once, with nothing reported to retry");
        GRANULARITY.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    use super::*;

    fn empty_guards() -> Guards {
        Guards {
            protected: BTreeSet::new(),
            clean: BTreeSet::new(),
            absent: BTreeSet::new(),
            alias: BTreeMap::new(),
            alias_of: BTreeMap::new(),
            views: BTreeSet::new(),
            guarded_at: BTreeMap::new(),
            hot: BTreeMap::new(),
        }
    }

    #[test]
    fn normalize_ahead_and_ahead_covers_match_page_union() {
        // Empty
        let mut ahead = Vec::new();
        normalize_ahead(&mut ahead);
        assert!(ahead.is_empty());
        assert!(!ahead_covers(&ahead, 0, 1));
        assert!(!ahead_covers(&ahead, 0, 0));

        // Unsorted, overlapping, nested, and adjacent runs normalize to disjoint sorted spans.
        let mut ahead = vec![(20, 30), (5, 10), (10, 15), (7, 12), (25, 40), (50, 55)];
        normalize_ahead(&mut ahead);
        assert_eq!(ahead, vec![(5, 15), (20, 40), (50, 55)]);

        assert!(ahead_covers(&ahead, 5, 15));
        assert!(ahead_covers(&ahead, 8, 12));
        assert!(ahead_covers(&ahead, 20, 40));
        assert!(ahead_covers(&ahead, 50, 55));
        assert!(!ahead_covers(&ahead, 4, 10));
        assert!(!ahead_covers(&ahead, 14, 16));
        assert!(!ahead_covers(&ahead, 15, 20));
        assert!(!ahead_covers(&ahead, 54, 56));
        // Explicit boundary cases: empty, reversed, spanning two adjacent runs,
        // touching an endpoint without containment, and arithmetic near usize::MAX.
        assert!(ahead_covers(&ahead, 5, 5));
        assert!(ahead_covers(&ahead, 15, 15));
        assert!(!ahead_covers(&ahead, 16, 16));
        assert!(!ahead_covers(&ahead, 0, 0));
        assert!(!ahead_covers(&ahead, 12, 8));
        assert!(!ahead_covers(&ahead, 20, 19));
        // Touching endpoints without being contained:
        assert!(!ahead_covers(&ahead, 4, 5));
        assert!(!ahead_covers(&ahead, 15, 16));
        assert!(!ahead_covers(&ahead, 4, 6));
        assert!(!ahead_covers(&ahead, 14, 16));
        assert!(!ahead_covers(&ahead, 19, 21));
        assert!(!ahead_covers(&ahead, 39, 41));
        // Spanning two adjacent runs merged by normalize_ahead ((5, 10) + (10, 15) -> (5, 15)):
        assert!(ahead_covers(&ahead, 8, 12));
        assert!(ahead_covers(&ahead, 5, 15));
        // Spanning across a 1-page gap between disjoint runs ((15, 20) gap):
        assert!(!ahead_covers(&ahead, 14, 21));

        // Arithmetic near usize::MAX:
        let max = usize::MAX;
        let mut hi = vec![(max - 20, max - 10), (max - 10, max), (max - 15, max - 5)];
        normalize_ahead(&mut hi);
        assert_eq!(hi, vec![(max - 20, max)]);
        assert!(ahead_covers(&hi, max - 20, max));
        assert!(ahead_covers(&hi, max - 1, max));
        assert!(ahead_covers(&hi, max, max));
        assert!(!ahead_covers(&hi, max - 21, max));
        assert!(!ahead_covers(&hi, max, max - 1));
        let mut hi_set: BTreeSet<usize> = (max - 4..max).collect();
        assert_eq!(first_missing(&hi_set, max - 4, max), max);
        assert_eq!(missing_runs(&hi_set, max - 4, max), Vec::new());
        hi_set.remove(&(max - 2));
        assert_eq!(first_missing(&hi_set, max - 4, max), max - 2);
        assert_eq!(missing_runs(&hi_set, max - 4, max), vec![(max - 2, max - 1)]);
        assert_eq!(first_missing(&hi_set, max, max), max);
        assert_eq!(missing_runs(&hi_set, max, max), Vec::new());

        // Randomized equivalence: normalize_ahead, incremental insert_ahead_run,
        // and ahead_covers vs exact page-union coverage.
        let mut seed = 0x5EED_CAFE_1234_5678u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..500 {
            let mut covered = [false; 128];
            let mut raw = Vec::new();
            let mut incremental = Vec::new();
            let count = (next() % 16) as usize;
            for _ in 0..count {
                let a = (next() % 120) as usize;
                let len = 1 + (next() % 16) as usize;
                let b = (a + len).min(128);
                raw.push((a, b));
                insert_ahead_run(&mut incremental, a, b);
                for slot in &mut covered[a..b] {
                    *slot = true;
                }
            }
            let mut norm = raw;
            normalize_ahead(&mut norm);
            assert_eq!(incremental, norm);
            for w in norm.windows(2) {
                assert!(w[0].0 < w[0].1);
                assert!(w[0].1 < w[1].0);
            }
            for _ in 0..64 {
                let a = (next() % 128) as usize;
                let b = (a + 1 + (next() % 20) as usize).min(128);
                let expected = covered[a..b].iter().all(|&c| c);
                assert_eq!(ahead_covers(&norm, a, b), expected, "norm={norm:?} query=({a},{b})");
            }
        }
    }

    #[test]
    fn ask_once_uncovered_normalizes_incrementally_and_counts_kernel_asks() {
        let p = |page: usize| page * PAGE;

        // 1. Adjacent asks merge immediately so a later query spanning their union issues 0 extra asks.
        let mut ahead = Vec::new();
        let mut asks = 0usize;
        let added = ask_uncovered(
            &mut ahead,
            &[(p(10), p(20)), (p(20), p(30)), (p(15), p(25))],
            |_| false,
            |_, _| {
                asks += 1;
                true
            },
        );
        assert_eq!(ahead, vec![(10, 30)]);
        assert_eq!(asks, 2);
        assert_eq!(added, vec![(10, 20), (20, 30)]);

        // 2. Partially overlapping asks merge immediately so a third range covered by their union issues 0 asks.
        let mut ahead = Vec::new();
        let mut asks = 0usize;
        let added = ask_uncovered(
            &mut ahead,
            &[(p(10), p(22)), (p(18), p(30)), (p(12), p(28))],
            |_| false,
            |_, _| {
                asks += 1;
                true
            },
        );
        assert_eq!(ahead, vec![(10, 30)]);
        assert_eq!(asks, 2);
        assert_eq!(added, vec![(10, 22), (18, 30)]);

        // 3. Nested, disjoint, empty, reversed, out-of-order, pre-existing ahead, and known-view ranges.
        let mut ahead = vec![(100, 110)];
        let mut asks = 0usize;
        let mut views = 0usize;
        let added = ask_uncovered(
            &mut ahead,
            &[
                (p(50), p(50)),       // empty -> ignored
                (p(60), p(55)),       // reversed -> ignored
                (p(102), p(108)),     // nested inside pre-existing ahead -> 0 asks
                (p(40), p(50)),       // out-of-order disjoint -> ask #1
                (p(42), p(48)),       // nested inside newly added (40, 50) -> 0 asks
                (p(10), p(20)),       // out-of-order before (40, 50) -> ask #2
                (p(70), p(75)),       // known view -> skipped without ask
                (p(110), p(120)),     // adjacent to pre-existing (100, 110) -> ask #3, merges to (100, 120)
                (p(105), p(115)),     // spans pre-existing + newly added -> covered, 0 asks
                (p(200), p(210)),     // failed kernel ask -> not added
            ],
            |first| {
                if first == 70 {
                    views += 1;
                    true
                } else {
                    false
                }
            },
            |first, _last| {
                asks += 1;
                first != 200
            },
        );
        assert_eq!(ahead, vec![(10, 20), (40, 50), (100, 120)]);
        assert_eq!(views, 1);
        assert_eq!(asks, 4); // (40,50), (10,20), (110,120), failed (200,210)
        assert_eq!(added, vec![(40, 50), (10, 20), (110, 120)]);

        // 4. Address arithmetic near usize::MAX (div_ceil(PAGE) must not overflow).
        let mut ahead = Vec::new();
        let mut asks = 0usize;
        let top_start = usize::MAX - 2 * PAGE + 1;
        let added = ask_uncovered(
            &mut ahead,
            &[(top_start, usize::MAX)],
            |_| false,
            |_, _| {
                asks += 1;
                true
            },
        );
        assert_eq!(asks, 1);
        let expected_pair = (top_start / PAGE, usize::MAX.div_ceil(PAGE));
        assert_eq!(ahead, vec![expected_pair]);
        assert_eq!(added, vec![expected_pair]);
        assert!(ahead_covers(&ahead, expected_pair.0, expected_pair.1));
    }

    #[test]
    fn only_committed_memory_that_is_no_view_is_other_memory() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_FREE, MEM_MAPPED, MEM_PRIVATE, MEM_RESERVE};
        assert_eq!(piece_of(MEM_COMMIT, MEM_MAPPED), Piece::View);
        // A thread's stack, a heap.
        assert_eq!(piece_of(MEM_COMMIT, MEM_PRIVATE), Piece::Other);
        assert_eq!(piece_of(MEM_RESERVE, MEM_MAPPED), Piece::Hole);
        assert_eq!(piece_of(MEM_RESERVE, MEM_PRIVATE), Piece::Hole);
        assert_eq!(piece_of(MEM_FREE, 0), Piece::Hole);
    }

    #[test]
    fn a_block_with_a_page_of_other_memory_in_it_is_other_memory() {
        let b = BLOCK;
        // A view, then another allocation, then a view.
        let regions = [(10 * b, 12 * b, Piece::View), (12 * b, 14 * b, Piece::Other), (14 * b, 16 * b, Piece::View)];
        assert_eq!(block_runs(10, 16, &regions), [(10, 12, Piece::View), (12, 14, Piece::Other), (14, 16, Piece::View)]);
        // Regions that meet inside a block: the block is the later kind.
        let regions = [(10 * b, 11 * b + 4096, Piece::View), (11 * b + 4096, 13 * b, Piece::Other)];
        assert_eq!(block_runs(10, 13, &regions), [(10, 11, Piece::View), (11, 13, Piece::Other)]);
        // A view with a hole in a block stays a view for `protect_run` to
        // try, and what no region names is a hole.
        let regions = [(10 * b, 10 * b + 4096, Piece::Hole), (10 * b + 4096, 11 * b, Piece::View)];
        assert_eq!(block_runs(10, 12, &regions), [(10, 11, Piece::View), (11, 12, Piece::Hole)]);
        // Regions that reach outside the run are cut to it.
        assert_eq!(block_runs(10, 12, &[(0, 100 * b, Piece::View)]), [(10, 12, Piece::View)]);
        assert_eq!(block_runs(10, 10, &[]), []);
    }

    /// Against real memory: a view with another allocation right behind it,
    /// guarded as one run. The view's blocks are made read-only and noted;
    /// the other allocation keeps its protection and is in no set.
    #[test]
    fn a_run_from_a_view_into_other_memory_guards_the_view_alone() {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION,
            MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFileEx, PAGE_READONLY, PAGE_READWRITE, UnmapViewOfFile, VirtualAlloc,
            VirtualFree, VirtualQuery,
        };
        let half = 4 * BLOCK;
        let protection = |at: usize| {
            // SAFETY: plain data filled in by the query.
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: a valid out pointer of the right size.
            unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
            info.Protect
        };
        // SAFETY: memory of this test's own, given back below.
        unsafe {
            let mapping =
                CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, half as u32, std::ptr::null());
            assert!(!mapping.is_null());
            // An address with room for both: found by reserving it, then
            // given back and taken again as a view and an allocation (another
            // thread may take it in between, so a few tries).
            let mut placed = None;
            for _ in 0..64 {
                let base = VirtualAlloc(std::ptr::null(), 2 * half, MEM_RESERVE, PAGE_READWRITE) as usize;
                assert_ne!(base, 0);
                VirtualFree(base as *mut _, 0, MEM_RELEASE);
                let view = MapViewOfFileEx(mapping, FILE_MAP_ALL_ACCESS, 0, 0, half, base as *const _);
                if view.Value.is_null() {
                    continue;
                }
                let other = VirtualAlloc((base + half) as *const _, half, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
                if other.is_null() {
                    UnmapViewOfFile(view);
                    continue;
                }
                placed = Some(base);
                break;
            }
            let base = placed.expect("a view with an allocation right behind it");
            let first = base / BLOCK;
            assert_eq!(pieces(first, first + 8), [(first, first + 4, Piece::View), (first + 4, first + 8, Piece::Other)]);

            let mut g = empty_guards();
            protect_views(&mut g, first, first + 8);
            assert_eq!(g.protected.iter().copied().collect::<Vec<_>>(), (first..first + 4).collect::<Vec<_>>());
            assert_eq!(g.clean, g.protected);
            assert!(g.absent.is_empty());
            assert_eq!(protection(base), PAGE_READONLY);
            assert_eq!(protection(base + half), PAGE_READWRITE);
            // Still written like any memory of its owner's.
            ((base + half) as *mut u8).write_volatile(1);

            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: base as *mut _ });
            VirtualFree((base + half) as *mut _, 0, MEM_RELEASE);
            CloseHandle(mapping);
        }
    }

    #[test]
    fn first_missing_and_missing_runs_match_reference() {
        let full: BTreeSet<usize> = (100..200).collect();
        assert_eq!(first_missing(&full, 100, 200), 200);
        let runs = missing_runs(&full, 100, 200);
        assert!(runs.is_empty());
        // All-clean fast path must perform zero heap allocation.
        assert_eq!(runs.capacity(), 0);

        // Empty or inverted ranges.
        assert_eq!(first_missing(&full, 150, 150), 150);
        assert_eq!(first_missing(&full, 160, 150), 150);
        assert_eq!(missing_runs(&full, 150, 150).capacity(), 0);
        assert_eq!(missing_runs(&full, 160, 150).capacity(), 0);

        // Randomized equivalence against element-by-element scan.
        let mut seed = 0xDEAD_BEEF_9876_5432u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..500 {
            let mut set = BTreeSet::new();
            let density = (next() % 101) as usize;
            for b in 0..128usize {
                if ((next() % 100) as usize) < density {
                    set.insert(b);
                }
            }
            let first = (next() % 128) as usize;
            let last = first + (next() % (129 - first) as u64) as usize;
            let expected_first = (first..last).find(|b| !set.contains(b)).unwrap_or(last);
            assert_eq!(first_missing(&set, first, last), expected_first);

            let runs = missing_runs(&set, first, last);
            let mut expanded = Vec::new();
            for &(a, b) in &runs {
                assert!(a < b);
                expanded.extend(a..b);
            }
            for w in runs.windows(2) {
                assert!(w[0].1 < w[1].0, "runs must be non-adjacent: {runs:?}");
            }
            let expected_missing: Vec<usize> = (first..last).filter(|b| !set.contains(b)).collect();
            assert_eq!(expanded, expected_missing);
            if expected_missing.is_empty() {
                assert_eq!(runs.capacity(), 0);
            }
        }
    }

    #[test]
    fn open_into_single_block_and_multi_block_match() {
        let mut g = empty_guards();
        // Empty guards -> fast false, no pushes.
        let mut to_open = Vec::new();
        assert!(!open_into(&mut g, 4 * BLOCK, 5 * BLOCK, &mut to_open));
        assert!(to_open.is_empty());

        // Single-block hit (no aliases).
        g.protected.extend([4, 5, 6]);
        g.clean.extend([4, 5, 6]);
        assert!(open_into(&mut g, 5 * BLOCK + 128, 5 * BLOCK + 129, &mut to_open));
        assert_eq!(to_open, vec![5]);
        assert!(!g.protected.contains(&5));
        assert!(!g.clean.contains(&5));
        assert!(g.protected.contains(&4) && g.protected.contains(&6));

        // Single-block miss (already opened).
        to_open.clear();
        assert!(!open_into(&mut g, 5 * BLOCK, 5 * BLOCK + 1, &mut to_open));
        assert!(to_open.is_empty());

        // Alias-block write opens the shown guarded block even if alias itself is also protected
        // (protected alias skips VirtualProtect in release_aliases so this is pure state test).
        g.protected.insert(10);
        g.clean.insert(10);
        g.protected.insert(20);
        g.clean.insert(20);
        g.alias.entry(20).or_default().insert(10);
        g.alias_of.entry(10).or_default().insert(20);
        to_open.clear();
        assert!(open_into(&mut g, 20 * BLOCK, 20 * BLOCK + 1, &mut to_open));
        assert!(to_open.contains(&20));
        assert!(to_open.contains(&10));
        assert!(!g.protected.contains(&10));
        assert!(!g.protected.contains(&20));
        assert!(g.alias.is_empty());
        assert!(g.alias_of.is_empty());
    }

    #[test]
    #[ignore = "manual release benchmark"]
    fn benchmark_watch_clean_guard_and_ahead_bsearch() {
        use std::hint::black_box;
        use std::time::Instant;

        // 1. Clean & sparse-dirty 174 MiB view heap (2,784 x 64 KiB blocks).
        const BLOCKS: usize = 2_784;
        const ITERS_GUARD: usize = 20_000;
        let clean_all: BTreeSet<usize> = (0..BLOCKS).collect();
        let mut clean_sparse = clean_all.clone();
        clean_sparse.remove(&10);
        clean_sparse.remove(&1_392);
        clean_sparse.remove(&2_780);

        let old_guard_scan = |set: &BTreeSet<usize>| -> usize {
            let clean: Vec<usize> = set.range(0..BLOCKS).copied().collect();
            let mut next_clean = 0;
            let mut dirty = 0usize;
            for block in 0..=BLOCKS {
                while next_clean < clean.len() && clean[next_clean] < block {
                    next_clean += 1;
                }
                let is_clean = next_clean < clean.len() && clean[next_clean] == block;
                if block < BLOCKS && !is_clean {
                    dirty += 1;
                }
            }
            dirty
        };

        let t0 = Instant::now();
        let mut old_clean_sum = 0usize;
        for _ in 0..ITERS_GUARD {
            old_clean_sum += old_guard_scan(black_box(&clean_all));
        }
        let old_clean_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let mut new_clean_sum = 0usize;
        for _ in 0..ITERS_GUARD {
            let runs = missing_runs(black_box(&clean_all), 0, BLOCKS);
            new_clean_sum += runs.len();
        }
        let new_clean_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(old_clean_sum, 0);
        assert_eq!(new_clean_sum, 0);

        let t2 = Instant::now();
        let mut old_sparse_sum = 0usize;
        for _ in 0..ITERS_GUARD {
            old_sparse_sum += old_guard_scan(black_box(&clean_sparse));
        }
        let old_sparse_ms = t2.elapsed().as_secs_f64() * 1000.0;

        let t3 = Instant::now();
        let mut new_sparse_sum = 0usize;
        for _ in 0..ITERS_GUARD {
            let runs = missing_runs(black_box(&clean_sparse), 0, BLOCKS);
            for (a, b) in runs {
                new_sparse_sum += b - a;
            }
        }
        let new_sparse_ms = t3.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(old_sparse_sum, new_sparse_sum);

        // 2. ahead_covers binary search vs linear scan over 256 runs.
        let mut ahead: Vec<(usize, usize)> = (0..256).map(|i| (i * 100, i * 100 + 80)).collect();
        normalize_ahead(&mut ahead);
        let queries: Vec<(usize, usize)> = (0..1024)
            .map(|i| {
                let run = (i * 37) % 256;
                if i % 5 == 0 {
                    (run * 100 + 85, run * 100 + 90) // miss
                } else {
                    (run * 100 + 10, run * 100 + 40) // hit
                }
            })
            .collect();
        const ROUNDS: usize = 4_000;

        let t4 = Instant::now();
        let mut old_hits = 0usize;
        for _ in 0..ROUNDS {
            for &(first, last) in &queries {
                if black_box(&ahead).iter().any(|&(a, b)| a <= first && last <= b) {
                    old_hits += 1;
                }
            }
        }
        let old_ahead_ms = t4.elapsed().as_secs_f64() * 1000.0;

        let t5 = Instant::now();
        let mut new_hits = 0usize;
        for _ in 0..ROUNDS {
            for &(first, last) in &queries {
                if ahead_covers(black_box(&ahead), first, last) {
                    new_hits += 1;
                }
            }
        }
        let new_ahead_ms = t5.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(old_hits, new_hits);

        println!(
            "watch all-clean guard (2784 blks x {ITERS_GUARD}): old={old_clean_ms:.2} ms -> new={new_clean_ms:.2} ms ({:.2}x)",
            old_clean_ms / new_clean_ms
        );
        println!(
            "watch sparse-dirty guard (3/2784 dirty x {ITERS_GUARD}): old={old_sparse_ms:.2} ms -> new={new_sparse_ms:.2} ms ({:.2}x)",
            old_sparse_ms / new_sparse_ms
        );
        println!(
            "watch ahead lookup (256 runs x {} queries): old={old_ahead_ms:.2} ms -> new={new_ahead_ms:.2} ms ({:.2}x)",
            ROUNDS * queries.len(),
            old_ahead_ms / new_ahead_ms
        );
    }

    /// A journal a test holds on the stack: what [`asked_any`] and [`writes_into`]
    /// answer when the asking that stands covers the range, with the locks left out.
    /// The running ones are the same code over one stripe of pages at a time, and
    /// which shard a page lands in is not what any of these assertions is about.
    struct Toy {
        written: crate::shadow::WrittenPages,
        sub: BTreeMap<usize, (u64, u64, u16)>,
        ahead: Vec<(usize, usize)>,
        asked: u64,
    }

    impl Toy {
        fn asked_any(&self, first: usize, last: usize, mut pred: impl FnMut(usize, u64) -> bool) -> Option<bool> {
            ahead_covers(&self.ahead, first, last)
                .then(|| self.written.range(first..last).any(|(&p, &w)| pred(p, w)))
        }

        fn writes_into(
            &self,
            first: usize,
            last: usize,
            out: &mut Vec<(usize, u64)>,
            marks: Option<&mut Vec<(usize, u64)>>,
            subs: Option<&mut Vec<(usize, u64, u64, u16)>>,
        ) -> Option<u64> {
            if !ahead_covers(&self.ahead, first, last) {
                return None;
            }
            self.written.extend_noted(first, last, marks, out);
            if let Some(subs) = subs {
                extend_subs(&self.sub, first, last, subs);
            }
            Some(self.asked)
        }
    }

    #[test]
    fn asked_any_and_writes_ahead_into_reuse_buffer_and_honor_ahead_bounds() {
        let mut written = crate::shadow::WrittenPages::new();
        let mut sub = BTreeMap::new();
        written.insert(12, 39);
        written.insert(15, 42);
        written.insert(35, 41);
        sub.insert(12, (39, 30, 0b0011));
        sub.insert(15, (42, 33, 0b1100));
        sub.insert(35, (41, 31, 0b0100));
        let j = Toy { written, sub, ahead: vec![(10, 20), (30, 40)], asked: 42 };

        // Uncovered range returns None without touching `out`.
        let mut out = Vec::with_capacity(16);
        let cap_before = out.capacity();
        assert_eq!(j.asked_any(5, 15, |_, _| true), None);
        assert_eq!(j.writes_into(20, 30, &mut out, None, None), None);
        assert!(out.is_empty());

        // Covered range checks predicate without allocating.
        assert_eq!(j.asked_any(10, 20, |_, w| w >= 42), Some(true));
        assert_eq!(j.asked_any(10, 20, |_, w| w > 42), Some(false));
        assert_eq!(j.asked_any(16, 20, |_, _| true), Some(false));

        // Covered writes fill `out` in order and preserve caller capacity across reuse.
        let mut marks = Vec::new();
        let mut subs = Vec::new();
        assert_eq!(
            j.writes_into(10, 20, &mut out, Some(&mut marks), Some(&mut subs)),
            Some(42)
        );
        // (The journal's own sub entries for the range ride along with the pages:
        // page 12 was noted at 39 and page 15 at 42, each with whatever bits the
        // test gave them.)
        assert_eq!(
            subs.iter().map(|(p, _, _, _)| *p).collect::<Vec<_>>(),
            vec![12, 15],
            "one entry per page of the range the journal has bits for"
        );
        // (The chunk marks covering that range come out with the pages, in the same
        // one look at the journal: page 12 and page 15 share a chunk, and the note
        // at 35 is in another one.)
        assert_eq!(marks.len(), 1, "one chunk covered, one mark");
        assert_eq!(marks[0].1, 2, "the chunk's mark is the count of notes when the later one was made");
        assert_eq!(out, vec![(12, 39), (15, 42)]);
        out.clear();
        assert_eq!(j.writes_into(30, 40, &mut out, None, None), Some(42));
        assert_eq!(out, vec![(35, 41)]);
        assert_eq!(out.capacity(), cap_before);
    }

    #[test]
    #[ignore]
    fn benchmark_asked_any_and_writes_into_zero_alloc() {
        use std::hint::black_box;
        use std::time::Instant;

        let mut written = crate::shadow::WrittenPages::new();
        for p in (0..4096).step_by(2) {
            written.insert(p, if p % 64 == 0 { 100 } else { 50 });
        }
        let j = Toy { written, sub: BTreeMap::new(), ahead: vec![(0, 4096)], asked: 100 };

        const QUERIES: usize = 200_000;
        let ranges: Vec<(usize, usize)> = (0..64).map(|i| (i * 64, i * 64 + 64)).collect();

        // 1. asked() allocating Vec vs asked_any_in() short-circuiting without allocation.
        let t0 = Instant::now();
        let mut old_any = 0usize;
        for i in 0..QUERIES {
            let (first, last) = ranges[i & 63];
            let hit = ahead_covers(&j.ahead, first, last).then(|| {
                let v: Vec<(usize, u64)> =
                    j.written.range(first..last).map(|(&p, &w)| (p, w)).collect();
                black_box(&v).iter().any(|&(_, w)| w >= 100)
            });
            old_any += usize::from(hit == Some(true));
        }
        let old_any_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let mut new_any = 0usize;
        for i in 0..QUERIES {
            let (first, last) = ranges[i & 63];
            let hit = black_box(&j).asked_any(first, last, |_, w| w >= 100);
            new_any += usize::from(hit == Some(true));
        }
        let new_any_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(old_any, new_any);

        // 2. writes() allocating fresh Vec per call vs writes_ahead_into() reusing scratch Vec.
        let t2 = Instant::now();
        let mut old_pages = 0usize;
        for i in 0..QUERIES {
            let (first, last) = ranges[i & 63];
            let v: Vec<(usize, u64)> =
                j.written.range(first..last).map(|(&p, &w)| (p, w)).collect();
            old_pages += black_box(&v).len();
        }
        let old_writes_ms = t2.elapsed().as_secs_f64() * 1000.0;

        let t3 = Instant::now();
        let mut new_pages = 0usize;
        let mut scratch = Vec::new();
        for i in 0..QUERIES {
            let (first, last) = ranges[i & 63];
            scratch.clear();
            let _ = black_box(&j).writes_into(first, last, &mut scratch, None, None);
            new_pages += black_box(&scratch).len();
        }
        let new_writes_ms = t3.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(old_pages, new_pages);

        println!(
            "watch asked_any vs allocating asked (32 entries/range x {QUERIES}): old={old_any_ms:.2} ms -> new={new_any_ms:.2} ms ({:.2}x)",
            old_any_ms / new_any_ms
        );
        println!(
            "watch writes_into vs allocating writes (32 entries/range x {QUERIES}): old={old_writes_ms:.2} ms -> new={new_writes_ms:.2} ms ({:.2}x)",
            old_writes_ms / new_writes_ms
        );
    }
}
