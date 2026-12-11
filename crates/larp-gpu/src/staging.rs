//! Upload memory for bytes the CPU sends to buffers in the card's memory.
//! A user cuts a piece of `n` bytes, writes the bytes into it, and queues a
//! copy out of it; the submission that takes the copy marks the piece taken
//! by its number. Pieces are cut from arenas of [`ARENA`] bytes, and an arena
//! is cut from again once nothing waits in it and the highest submission
//! that took a piece of it has finished. A piece of more than
//! [`ARENA_PIECE_MOST`] bytes is an upload buffer of its own, which the
//! caller retires once its copy is on a queue.
//!
//! Each user keeps its own [`Staging`] behind its own lock (the buffer
//! objects' uploads, `crate::shadow`; the fed heap, `crate::heapfeed`): the
//! arenas are written only under it.
//!
//! The lock protects the arenas; the host's call that makes upload memory is
//! made with no lock held, since the submitting thread waits for the users'
//! locks. So [`Staging::cut`] never makes memory: where no arena has room
//! and none is free, or the piece is a buffer of its own, it says what is
//! wanted ([`Want`]). The user lets its lock go, has it made
//! ([`Want::make`]), takes the lock again and cuts the piece from what was
//! made ([`Staging::cut_with`]). An arena made by a thread that another
//! thread's arena overtook meanwhile is a spare. Idle spares go back
//! after the load ([`Staging::trim`]).
//!
//! What the users keep for it: a piece's bytes are read and its copy queued
//! in one section of the user's lock, the cut included, so that a later
//! copy holds later bytes whichever threads make them.

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::host;

/// Bytes of an upload arena.
const ARENA: u64 = 16 << 20;
/// An upload of more than this gets a buffer of its own.
const ARENA_PIECE_MOST: u64 = 4 << 20;
const IDLE_MS: u64 = 5_000;

/// Upload memory cut for one upload: the CPU writes the piece, and the
/// copy of the submission that takes it reads it.
pub(crate) struct Piece {
    pub(crate) buffer: ID3D12Resource,
    /// Where the piece begins in `buffer`.
    pub(crate) offset: u64,
    /// Where the CPU writes it (`buffer`'s mapping at `offset`).
    pub(crate) data: *mut u8,
    /// The arena it was cut from; none for a buffer of its own.
    pub(crate) arena: Option<usize>,
}

/// One arena of upload memory.
struct Arena {
    buffer: ID3D12Resource,
    data: *mut u8,
    /// Bytes cut since it was last (re)started.
    used: u64,
    usage: Usage,
}

#[derive(Default)]
struct Usage {
    /// Pieces cut and not yet taken by a submission.
    waiting: u32,
    /// The highest submission that took a piece of it: it is used again
    /// once that one has finished and nothing waits in it.
    sent_in: u64,
    idle_since: Option<u64>,
}

impl Usage {
    fn reusable(&self, finished: u64) -> bool {
        self.waiting == 0 && self.sent_in <= finished
    }

    fn expired(&mut self, finished: u64, now: u64) -> bool {
        self.reusable(finished) && now.saturating_sub(*self.idle_since.get_or_insert(now)) >= IDLE_MS
    }
}

/// A user's arenas.
pub(crate) struct Staging {
    // Keep indices stable while queued pieces still refer to them.
    arenas: Vec<Option<Arena>>,
    /// The arena pieces are cut from now.
    current: Option<usize>,
    /// The name its arenas are given on the host.
    name: &'static str,
    /// Told of every upload buffer made: whether an arena, and its bytes.
    made: fn(bool, u64),
}

// SAFETY: the arenas' mappings are written only by the holder of the
// `Staging` (each user keeps it behind its own lock); D3D12 objects are
// free-threaded.
unsafe impl Send for Staging {}

impl Staging {
    /// No arenas yet. `name`: what its arenas are called on the host;
    /// `made`: told of each upload buffer made (whether an arena, bytes).
    pub(crate) const fn new(name: &'static str, made: fn(bool, u64)) -> Staging {
        Staging { arenas: Vec::new(), current: None, name, made }
    }

    /// Upload memory for `len` bytes: from an arena, or a buffer of its own
    /// over [`ARENA_PIECE_MOST`]. Makes nothing: where that takes upload
    /// memory not yet made, what is wanted, which the caller makes with its
    /// lock let go and cuts from with [`Staging::cut_with`].
    pub(crate) fn cut(&mut self, len: u64) -> Result<Piece, Want> {
        let (name, made) = (self.name, self.made);
        let want = |own| Want { len, own, name, made };
        if len > ARENA_PIECE_MOST {
            return Err(want(true));
        }
        let piece = len.max(1).next_multiple_of(16);
        if !self.has_room(piece) {
            let finished = crate::host::finished();
            let free = self
                .arenas
                .iter()
                .position(|a| a.as_ref().is_some_and(|a| a.usage.reusable(finished)));
            let Some(i) = free else {
                return Err(want(false));
            };
            self.arenas[i].as_mut().unwrap().used = 0;
            self.current = Some(i);
        }
        Ok(self.cut_current(piece))
    }

    /// Upload memory for `len` bytes from `made` (a [`Want`]'s, made with
    /// no lock held): a buffer of its own is the piece; an arena is added
    /// to the arenas, becomes the current one if that has no room for the
    /// piece, and the piece is cut from the current one. `Err(made)`, with
    /// nothing changed, where `made` cannot hold the piece (an arena for a
    /// piece over [`ARENA_PIECE_MOST`], a buffer of its own shorter than
    /// `len`): never for the `len` of the [`Want`] it was made for. The
    /// caller drops it with its lock let go.
    pub(crate) fn cut_with(&mut self, len: u64, made: Made) -> Result<Piece, Made> {
        if made.own {
            if made.len < len {
                return Err(made);
            }
            return Ok(Piece { buffer: made.buffer, offset: 0, data: made.data, arena: None });
        }
        if len > ARENA_PIECE_MOST {
            return Err(made);
        }
        let arena = Some(Arena { buffer: made.buffer, data: made.data, used: 0, usage: Usage::default() });
        let i = self.arenas.iter().position(Option::is_none).unwrap_or(self.arenas.len());
        if i == self.arenas.len() {
            self.arenas.push(arena);
        } else {
            self.arenas[i] = arena;
        }
        let piece = len.max(1).next_multiple_of(16);
        if !self.has_room(piece) {
            self.current = Some(i);
        }
        Ok(self.cut_current(piece))
    }

    /// [`Staging::cut_with`] of `made` where there is some and it holds the
    /// piece, else [`Staging::cut`]. What of `made` is not used stays in it,
    /// for the caller to drop with its lock let go.
    pub(crate) fn cut_from(&mut self, len: u64, made: &mut Option<Made>) -> Result<Piece, Want> {
        match made.take().map(|m| self.cut_with(len, m)) {
            Some(Ok(piece)) => Ok(piece),
            Some(Err(m)) => {
                *made = Some(m);
                self.cut(len)
            }
            None => self.cut(len),
        }
    }

    fn has_room(&self, piece: u64) -> bool {
        self.current.is_some_and(|i| self.arenas[i].as_ref().unwrap().used + piece <= ARENA)
    }

    /// A piece of `piece` bytes (on 16) from the current arena, which has
    /// room for it.
    fn cut_current(&mut self, piece: u64) -> Piece {
        let i = self.current.expect("an arena with room is current");
        let a = self.arenas[i].as_mut().unwrap();
        let at = a.used;
        a.used += piece;
        a.usage.waiting += 1;
        a.usage.idle_since = None;
        // SAFETY: inside the arena's mapping (`ARENA` bytes).
        Piece { buffer: a.buffer.clone(), offset: at, data: unsafe { a.data.add(at as usize) }, arena: Some(i) }
    }

    /// A piece cut from arena `arena` (a [`Piece`]'s) is taken by
    /// submission `number`: the arena is used again once that one has
    /// finished. Nothing for a buffer of its own.
    pub(crate) fn taken(&mut self, arena: Option<usize>, number: u64) {
        if let Some(i) = arena {
            let usage = &mut self.arenas[i].as_mut().unwrap().usage;
            usage.waiting = usage.waiting.saturating_sub(1);
            usage.sent_in = usage.sent_in.max(number);
        }
    }

    /// Takes spare arenas no upload has used for a while, down to what
    /// [`keep_bytes`] says is worth holding: the rest stay committed, ready
    /// for the next load's cuts. Keeps the current arena ready whatever the
    /// budget. The caller drops the returned buffers outside its lock.
    pub(crate) fn trim(&mut self, finished: u64, now: u64) -> Vec<ID3D12Resource> {
        let mut idle: Vec<(u64, usize)> = Vec::new();
        for (i, slot) in self.arenas.iter_mut().enumerate() {
            if Some(i) == self.current {
                continue;
            }
            // (An arena that has never gone idle is stamped 0 here: `expired`
            // only says true for one with a stamp, so this is the oldest of the
            // idle rather than a missing key.)
            if slot.as_mut().is_some_and(|a| a.usage.expired(finished, now)) {
                idle.push((slot.as_ref().unwrap().usage.idle_since.unwrap_or(0), i));
            }
        }
        let keep = idle_to_release(&idle, keep_bytes(), ARENA);
        let mut released = Vec::new();
        for (_, i) in &idle {
            if keep.contains(i) {
                continue;
            }
            if let Some(arena) = self.arenas[*i].take() {
                released.push(arena.buffer);
            }
        }
        if !idle.is_empty() && !keep.is_empty() {
            tracing::debug!(
                kept = keep.len(),
                released = released.len(),
                "upload staging: idle arenas kept committed for the next load (LARP_ARENA_KEEP)"
            );
        }
        released
    }
}

/// Idle upload arenas this user of the staging holds back instead of freeing,
/// in bytes (`LARP_ARENA_KEEP`, MiB; `0` frees every idle arena, which is what
/// this did before the number existed).
///
/// An idle arena is 16 MiB of upload memory that took a
/// `CreateCommittedResource`, a mapping and a name to make. The load that
/// needs it needs it in a burst - thousands of uploads one after another - so
/// the choice at every `trim` is between holding memory the frame is not using
/// and paying that making cost again in the middle of the next burst, which is
/// what a drive into new territory is. `0` is the A/B.
fn keep_bytes() -> u64 {
    static KEEP: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *KEEP.get_or_init(|| {
        let bytes = parse_keep(std::env::var("LARP_ARENA_KEEP").ok().as_deref());
        tracing::info!(
            mib = bytes >> 20,
            "upload staging: idle arenas up to this much stay committed between loads (LARP_ARENA_KEEP=0 frees them)"
        );
        bytes
    })
}

/// `LARP_ARENA_KEEP` as read from `value`, in MiB: unset is [`KEEP_DEFAULT_MIB`],
/// the off words free every idle arena, a number is taken in whole arenas (an
/// arena is the unit that is made and freed, so a budget that is not a multiple
/// of one holds one arena fewer than it names), and anything unreadable is the
/// default with a line.
fn parse_keep(value: Option<&str>) -> u64 {
    const KEEP_DEFAULT_MIB: u64 = 256;
    const MIB: u64 = 1 << 20;
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return KEEP_DEFAULT_MIB * MIB;
    };
    if raw.eq_ignore_ascii_case("off") || raw.eq_ignore_ascii_case("no") || raw.eq_ignore_ascii_case("false") || raw == "0" {
        return 0;
    }
    match raw.parse::<u64>() {
        // (Rounded down to whole arenas: a budget of 100 MiB holds six 16 MiB
        // arenas, not six-and-a-bit.)
        Ok(mib) => (mib * MIB / ARENA * ARENA).min(MAX_KEEP),
        Err(_) => {
            tracing::warn!(
                keep = raw,
                "LARP_ARENA_KEEP: not a MiB count, 0 or off; holding the default"
            );
            KEEP_DEFAULT_MIB * MIB
        }
    }
}

/// The most one user of the staging may hold back: a gigabyte of upload memory
/// per user is already more than any load asks for between bursts, and a
/// mistyped number should not turn idle memory into a leak.
const MAX_KEEP: u64 = 8 << 30;

/// Which of `idle` (each `(the frame it went idle, its arena)`) this staging
/// keeps, given a `budget` of bytes for arenas of `arena_bytes`: the most
/// recently idle first, until the budget is out, because the arena that was
/// used last is the one the next cut most likely wants.
fn idle_to_release(idle: &[(u64, usize)], budget: u64, arena_bytes: u64) -> Vec<usize> {
    if budget == 0 || idle.is_empty() {
        return Vec::new();
    }
    let mut by_age: Vec<(u64, usize)> = idle.to_vec();
    // (Most recently idle first; an arena with no stamp went idle before any
    // that has one, which is what its `unwrap_or(0)` already says.)
    by_age.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    by_age
        .into_iter()
        .scan(0u64, |held, (_, i)| {
            if *held + arena_bytes > budget {
                return None;
            }
            *held += arena_bytes;
            Some(i)
        })
        .collect()
}

/// Upload memory a [`Staging::cut`] wants made: an arena, or a buffer of
/// its own of `len` bytes.
pub(crate) struct Want {
    len: u64,
    own: bool,
    name: &'static str,
    made: fn(bool, u64),
}

/// Allocates CPU-written, GPU-read staging memory.
///
/// Under Wine/Proton (`on_wine == true`) while local card memory stays within
/// the placeable budget (`within_budget() == true`, i.e. `cardmem::may_place`,
/// `<= 80%` of the active local VRAM budget), prefers a card-mapped buffer
/// (`D3D12_HEAP_TYPE_GPU_UPLOAD` / ReBAR, matching `host::scratch_buffer` and
/// `descriptor::host`) and falls back to a standard `UPLOAD` buffer when
/// unavailable or out of VRAM. In vkd3d-proton (`libs/vkd3d/memory.c`), once
/// any buffer is allocated on `GPU_UPLOAD_HEAP`, automatic `UPLOAD -> ReBAR`
/// promotion is disabled (`has_used_gpu_upload_heap = 1`) and subsequent
/// `UPLOAD` allocations lose `VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT`; requesting
/// `card_mapped_buffer` directly keeps write-only staging arenas in ReBAR VRAM
/// instead of stranding upload reads across PCIe, while the `cardmem::may_place`
/// guard keeps VRAM-constrained (e.g. 8 GiB) adapters on host `UPLOAD` memory
/// once local usage nears budget.
///
/// On native Windows (`on_wine == false`), keeps the existing `UPLOAD` path
/// unchanged until native Windows ReBAR / 8 GiB VRAM behavior is separately
/// verified.
fn allocate_staging<T>(
    on_wine: bool,
    within_budget: impl FnOnce() -> bool,
    try_card: impl FnOnce() -> Option<T>,
    try_upload: impl FnOnce() -> Option<T>,
) -> Option<T> {
    if on_wine && within_budget() {
        try_card().or_else(try_upload)
    } else {
        try_upload()
    }
}

impl Want {
    /// Makes it on the host, with no lock of the user's held (the host's
    /// call may wait). `None` if the host made no upload buffer.
    pub(crate) fn make(self) -> Option<Made> {
        let host = host()?;
        let bytes = if self.own { self.len } else { ARENA };
        let (buffer, data) = allocate_staging(
            crate::host::on_wine(),
            || crate::cardmem::may_place(bytes),
            || host.card_mapped_buffer(crate::hostmem::Pool::Upload, bytes),
            || host.upload_buffer(crate::hostmem::Pool::Upload, bytes),
        )?;
        if !self.own {
            let name = self.name;
            crate::host::name(&buffer, || name.into());
        }
        (self.made)(!self.own, bytes);
        Some(Made { buffer, data, own: self.own, len: bytes })
    }
}

/// Upload memory made for a [`Want`], for [`Staging::cut_with`].
pub(crate) struct Made {
    buffer: ID3D12Resource,
    data: *mut u8,
    own: bool,
    len: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hold-back budget is the whole of the new behaviour, so it is the
    /// thing pinned: nothing held when the switch says free them, the most
    /// recently idle held first, a budget that does not fill an arena holds one
    /// fewer, and a big enough budget holds all of them.
    #[test]
    fn idle_arenas_are_held_back_most_recent_first() {
        let idle = [(700u64, 0usize), (900, 1), (800, 2)];
        assert!(idle_to_release(&idle, 0, ARENA).is_empty(), "LARP_ARENA_KEEP=0 frees them all");
        assert_eq!(idle_to_release(&idle, ARENA, ARENA), vec![1], "one arena of budget goes to the newest");
        assert_eq!(
            idle_to_release(&idle, 2 * ARENA, ARENA),
            vec![1, 2],
            "two go to the two newest, whatever the order they were listed in"
        );
        let mut all = idle_to_release(&idle, 16 * ARENA, ARENA);
        all.sort_unstable();
        assert_eq!(all, vec![0, 1, 2], "a budget bigger than the idle holds every one");
        assert_eq!(
            idle_to_release(&idle, ARENA * 2 - 1, ARENA).len(),
            1,
            "a budget a hair short of two arenas holds one"
        );
        assert!(idle_to_release(&[], 8 * ARENA, ARENA).is_empty(), "nothing idle, nothing held");
    }

    /// MiB in, whole arenas out: the unit made and freed is the arena, so a
    /// budget between two arena sizes holds the smaller number, and the off
    /// words mean off.
    #[test]
    fn the_hold_back_is_a_mib_count_taken_in_whole_arenas() {
        assert_eq!(parse_keep(None), 256 << 20, "unset");
        assert_eq!(parse_keep(Some("")), 256 << 20, "empty is as unset");
        assert_eq!(parse_keep(Some("0")), 0);
        assert_eq!(parse_keep(Some(" off ")), 0);
        assert_eq!(parse_keep(Some("no")), 0);
        assert_eq!(parse_keep(Some("64")), 64 << 20, "a plain MiB count");
        assert_eq!(parse_keep(Some("7")), 0, "under one arena holds none: the arena is the unit");
        assert_eq!(parse_keep(Some("30")), ARENA, "thirty MiB holds the one whole arena in it");
        assert_eq!(parse_keep(Some("32")), 2 * ARENA, "and at two arenas exactly, two");
        assert_eq!(parse_keep(Some("99999999")), MAX_KEEP, "a number that large is not a leak");
        assert_eq!(parse_keep(Some("plenty")), 256 << 20, "a word that is not one reads as the default");
    }

    #[test]
    fn a_spare_waits_for_every_piece_and_its_last_submission() {
        let mut usage = Usage { waiting: 1, sent_in: 12, idle_since: None };
        assert!(!usage.expired(12, 0));
        assert!(!usage.expired(12, IDLE_MS));
        usage.waiting = 0;
        usage.sent_in = 14;
        assert!(!usage.expired(13, 2 * IDLE_MS));
        let idle_since = 3 * IDLE_MS;
        assert!(!usage.expired(14, idle_since));
        assert!(!usage.expired(14, idle_since + IDLE_MS - 1));
        assert!(usage.expired(14, idle_since + IDLE_MS));
    }

    #[test]
    fn allocate_staging_gates_card_mapped_on_wine_budget_and_falls_back_to_upload() {
        let mut fallback_called = false;
        let got = allocate_staging(
            true,
            || true,
            || Some("card_mapped"),
            || {
                fallback_called = true;
                Some("upload")
            },
        );
        assert_eq!(got, Some("card_mapped"));
        assert!(!fallback_called, "fallback must not run when card-mapped allocation succeeds");

        let got = allocate_staging(true, || true, || None, || Some("upload"));
        assert_eq!(got, Some("upload"));

        let got: Option<&str> = allocate_staging(true, || true, || None, || None);
        assert_eq!(got, None);

        // Over local VRAM budget under Wine: must skip card-mapped and stay on host UPLOAD.
        let mut card_called = false;
        let got = allocate_staging(
            true,
            || false,
            || {
                card_called = true;
                Some("card_mapped")
            },
            || Some("upload"),
        );
        assert_eq!(got, Some("upload"));
        assert!(!card_called, "over-budget Wine path must not try card-mapped allocation");

        // Native Windows: must neither query the Wine budget gate nor try card-mapped.
        let mut budget_called = false;
        let mut card_called = false;
        let got = allocate_staging(
            false,
            || {
                budget_called = true;
                true
            },
            || {
                card_called = true;
                Some("card_mapped")
            },
            || Some("upload"),
        );
        assert_eq!(got, Some("upload"));
        assert!(!budget_called, "native Windows path must not query the Wine budget gate");
        assert!(!card_called, "native Windows path must not try card-mapped allocation");
    }

    #[test]
    #[ignore = "requires D3D12 upload buffers"]
    fn trimming_a_spare_preserves_the_indices_of_queued_uploads() {
        let mut staging = Staging::new("test upload", |_, _| {});
        let make = || Want { len: ARENA_PIECE_MOST, own: false, name: "test upload", made: |_, _| {} }.make().unwrap();
        let first = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        for _ in 1..ARENA / ARENA_PIECE_MOST {
            let piece = staging.cut(ARENA_PIECE_MOST).ok().unwrap();
            staging.taken(piece.arena, 7);
        }
        let active = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        assert_eq!(first.arena, Some(0));
        assert_eq!(active.arena, Some(1));

        assert!(staging.trim(7, IDLE_MS).is_empty());
        staging.taken(first.arena, 8);
        assert!(staging.trim(7, IDLE_MS * 2).is_empty());
        assert!(staging.trim(8, IDLE_MS * 3).is_empty());
        let released = staging.trim(8, IDLE_MS * 4);
        assert_eq!(released.as_slice(), &[first.buffer]);
        assert!(staging.arenas[0].is_none());
        staging.taken(active.arena, 9);
        let _ = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        assert_eq!(staging.arenas.len(), 2);
        assert_eq!(staging.arenas[1].as_ref().unwrap().usage.sent_in, 9);
    }
}
