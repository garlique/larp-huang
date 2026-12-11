//! Revisit large read-only shadows that fell back to the PC's memory under the
//! card-placement line or the pools' caps (`LARP_PLACE_MOVE=0` turns the revisiting
//! off; on by default, and on with the harvest).
//!
//! A copy is placed on the card at the moment its buffer is first asked for, and the
//! card's room is decided then, by the budget the system reports at that instant. A
//! world that loads after that moment - or a card whose use drops again when the
//! textures it streamed out are released - leaves a copy in the PC's memory for the
//! rest of the run, however much room the card has since found: every refresh of it
//! crosses the bus, and a read-only one is read by the card on every draw that binds
//! it.
//!
//! So a copy that was refused the card is watched. Each of its *read* uses - a draw
//! binding it, not a copy or a fill moving bytes into it - says the card would want
//! it again soon, and once per frame the copies with a use that recent are offered to
//! the card again, within a per-frame budget, in the order they were last read. A
//! copy that has been written on the GPU's side, or that has sends of its own still
//! outstanding, or whose bytes any flight is still writing, is left alone: the move
//! replaces the copy, and only a copy nobody is writing can be replaced under them.
//!
//! A window outside the title's buffers is not watched. Moving one means the
//! mapped-in-card path, which our `loose` does not separate from the rest of its
//! making; that is a refactor of its own, and a window's copies are the smaller
//! population.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};

use crate::askwhy::Who;

/// The most bytes moved to the card in one frame: enough that a world's load of
/// refused copies is worked through in a few frames, small enough that the copies do
/// not arrive on the card faster than the frame can pay for them.
const PER_FRAME: u64 = 64 << 20;

/// Not watched at all.
const UNTRACKED: u64 = 0;
/// Watched, and nothing has read it since it was refused the card.
const SPILLED: u64 = 1;
/// Nothing will move it: it has been written where the move could not keep the bytes.
const INELIGIBLE: u64 = u64::MAX;

/// Whether the copies are watched and moved at all.
pub(crate) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::harvest::on(crate::harvest::PLACE_MOVE, true))
}

/// What one copy is worth moving for: nothing, the frame its bytes were last read
/// plus two, or never.
///
/// The `plus two` is the point: a copy read this frame is still wanted next frame,
/// and a frame's worth of slack is what keeps a copy that is read every other frame
/// from being refused, moved back, and refused again.
pub(crate) struct Mark(AtomicU64);

impl Mark {
    pub(crate) const fn new() -> Mark {
        Mark(AtomicU64::new(UNTRACKED))
    }

    /// The copy was made in the PC's memory although it is big enough to want the
    /// card: it is worth watching from now on.
    pub(crate) fn spilled(&self) {
        if enabled() {
            self.0.store(SPILLED, Relaxed);
        }
    }

    /// A use of the copy by something that only reads it: the card would want these
    /// bytes close. A copy or a fill moving bytes *into* it is not that, and neither
    /// is a ray-tracing range read, which binds it once for a build.
    pub(crate) fn asked(&self, who: Who) {
        let state = self.0.load(Relaxed);
        if state == UNTRACKED
            || state == INELIGIBLE
            || matches!(who, Who::CopySource | Who::CopyDest | Who::Fill | Who::RtRange)
        {
            return;
        }
        let now = crate::frame::current() + 2;
        if state < now {
            // (A title thread may declare a write while another is recording a read;
            // `INELIGIBLE` is reached only by `wrote` and `promoted`, and this must
            // not lift it.)
            self.0.fetch_max(now, Relaxed);
        }
    }

    /// The GPU wrote into this copy: it is no longer a one-way mirror of title
    /// memory, and replacing it would lose bytes nothing else holds.
    pub(crate) fn wrote(&self) {
        if self.0.load(Relaxed) != UNTRACKED {
            self.0.store(INELIGIBLE, Relaxed);
        }
    }

    /// This copy has been replaced by one on the card: it is out of the running.
    pub(crate) fn promoted(&self) {
        self.0.store(INELIGIBLE, Relaxed);
    }

    fn eligible(&self) -> bool {
        !matches!(self.0.load(Relaxed), UNTRACKED | INELIGIBLE)
    }

    /// Whether something read this copy recently enough to be worth moving it for.
    pub(crate) fn recent(&self, frame: u64) -> bool {
        let state = self.0.load(Relaxed);
        state > SPILLED && state != INELIGIBLE && state >= frame + 1
    }
}

/// The copies watched for a move, weak because a copy is freed when its buffer's
/// entry hands it over.
static SPILLS: Mutex<Vec<Weak<crate::shadow::Shadow>>> = Mutex::new(Vec::new());

/// A copy has been stored: watch it if it is being watched. Called with no table
/// lock held.
pub(crate) fn note(copy: &Arc<crate::shadow::Shadow>) {
    // (A use may have made the copy eligible and moved it already between the table
    // being unlocked and this call; the mark is what decides, and a frame stamp on it
    // still identifies an eligible copy.)
    if copy.place.eligible() {
        SPILLS.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::downgrade(copy));
    }
}

/// Once a frame, offer the recently-read refused copies to the card again, within
/// [`PER_FRAME`]. Called with the submission lock held, before any new flight is
/// planned: the move replaces a copy in the tables, and a flight being planned must
/// not see one copy on one side of that and another on the other.
pub(crate) fn mover() {
    if !enabled() {
        return;
    }
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    let frame = crate::frame::current();
    if LAST.swap(frame, Relaxed) == frame {
        return;
    }

    let candidates: Vec<_> = {
        let mut spills = SPILLS.lock().unwrap_or_else(|e| e.into_inner());
        let mut candidates = Vec::new();
        spills.retain(|weak| {
            let Some(copy) = weak.upgrade() else { return false };
            if copy.place.recent(frame) {
                candidates.push(copy);
                true
            } else {
                copy.place.eligible()
            }
        });
        candidates
    };
    if candidates.is_empty() {
        return;
    }

    let mut room = crate::cardmem::placement_room().min(PER_FRAME);
    let mut moved = 0;
    for copy in candidates {
        if room == 0 {
            break;
        }
        let (start, len) = copy.span();
        let bytes = len.next_multiple_of(1 << 16);
        if bytes > room
            || crate::host::flights_write(start as usize, (start + len) as usize)
            || copy.writes_pending()
        {
            continue;
        }
        if crate::shadow::place_move(&copy, bytes, frame) {
            room -= bytes;
            moved += bytes;
        }
    }
    if moved != 0 {
        tracing::debug!(
            frame,
            mib = (moved as f64) / ((1 << 20) as f64),
            "card memory: read-only copies moved into the card's memory"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What makes a watched copy a candidate, and what takes it out of the running
    /// for good: a copy or fill moving bytes into it is not a use the card would
    /// want to serve, a GPU write ends its watch, and a frame's worth of slack is
    /// what keeps a copy read every other frame from being refused and moved back.
    #[test]
    fn only_recent_read_only_uses_make_a_copy_a_candidate() {
        let frame = crate::frame::current();
        let mark = Mark::new();
        assert!(!mark.eligible(), "unwatched is not a candidate");
        mark.spilled();
        assert!(mark.eligible(), "a refused copy is watched");
        mark.asked(Who::CopySource);
        assert!(!mark.recent(frame), "a copy moving bytes in is not a read the card serves");
        mark.asked(Who::Vertex);
        assert!(mark.recent(frame), "a draw binding it is");
        assert!(mark.recent(frame + 1), "and it carries a frame of slack");
        assert!(!mark.recent(frame + 2), "no further");
        mark.wrote();
        mark.asked(Who::Index);
        assert!(!mark.recent(frame), "a GPU write ends the watch");
        assert!(!mark.eligible(), "and nothing brings it back");
    }

    /// `Mark::spilled` is what starts a watch, and it starts none while the feature
    /// is off: a copy that is never watched is never offered, and the table of the
    /// watched stays empty rather than holding weak references for nothing.
    #[test]
    fn a_watch_starts_only_when_the_feature_is_on() {
        let mark = Mark::new();
        if enabled() {
            mark.spilled();
            assert!(mark.eligible());
        } else {
            mark.spilled();
            assert!(!mark.eligible(), "off: no watch, no candidates");
        }
    }

    /// A promoted copy leaves the running: the move that replaced it has nothing
    /// further to do with it, and a stale reference in the watched list must not
    /// offer the old copy again.
    #[test]
    fn a_promoted_copy_is_out_of_the_running() {
        let mark = Mark::new();
        mark.spilled();
        mark.asked(Who::TableSrv);
        assert!(mark.eligible());
        mark.promoted();
        assert!(!mark.eligible());
        assert!(!mark.recent(crate::frame::current()));
    }
}
