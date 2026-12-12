//! The features this fork took from another, and the one switch that turns them
//! all on.
//!
//! Every harvested feature has its own variable, because an improvement bundled
//! with nine others cannot be judged: the A/B that shows one of them costing frame
//! time has to be able to say which. But listing nine variables in a launch script
//! is how a run ends up testing three of them, so one variable - `LARP_VODKA=1` -
//! is the *default* for every feature below, and each still answers its own name
//! when that name is set. Leaving it unset is the fork's own behaviour, feature by
//! feature, exactly as it was before any of this.
//!
//! A feature whose own variable is set is decided by its own variable, whatever the
//! master says: once the master is on, taking one feature out for a comparison run
//! is one line, not a rebuild.

use std::fmt::Write as _;
use std::sync::OnceLock;

/// The harvested switches, each named once so a gate and the listing cannot drift
/// apart on a spelling.
pub(crate) const THIN_THREADS: &str = "LARP_THIN_THREADS";
pub(crate) const USES_MRU: &str = "LARP_USES_MRU";
pub(crate) const TEX_BLOCK_MB: &str = "LARP_TEX_BLOCK_MB";
pub(crate) const BLOB_QUEUE_GATE: &str = "LARP_BLOB_QUEUE_GATE";
pub(crate) const PLACE_MOVE: &str = "LARP_PLACE_MOVE";
pub(crate) const SEND_AS_PREPARED: &str = "LARP_SEND_AS_PREPARED";
pub(crate) const LAZY_PIPELINES: &str = "LARP_LAZY_PIPELINES";
pub(crate) const WAIT_PIPELINES: &str = "LARP_WAIT_PIPELINES";
pub(crate) const DEFER_LISTS: &str = "LARP_DEFER_LISTS";
pub(crate) const DEFER_BACKLOG: &str = "LARP_DEFER_BACKLOG";
pub(crate) const COLD_SKIP: &str = "LARP_COLD_SKIP";
pub(crate) const DIRTY_4K: &str = "LARP_DIRTY_4K";
pub(crate) const CULL_FIRST: &str = "LARP_CULL_FIRST";
pub(crate) const MIP_BIAS: &str = "LARP_MIP_BIAS";
pub(crate) const THROTTLE_NV_COMPILER: &str = "LARP_THROTTLE_NV_COMPILER";
pub(crate) const NV_COMPILER_PRIO: &str = "LARP_NV_COMPILER_PRIO";
pub(crate) const PIPELINE_THROTTLE: &str = "LARP_PIPELINE_THROTTLE";
pub(crate) const ARENA_KEEP: &str = "LARP_ARENA_KEEP";
pub(crate) const HEAP_GAP: &str = "LARP_HEAP_GAP";
pub(crate) const GPU_DETILE: &str = "LARP_GPU_DETILE";
pub(crate) const THIN_PRIORITY: &str = "LARP_THIN_PRIORITY";
pub(crate) const THIN_CORES: &str = "LARP_THIN_CORES";

/// One harvested switch: its name, what it does when it is on, and whether the
/// fork runs it on without being asked. A count or a word (`LARP_ARENA_KEEP`,
/// `LARP_MIP_BIAS`) is listed with the value its absence means.
pub(crate) struct Feature {
    pub(crate) name: &'static str,
    pub(crate) default: &'static str,
    pub(crate) what: &'static str,
}

/// Everything this fork took from the other, in the order a run would meet it.
/// `larp harvest` prints this, and a gate that is not listed here is a gate nobody
/// can find.
pub(crate) const FEATURES: &[Feature] = &[
    Feature {
        name: DEFER_LISTS,
        default: "off",
        what: "draws, dispatches and the per-mesh state binds go onto a per-list stream for six workers of ours to translate; every argument is a value or copied at the call",
    },
    Feature {
        name: LAZY_PIPELINES,
        default: "off",
        what: "make only the pipelines a draw or dispatch actually asks for, for a fast rebuild-to-rebuild loop",
    },
    Feature {
        name: WAIT_PIPELINES,
        default: "off",
        what: "waits for every pipeline being made even on a build whose watchdog cannot be fed",
    },
    Feature {
        name: "LARP_LIGHT_REFRESH",
        default: "on",
        what: "a standing copy that asked about a span and found it unchanged asks again only when a per-block write epoch moves, instead of scanning the journal for the range at every submission",
    },
    Feature {
        name: "LARP_EPOCH_SHIFT",
        default: "16 (64 KiB blocks)",
        what: "the block of address space one write epoch counts, for a title whose buffers are few and huge",
    },
    Feature {
        name: SEND_AS_PREPARED,
        default: "off (`report` plans and counts; sending groups early is not in this build)",
        what: "a large immediate submission is planned as groups the card could run while the next is still being prepared, and the report line says whether this title's submissions have dependency-closed boundaries worth cutting",
    },
    Feature {
        name: PLACE_MOVE,
        default: "on",
        what: "a large read-only copy that was refused the card at the moment it was made is offered to the card again, once a frame, when something has read it",
    },
    Feature {
        name: BLOB_QUEUE_GATE,
        default: "on",
        what: "the blob writer's queue holds at most an eighth of the commit headroom; a worker waits for room, a title thread's blob is dropped instead of piled up",
    },
    Feature {
        name: TEX_BLOCK_MB,
        default: "the card's own (64 MiB, 32 MiB on a tight budget)",
        what: "the size of the heaps the placed-texture pools are grown by, for a card that cannot fill a big one",
    },
    Feature {
        name: USES_MRU,
        default: "on",
        what: "a repeated use of the same texture by one list skips the named-use map instead of locking and hashing it",
    },
    Feature {
        name: THIN_THREADS,
        default: "6 threads",
        what: "how many of ours translate the written-down list calls",
    },
    Feature {
        name: DEFER_BACKLOG,
        default: "4096 calls",
        what: "how far a list's stream may run ahead before the title runs its own call",
    },
    Feature {
        name: COLD_SKIP,
        default: "on",
        what: "a shadow refresh passes over a 2 MiB chunk nothing has been written into",
    },
    Feature {
        name: DIRTY_4K,
        default: "on",
        what: "a stale page the copy already holds takes only the 4 KiB sub-pages the kernel named",
    },
    Feature {
        name: CULL_FIRST,
        default: "on",
        what: "the title's culling chain is never left out of the pipelines that get made",
    },
    Feature {
        name: MIP_BIAS,
        default: "off (the title's own bias)",
        what: "samplers the title makes carry the render scale's mip bias (auto is NVIDIA's number)",
    },
    Feature {
        // (`MASTER_EXEMPT`: the master switch leaves this one off, and the listing
        // says so rather than letting someone find out from a stalled load.)
        name: THROTTLE_NV_COMPILER,
        default: "off, and the master leaves it off",
        what: "the host's own shader-compile threads are put where the run's phase wants them",
    },
    Feature {
        name: NV_COMPILER_PRIO,
        default: "-1 (below normal)",
        what: "where those threads go while the title is being played",
    },
    Feature {
        name: PIPELINE_THROTTLE,
        default: "on",
        what: "pipeline compiles wait when Windows is short of commit headroom, instead of into the pagefile",
    },
    Feature {
        name: ARENA_KEEP,
        default: "256 MiB",
        what: "idle upload arenas stay committed between loads instead of being made again",
    },
    Feature {
        name: HEAP_GAP,
        default: "2048 bytes",
        what: "how far apart two fed-heap announcements may be and still become one copy",
    },
    Feature {
        name: GPU_DETILE,
        default: "off",
        what: "a streamed block-compressed mip of 64 KiB or more, in a layout the address maths reaches, is detiled by one compute dispatch on the card instead of a pass over its bytes by the worker that read them",
    },
    Feature {
        name: THIN_PRIORITY,
        default: "below (as this fork has always run them)",
        what: "which lane the threads that translate the written-down list calls stand in: below the title, with it, or above it unthrottled (what the other fork runs them at)",
    },
    Feature {
        name: THIN_CORES,
        default: "off",
        what: "those same threads ask for the processors the layer's frame threads are placed on, instead of running wherever the process was started",
    },
];

/// What the switches in [`FEATURES`] would do in this environment: their own value
/// if they have one, the master's on otherwise, and their own default with neither.
/// For `larp harvest`, which is a report, so nothing here is cached.
pub fn listing() -> String {
    let master = asked_any();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "harvest: {} features taken from the other fork; master switch {} = {}",
        FEATURES.len(),
        MASTER[0],
        if master { "on" } else { "off (each feature's own default stands)" }
    );
    for f in FEATURES {
        let said = std::env::var(f.name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let state = match said.as_deref() {
            Some(said) => format!("{said} (its own variable)"),
            // (Already on by its own default: the master adds nothing to say.)
            None if !master || default_on(f.default) => format!("{} (default)", f.default),
            None if raised_by_master(f) => "on (by the master)".to_string(),
            None if !switch_shaped(f.default) => format!("{} (default: a value the master cannot set)", f.default),
            // (Told to leave it off: the row's own default text says so, which is
            // how `LARP_THROTTLE_NV_COMPILER` already reads.)
            None => format!("{} (default)", f.default),
        };
        let _ = writeln!(out, "  {:<26} {:<24} {}", f.name, state, f.what);
    }
    out
}

/// Whether the master's "everything the branch harvested" can raise `f` out of
/// its off. Two kinds of row it cannot: a count or a word (`LARP_ARENA_KEEP`,
/// `LARP_THIN_PRIORITY`), whose answer is a value the shorthand has no way to
/// choose, and a row in [`MASTER_EXEMPT`], off because it was measured to hurt.
/// Saying otherwise in the report is how someone reads a measured off as a
/// tested on, in the one listing that is supposed to be trustworthy.
fn raised_by_master(f: &Feature) -> bool {
    master_raises(f.name) && switch_shaped(f.default)
}

/// Whether a listed default is phrased as a switch (`on ...` / `off ...`) rather
/// than as the number or word the feature actually takes.
fn switch_shaped(default: &str) -> bool {
    default_on(default) || default.starts_with("off")
}

/// Whether a listed default means the feature runs without being asked, read from
/// the words [`listing`] prints so the report and the gate cannot disagree about
/// what "on" means.
fn default_on(default: &str) -> bool {
    default.starts_with("on")
}

/// The master switch's name. `LARP_HARVEST` is accepted for the same value, so the
/// branch's own name works too.
pub(crate) const MASTER: [&str; 2] = ["LARP_VODKA", "LARP_HARVEST"];

/// Whether either master name is set to something that is not an off word, without
/// caching: the report asks this outside any run.
fn asked_any() -> bool {
    MASTER.iter().any(|name| {
        std::env::var(name)
            .ok()
            .as_deref()
            .map(str::trim)
            .is_some_and(|said| !said.is_empty() && !off_word(said))
    })
}

/// Whether the master asks for everything.
pub(crate) fn master() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = MASTER.iter().any(|name| {
            std::env::var(name)
                .ok()
                .as_deref()
                .map(str::trim)
                .is_some_and(|said| !said.is_empty() && !off_word(said))
        });
        if asked {
            tracing::info!(
                "harvest: {} is on, so every feature taken from the other fork is on unless its own variable says otherwise",
                MASTER[0]
            );
        }
        asked
    })
}

/// Features the master switch does not raise out of their off.
///
/// `LARP_VODKA` is a shorthand for "give me everything this branch took from the other
/// fork", and for most of them that is the right reading. It is the wrong one for a
/// feature whose own default is off *because it was measured to hurt*: the module for
/// the driver's compile-thread priorities says in its own text that the fork it came
/// from ships it opt-in after measuring multi-second stalls, and the master turning it
/// on is what stopped a title loading at its first screen on the machine that runs it -
/// a call that takes the loader lock, made from the thread that feeds the title's hold.
/// A shorthand must not override a measured off, so it does not raise these.
pub(crate) const MASTER_EXEMPT: &[&str] = &[THROTTLE_NV_COMPILER];

/// Whether the master may raise `name` out of its own off.
fn master_raises(name: &str) -> bool {
    !MASTER_EXEMPT.contains(&name)
}

/// Whether `name` is on: its own variable if it has one, the master otherwise,
/// `fallback` if neither has an opinion. A feature the master turned on is noted,
/// so [`said_features`] can say what a run actually switched on.
pub(crate) fn on(name: &str, fallback: bool) -> bool {
    let said = asked(name);
    if let Some(said) = said.as_deref() {
        if !known(said) {
            tracing::warn!("{name}: {said:?} is not a switch word, read as on; use 1 or 0");
        }
    }
    let asked = decide(said.as_deref(), fallback, master() && master_raises(name));
    if asked && !fallback && master() {
        let names = ON_BY_MASTER.get_or_init(Default::default);
        let mut names = names.lock().unwrap_or_else(|e| e.into_inner());
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
            // (Said as it happens, once per feature: a run that turned the harvest
            // on reads off this line what it turned on, in the order the layer
            // asked - and each of them still answers its own variable.)
            tracing::info!(
                feature = name,
                on = names.len(),
                "harvest: this feature is on because of the master switch (its own variable still decides)"
            );
        }
    }
    asked
}

/// Which of the three opinions decides: the feature's own words, then the master,
/// then the fallback. An empty value is as unset, which is what
/// `set LARP_X= && ...` from cmd leaves behind.
pub(crate) fn decide(said: Option<&str>, fallback: bool, master: bool) -> bool {
    match said.map(str::trim) {
        Some(said) if !said.is_empty() => on_word(said),
        _ => master || fallback,
    }
}

/// Whether `name` was set to something: an unset or empty variable is no opinion,
/// which is what `set LARP_X= && ...` from cmd leaves behind.
fn asked(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// A harvested switch that counts: `0` off, `1` on, `2` a feature's own middle
/// setting (its name, `alt`, is read through [`word`]). Same three opinions as
/// [`on`]: its own variable, then the master, then the feature's default.
pub(crate) fn level(name: &str, default: u8) -> u8 {
    decide_level(asked(name).as_deref(), default, master(), word(name).as_deref())
}

/// The counting decision, apart from the environment.
fn decide_level(said: Option<&str>, default: u8, master: bool, lowered: Option<&str>) -> u8 {
    match said.map(str::trim) {
        Some(said) if !said.is_empty() => {
            let said = lowered.unwrap_or(said);
            match said {
                "0" | "off" | "no" | "false" => 0,
                "1" | "on" | "yes" | "true" => 1,
                "2" => 2,
                "alt" => 2,
                other => other.parse::<u8>().unwrap_or(1),
            }
        }
        _ => {
            if master {
                1
            } else {
                default
            }
        }
    }
}

/// A harvested variable's own word, lowercased and trimmed (`alt`, `auto-soft`),
/// `None` when it is unset or empty.
pub(crate) fn word(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
}

/// The words that mean on: anything that is not one of the off words, so a typo
/// keeps the feature in a run that asked for it.
fn on_word(said: &str) -> bool {
    !off_word(said)
}

/// Whether a word is one of the four that mean on; a word that is neither set of
/// words is on, with a warning from [`on`] - which is how every other switch in
/// this layer reads a value nobody meant.
fn known(said: &str) -> bool {
    matches!(said.to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes" | "0" | "off" | "false" | "no")
}

/// The words that mean off.
fn off_word(said: &str) -> bool {
    matches!(said.to_ascii_lowercase().as_str(), "0" | "off" | "no" | "false")
}

/// The features turned on by the master rather than by their own variable, each
/// named once, in the order they were first asked about.
static ON_BY_MASTER: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> = std::sync::OnceLock::new();

#[cfg(test)]
mod tests {
    use super::{
        ARENA_KEEP, DEFER_LISTS, Feature, THIN_PRIORITY, THROTTLE_NV_COMPILER, default_on, decide, decide_level,
        master_raises, off_word, on_word, raised_by_master, switch_shaped, FEATURES, MASTER,
    };

    /// A row of the report, for the rules the report follows.
    const fn row(name: &'static str, default: &'static str) -> Feature {
        Feature { name, default, what: "" }
    }

    /// The report may only say "on (by the master)" of a switch the master can
    /// actually raise: not of a measured off, and not of a knob whose answer is
    /// a number or one of several words, which no shorthand can choose.
    #[test]
    fn the_report_promises_only_what_the_master_can_set() {
        assert!(raised_by_master(&row(DEFER_LISTS, "off")), "a switch off for caution is the shorthand's to raise");
        assert!(
            !raised_by_master(&row(THROTTLE_NV_COMPILER, "off, and the master leaves it off")),
            "a measured off is not"
        );
        assert!(!raised_by_master(&row(ARENA_KEEP, "256 MiB")), "a count is not something to turn on");
        assert!(
            !raised_by_master(&row(THIN_PRIORITY, "below (as this fork has always run them)")),
            "neither is one of several words"
        );
        // Every row of the report follows one of those two rules, so the line a
        // run reads cannot name a feature the run does not have.
        for f in FEATURES {
            if !switch_shaped(f.default) {
                assert!(!raised_by_master(f), "{}: a value the master cannot set", f.name);
            }
        }
    }

    /// `LARP_VODKA` is shorthand for "everything this branch harvested", and that is
    /// the wrong reading for a feature that is off *because it was measured to hurt*:
    /// the master may raise the cautious ones, and must not raise that one. Its own
    /// variable still decides either way - the exemption is about the shorthand, not
    /// about anyone who asked for the feature by name.
    #[test]
    fn the_master_raises_a_cautionary_off_but_not_a_measured_one() {
        assert!(master_raises(DEFER_LISTS), "off for caution is the shorthand's to raise");
        assert!(!master_raises(THROTTLE_NV_COMPILER), "off after measurement is not");
        let shorthand = true;
        assert!(decide(None, false, shorthand && master_raises(DEFER_LISTS)), "raised by the master");
        assert!(!decide(None, false, shorthand && master_raises(THROTTLE_NV_COMPILER)), "left off");
        assert!(
            decide(Some("1"), false, false),
            "asked for by its own name, it comes on whatever the master does"
        );
    }

    /// The listing is what a person runs an A/B from, so it has to be a table and
    /// not a guess: every feature named once, every feature saying what it does, and
    /// the state of one that has its own variable beating the master.
    #[test]
    fn the_listing_names_every_feature_once_and_says_what_it_does() {
        assert!(!FEATURES.is_empty(), "the harvest has features to list");
        for (i, f) in FEATURES.iter().enumerate() {
            assert!(f.name.starts_with("LARP_"), "{} is not a switch name", f.name);
            assert!(!f.what.is_empty(), "{} says nothing about what it does", f.name);
            assert!(!f.default.is_empty(), "{} does not say its default", f.name);
            assert!(
                FEATURES.iter().skip(i + 1).all(|other| other.name != f.name),
                "{} is listed twice",
                f.name
            );
        }
        assert!(default_on("on"), "a default that starts with on is on");
        assert!(default_on("on (by the master)"));
        assert!(!default_on("off"), "off is not on");
        assert!(!default_on("256 MiB"), "a number is not on: it is a value");
        assert!(!default_on("off (the title's own bias)"));
    }

    /// The master's names, pinned: a run that turns the harvest on with a
    /// variable nobody reads would silently test the old behaviour.
    #[test]
    fn the_master_is_named_and_named_again() {
        assert_eq!(MASTER, ["LARP_VODKA", "LARP_HARVEST"]);
    }

    /// The three opinions in order: the feature's own word beats the master, the
    /// master beats the fallback, and an empty value is no value at all.
    #[test]
    fn a_feature_owns_its_own_variable_and_the_master_owns_the_rest() {
        // (Its own word decides, both ways, whatever the master and fallback say.)
        assert!(!decide(Some("0"), true, true), "the feature says off, so off");
        assert!(!decide(Some("off"), true, true));
        assert!(decide(Some("1"), false, false), "the feature says on, so on");
        assert!(decide(Some("on"), false, false));
        // (No own word: the master turns a default-off feature on...)
        assert!(decide(None, false, true), "master on, fallback off: on");
        assert!(decide(Some("  "), false, true), "blank is as unset");
        // (...and with neither, the feature's own default stands.)
        assert!(!decide(None, false, false), "nothing asked: the fork's default");
        assert!(decide(None, true, false), "a feature that is on by default stays on");
        assert!(decide(Some("nonsense"), false, false), "a typo keeps it on: it is not an off word");
    }

    /// The off words, exactly: a value that is not one of them is on.
    /// The same three opinions for the switches that count, with the words this
    /// layer already understands and `alt` as the middle setting it means.
    #[test]
    fn a_counting_switch_takes_the_same_three_opinions() {
        assert_eq!(decide_level(Some("0"), 1, true, Some("0")), 0, "its own off beats the master");
        assert_eq!(decide_level(Some("off"), 1, true, Some("off")), 0);
        assert_eq!(decide_level(Some("alt"), 1, false, Some("alt")), 2, "a feature's middle setting");
        assert_eq!(decide_level(Some("1"), 0, false, Some("1")), 1);
        assert_eq!(decide_level(None, 1, false, None), 1, "the feature's default stands");
        assert_eq!(decide_level(None, 0, true, None), 1, "the master turns it on");
        assert_eq!(decide_level(None, 0, false, None), 0, "nothing asked");
        assert_eq!(decide_level(Some(""), 0, false, None), 0, "empty is unset");
        assert_eq!(decide_level(Some("7"), 1, false, Some("7")), 7, "a number is a number");
        assert_eq!(decide_level(Some("odd"), 0, false, Some("odd")), 1, "a word that is not one is on");
    }

    #[test]
    fn only_the_off_words_turn_a_feature_out() {
        for said in ["0", "off", "no", "false"] {
            assert!(off_word(said), "{said}");
            assert!(!on_word(said));
        }
        for said in ["1", "on", "yes", "true", "alt", "maybe", "0x", "OFF-ish"] {
            assert!(on_word(said), "{said} is on: it is not an off word");
        }
    }
}
