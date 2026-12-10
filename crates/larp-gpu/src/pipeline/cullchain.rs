//! The title's culling chain: the programs that build its depth pyramid, reset
//! its culling counts and cull into them, and the rule that a pipeline with one
//! of them in it is never left out and never left to its first draw.
//!
//! The title's indirect mesh dispatches read counts that compute programs
//! wrote earlier in the same frame: a depth pyramid
//! (`CS_InitDepthPyramid3x3`, `CS_DepthPyramid2`/`4`, `PS_DownsampleMinDepth`),
//! the count resets (`CS_InitBatchCullDispatchArgs`, `CS_BatchCullInitArgs`,
//! `CS_InitTotalCulledMeshlets`, `CS_ClearCulledMeshletOffsets`,
//! `CS_AllocBatchCSCullOutput`) and the culls themselves (`CS_BatchCullMeshlets`
//! and its `CS_Prop_`/`CS_Tree_`/`CS_Grass_`/`CS_Slod_`/`CS_Simple_` forms,
//! `CS_Visibility`, `CS_CullMaskPass`). Nothing draws those programs the way a
//! mesh is drawn - they are entered once a frame and their only output is the
//! numbers another command reads later - so any policy that treats "not drawn"
//! as "not needed" leaves one of them behind. The dispatches that follow then run
//! with the *previous* frame's counts, and what the player sees is trees, grass
//! and props arriving a frame late or not at all, flickering as the counts and
//! the draws fail to agree.
//!
//! Which is why this is a rule about *omission* rather than about waiting: the
//! waiting half is already this tree's, and stronger -
//! [`crate::pipeline::make`] waits for a pipeline being made however long it
//! takes wherever the title's watchdog can be fed, precisely because dropped
//! once-a-frame work (hair strands, the sky's caches) stayed wrong for minutes.
//! What was left is the two ways a pipeline can be *never made in time*: named out
//! by `LARP_LEAVE_OUT`, and left to its first draw because it warmed from a blob
//! on disk. Both are right for almost everything and wrong for this chain, and
//! the chain is not something a player or a script can be expected to recognise by
//! hash. `LARP_CULL_FIRST=0` puts both back for an A/B.

use std::sync::OnceLock;

use super::Shader;

/// Whether the chain is protected: on, unless `LARP_CULL_FIRST` says off.
pub(crate) fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("LARP_CULL_FIRST")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
    })
}

/// The name the title gave the program in `container` (`group:Name_hash`, ending
/// `_Wrapped` there), read the way its own containers hold it.
pub(crate) fn name(container: &[u8]) -> Option<&str> {
    const END: &[u8] = b"_Wrapped";
    let at = container.windows(END.len()).position(|w| w == END)?;
    let start = container[..at]
        .iter()
        .rposition(|&b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b':'))
        .map_or(0, |i| i + 1);
    (at - start >= 4).then(|| std::str::from_utf8(&container[start..at]).ok()).flatten()
}

/// A program name without its group (`group:`) and without its hash suffix
/// (`_445ed429`), because the chain's programs come in per-material and
/// per-quality forms whose suffixes differ every rebuild.
fn bare(name: &str) -> &str {
    let name = name.rsplit(':').next().unwrap_or(name);
    match name.rsplit_once('_') {
        Some((head, tail)) if tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_hexdigit()) => head,
        _ => name,
    }
}

/// Whether the program named `name` builds the depth pyramid, resets the culling's
/// counts or culls into them.
///
/// Matched on the stem rather than on whole names, because the title's forms of
/// each are named after what they cull (`CS_Tree_BatchCull`, `CS_Grass_BatchCull`,
/// `CS_Slod_BatchCull`) and a new form is the same role; the two whole-name
/// comparisons are the ones whose stems are too ordinary to match loosely
/// (`CS_Visibility` could not be, and `CS_CullMaskPass` is named just once).
pub(crate) fn in_chain(name: &str) -> bool {
    let n = bare(name);
    let has = |s: &str| n.contains(s);
    has("DepthPyramid")
        || has("DownsampleMinDepth")
        || has("HiZ")
        || has("Hiz")
        || has("BatchCull")
        || has("CullMeshlets")
        || has("CulledMeshlet")
        || has("BatchCSCull")
        || has("BatchNoCull")
        || has("CullInit")
        || has("CullMaskPass")
        || n == "CS_Visibility"
}

/// Whether any shader of this pipeline runs a program of the chain. Compute and
/// pixel stages only: the chain is those two, and matching the name of a vertex
/// or geometry program that merely mentions culling would protect a pipeline that
/// does not need protecting.
pub(crate) fn of(shaders: &[std::sync::Arc<Shader>]) -> bool {
    shaders.iter().any(|s| {
        matches!(s.stage, "cs" | "ps" | "compute" | "pixel")
            && name(&s.container).is_some_and(|n| in_chain(n))
    })
}

/// Said once per run, because a rule that quietly overrides a switch the player
/// set has to say that it did.
pub(crate) fn note_left_out_asked(name: &str) {
    static SAID: OnceLock<()> = OnceLock::new();
    SAID.get_or_init(|| {
        tracing::info!(
            program = name,
            "culling chain: LARP_LEAVE_OUT named a program the title's indirect draws read the counts of; it is made anyway (LARP_CULL_FIRST=0 leaves it out as asked)"
        );
    });
}

#[cfg(test)]
mod tests {
    use super::{bare, in_chain, name};

    /// A container's program name, as the title's containers hold it: the group
    /// prefix and the `_Wrapped` tail are part of what is there, and a container
    /// with no name in it answers `None` rather than a guess from the bytes.
    #[test]
    fn the_program_name_comes_out_of_the_container() {
        let container = |n: &str| -> Vec<u8> {
            let mut v = vec![0u8; 12];
            v.extend_from_slice(b"whatever\0");
            v.extend_from_slice(n.as_bytes());
            v.extend_from_slice(b"\0 padding");
            v
        };
        // (The name ends where `_Wrapped` begins: the tail is the container's
        // own marker, not part of what the rule matches.)
        assert_eq!(
            name(&container("scene:CS_BatchCullMeshlets_445ed429_Wrapped")),
            Some("scene:CS_BatchCullMeshlets_445ed429")
        );
        assert_eq!(name(&container("PS_Composite_97148495_Wrapped")), Some("PS_Composite_97148495"));
        assert_eq!(name(b"no name here at all"), None, "nothing to read");
        assert_eq!(name(&container("_Wrapped")), None, "an empty name is not a name");
        assert_eq!(name(&container("ab_Wrapped")), None, "two bytes are not a program");
    }

    /// The stem the rule matches on: group off, hash off, and a name whose
    /// suffix is not a hash keeps its tail.
    #[test]
    fn the_stem_drops_the_group_and_the_hash() {
        assert_eq!(bare("scene:CS_BatchCullMeshlets_445ed429_Wrapped"), "CS_BatchCullMeshlets_445ed429_Wrapped");
        assert_eq!(bare("CS_InitTotalCulledMeshlets_93ab12ef"), "CS_InitTotalCulledMeshlets");
        assert_eq!(bare("CS_Visibility"), "CS_Visibility", "no group and no hash");
        assert_eq!(bare("PS_Something_Long_Tail"), "PS_Something_Long_Tail", "a tail that is not a hash stays");
    }

    /// The chain is the depth pyramid, the count resets and the culls - and not
    /// the shadow traces, the composite, or a name that only mentions culling in
    /// passing.
    #[test]
    fn the_chain_is_the_pyramid_the_counts_and_the_culls() {
        for n in [
            "CS_InitDepthPyramid3x3_ab12cd34",
            "CS_DepthPyramid2_1111aaaa",
            "PS_DownsampleMinDepth_2222bbbb",
            "CS_InitBatchCullDispatchArgs_3333cccc",
            "CS_BatchCullInitArgs_4444dddd",
            "CS_InitTotalCulledMeshlets_5555eeee",
            "CS_ClearCulledMeshletOffsets_6666ffff",
            "CS_AllocBatchCSCullOutput_77770000",
            "scene:CS_BatchCullMeshlets_445ed429",
            "scene:CS_Tree_BatchCull_88881111",
            "scene:CS_Grass_BatchCull_22223333",
            "scene:CS_Slod_BatchCull_44445555",
            "scene:CS_Prop_BatchCull_66667777",
            "scene:CS_Simple_BatchCull_88889999",
            "scene:CS_Visibility_aaaabbbb",
            "scene:CS_CullMaskPass_ccccdddd",
        ] {
            assert!(in_chain(n), "{n} is of the chain");
        }
        for n in [
            "PS_Composite_97148495",
            "CS_RTDistantShadowTrace32_Tiled_a1b20b00",
            "CS_GenerateShadowMasks_HairOnly_1d440000",
            "PS_MainPS_abcdef01",
            "CS_ParticleUpdate_0f0f0f0f",
        ] {
            assert!(!in_chain(n), "{n} is not of the chain");
        }
    }

    /// A stem match must not be so loose that it protects everything that
    /// mentions the words: the rule is the stems above, and an unrelated program
    /// named near them is left alone.
    #[test]
    fn the_match_is_the_stems_and_not_any_mention() {
        assert!(in_chain("CS_BatchCullMeshlets_445ed429"));
        assert!(!in_chain("CS_MeshletCullDebugDraw_445ed429"), "a debug draw that only mentions culling");
        assert!(!in_chain("CS_CountMeshlets_12345678"), "counting meshlets is not culling them");
        assert!(!in_chain(""), "nothing is not the chain");
    }
}
