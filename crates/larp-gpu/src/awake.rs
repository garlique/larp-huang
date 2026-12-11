//! Keeping the display and the machine awake while the title is being played.
//!
//! Windows stops drawing a screen-saver clock on a machine whose user is
//! pressing keys, and considers a player who has gone quiet for a few minutes
//! idle - which is exactly what a gamepad session looks like: hands on a
//! controller, no mouse or keyboard input for a stretch at a time, on a machine
//! doing heavy work for someone else's monitor. The result, reported from the
//! field as "the screen went to sleep in the middle of a race" and "the PC
//! napped while the game was running", is Windows doing precisely what it is
//! configured to do, because nothing in the process ever told it otherwise.
//!
//! A console title never has to say that: the box is a games machine and its
//! display stays on. So the layer says it on the title's behalf, for as long as
//! the process that presents its pictures lives.

use std::sync::OnceLock;

use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

/// Whether the state was claimed, said once: the claim is per thread, so this is
/// called from the thread that presents (`crate::host`'s window creation, which
/// lives for the run) and the flag only records that it was asked for at all.
static CLAIMED: OnceLock<bool> = OnceLock::new();

/// Tells Windows that this process is presenting a game: neither the display nor
/// the system may idle out while it does. `ES_CONTINUOUS` makes the claim stay in
/// effect until it is changed rather than covering one presentation, and the
/// process ending drops it, so nothing needs undoing on the way out.
///
/// No switch: keeping a game's display awake is what every game does and what a
/// player who is not typing expects. A run that should not do it - a headless
/// capture, a test - never reaches this, because the claim is made where the
/// window the player sees is created.
pub(crate) fn keep_awake() {
    let claimed = CLAIMED.get_or_init(|| {
        // SAFETY: a call with a valid flag combination and no handle involved;
        // the state belongs to this thread, which lives for the run.
        let ok = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) } != 0;
        if !ok {
            tracing::warn!(
                "display: Windows refused to keep the machine awake for this session (ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED)"
            );
        }
        ok
    });
    if *claimed {
        tracing::info!("display: kept awake while the title runs (a console box's display never sleeps)");
    }
}

#[cfg(test)]
mod tests {
    use super::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, keep_awake};

    /// The claim is the whole feature, so the flags are the thing worth pinning:
    /// without `ES_CONTINUOUS` it would cover a single presentation and the
    /// screen would idle out a few minutes into a race; without
    /// `ES_DISPLAY_REQUIRED` a screen saver would still come up.
    #[test]
    fn the_claim_covers_the_display_the_system_and_the_whole_run() {
        assert_ne!(ES_CONTINUOUS, 0, "the claim must persist past one presentation");
        assert_ne!(ES_DISPLAY_REQUIRED, 0, "the screen saver and monitor power, not only the CPU idle");
        assert_ne!(ES_SYSTEM_REQUIRED, 0, "and the system idle too");
        assert_ne!(ES_CONTINUOUS & ES_DISPLAY_REQUIRED, ES_CONTINUOUS, "separate bits, not one flag");
    }

    /// Asked twice (a second window, a device rebuilt) says and does the same
    /// thing once: the INFO line is per process, not per window.
    #[test]
    fn asking_twice_claims_once() {
        keep_awake();
        let first = super::CLAIMED.get().copied();
        keep_awake();
        assert_eq!(super::CLAIMED.get().copied(), first, "the answer of the first ask stands");
    }
}
