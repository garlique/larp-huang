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

use std::sync::OnceLock;

/// The master switch's name. `LARP_HARVEST` is accepted for the same value, so the
/// branch's own name works too.
pub(crate) const MASTER: [&str; 2] = ["LARP_VODKA", "LARP_HARVEST"];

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
    let asked = decide(said.as_deref(), fallback, master());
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
    use super::{MASTER, decide, decide_level, off_word, on_word};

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
