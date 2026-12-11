//! Refreshes of host copies that pass over title memory nothing was written in
//! (`LARP_COLD_SKIP=0` disables, `=alt` alternates for the A/B; on by default).
//!
//! A refresh walks every 64 KiB page of its range and compares the asking the copy
//! last took the page at with the asking that last found it written
//! ([`Shadow::copy_stale`]). A large copy that many submissions refresh is walked
//! whole each time, mostly to find nothing.
//!
//! The journal keeps, per 2 MiB chunk, a monotonic mark of its last write note. A
//! copy keeps per chunk the mark seen when a walk of the whole chunk left every
//! page [`fresh`]. While that mark has not moved, no page of the chunk can be
//! stale, so the chunk is passed over whole.
//!
//! [`Shadow::copy_stale`]: super::Shadow::copy_stale

use std::collections::BTreeMap;
use std::ops::{Deref, Range};

/// Pages of a chunk: 2 MiB of the console's 64 KiB pages.
pub(crate) const CHUNK_PAGES: usize = 32;

/// `LARP_COLD_SKIP`: 0 off, 1 on (default), 2 alternating (`alt`), which walks
/// every other chunk so one run shows both sides of the rule in one frame line.
pub(crate) fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| crate::harvest::level("LARP_COLD_SKIP", 1))
}

/// Whether a page taken at asking `taken` (0: never) holds its last write, found
/// at asking `write` (0: none).
pub(crate) fn fresh(taken: u64, write: u64) -> bool {
    taken != 0 && write <= taken
}

/// The journal's written pages (`page -> asking`) together with the per-2 MiB
/// chunk marks the cold skip reads. Derefs to the page map, so the asking code
/// that ranges over written pages goes on reading it the same way.
pub(crate) struct Written {
    pages: BTreeMap<usize, u64>,
    /// Chunk number -> the note count when a page of it was last written. A
    /// chunk's mark is the *count* of notes so far, which is monotonic and
    /// moves whenever any page of that chunk is noted, whichever page it is.
    marks: BTreeMap<usize, u64>,
    notes: u64,
}

impl Written {
    /// An empty journal store.
    pub(crate) const fn new() -> Written {
        Written {
            pages: BTreeMap::new(),
            marks: BTreeMap::new(),
            notes: 0,
        }
    }

    /// Notes `page` found written at `asking`, returning any prior asking. The
    /// chunk mark moves with it whenever the cold skip is on.
    pub(crate) fn insert(&mut self, page: usize, asking: u64) -> Option<u64> {
        self.note(page, asking, mode() != 0)
    }

    /// Notes a write, and the chunk it lies in when `mark` says to: the mark is
    /// bumped to the new note count, so a reader who saw the older count knows
    /// something in the chunk moved since.
    fn note(&mut self, page: usize, asking: u64, mark: bool) -> Option<u64> {
        if mark {
            self.notes += 1;
            self.marks.insert(page / CHUNK_PAGES, self.notes);
        }
        self.pages.insert(page, asking)
    }

    /// Appends the `[first, last)` written `(page, asking)` entries into `out`
    /// and, when `marks` is `Some`, the covering `(chunk, mark)` pairs.
    pub(crate) fn extend_noted(
        &self,
        first: usize,
        last: usize,
        marks: Option<&mut Vec<(usize, u64)>>,
        out: &mut Vec<(usize, u64)>,
    ) {
        if let Some(marks) = marks {
            marks.extend(
                (first / CHUNK_PAGES..last.div_ceil(CHUNK_PAGES))
                    .filter_map(|c| self.marks.get(&c).map(|m| (c, *m))),
            );
        }
        out.extend(self.pages.range(first..last).map(|(&p, &w)| (p, w)));
    }

    /// The chunks this journal has notes for.
    #[cfg(test)]
    fn marked(&self) -> Vec<usize> {
        self.marks.keys().copied().collect()
    }

    /// Forgets pages and chunk marks of `[first, last)`: a page that stops being
    /// watched stops moving its chunk's mark, so the copy's word for that chunk
    /// would otherwise be held by a note nobody can see any more.
    #[cfg(test)]
    pub(crate) fn clear_range(&mut self, first: usize, last: usize) {
        if first >= last {
            return;
        }
        let keys: Vec<usize> = self.pages.range(first..last).map(|(&p, _)| p).collect();
        for p in keys {
            self.pages.remove(&p);
        }
        let chunks: Vec<usize> = self
            .marks
            .range(first / CHUNK_PAGES..last.div_ceil(CHUNK_PAGES))
            .map(|(&c, _)| c)
            .collect();
        for c in chunks {
            self.marks.remove(&c);
        }
    }
}

impl Deref for Written {
    type Target = BTreeMap<usize, u64>;

    fn deref(&self) -> &Self::Target {
        &self.pages
    }
}

/// Pages `[first, last]` split at chunk boundaries, in order.
pub(crate) fn spans(first: usize, last: usize) -> impl Iterator<Item = Range<usize>> {
    let (first_chunk, last_chunk) = (first / CHUNK_PAGES, last / CHUNK_PAGES);
    (first_chunk..=last_chunk).map(move |chunk| {
        (chunk * CHUNK_PAGES).max(first)..((chunk + 1) * CHUNK_PAGES).min(last + 1)
    })
}

/// One `copy_stale` pass's memory of which of the copy's chunks it has already
/// verified, and the journal's marks it verified them against.
pub(crate) struct Chunks<'a> {
    /// The copy's own page range: a chunk is only ever verified whole, and a
    /// copy that does not cover a whole chunk never verifies it.
    pages: Range<usize>,
    verified: &'a mut Vec<u64>,
    marks: &'a [(usize, u64)],
}

impl<'a> Chunks<'a> {
    /// A cursor over `pages` of the copy, holding `verified` (one slot per chunk
    /// of that range) against the journal's `marks` (chunk, mark, ascending).
    pub(crate) fn new(
        verified: &'a mut Vec<u64>,
        pages: Range<usize>,
        marks: &'a [(usize, u64)],
    ) -> Chunks<'a> {
        let count = pages
            .end
            .div_ceil(CHUNK_PAGES)
            .saturating_sub(pages.start / CHUNK_PAGES);
        verified.resize(count, 0);
        Chunks {
            pages,
            verified,
            marks,
        }
    }

    /// The slot of `page`'s chunk in `verified`, and the journal's mark for it
    /// (0 when the journal has never noted anything in that chunk).
    fn of(&self, page: usize) -> (usize, u64) {
        let chunk = page / CHUNK_PAGES;
        let mark = self
            .marks
            .binary_search_by_key(&chunk, |m| m.0)
            .map_or(0, |i| self.marks[i].1);
        (chunk - self.pages.start / CHUNK_PAGES, mark)
    }

    /// Whether every page of `span` was left fresh by a walk that saw the mark
    /// this journal still carries: the chunk holds what the copy holds.
    pub(crate) fn unchanged(&self, span: &Range<usize>) -> bool {
        let (at, mark) = self.of(span.start);
        // (`mark < v`: the stored value is the mark *plus one* from `walked`, so
        // a mark that has not moved is below it, and any newer note is not.)
        self.verified.get(at).is_some_and(|&v| v != 0 && mark < v)
    }

    /// Says whether walking `span` left every page in it fresh. A chunk is only
    /// believed when the walk covered all of it that lies in the copy: a partial
    /// walk says nothing about the pages it did not see.
    pub(crate) fn walked(&mut self, span: &Range<usize>, all_fresh: bool) {
        let chunk = span.start / CHUNK_PAGES;
        let whole = span.start <= (chunk * CHUNK_PAGES).max(self.pages.start)
            && span.end >= ((chunk + 1) * CHUNK_PAGES).min(self.pages.end);
        if !(all_fresh && whole) {
            return;
        }
        let (at, mark) = self.of(span.start);
        if let Some(slot) = self.verified.get_mut(at) {
            *slot = mark + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pages split at the chunk boundary, cut to the asked range at both ends.
    #[test]
    fn an_asked_range_splits_at_chunk_boundaries() {
        let all: Vec<Range<usize>> = spans(0, CHUNK_PAGES * 3 - 1).collect();
        assert_eq!(
            all,
            vec![
                0..CHUNK_PAGES,
                CHUNK_PAGES..2 * CHUNK_PAGES,
                2 * CHUNK_PAGES..3 * CHUNK_PAGES
            ]
        );
        let cut: Vec<Range<usize>> = spans(3, 2 * CHUNK_PAGES + 4).collect();
        assert_eq!(cut, vec![3..CHUNK_PAGES, CHUNK_PAGES..2 * CHUNK_PAGES, 2 * CHUNK_PAGES..2 * CHUNK_PAGES + 5]);
        assert_eq!(spans(5, 5).collect::<Vec<_>>(), vec![5..6], "one page is one span");
    }

    /// What a chunk may be believed about: a page taken at a later asking than
    /// its last note, and never a page the copy has not taken yet.
    #[test]
    fn a_page_is_fresh_when_the_copy_took_it_after_its_last_note() {
        assert!(!fresh(0, 0), "never taken is not fresh: it has to be copied");
        assert!(fresh(5, 3), "taken after the note");
        assert!(fresh(5, 5), "taken at the note is enough: that note is in the copy");
        assert!(!fresh(5, 6), "written after the copy took it");
        assert!(!fresh(5, 0) == false, "a page with no note at all cannot be stale");
    }

    /// The journal's mark is what moves when a chunk is written in, and it moves
    /// however few notes the chunk has had.
    #[test]
    fn a_note_moves_its_chunks_mark_and_no_other_chunks() {
        let mut written = Written::new();
        written.note(1, 10, true);
        written.note(CHUNK_PAGES + 4, 11, true);
        assert_eq!(written.marked(), vec![0, 1], "one mark per chunk touched");
        // (A mark is the count of notes at the moment that chunk was written into:
        // the first chunk's is 1, the second's is 2. What a reader compares is
        // whether the number moved, so any monotone stand would do - and this one
        // never needs a pass over the pages to compute.)
        let mut first = Vec::new();
        let mut noted = Vec::new();
        written.extend_noted(0, CHUNK_PAGES, Some(&mut first), &mut noted);
        assert_eq!(first, vec![(0, 1)], "the asked range brings its own chunk's mark");
        assert_eq!(noted, vec![(1, 10)]);
        let mut none = Vec::new();
        // (Chunk 6 has no notes at all: a range inside it asks the journal for a
        // mark and gets nothing, which is what makes a copy of it walk every time.)
        written.extend_noted(6 * CHUNK_PAGES, 6 * CHUNK_PAGES + 1, Some(&mut none), &mut Vec::new());
        assert!(none.is_empty(), "a range whose chunk was never noted carries no mark");
    }

    /// A note taken without marking (the skip off) leaves the journal able to
    /// answer pages and unable to answer chunks - which is exactly the
    /// difference between the two paths through `copy_stale`.
    #[test]
    fn unmarked_notes_answer_for_pages_and_not_for_chunks() {
        let mut written = Written::new();
        written.note(3, 7, false);
        written.note(4, 8, false);
        assert_eq!(written.marked(), Vec::<usize>::new(), "no marks at all");
        let mut noted = Vec::new();
        written.extend_noted(0, 8, None, &mut noted);
        assert_eq!(noted, vec![(3, 7), (4, 8)], "the pages are still there");
    }

    /// The whole point: a chunk walked fresh is passed over on the next refresh,
    /// and a single note anywhere in it takes that back.
    #[test]
    fn a_chunk_walked_fresh_is_passed_over_until_something_in_it_is_written() {
        let pages = 0..CHUNK_PAGES * 2;
        let mut verified = Vec::new();
        let mut marks: Vec<(usize, u64)> = Vec::new();
        // (Nothing has been noted anywhere: the mark of both chunks is 0.)
        {
            let mut chunks = Chunks::new(&mut verified, pages.clone(), &marks);
            let first = CHUNK_PAGES..CHUNK_PAGES * 2;
            assert!(!chunks.unchanged(&(0..CHUNK_PAGES)), "nothing verified yet");
            chunks.walked(&(0..CHUNK_PAGES), true);
            assert!(chunks.unchanged(&(0..CHUNK_PAGES)), "the walk left it fresh, so it is believed");
            assert!(!chunks.unchanged(&first), "the chunk that was not walked is not");
            chunks.walked(&first, false);
            assert!(!chunks.unchanged(&first), "a stale page in it means no belief at all");
        }
        assert_eq!(verified[0], 1, "the stored word is the mark plus one");

        // (A note lands in the first chunk: its mark moves past what was stored.)
        marks.push((0, 5));
        {
            let chunks = Chunks::new(&mut verified, pages.clone(), &marks);
            assert!(!chunks.unchanged(&(0..CHUNK_PAGES)), "the note took the belief back");
            assert!(!chunks.unchanged(&(CHUNK_PAGES..2 * CHUNK_PAGES)), "the never-walked chunk is still not");
        }
    }

    /// Belief is for the copy's own slice of a chunk, and only once a walk has
    /// covered all of that slice: an ask that touched part of it says nothing about
    /// the pages the copy holds and the walk did not see.
    #[test]
    fn a_chunk_is_believed_only_after_a_walk_that_covered_all_of_it_the_copy_holds() {
        let marks: Vec<(usize, u64)> = Vec::new();
        // A copy that starts and ends mid-chunk: its slice of chunk 0 is 4..32, of
        // chunk 1 the whole 32, of chunk 2 64..68.
        let pages = 4..(64 + 4);
        let mut verified = Vec::new();
        {
            let mut chunks = Chunks::new(&mut verified, pages.clone(), &marks);
            assert_eq!(chunks.verified.len(), 3, "one slot per chunk the copy touches");
            // A walk over part of the copy's slice of chunk 0 proves nothing about
            // the rest of it, so no part of the chunk is believed yet.
            chunks.walked(&(4..14), true);
            assert!(!chunks.unchanged(&(4..14)), "a partial walk of the slice proves nothing");
            // Covering the whole slice - 4..32, all of chunk 0 the copy holds -
            // is what earns the belief, and it covers every ask inside it after.
            chunks.walked(&(4..32), true);
            assert!(chunks.unchanged(&(4..14)), "the chunk is believed as a whole");
            assert!(chunks.unchanged(&(20..32)), "for any ask inside it");
            // The middle chunk, walked exactly: believed.
            chunks.walked(&(32..64), true);
            assert!(chunks.unchanged(&(32..64)));
            // And a chunk whose walk found a stale page in it is never believed.
            chunks.walked(&(64..68), false);
            assert!(!chunks.unchanged(&(64..68)), "a stale page in it means no belief");
        }
    }
}
