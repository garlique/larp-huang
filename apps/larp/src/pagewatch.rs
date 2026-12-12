//! `LARP_PAGEWATCH=1` (temporary measure, for the `+0x4f3fc13` crashes): watch
//! the title's 4 MiB page pool - the lock-free Treiber stack whose claim path
//! initialises a null node when its 131,072-node free list runs dry - and say
//! every thirty seconds how many of its nodes are out, how fast claims run,
//! and whether the list still ends.
//!
//! **Why this pool.** The crashes are `write 0x10` at `title+0x4F3FC13`, in the
//! claim path at `+0x4F3FAD0`: it pops the free list head from the cursor at
//! the object's `+0x18` (low 17 bits the head, bits 17-33 a claim count), and
//! when the head is the `0x1FFFF` sentinel the pool is empty and the title
//! writes a fresh node at address zero. Thirteen threads do this at once, and
//! the game's own crash context pins its `Pool:` counter at 591,978,3xx of
//! 624,951,280 every single time, in every build since Dec 5. The layer's
//! `#395`/`#466`/`#709` work guards a different allocator (5,603 nodes at
//! `+0x908F01C`); nothing here watches this one.
//!
//! **What it is not.** Read-only: it touches no title code and no title byte,
//! only the pool's own words, on its own thread. A list walked while the title
//! works can show a count off by the nodes in flight, and a torn cursor can
//! read a head that no longer stands - said as `not ended`, never assumed.
//! Remove this module, its line in the variables sheet, and the install call
//! once the leaking caller is named and fixed; it exists to answer one
//! question (how fast do the nodes go out, and does the free list come back)
//! in one or two runs.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// The build these places are for.
const KNOWN_BLAKE3: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The image's global that holds the page pool's object pointer.
const POOL_GLOBAL: usize = 0x08F2_37C8;
/// The image's dword the pool is sized from (the getter at `+0x50CEE40`),
/// read as a third opinion on how many nodes the title thinks it has.
const COUNT_GLOBAL: usize = 0x077B_EE00;
/// The image's qword the window base comes from (the getter at `+0x50CEE50`).
const WINDOW_GLOBAL: usize = 0x077B_EEF8;

/// The pool object's own fields, as its claim at `+0x4F3FAD0` and its init at
/// `+0xCC1345` use them.
const NODES: usize = 0x10;
const CURSOR: usize = 0x18;
const STRIDE: usize = 0x20;
const COUNT: usize = 0x24;

/// The free list's end, and the width of its head field.
const NIL: u64 = 0x1_FFFF;
const HEAD_MASK: u64 = 0x1_FFFF;

/// Whether this watch was asked for; read once.
fn asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_PAGEWATCH"))
}

/// Claims since the last look: the cursor's count field is 17 bits and rolls.
fn claims_since(prev: u64, now: u64) -> u64 {
    now.wrapping_sub(prev) & HEAD_MASK
}

/// One look at the pool. `None` while the title has not made it yet.
struct Glance {
    /// Nodes walked off the free list: `count` minus these are out.
    free: u64,
    /// The title's own sizing words.
    count: u64,
    stride: usize,
    /// The cursor's rolled claim count, for `claims_since`.
    generation: u64,
    /// The walk never met the sentinel inside `count + 8` steps: the list is
    /// a cycle or a torn read, and `free` means nothing this look.
    not_ended: bool,
}

/// # Safety
/// `base` is the mapped title image, and the caller knows the build matches
/// [`KNOWN_BLAKE3`]. Reads only, of words the title keeps live while it runs.
unsafe fn glance(base: usize) -> Option<Glance> {
    let read_ptr = |rva: usize| unsafe { ((base + rva) as *const usize).read_volatile() };
    let read_u64 = |at: usize| unsafe { (at as *const u64).read_volatile() };
    let read_u32 = |at: usize| unsafe { (at as *const u32).read_volatile() as u64 };
    let object = read_ptr(POOL_GLOBAL);
    if object == 0 {
        return None;
    }
    let nodes = read_u64(object + NODES) as usize;
    let stride = read_u32(object + STRIDE) as usize;
    let count = read_u32(object + COUNT);
    let cursor = read_u64(object + CURSOR);
    if nodes == 0 || stride == 0 || count == 0 || count > 1 << 20 {
        return None;
    }
    let mut free = 0u64;
    let mut head = cursor & HEAD_MASK;
    let mut not_ended = false;
    if head == NIL {
        // Empty: every node out, or a head in flight. The claim overflow reads
        // exactly this, so say so loudly with the walk skipped.
        return Some(Glance {
            free: 0,
            count,
            stride,
            generation: (cursor >> 17) & HEAD_MASK,
            not_ended: false,
        });
    }
    while head != NIL {
        if free > count {
            not_ended = true;
            break;
        }
        let node = nodes + (head as usize) * stride;
        head = read_u32(node) & HEAD_MASK;
        free += 1;
    }
    Some(Glance {
        free,
        count,
        stride,
        generation: (cursor >> 17) & HEAD_MASK,
        not_ended,
    })
}

/// Starts the watch for a build we have the places for, if asked. Call before
/// the title runs; the thread reads only, at its own pace.
pub fn install(blake3_hex: &str, base: usize) {
    if !asked() {
        return;
    }
    if blake3_hex != KNOWN_BLAKE3 {
        tracing::warn!("LARP_PAGEWATCH: not for this build, not watching");
        return;
    }
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Relaxed) {
        return;
    }
    tracing::info!(
        "title page pool: watching (LARP_PAGEWATCH), every 30 s: nodes out, claims a second, free list alive"
    );
    // `base` is the mapped image and the build is checked above; the thread
    // only calls the read-only `glance`, on no title thread.
    std::thread::Builder::new()
        .name("larp-pagewatch".into())
        .spawn(move || {
            let mut prev: Option<(u64, std::time::Instant)> = None;
            // SAFETY: read-only words of the checked build, as in `glance`.
            let sizing = || unsafe {
                (
                    ((base + COUNT_GLOBAL) as *const u32).read_volatile(),
                    ((base + WINDOW_GLOBAL) as *const u64).read_volatile(),
                )
            };
            loop {
                std::thread::sleep(std::time::Duration::from_secs(30));
                // SAFETY: as above, and only while the process lives.
                let Some(g) = (unsafe { glance(base) }) else { continue };
                let (cfg_count, cfg_window) = sizing();
                let out = g.count.saturating_sub(g.free);
                let claims = match prev {
                    Some((pg, t)) => {
                        let secs = t.elapsed().max(std::time::Duration::from_millis(1));
                        claims_since(pg, g.generation) as f64 * 1000. / secs.as_millis() as f64
                    }
                    None => 0.,
                };
                prev = Some((g.generation, std::time::Instant::now()));
                if g.not_ended {
                    tracing::warn!(
                        out, count = g.count, stride = g.stride, cfg_count, cfg_window,
                        "title page pool: the free list walk did not end (a cycle, or a head in flight); counts this look mean nothing"
                    );
                } else if g.free == 0 {
                    tracing::error!(
                        out, count = g.count, cfg_count, cfg_window,
                        "title page pool: the free list is EMPTY - this is the state the +0x4f3fc13 crashes claim from"
                    );
                } else {
                    tracing::info!(
                        out, free = g.free, count = g.count, cfg_count, cfg_window,
                        claims_per_s = format!("{claims:.1}"),
                        "title page pool (LARP_PAGEWATCH): nodes out, and claims a second since the last look"
                    );
                }
            }
        })
        .expect("the page watch thread");
}

#[cfg(test)]
mod tests {
    use super::claims_since;

    #[test]
    fn a_rolled_claim_count_reports_the_claims_between_two_looks() {
        assert_eq!(claims_since(10, 260), 250);
        // Rolled once and 30 past the top.
        assert_eq!(claims_since(0x1_FFFF - 20, 29), 50);
    }
}
