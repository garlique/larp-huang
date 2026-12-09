//! The replacement container cache: what flags a kept `target/shader-replace`
//! container was compiled with, and when a build must compile it again.
//!
//! The bug these hold is the one that cost v0.45 its frame time in a scene
//! with the windshield across the screen: `cargo check --features diagnostics`
//! wrote the six `RaytraceVBuffer_*` containers with `-DLARP_RT_COUNTS` into
//! `target/shader-replace/`, the `cargo build --release` that followed found
//! every one of them newer than its source, kept it, and shipped the counters
//! that 71dcc2c had taken out of the plain build because they cost a wave an
//! atomic add per counter to one cache line of one buffer, per ray-path, at
//! full-screen glass.

#[path = "../build_support/dxc_cache.rs"]
mod dxc_cache;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use dxc_cache::{Key, dxc_args, flags_of, key_of, need_compile, parse, text};

fn key(name: &str) -> Key {
    key_of(Path::new(name))
}

/// An hour ago, for a container written before its sources changed.
fn older() -> SystemTime {
    SystemTime::now() - Duration::from_secs(3600)
}

/// The plain and diagnostics argument lists of one variant, as the script
/// makes them.
fn plain() -> Vec<String> {
    dxc_args("cs_6_6", "-O3", Some(1_000_000), false)
}

fn counted() -> Vec<String> {
    dxc_args("cs_6_6", "-O3", Some(1_000_000), true)
}

/// The v0.45 case: the container on disk is the diagnostics build's, newer
/// than every input, and the build asking is a plain one.
#[test]
fn a_container_made_with_the_counters_is_not_kept_for_a_build_without_them() {
    let made = flags_of(&counted());
    let want = flags_of(&plain());
    assert_ne!(made, want, "the counters are in what the record names");
    assert!(
        need_compile(Some(&made), Some(SystemTime::now()), &want, older()),
        "a fresh container compiled with other flags is a container of another build's code"
    );
}

/// ... and the same the other way: a diagnostics build may not keep the
/// plain build's container, whose counters the diagnostics report reads.
#[test]
fn a_container_made_without_the_counters_is_not_kept_for_a_diagnostics_build() {
    let made = flags_of(&plain());
    let want = flags_of(&counted());
    assert!(need_compile(Some(&made), Some(SystemTime::now()), &want, older()));
}

#[test]
fn a_container_of_the_same_flags_and_newer_than_its_inputs_is_kept() {
    let want = flags_of(&plain());
    assert!(!need_compile(Some(&want), Some(SystemTime::now()), &want, older()), "nothing to do");
}

/// The rule that was there before the flags were recorded, kept as it was: a
/// source, include, or compiler newer than the container rebuilds it.
#[test]
fn a_container_older_than_its_newest_input_is_recompiled() {
    let want = flags_of(&plain());
    assert!(need_compile(Some(&want), Some(older()), &want, SystemTime::now()));
}

/// A container the record says nothing about is not trusted, even when the
/// file is there and fresh: an unknown container is how a release ends up
/// shipping another build's code, which is the bug this records against.
#[test]
fn a_container_of_unknown_flags_is_recompiled() {
    let want = flags_of(&plain());
    assert!(need_compile(None, Some(SystemTime::now()), &want, older()));
    assert!(need_compile(Some(&want), None, &want, older()), "no file: compile");
}

#[test]
fn the_flags_name_everything_that_changes_the_code() {
    let base = flags_of(&plain());
    assert_eq!(base, flags_of(&plain()), "the same variant says the same thing");
    assert_ne!(base, flags_of(&counted()), "the counters");
    assert_ne!(base, flags_of(&dxc_args("cs_6_6", "-O3", Some(2_097_152), false)), "the heap's slots");
    assert_ne!(base, flags_of(&dxc_args("cs_6_6", "-Od", Some(1_000_000), false)), "the optimization");
    assert_ne!(base, flags_of(&dxc_args("ps_6_6", "-O3", Some(1_000_000), false)), "the stage");
    // The two variants of the `nvidia-od` sidecar, which the folder's name
    // tells apart but whose record lines must not read the same.
    assert_ne!(
        flags_of(&dxc_args("cs_6_6", "-Od", Some(1_000_000), false)),
        flags_of(&dxc_args("cs_6_6", "-Od", Some(2_097_152), false))
    );
}

#[test]
fn the_record_round_trips_over_its_own_text() {
    let mut record: BTreeMap<Key, String> = Default::default();
    for (name, args) in [
        ("6d7fe7745ab9c6d8.compute.dxil", plain()),
        ("heap-2097152/6d7fe7745ab9c6d8.compute.dxil", dxc_args("cs_6_6", "-O3", Some(2_097_152), false)),
        ("nvidia-od/191ecaed66eea3b1.compute.dxil", dxc_args("cs_6_6", "-Od", Some(1_000_000), false)),
        ("08e50a381bf0a55d.compute.dxil", counted()),
    ] {
        record.insert(key(name), flags_of(&args));
    }
    assert_eq!(parse(&text(&record)), record);
}

/// A torn or hand-edited record is not a build error: what it fails to name
/// is compiled again.
/// The wide and `nvidia-od` variants are the record's only subdirectories, and
/// a key spelled with the host's separator on one side and `/` on the other
/// would name nothing: the variant would be compiled by every build, and the
/// record would grow the other spelling beside it.
#[test]
fn a_subdirectory_key_is_the_same_key_from_either_spelling() {
    assert_eq!(key_of(Path::new("heap-2097152/name.dxil")), key_of(Path::new("heap-2097152\\name.dxil")));
    let mut record: BTreeMap<Key, String> = Default::default();
    record.insert(key("heap-2097152/name.dxil"), flags_of(&plain()));
    let read = parse(&text(&record));
    assert_eq!(read, record, "the record reads back the keys it wrote");
    assert_eq!(
        read.get(&key("heap-2097152\\name.dxil")).map(String::as_str),
        Some(flags_of(&plain()).as_str()),
        "a host path finds the entry the file spelled the other way"
    );
}

#[test]
fn the_record_drops_the_lines_it_cannot_read() {
    let read = parse("no tab here\n-O3 -T cs_6_6\tname.dxil\n\n");
    assert_eq!(read.len(), 1);
    assert_eq!(read.get(&key("name.dxil")).map(String::as_str), Some("-O3 -T cs_6_6"));
    assert!(need_compile(read.get(&key("other.dxil")), Some(SystemTime::now()), "-O3", older()));
}
