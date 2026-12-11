//! What each replacement container was compiled with.
//!
//! A container's bytes depend on the flags dxc ran with, and one of those
//! flags is not a file: `LARP_RT_COUNTS` is defined where the `diagnostics`
//! feature is on, so the *same* `.hlsl` compiles to a container with the
//! replacements' per-wave counters and to one without them. The counters cost
//! a wave an atomic add per counter, all of them to one cache line of one
//! buffer, and the `RaytraceVBuffer_*` walkers' cost runs with how much of
//! the screen is glass: 71dcc2c took them out of the plain build for that
//! reason, and `shaders/replace/README.md` makes "counters and hit samples are
//! diagnostics only" one of the three rules a walk keeps.
//!
//! Modification time cannot answer "compiled with what flags", and it is
//! actively misleading here: a `cargo check --features diagnostics` run leaves
//! its containers in `target/shader-replace/` newer than every source, and the
//! `cargo build --release` that follows keeps them and ships the counters.
//! v0.45 did exactly that, and the release's frame time went back to the
//! full-screen-glass dip the counters were removed for. So the flags are
//! recorded beside the container, in a file outside the replacement folder:
//! `tools/release.py` ships that folder's files as they are.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A compiled container, named by its path under the replacement folder:
/// `<name>.dxil`, or `heap-2097152/<name>.dxil` for the wide variant.
pub(crate) type Key = PathBuf;

/// dxc's arguments for one variant: its target profile, its optimization, and
/// what is defined. The source file and `-Fo`'s output are the caller's, and
/// the record's text is these arguments joined: one list decides both the
/// command and what a kept container must match, so the two cannot drift.
pub(crate) fn dxc_args(profile: &str, opt: &str, heap_size: Option<u32>, counts: bool) -> Vec<String> {
    let mut args = vec![
        "-nologo".to_string(),
        "-T".to_string(),
        profile.to_string(),
        "-E".to_string(),
        "main".to_string(),
        "-HV".to_string(),
        "2021".to_string(),
        // Upstream's: the cs_6_6 replacements use `float16_t`, and dxc only lets them
        // with the flag on - without it a program that asks for native 16-bit comes out
        // with the wide arithmetic instead. `shader_replace` reads the SFI0 feature bit
        // dxc sets for it, so a container built either way is at least recognised.
        "-enable-16bit-types".to_string(),
        opt.to_string(),
        "-Qstrip_reflect".to_string(),
        "-Qstrip_debug".to_string(),
    ];
    // A replacement's per-wave diagnostics counters (`rt_count`, README "Ray
    // tracing"): compiled in only where the report reads them, because in a
    // plain build they cost an atomic add per counter per wave to one cache
    // line of one buffer, and the numbers go nowhere.
    if counts {
        args.push("-DLARP_RT_COUNTS".to_string());
    }
    if let Some(size) = heap_size {
        // No -validator-version pin: dxc 1.8 (the current Windows SDK) rejects
        // 1.9, and the DXIL it emits is what every existing replacement uses.
        args.push(format!("-DLARP_VIEW_HEAP_SIZE={size}u"));
    }
    args
}

/// What a list of arguments says about the code, for the record.
pub(crate) fn flags_of(args: &[String]) -> String {
    args.iter().map(String::as_str).collect::<Vec<_>>().join(" ")
}

/// A container's path under the replacement folder, spelled the way the record
/// spells it: a `/` between the parts, whatever the host's separator, since
/// the record is read back on this host and a key that comes back with the
/// other spelling names nothing. A key is only ever looked up, never opened.
pub(crate) fn key_of(rel: &Path) -> Key {
    PathBuf::from(rel.to_string_lossy().replace('\\', "/"))
}

/// The record as text: one line per container, its flags, a tab, its path.
pub(crate) fn text(record: &BTreeMap<Key, String>) -> String {
    let mut text = String::new();
    for (key, flags) in record {
        text.push_str(flags);
        text.push('\t');
        text.push_str(&key.to_string_lossy().replace('\\', "/"));
        text.push('\n');
    }
    text
}

/// `text` read back. A line without a tab is dropped rather than failed on:
/// the record is a cache, and the answer to an unreadable one is to compile
/// everything again, which is always safe.
pub(crate) fn parse(text: &str) -> BTreeMap<Key, String> {
    let mut record = BTreeMap::new();
    for line in text.lines() {
        let Some((flags, key)) = line.split_once('\t') else { continue };
        record.insert(key_of(Path::new(key)), flags.to_string());
    }
    record
}

/// Whether the container `key` names must be compiled again: `made` is what
/// the record says it was compiled with, if the record has it at all, and
/// `written` when the file was written, if it is there.
///
/// A container the record does not name is compiled: the flags it was made
/// with are then unknown, and keeping an unknown container is how a release
/// ends up shipping another build's code. `written` older than the newest of
/// the inputs is the rule that was there before (a source, include, or dxc
/// newer than the container rebuilds it), kept exactly as it was.
pub(crate) fn need_compile(made: Option<&String>, written: Option<SystemTime>, want: &str, newest: SystemTime) -> bool {
    match (made.map(String::as_str), written) {
        (Some(flags), Some(at)) => flags != want || at < newest,
        _ => true,
    }
}
