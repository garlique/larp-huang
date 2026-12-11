//! The two ways a scripted edit has damaged this repository's sources on this branch,
//! asserted from the files on disk rather than from a reviewer's eye.
//!
//! First: a script that opens a file without naming an encoding uses the console's code
//! page on Windows, reads the UTF-8 bytes of a `→` as three characters of CP1252, and
//! writes back `â†’`. That destroyed the text of `docs/environment-variables.md` once
//! and quietly rewrote five comments in `watch.rs` another time; both were caught only
//! when a later script could not decode what the earlier one had written. Real prose in
//! the Rust sources uses arrows and em dashes and nothing else outside ASCII, so the
//! signature characters of the damage are recognizable.
//!
//! Second: the bytes of `crates/larp-shader/src/**/*.rs` and of `shader_cache.rs` are
//! hashed verbatim into the key every user's pipeline blob is named by (`include_str!`
//! feeds `larp_shader::sources()`). A script that writes one of those files with CRLF
//! does not reformat it, it renames the cache. `.gitattributes` pins them to LF in the
//! repository, which is why the damage hides in a working tree rather than in a diff.

use std::path::{Path, PathBuf};

/// Every `.rs` under `dir`, and the file itself if it is one.
fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        panic!("{} is not readable: is the checkout where the test expects?", dir.display());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(sources(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    out
}

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("larp-gpu sits in a workspace's crates directory")
        .to_path_buf()
}

/// A Rust source that decodes as UTF-8 and holds none of the characters a CP1252
/// misdecode writes: `â` and `Â` are what the first byte of a UTF-8 character above
/// U+00C0 looks like when it is read in CP1252 - the arrow and the dash this document
/// argues in, in either of the two orders a misdecode can leave them in (`Â` leads the
/// two-byte Latin-1 supplements, `â` the three-byte arrows, dashes and quotes) - and
/// neither belongs in this workspace's code. The prose that legitimately carries them
/// lives in `locales/*.json`, which Hygiene checks, not this test.
#[test]
fn rust_sources_hold_no_console_code_page_damage() {
    let mut checked = 0;
    let mut damaged = Vec::new();
    for crate_dir in ["larp-gpu", "larp-shader", "larp-hle", "larp-formats", "larp-core"] {
        for file in sources(&crates_dir().join(crate_dir).join("src")) {
            let bytes = std::fs::read(&file).expect("a source just listed");
            let Ok(text) = std::str::from_utf8(&bytes) else {
                damaged.push(format!("{}: does not decode as UTF-8", file.display()));
                continue;
            };
            checked += 1;
            for signature in ['â', 'Ã'] {
                if text.contains(signature) {
                    let line = text
                        .lines()
                        .find(|l| l.contains(signature))
                        .map(|l| l.trim().to_string())
                        .unwrap_or_default();
                    damaged.push(format!(
                        "{}: contains `{signature}`, which is what a UTF-8 byte looks like after a \
                         script has read it in the console's code page - first line: {line}",
                        file.display()
                    ));
                }
            }
        }
    }
    assert!(damaged.is_empty(), "{} source(s) damaged:\n{}", damaged.len(), damaged.join("\n"));
    // (Not a magic number someone must keep up to date: a tree that suddenly holds a
    // tenth of the files it had means the walk is looking in the wrong place.)
    assert!(checked > 250, "only {checked} Rust sources walked: the walk is not covering the workspace");
}

/// The files `.gitattributes` pins to LF must not hold a carriage return in the working
/// tree, because their bytes are the shader-translation cache key. Git normalizes on
/// commit, so a CRLF working tree shows nothing in `git diff` while every blob a user
/// has kept is named by the LF form.
#[test]
fn the_cache_keyed_sources_are_pure_lf() {
    let mut files: Vec<PathBuf> = sources(&crates_dir().join("larp-shader").join("src"));
    files.push(crates_dir().join("larp-gpu").join("src").join("shader_cache.rs"));
    let mut crlf = Vec::new();
    for file in &files {
        let bytes = std::fs::read(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        if bytes.contains(&b'\r') {
            crlf.push(file.display().to_string());
        }
    }
    assert!(
        crlf.is_empty(),
        "{} file(s) whose bytes are the translator's cache key hold CRLF in the working tree: \
         convert them back to LF before anything hashes them again:\n{}",
        crlf.len(),
        crlf.join("\n")
    );
    assert!(files.len() > 20, "only {} cache-keyed sources found: the walk is not covering larp-shader", files.len());
}
