//! `LARP_DEFER_LISTS=auto`: whether threads of ours translate the lists written
//! down, chosen by trying both while the title runs.
//!
//! Why: the A/Bs of the deferral split by machine, and this fork's own testers have
//! reported both signs. Where cores sit idle, our threads take the translation off the
//! title's render workers and frames come shorter. Where the title already keeps the
//! cores busy, our threads compete with the title's, a submission waits for a list a
//! descheduled thread of ours holds, and frames come long and short in turn. Core
//! counts, cache sizes and vendor do not tell the two apart beforehand; the frames
//! themselves do, in about six seconds of driving.
//!
//! How, in this tree: the lists are written down either way - that is what
//! [`super::Stream`] is for - and what the trial switches is who *translates* a chunk
//! that has been handed over: one of our pool workers, or the title's own thread that
//! recorded it, right after recording. Switching `super::deferred` off instead would
//! have run the new calls inline while a chunk of the same list still sat unclaimed in
//! its stream, which is the ordering rule this whole module exists to keep.
//!
//! [`Adapt`] tries each way for a [`WINDOW`] in turn, [`PAIRS`] times, then keeps the
//! faster for [`HOLD`] and tries again ([`RETRY`] after a trial that could compare too
//! few pairs - menus and loading screens, where keeping the title's threads for a
//! minute after every start cost a tester twelve percent). A window is scored by its
//! mean frame time, plus half the mean change from one frame to the next (uneven frames
//! count against a way even when its mean is shorter), plus a quarter of how far its
//! longest frame lies above the mean (a way that hitches loses, even when its mean is
//! shorter; the longest of a thirty-to-sixty-frame window is around its p97). Only
//! neighbouring windows of a like load are compared - draws a frame within
//! [`LIKE_DRAWS`] - because the title's load moves with the camera, and a window in a
//! car park is not evidence about a window in the city. Below [`FEW_DRAWS`] draws a
//! frame a window says nothing at all. Deferring is kept only if it wins by [`MARGIN`]
//! in most pairs and by that margin in the median; a tie keeps the title's threads,
//! which costs less processor time.

use std::time::{Duration, Instant};

/// How long each way is tried at a time.
pub(super) const WINDOW: Duration = Duration::from_millis(1000);
/// What of a window is not counted: lists recorded before the switch are still
/// being translated by the way that is being switched away from.
const SETTLE: Duration = Duration::from_millis(200);
/// Windows of each way per trial.
pub(super) const PAIRS: usize = 6;
/// How long the better way is kept before the next trial.
pub(super) const HOLD: Duration = Duration::from_secs(60);
/// After a trial that compared too few pairs to mean anything, how long until the
/// next one: not [`HOLD`], because that kept the title's threads for the first half
/// minute in the world after every start, on a menu's evidence.
pub(super) const RETRY: Duration = Duration::from_secs(5);
/// Neighbouring windows are compared only if their draws a frame are within this
/// share of each other.
const LIKE_DRAWS: f64 = 0.20;
/// Below this many draws a frame a window is a menu or a load, and says nothing
/// about the world.
const FEW_DRAWS: f64 = 500.0;
/// The share by which our threads must score better in a pair to count as a win.
const MARGIN: f64 = 0.03;
/// The weight of the frame-to-frame change in a window's score.
const UNEVEN: f64 = 0.5;
/// The weight of the longest frame's distance above the mean.
const TAIL: f64 = 0.25;

/// A window's frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Window {
    frames: u32,
    /// Sum of the frame times, ms.
    ms: f64,
    /// Sum of the changes from one frame time to the next, ms.
    steps: f64,
    steps_n: u32,
    draws: f64,
    /// The longest frame, ms.
    worst: f64,
}

impl Window {
    fn add(&mut self, ms: f64, step: Option<f64>, draws: f64) {
        self.frames += 1;
        self.ms += ms;
        self.worst = self.worst.max(ms);
        self.draws += draws;
        if let Some(step) = step {
            self.steps += step;
            self.steps_n += 1;
        }
    }

    fn draws(&self) -> f64 {
        self.draws / f64::from(self.frames.max(1))
    }

    /// Mean, plus [`UNEVEN`] times the mean change between frames, plus [`TAIL`]
    /// times the longest frame's distance above the mean, ms. `None` when the window
    /// says nothing: three frames is not a window, and under [`FEW_DRAWS`] the title
    /// is not in the world.
    fn score(&self) -> Option<f64> {
        if self.frames < 3 || self.draws() < FEW_DRAWS {
            return None;
        }
        let mean = self.ms / f64::from(self.frames);
        let uneven = if self.steps_n > 0 { self.steps / f64::from(self.steps_n) } else { 0.0 };
        Some(mean + UNEVEN * uneven + TAIL * (self.worst - mean).max(0.0))
    }
}

/// What a trial found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Verdict {
    /// Whether threads of ours should translate.
    pub(super) defer: bool,
    /// Pairs compared, and of them the ones our threads won.
    pub(super) pairs: usize,
    pub(super) wins: usize,
    /// Median over the pairs of (our threads' score) over (the title's score):
    /// below 1 means ours was better.
    pub(super) ratio: f64,
}

/// The verdict of the pairs of (ours, theirs) windows a trial collected.
pub(super) fn verdict(pairs: &[(Window, Window)]) -> Verdict {
    let mut ratios: Vec<f64> = pairs
        .iter()
        .filter_map(|(on, off)| {
            let (a, b) = (on.score()?, off.score()?);
            let (da, db) = (on.draws(), off.draws());
            ((da - db).abs() <= LIKE_DRAWS * da.max(db)).then_some(a / b)
        })
        .collect();
    let wins = ratios.iter().filter(|&&r| r < 1.0 - MARGIN).count();
    ratios.sort_by(f64::total_cmp);
    let n = ratios.len();
    let ratio = if n == 0 {
        1.0
    } else if n % 2 == 1 {
        ratios[n / 2]
    } else {
        (ratios[n / 2 - 1] + ratios[n / 2]) / 2.0
    };
    // Most of the usable pairs, and at least half the trial's: a trial that produced
    // two usable windows out of twelve is a car park and a menu, and keeps the title's
    // threads, which is the way that asks less of the machine.
    let defer = n * 2 >= PAIRS && wins * 2 > n && ratio < 1.0 - MARGIN;
    Verdict { defer, pairs: n, wins, ratio }
}

#[derive(Debug)]
enum Phase {
    /// Trying: the window under way, whose way it is, the windows so far, and the
    /// ours-window waiting for its pair.
    Trying {
        since: Instant,
        defer: bool,
        window: Window,
        waiting: Option<Window>,
        pairs: Vec<(Window, Window)>,
    },
    /// Keeping the way a verdict chose until `until`.
    Keeping { until: Instant },
}

/// The controller: told of each frame the title presents, says who translates.
#[derive(Debug)]
pub(super) struct Adapt {
    defer: bool,
    phase: Phase,
    last: Option<Instant>,
    last_ms: Option<f64>,
    drawn: Option<u64>,
}

impl Adapt {
    /// Starts trying, with threads of ours first.
    pub(super) fn new(now: Instant) -> Self {
        Adapt {
            defer: true,
            phase: Phase::Trying {
                since: now,
                defer: true,
                window: Window::default(),
                waiting: None,
                pairs: Vec::new(),
            },
            last: None,
            last_ms: None,
            drawn: None,
        }
    }

    /// Whether threads of ours translate now.
    pub(super) fn defer(&self) -> bool {
        self.defer
    }

    /// A frame presented at `now`, with `drawn` the draws counted since the start.
    /// The verdict, when a trial ends.
    pub(super) fn frame(&mut self, now: Instant, drawn: u64) -> Option<Verdict> {
        let ms = self.last.map(|l| now.saturating_duration_since(l).as_secs_f64() * 1000.0);
        let draws = self.drawn.map(|d| drawn.saturating_sub(d) as f64);
        let step = match (ms, self.last_ms) {
            (Some(a), Some(b)) => Some((a - b).abs()),
            _ => None,
        };
        self.last = Some(now);
        self.last_ms = ms;
        self.drawn = Some(drawn);
        match &mut self.phase {
            Phase::Keeping { until } => {
                if now >= *until {
                    self.defer = true;
                    self.phase = Phase::Trying {
                        since: now,
                        defer: true,
                        window: Window::default(),
                        waiting: None,
                        pairs: Vec::new(),
                    };
                }
                None
            }
            Phase::Trying { since, defer, window, waiting, pairs } => {
                let into = now.saturating_duration_since(*since);
                if let (Some(ms), Some(draws)) = (ms, draws)
                    && into >= SETTLE
                {
                    window.add(ms, step, draws);
                }
                if into < WINDOW {
                    return None;
                }
                let done = std::mem::take(window);
                if *defer {
                    *waiting = Some(done);
                } else if let Some(on) = waiting.take() {
                    pairs.push((on, done));
                }
                *defer = !*defer;
                *since = now;
                self.defer = *defer;
                if pairs.len() < PAIRS {
                    return None;
                }
                let v = verdict(pairs);
                self.defer = v.defer;
                let next = if v.pairs * 2 < PAIRS { RETRY } else { HOLD };
                self.phase = Phase::Keeping { until: now + next };
                Some(v)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames of `ms` each with `draws` a frame, for `secs` seconds, asked each
    /// frame which way is being tried - so a scenario can say "ours is faster"
    /// without knowing when the controller is trying which.
    fn run(a: &mut Adapt, at: &mut Instant, drawn: &mut u64, secs: f64, frame: impl Fn(bool, u64) -> (f64, u64)) -> Vec<Verdict> {
        let end = *at + Duration::from_secs_f64(secs);
        let mut out = Vec::new();
        let mut n = 0;
        while *at < end {
            let (ms, draws) = frame(a.defer(), n);
            n += 1;
            *at += Duration::from_secs_f64(ms / 1000.0);
            *drawn += draws;
            out.extend(a.frame(*at, *drawn));
        }
        out
    }

    /// A trial on a title that is measurably faster with our threads has to say so,
    /// after comparing every pair it was asked for.
    #[test]
    fn our_threads_are_kept_where_they_make_frames_shorter() {
        let (mut at, mut drawn) = (Instant::now(), 0);
        let mut a = Adapt::new(at);
        let v = run(&mut a, &mut at, &mut drawn, 14.0, |defer, _| (if defer { 25.0 } else { 33.0 }, 6000));
        assert_eq!(v.len(), 1, "{v:?}");
        assert!(v[0].defer, "ours won: {v:?}");
        assert_eq!(v[0].pairs, PAIRS, "and every pair was usable");
        assert!(a.defer(), "and the controller kept them");
    }

    /// ... and the same machine, told the other way round, keeps the title's threads.
    #[test]
    fn the_title_keeps_its_own_threads_where_ours_only_compete() {
        let (mut at, mut drawn) = (Instant::now(), 0);
        let mut a = Adapt::new(at);
        let v = run(&mut a, &mut at, &mut drawn, 14.0, |defer, _| (if defer { 34.0 } else { 25.0 }, 6000));
        assert_eq!(v.len(), 1, "{v:?}");
        assert!(!v[0].defer, "theirs won: {v:?}");
        assert!(!a.defer());
    }

    /// Uneven frames count against a way even when its mean is shorter, and so does
    /// a hitch: a way that is faster on average but rougher must lose the trial.
    /// Both halves of the score are asserted separately, because a window that only
    /// tested the mean would pass this test with the other two terms missing.
    #[test]
    fn a_shorter_mean_that_is_rougher_does_not_win() {
        let mut smooth = Window::default();
        let mut rough = Window::default();
        for i in 0..40 {
            // 24 ms flat, against 20 ms alternating with 28 ms: the same mean for
            // rough as ... none: its mean is 24 too, its steps are not.
            smooth.add(24.0, Some(0.0), 6000.0);
            rough.add(if i % 2 == 0 { 20.0 } else { 28.0 }, Some(8.0), 6000.0);
        }
        let (s, r) = (smooth.score().unwrap(), rough.score().unwrap());
        assert!((s - 24.0).abs() < 1e-9, "a flat window scores its mean: {s}");
        assert!(r > s, "the same mean, swinging 8 ms between frames, scores worse: {r} vs {s}");

        // A single long frame, same mean and no swing: the tail term must pay for it.
        let mut tailed = Window::default();
        for i in 0..40 {
            tailed.add(if i == 39 { 240.0 } else { 20.0 }, Some(0.0), 6000.0);
        }
        let t = tailed.score().unwrap();
        let mean = tailed.ms / 40.0;
        assert!(t > mean, "a hitch above the mean adds to the score: {t} over a mean of {mean}");
    }

    /// A window under the draw floor says nothing, and a trial whose pairs are not
    /// comparable (a car park next to a city block) is refused rather than averaged:
    /// the ratio of such a pair is a statement about the camera, not about threads.
    #[test]
    fn a_window_that_says_nothing_is_not_compared() {
        let mut few = Window::default();
        for _ in 0..40 {
            few.add(20.0, Some(0.0), 100.0);
        }
        assert_eq!(few.score(), None, "under the draw floor: no score");

        let mut busy = Window::default();
        let mut quiet = Window::default();
        for _ in 0..40 {
            busy.add(24.0, Some(0.0), 9000.0);
            quiet.add(20.0, Some(0.0), 3000.0);
        }
        let v = verdict(&[(busy, quiet); PAIRS]);
        assert_eq!(v.pairs, 0, "unlike loads are not a comparison");
        assert!(!v.defer, "and a trial with nothing to say keeps the title's threads");
    }

    /// A tie, a near-tie, and a trial that splits down the middle all keep the
    /// title's threads: the way being asked for adds threads and costs processor time,
    /// so the burden of proof is on it. (The win count and the median refuse the split
    /// trial together, not independently: more than half the pairs under the margin is
    /// what puts the median under it too, which is why the case worth pinning is the
    /// coin flip rather than a contrived disagreement between the two.)
    #[test]
    fn a_tie_a_near_tie_and_a_split_trial_keep_the_title_on_its_own_threads() {
        let w = |ms: f64| {
            let mut win = Window::default();
            for _ in 0..40 {
                win.add(ms, Some(0.0), 6000.0);
            }
            win
        };
        assert!(!verdict(&[(w(24.0), w(24.0)); PAIRS]).defer, "an exact tie");
        // Two percent better, under the three percent margin.
        assert!(!verdict(&[(w(23.5), w(24.0)); PAIRS]).defer, "inside the margin");
        // Half the pairs clearly ours, half clearly the title's: no verdict for
        // switching, and the cheaper-on-threads way stands.
        let mut split = vec![(w(20.0), w(24.0)); 3];
        split.extend(vec![(w(40.0), w(24.0)); 3]);
        let v = verdict(&split);
        assert_eq!((v.pairs, v.wins), (6, 3), "three pairs each way: {v:?}");
        assert!(!v.defer, "a coin flip does not add threads: {v:?}");
        assert!(v.ratio > 1.0, "and the median says the same: {v:?}");
    }
}
