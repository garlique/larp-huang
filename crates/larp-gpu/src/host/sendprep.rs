//! Split a large immediate title submission at dependency-closed list
//! boundaries so the card can run one group while the CPU prepares the next
//! (`LARP_SEND_AS_PREPARED`, off; `LARP_SEND_AS_PREPARED_PARTS` for how many
//! groups; `LARP_SEND_AS_PREPARED_MIN_WEIGHT` for what is worth splitting).
//!
//! A submission of several lists is prepared - the title's copies, fills and
//! refreshes run on the CPU - list by list, and then the whole batch goes to the
//! queue at once. The card starts nothing until the last list is prepared, so on a
//! CPU-bound frame the GPU sits idle through the preparation of everything after
//! the first list. Cutting the batch at a boundary where nothing that follows
//! depends on what precedes it lets the first part go early, which is the whole
//! idea: the CPU prepares group two while the card runs group one.
//!
//! # What this file does today, and what it does not
//!
//! It plans, and it counts. **Sending a group early is not implemented in this
//! tree**: their live path runs on `Host::execute_late_group`, a variant of this
//! tree's [`super::Host::execute_late`] that keeps the submitted lock chained
//! across the groups, and this tree has no such entry point - the late flight path
//! takes the whole batch at once. Asking for `LARP_SEND_AS_PREPARED=1` here says
//! so in the log and submits as it always did, rather than pretending.
//!
//! `report` mode is the half that costs nothing and answers the question first:
//! whether this title's submissions *have* dependency-closed boundaries worth
//! cutting, how many groups they would fall into, what the plan costs to compute,
//! and - with [`super::submitzones`] - where the preparation time actually sits.
//! If the counters say the boundaries are not there, the second half is not worth
//! the risk, and the risk here is the ordering of the title's own work: a cut in the
//! wrong place is a draw that runs before the copy that filled what it reads.
//!
//! # What a cut may not do
//!
//! A boundary is a cut only if everything after it is closed against everything
//! before it ([`rest_reason`]): no later list may run work that can write title
//! memory anywhere (`Step::Run`); no later preparation may write bytes an earlier
//! list reads (its buffer copies, its fills, its reads back to the CPU, the ranges
//! its shaders declare writes into); and no later read may touch bytes an earlier
//! list writes. Refreshes are checked per host copy rather than per address
//! ([`meets_other`]) - two copies of the same bytes are not the same copy, and a
//! refresh of copy B over bytes an earlier list wrote into copy A is no dependence,
//! which is what makes the dense submissions of a city cut at all.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use crate::object::This;

const OFF: u8 = 0;
const REPORT: u8 = 1;

/// A call lighter than this (in steps, plus a unit per 64 KiB copied) is not
/// worth the planning, let alone the split. Their default is 512 on a CPU of at
/// most twelve threads and 256 above that, on the reasoning that over-splitting a
/// light batch buys six to eight `ExecuteCommandLists` calls a frame where the
/// frame was never going to be GPU-idle anyway.
fn min_weight() -> u64 {
    static MIN: OnceLock<u64> = OnceLock::new();
    *MIN.get_or_init(|| {
        std::env::var("LARP_SEND_AS_PREPARED_MIN_WEIGHT")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or_else(|| {
                let logical = std::thread::available_parallelism().map_or(8, |n| n.get());
                if logical <= 12 { 512 } else { 256 }
            })
    })
}

/// The most groups a call would be cut into, and the targets: `parts - 1` cut
/// points at a quarter, a quarter and a half, ... of the batch's weight.
fn parts() -> usize {
    static PARTS: OnceLock<usize> = OnceLock::new();
    *PARTS.get_or_init(|| {
        std::env::var("LARP_SEND_AS_PREPARED_PARTS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(3)
            .clamp(2, 3)
    })
}

/// Boundaries looked at and found open, at most, in one call: after this many the
/// rest goes as one group rather than hunting on.
const MAX_TRIES: usize = 4;

/// The switch, read once.
fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| {
        let said = std::env::var("LARP_SEND_AS_PREPARED").unwrap_or_default().trim().to_ascii_lowercase();
        let m = match said.as_str() {
            "" | "0" | "off" | "false" | "no" => OFF,
            "report" => REPORT,
            _ => {
                // (Said rather than silently downgraded: someone asking for this by
                // name is asking for the split, and this build does not do it.)
                tracing::warn!(
                    asked = said,
                    "send as prepared (LARP_SEND_AS_PREPARED): this build plans and counts cuts only - \
                     sending a group before the batch is prepared needs an entry point this tree does not \
                     have; use report to see whether there is anything to win"
                );
                OFF
            }
        };
        if m != OFF {
            tracing::info!(
                parts = parts(),
                min_weight = min_weight(),
                "send as prepared: groups planned and timed, behaviour unchanged (LARP_SEND_AS_PREPARED=report)"
            );
        }
        m
    })
}

// The counters, since the start.
const CALLS: usize = 0;
const LIGHT: usize = 1;
const SPLIT: usize = 2;
const GROUPS: usize = 3;
const PLAN_US: usize = 4;
const BOUNDS: usize = 5;
const MISSED: usize = 6;
/// A boundary that was due and could not be made, by the first reason found.
const CUT_TWICE: usize = 7;
const CUT_RUN: usize = 8;
const CUT_TITLE_WRITE: usize = 9;
const CUT_READ_REFRESH: usize = 10;
const CUT_READ_FILL: usize = 11;
const CUT_READ_HOST: usize = 12;
const CUT_READ_COPY: usize = 13;
const N: usize = 14;

static TOTAL: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

fn add(i: usize, n: u64) {
    TOTAL[i].fetch_add(n, Relaxed);
}

fn reason_name(r: usize) -> &'static str {
    match r {
        CUT_TWICE => "a list named twice in the call",
        CUT_RUN => "a later list may write title memory anywhere",
        CUT_TITLE_WRITE => "a later preparation writes what an earlier list reads",
        CUT_READ_REFRESH => "a later refresh of the same copy over what an earlier list writes",
        CUT_READ_FILL => "a later fill reads what an earlier list writes",
        CUT_READ_HOST => "a later read on the CPU of what an earlier list writes",
        CUT_READ_COPY => "a later title buffer copy touches what an earlier list writes",
        _ => "?",
    }
}

/// The reasons a cut was due and not made, taken: what a report line prints, and
/// what says whether a live implementation would find work to do.
fn missed() -> Vec<(&'static str, u64)> {
    [CUT_TWICE, CUT_RUN, CUT_TITLE_WRITE, CUT_READ_REFRESH, CUT_READ_FILL, CUT_READ_HOST, CUT_READ_COPY]
        .into_iter()
        .map(|r| (reason_name(r), TOTAL[r].load(Relaxed)))
        .filter(|(_, n)| *n != 0)
        .collect()
}

// What a step reads, as the checks need it.
const K_REFRESH: u8 = 0;
const K_FILL: u8 = 1;
const K_HOST: u8 = 2;
const K_COPY: u8 = 3;

/// What one title list's host lists do at submission: everything a boundary on
/// either side of it has to know about it.
#[derive(Default)]
struct Summary {
    /// What splitting this costs to think about: their weight, steps plus a unit
    /// per 64 KiB of bytes a copy or a fill moves.
    weight: u64,
    /// A step that may write title memory anywhere, so nothing may follow it in a
    /// later group without the whole batch staying together.
    run: bool,
    /// What its steps read: the copy a refresh belongs to (`0`: not a copy), the
    /// range, and what kind of read.
    reads: Vec<(usize, usize, usize, u8)>,
    /// What it writes that a later preparation could see: shader-declared writes,
    /// read-backs, card copies. The first is the copy's owner (`0`: any copy).
    writes: Vec<(usize, usize, usize)>,
    /// Title memory its buffer copies write.
    title_writes: Vec<(usize, usize)>,
}

/// The summary of `hosts`, one title list's host lists. `line` is what the flights
/// already in the air write, joined and by copy: a refresh whose range meets a
/// flight's write may be taken to the card during preparation, ahead of every list
/// in its group, and that makes the bytes other copies' flights write under it part
/// of this list's writes.
fn summary(hosts: &[&super::HostList], line: Option<(&[(usize, usize)], &[(usize, usize, usize)])>) -> Summary {
    use super::Step;
    let mut s = Summary::default();
    for h in hosts {
        let d = h.deferred();
        s.weight += 1;
        for step in &d.copies {
            s.weight += 1;
            match step {
                &Step::Copy(dst, src, len, _) => {
                    s.weight += (len >> 16) as u64;
                    s.reads.push((0, src, src + len, K_COPY));
                    s.reads.push((0, dst, dst + len, K_COPY));
                    s.title_writes.push((dst, dst + len));
                    s.writes.push((0, dst, dst + len));
                }
                &Step::Fill(_, src, len, _) => {
                    s.weight += (len >> 16) as u64;
                    s.reads.push((0, src, src + len, K_FILL));
                }
                &Step::HostRead(src, len, _) => s.reads.push((0, src, src + len, K_HOST)),
                Step::Refresh(copy, address, len, _) | Step::Exact(copy, address, len, _) => {
                    let (from, to) = (*address, *address + *len);
                    let mine = std::sync::Arc::as_ptr(copy) as usize;
                    s.reads.push((mine, from, to, K_REFRESH));
                    if matches!(step, Step::Refresh(..))
                        && let Some((w, by)) = line
                        && super::touches_other(w, by, mine, from, to)
                    {
                        s.title_writes.push((from, to));
                        for &(o, a, b) in by.iter().filter(|&&(o, a, b)| o != mine && a < to && from < b) {
                            s.writes.push((o, a.max(from), b.min(to)));
                        }
                    }
                }
                Step::GpuWrite(copy, address, len) => {
                    s.writes.push((std::sync::Arc::as_ptr(copy) as usize, *address, *address + *len));
                }
                Step::Run(_) => s.run = true,
                Step::Host(_) => {}
            }
        }
        s.writes.extend(d.writes.iter().map(|&(at, _, len)| (0, at, at.saturating_add(len))));
        for &(_, at, [row, rows, pitch]) in d.backs.iter() {
            if row > 0 && rows > 0 {
                let span = rows.saturating_sub(1).saturating_mul(pitch).saturating_add(row);
                s.writes.push((0, at, at.saturating_add(span)));
            }
        }
    }
    s
}

/// The lists before a boundary: their writes and reads, joined, which is all a
/// boundary on their far side has to be checked against.
#[derive(Default)]
struct Prefix {
    written: Vec<(usize, usize)>,
    by_copy: Vec<(usize, usize, usize)>,
    read: Vec<(usize, usize)>,
}

impl Prefix {
    fn take(&mut self, summaries: &[Summary]) {
        let writes = || summaries.iter().flat_map(|s| s.writes.iter().copied());
        super::join_ranges(&mut self.written, writes().map(|(_, a, b)| (a, b)));
        super::join_copy_ranges(&mut self.by_copy, writes());
        super::join_ranges(
            &mut self.read,
            summaries.iter().flat_map(|s| s.reads.iter().map(|&(_, a, b, _)| (a, b))),
        );
    }
}

/// Whether `copy`'s refresh of `[from, to)` meets a write of *another* copy. An
/// owner of `0` - a read-back, or a card copy whose copy is not known - is another
/// copy to every copy, because a copy is never at address `0`.
fn meets_other(p: &Prefix, copy: usize, from: usize, to: usize) -> bool {
    super::touches_other(&p.written, &p.by_copy, copy, from, to)
}

/// Why `rest` is not closed against the prefix `p`, if it is not: the first reason
/// found, in the order the report names them.
fn rest_reason(p: &Prefix, rest: &[Summary]) -> Option<usize> {
    if rest.iter().any(|s| s.run) {
        return Some(CUT_RUN);
    }
    if rest.iter().flat_map(|s| s.title_writes.iter()).any(|&(a, b)| super::touches(&p.read, a, b)) {
        return Some(CUT_TITLE_WRITE);
    }
    if p.written.is_empty() {
        return None;
    }
    for s in rest {
        for &(copy, a, b, kind) in &s.reads {
            let hit = match kind {
                K_REFRESH => meets_other(p, copy, a, b),
                _ => super::touches(&p.written, a, b),
            };
            if hit {
                return Some(match kind {
                    K_REFRESH => CUT_READ_REFRESH,
                    K_FILL => CUT_READ_FILL,
                    K_HOST => CUT_READ_HOST,
                    _ => CUT_READ_COPY,
                });
            }
        }
    }
    None
}

/// The cut plan of one call: the title-list boundaries `[0, .., n]`, and for each
/// title list how many host lists it brings.
struct Plan {
    bounds: Vec<usize>,
    summaries: Vec<Summary>,
}

/// A lower bound on a call's weight, without the allocations `summary` does: most
/// calls are light and the whole point of this check is that they pay nothing for
/// finding that out. Stops at `threshold`.
fn quick_weight(lists: &[This], threshold: u64) -> u64 {
    use super::Step;
    let mut total = 0u64;
    for &l in lists {
        for h in crate::list::host_lists_of(l) {
            let d = h.deferred();
            total += 1 + d.copies.len() as u64;
            if total >= threshold {
                return total;
            }
            for step in &d.copies {
                match step {
                    &Step::Copy(_, _, len, _) | &Step::Fill(_, _, len, _) => {
                        total += (len >> 16) as u64;
                        if total >= threshold {
                            return total;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    total
}

/// Plans the boundaries of `lists`, the lists of one call that run at once.
fn plan(lists: &[This], threshold: u64) -> Plan {
    let n = lists.len();
    // (A list named twice in one call is a submission this cannot reason about:
    // the same recording would be prepared in two groups.)
    let mut seen = std::collections::HashSet::new();
    if lists.iter().copied().filter(|l| !l.is_null()).any(|l| !seen.insert(l as usize)) {
        add(CUT_TWICE, 1);
        return Plan { bounds: vec![0, n], summaries: Vec::new() };
    }
    let hosts: Vec<Vec<&super::HostList>> = lists.iter().map(|&l| crate::list::host_lists_of(l)).collect();
    let (written, by_copy) = {
        let line = super::line();
        (line.written.clone(), line.by_copy.clone())
    };
    let summaries: Vec<Summary> =
        hosts.iter().map(|hosts| summary(hosts, Some((&written, &by_copy)))).collect();
    let bounds = cut_bounds(&summaries, threshold);
    Plan { bounds, summaries }
}

/// The boundaries of a batch: cut at the targets of [`parts`], wherever a boundary
/// is closed, and never past [`MAX_TRIES`] open ones.
fn cut_bounds(summaries: &[Summary], threshold: u64) -> Vec<usize> {
    let n = summaries.len();
    let total: u64 = summaries.iter().map(|s| s.weight).sum();
    if total < threshold {
        add(LIGHT, 1);
        return vec![0, n];
    }
    let groups = parts();
    let targets: Vec<u64> = (1..groups).map(|k| total >> (groups - k)).collect();
    let mut bounds = vec![0];
    let mut t = 0;
    let mut weight = 0u64;
    let mut prefix = Prefix::default();
    let mut covered = 0;
    let mut tries = 0;
    for j in 1..n {
        weight += summaries[j - 1].weight;
        if t >= targets.len() {
            break;
        }
        if weight < targets[t] {
            continue;
        }
        prefix.take(&summaries[covered..j]);
        covered = j;
        match rest_reason(&prefix, &summaries[j..]) {
            None => {
                bounds.push(j);
                add(BOUNDS, 1);
                while t < targets.len() && weight >= targets[t] {
                    t += 1;
                }
            }
            Some(why) => {
                add(why, 1);
                tries += 1;
                if tries >= MAX_TRIES {
                    break;
                }
            }
        }
    }
    add(MISSED, (targets.len() - t) as u64);
    bounds.push(n);
    bounds
}

/// One submission, seen from the title's `ExecuteCommandLists`: planned, counted,
/// and otherwise untouched. Called with the lists that would run at once, from
/// [`crate::queue`]'s cut, before anything is detached.
pub(crate) fn report(lists: &[This]) {
    if mode() != REPORT {
        return;
    }
    add(CALLS, 1);
    if lists.len() < 2 {
        add(LIGHT, 1);
        return;
    }
    let threshold = min_weight();
    if quick_weight(lists, threshold) < threshold {
        add(LIGHT, 1);
        return;
    }
    let began = Instant::now();
    let plan = plan(lists, threshold);
    add(PLAN_US, began.elapsed().as_micros() as u64);
    let groups = plan.bounds.len() - 1;
    if groups <= 1 {
        return;
    }
    add(SPLIT, 1);
    add(GROUPS, groups as u64);
    tracing::debug!(
        lists = lists.len(),
        groups,
        plan_us = began.elapsed().as_micros() as u64,
        bounds = ?plan.bounds,
        "send as prepared (report): this call would be sent in groups; nothing was"
    );
}

/// The line of what the planning found, beside the submission's other lines.
pub(crate) fn line(frames: f64) {
    if mode() != REPORT {
        return;
    }
    let take = |i: usize| TOTAL[i].swap(0, Relaxed) as f64 / frames;
    let calls = take(CALLS);
    if calls == 0.0 {
        return;
    }
    let why: Vec<String> = missed()
        .into_iter()
        .map(|(name, n)| format!("; {name} {:.1} a frame", n as f64 / frames))
        .collect();
    tracing::debug!(
        "  send as prepared (report, so nothing split): {:.1} heavy calls a frame, {:.1} of them light \
         enough not to plan, {:.1} that would fall into groups ({:.1} groups a frame, {:.1} boundaries \
         closed, {:.1} due and missed), {:.3} ms a frame planning{}",
        calls,
        take(LIGHT),
        take(SPLIT),
        take(GROUPS),
        take(BOUNDS),
        take(MISSED),
        take(PLAN_US) / 1000.0,
        why.join("")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(weight: u64, run: bool, reads: Vec<(usize, usize, usize, u8)>, writes: Vec<(usize, usize, usize)>) -> Summary {
        Summary { weight, run, reads, writes, title_writes: Vec::new() }
    }

    /// The four things a boundary is refused for, and the one case it is not:
    /// reads and writes that do not meet. These `Summary`s are built by hand
    /// rather than from lists, because what is being pinned is the rule, and a
    /// test that reaches the rule through the submission path would pin the
    /// shape of `Step` as much as the rule.
    #[test]
    fn a_boundary_is_open_only_for_the_reasons_named() {
        let mut p = Prefix::default();
        // An earlier list that writes [100, 200).
        p.take(&[summary(1, false, Vec::new(), vec![(0, 100, 200)])]);

        // A later list that runs work able to write title memory anywhere.
        assert_eq!(rest_reason(&p, &[summary(1, true, Vec::new(), Vec::new())]), Some(CUT_RUN));
        // A later list that reads those bytes with a fill.
        let reads_fill = summary(1, false, vec![(0, 150, 160, K_FILL)], Vec::new());
        assert_eq!(rest_reason(&p, &[reads_fill]), Some(CUT_READ_FILL));
        // ... with a read on the CPU.
        let reads_host = summary(1, false, vec![(0, 150, 160, K_HOST)], Vec::new());
        assert_eq!(rest_reason(&p, &[reads_host]), Some(CUT_READ_HOST));
        // ... as the end of a buffer copy.
        let reads_copy = summary(1, false, vec![(0, 150, 160, K_COPY)], Vec::new());
        assert_eq!(rest_reason(&p, &[reads_copy]), Some(CUT_READ_COPY));
        // Refreshes are the interesting case, and the rule is the one
        // `super::touches_other` states: a refresh of copy X is held up by an
        // earlier write that belongs to a copy *other than* X - two host copies of
        // overlapping bytes alias, so the refresh could carry bytes the earlier
        // list's shaders had not written yet - and not by an earlier write on X
        // itself, whose ordering with its own refresh is already settled by the
        // card-order planning (`plan_card_order`). An owner of 0 (a read-back, a
        // card copy of no known copy) is "another" to every copy.
        let unknown_owner = summary(1, false, vec![(7, 150, 160, K_REFRESH)], Vec::new());
        assert_eq!(rest_reason(&p, &[unknown_owner]), Some(CUT_READ_REFRESH), "a write of no known copy is another to every copy");

        let mut q = Prefix::default();
        q.take(&[summary(1, false, Vec::new(), vec![(3, 100, 200)])]);
        let other_copy = summary(1, false, vec![(7, 150, 160, K_REFRESH)], Vec::new());
        assert_eq!(rest_reason(&q, &[other_copy]), Some(CUT_READ_REFRESH), "aliased copies: another copy's write is a dependence");
        let same_copy = summary(1, false, vec![(3, 150, 160, K_REFRESH)], Vec::new());
        assert_eq!(rest_reason(&q, &[same_copy]), None, "the same copy's own write is not");
        // Nothing meeting anything: the boundary is closed.
        let clear = summary(1, false, vec![(9, 300, 400, K_REFRESH)], Vec::new());
        assert_eq!(rest_reason(&q, &[clear]), None);
    }

    /// A later list that *writes* what an earlier list read is the case the check
    /// that catches it has to see from the other side: title bytes an earlier
    /// list's commands read would change under it.
    #[test]
    fn a_later_write_over_what_an_earlier_list_read_keeps_the_batch_together() {
        let mut p = Prefix::default();
        p.take(&[summary(1, false, vec![(0, 1000, 1100, K_COPY)], Vec::new())]);
        let mut later = summary(1, false, Vec::new(), Vec::new());
        later.title_writes.push((1050, 1080));
        assert_eq!(rest_reason(&p, &[later]), Some(CUT_TITLE_WRITE));
    }

    /// The boundaries come out in order, at or after the targets, never at the
    /// ends, and a batch lighter than the threshold is not cut at all. A group
    /// count of one is the answer "leave this call alone", and the code that
    /// decides it is this function, so it is what the test names.
    #[test]
    fn a_light_batch_is_not_cut_and_a_heavy_one_falls_into_ordered_groups() {
        // (Four lists of weight 100 each: the targets of three groups are 100 and
        // 200, so boundaries at 1 and 2, giving bounds [0, 1, 2, 4].)
        let sums: Vec<Summary> = (0..4).map(|_| summary(100, false, Vec::new(), Vec::new())).collect();
        let bounds = cut_bounds(&sums, 50);
        assert_eq!(bounds.first(), Some(&0));
        assert_eq!(*bounds.last().unwrap(), sums.len(), "the last bound is the end of the call");
        assert!(bounds.windows(2).all(|w| w[0] < w[1]), "strictly increasing: no empty group");
        assert!(bounds.len() > 2, "a batch heavy enough with nothing depending across it is cut: {bounds:?}");

        let light = || summary(1, false, Vec::new(), Vec::new());
        assert_eq!(cut_bounds(&[light(), light(), light()], 50), vec![0, 3], "under the weight: one group");
    }
}
