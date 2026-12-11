//! `LARP_MIP_BIAS`: the LOD bias added to the samplers the title makes, so an
//! upscaled picture is filtered for the picture that is shown rather than for
//! the one that was rendered.
//!
//! The title renders small and the upscaler makes the display's size out of it,
//! and every texture lookup in between is filtered by the mip bias the art
//! tuned for the *console's* fixed pair of sizes. On the console that is right,
//! because the console renders at its own size; here a player at Performance
//! scale renders a third of the display's pixels, so a surface minified for 1080
//! is read at 1080 while it is only being sampled at 540 - which is what "the
//! detail turns to porridge when I drop the render scale" is, and no amount of
//! in-game `manual_mip_bias` fixes it because that number is not scaled with the
//! scale the player chose.
//!
//! NVIDIA say the number in the DLSS programming guide: a sampler's bias should
//! carry `log2(render width / display width) - 1`. `auto` is that; `auto-soft` is
//! the same without the extra step (the guide's own fallback where the full term
//! flickers on thin geometry, and the form Intel's and AMD's upscalers document);
//! a plain number is that offset, for a player who wants to dial it by hand. The
//! offset is *added* to whatever the title asked for, per sampler, and clamped to
//! what D3D12 takes.
//!
//! Untouched, by default: an unset `LARP_MIP_BIAS` leaves every descriptor as the
//! title made it. This changes what the whole picture looks like, so it is asked
//! for, not applied.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::D3D12_SAMPLER_DESC;

/// What `LARP_MIP_BIAS` asks for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Mode {
    /// Leave the title's samplers alone (unset, empty, `off`).
    Off,
    /// `log2(render / display) - 1`, NVIDIA's number.
    Auto,
    /// `log2(render / display)`, the softer bound.
    Soft,
    /// That offset, whatever the scale.
    Fixed(f32),
}

/// The mode, read once.
fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let asked = crate::harvest::word("LARP_MIP_BIAS");
        // (No word of its own and the master on: the guide's number, which is the
        // setting the fork that wrote this ships.)
        let mode = match asked.as_deref() {
            Some(said) => parse_mode(Some(said)),
            // (No word of its own and the harvest on: the guide's number, which
            // is the setting the fork that wrote this ships.)
            None if crate::harvest::master() => Mode::Auto,
            None => Mode::Off,
        };
        tracing::info!(
            ?mode,
            "mip bias: the samplers the title makes get this offset while an upscaler is dispatching (LARP_MIP_BIAS)"
        );
        mode
    })
}

/// `LARP_MIP_BIAS` as read from `value`. Words first, then a number; anything
/// else is `Off` with a line, because a bias nobody can read is a bias that
/// cannot be blamed for a blurry tree.
fn parse_mode(value: Option<&str>) -> Mode {
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Mode::Off;
    };
    match raw.to_ascii_lowercase().as_str() {
        "off" | "no" | "false" | "keep" => Mode::Off,
        "auto" => Mode::Auto,
        "auto-soft" | "soft" => Mode::Soft,
        said => match said.parse::<f32>() {
            Ok(bias) if bias.is_finite() => Mode::Fixed(bias.clamp(BIAS_MIN, BIAS_MAX)),
            _ => {
                tracing::warn!(
                    said = raw,
                    "LARP_MIP_BIAS: not auto, auto-soft or a number; leaving the title's samplers alone"
                );
                Mode::Off
            }
        },
    }
}

/// What D3D12 takes for `MipLODBias`.
const BIAS_MIN: f32 = -32000.0;
const BIAS_MAX: f32 = 32000.0;

/// The render and display widths the upscaler last dispatched at, packed; 0 when
/// nothing has dispatched, which is the state a title that is not upscaling
/// stays in - and the reason the offset is 0 there.
static SCALE: AtomicU64 = AtomicU64::new(0);
/// The frame the scale was noted on (`crate::host::moment`'s unit is not a
/// frame, so this is the same clock the idle windows use).
static SCALE_AT: AtomicU64 = AtomicU64::new(0);

/// An upscaler is about to dispatch from `render` to `display`: remember the
/// ratio, because a sampler made after this point belongs to a picture rendered
/// at `render`.
pub(crate) fn note_scale(render: [u32; 2], display: [u32; 2]) {
    if render[0] == 0 || display[0] == 0 {
        return;
    }
    SCALE.store((u64::from(render[0]) << 32) | u64::from(display[0]), Relaxed);
    SCALE_AT.store(crate::host::moment(), Relaxed);
}

/// The offset to add to an eligible sampler's own bias: 0 when nobody asked for
/// a bias, when no upscaler has dispatched, or when the two sizes are the same.
pub(crate) fn extra() -> f32 {
    let scale = SCALE.load(Relaxed);
    if scale == 0 {
        return 0.0;
    }
    // (An upscaler that stopped dispatching stops refreshing this, so a title
    // that switches upscaling off mid-session goes back to its own bias once the
    // note has aged out; nothing of the layer's keeps it alive.)
    if crate::host::moment().saturating_sub(SCALE_AT.load(Relaxed)) > STALE_MS {
        return 0.0;
    }
    let (render, display) = ((scale >> 32) as u32, scale as u32);
    bias_at(mode(), render, display)
}

/// How long a noted scale stays believable after the last dispatch: a few frames
/// covers a run whose upscaler is only asked about every other frame, and no more
/// than that is the point of having a note expire.
const STALE_MS: u64 = 1_000;

/// The offset for a mode at a render of `render` shown at `display`.
fn bias_at(mode: Mode, render: u32, display: u32) -> f32 {
    if render == 0 || display == 0 {
        return 0.0;
    }
    match mode {
        Mode::Off => 0.0,
        Mode::Fixed(bias) => bias,
        Mode::Auto | Mode::Soft => {
            let ratio = f64::from(render) / f64::from(display);
            if ratio <= 0.0 || !ratio.is_finite() {
                return 0.0;
            }
            let log = ratio.log2();
            let bias = if mode == Mode::Auto { log - 1.0 } else { log };
            (bias as f32).clamp(BIAS_MIN, BIAS_MAX)
        }
    }
}

/// Whether a sampler may take the offset. Four kinds are left exactly as the
/// title made them, because for them the offset is not a matter of taste:
///
/// - a **comparison** sampler, whose result is a depth test, not a look;
/// - a **minimum or maximum reduction** sampler, which is the title reading a
///   conservative value out of a footprint (contact-shadow and AO forms) and
///   wants the footprint it asked for, not a smaller one;
/// - a **flat** LOD range (`min_lod >= max_lod`, which is also what the console's
///   "no mip filter" becomes): there is no other mip to bias towards, so an
///   offset only clamps against the range and changes nothing except the record;
/// - a **point** sampler in both directions, which reads one texel: it has no
///   filtering to soften and no mip to bias.
fn eligible(filter: u32, min_lod: f32, max_lod: f32) -> bool {
    let bits = FilterBits::of(filter);
    !bits.comparison && !bits.reduction && !bits.point && !(min_lod >= max_lod)
}

/// The parts of a host filter word this decision needs. The layer writes its own
/// filters ([`crate::sampler`]) and passes the title's 13-word descriptors
/// through nearly as they are, so both encodings are read here: the reduction
/// mode lives in bits 7-6 of what this tree composes, and the minification and
/// magnification choices in bits 5-4 and 3-2, with anisotropy a whole different
/// pattern (`0x55`).
struct FilterBits {
    comparison: bool,
    reduction: bool,
    point: bool,
}

impl FilterBits {
    fn of(filter: u32) -> FilterBits {
        let reduction_mode = (filter >> 7) & 3;
        let anisotropic = filter & 0x55 == 0x55;
        FilterBits {
            comparison: reduction_mode == 1,
            reduction: reduction_mode == 2 || reduction_mode == 3,
            // (Point both ways, and not anisotropic: an anisotropic sampler is
            // filtering deliberately in a direction and takes the bias with it.)
            point: !anisotropic && (filter >> 4) & 1 == 0 && (filter >> 2) & 1 == 0,
        }
    }
}

/// Add the offset to `desc` in place, where the sampler is eligible and the
/// mode says to. Every field but `MipLODBias` is left as it was, and the sum is
/// clamped to what the host takes.
pub(crate) fn apply(desc: &mut D3D12_SAMPLER_DESC) {
    let extra = extra();
    if extra == 0.0 || !eligible(desc.Filter.0 as u32, desc.MinLOD, desc.MaxLOD) {
        return;
    }
    desc.MipLODBias = (desc.MipLODBias + extra).clamp(BIAS_MIN, BIAS_MAX);
}

/// A sampler's own bias, counted once per process for the report: how many of
/// them the offset was added to.
static APPLIED: AtomicU32 = AtomicU32::new(0);

/// Said once: the first sampler the offset was added to, so a run can tell the
/// bias is live without reading the F10 menu.
pub(crate) fn note_applied() {
    if APPLIED.fetch_add(1, Relaxed) == 0 {
        tracing::info!("mip bias: added to the title's samplers (LARP_MIP_BIAS; {} taken so far)", 1);
    }
}

#[cfg(test)]
mod tests {
    use super::{BIAS_MAX, BIAS_MIN, FilterBits, Mode, bias_at, eligible, parse_mode};

    /// The words a player reaches for, and the default that touches nothing.
    #[test]
    fn the_mode_is_asked_for_and_never_assumed() {
        assert_eq!(parse_mode(None), Mode::Off, "unset: the title's own bias");
        assert_eq!(parse_mode(Some("")), Mode::Off, "empty is as unset");
        assert_eq!(parse_mode(Some("off")), Mode::Off);
        assert_eq!(parse_mode(Some("auto")), Mode::Auto);
        assert_eq!(parse_mode(Some("AUTO")), Mode::Auto, "case, as every switch reads it");
        assert_eq!(parse_mode(Some(" auto-soft ")), Mode::Soft, "and cmd's trailing space");
        assert_eq!(parse_mode(Some("soft")), Mode::Soft);
        assert_eq!(parse_mode(Some("-1.5")), Mode::Fixed(-1.5));
        assert_eq!(parse_mode(Some("0")), Mode::Fixed(0.0), "zero is asked for, not off");
        assert_eq!(parse_mode(Some("nan")), Mode::Off, "not a number, and said so");
    }

    /// NVIDIA's number, at the scales the launcher offers. The guide's own
    /// examples, so a future refactor that moves the `log2` or the `- 1` fails
    /// here rather than in someone's screenshot.
    #[test]
    fn auto_is_the_guides_number_at_every_scale() {
        // (720 rendered, shown at 1080 / 1440 / 2160.)
        assert!((bias_at(Mode::Auto, 720, 1080) - -1.585).abs() < 0.001);
        assert!((bias_at(Mode::Auto, 720, 1440) - -2.0).abs() < 0.001);
        assert!((bias_at(Mode::Auto, 720, 2160) - -2.585).abs() < 0.001);
        assert!((bias_at(Mode::Soft, 720, 1080) - -0.585).abs() < 0.001);
        assert!((bias_at(Mode::Soft, 720, 1440) - -1.0).abs() < 0.001);
        assert!((bias_at(Mode::Soft, 720, 2160) - -1.585).abs() < 0.001);
        assert_eq!(bias_at(Mode::Auto, 1080, 1080), -1.0, "native is still a step: that is the guide's term");
        assert_eq!(bias_at(Mode::Off, 720, 1080), 0.0, "and nothing at all when it is off");
        assert_eq!(bias_at(Mode::Fixed(-2.0), 1080, 1080), -2.0, "a dialed number ignores the scale");
        assert_eq!(bias_at(Mode::Auto, 0, 1080), 0.0, "a size of none is no ratio");
        assert_eq!(bias_at(Mode::Auto, 720, 0), 0.0);
        assert!(
            bias_at(Mode::Auto, 1, u32::MAX).max(BIAS_MIN) >= BIAS_MIN,
            "an absurd ratio stays inside what the host takes"
        );
        assert!(bias_at(Mode::Auto, 1, u32::MAX) >= BIAS_MIN && bias_at(Mode::Auto, 1, u32::MAX) <= BIAS_MAX);
    }

    /// The four kinds that keep the title's own bias. Each one is a different
    /// reason, so each is its own answer rather than one table.
    #[test]
    fn comparison_reduction_flat_and_point_samplers_keep_their_own_bias() {
        let linear = |min: bool, mag: bool, mip: bool| u32::from(min) << 4 | u32::from(mag) << 2 | u32::from(mip);
        let plain = linear(true, true, true);
        assert!(eligible(plain, 0.0, 14.0), "an ordinary bilinear, mip-filtered sampler takes it");
        assert!(!eligible(1 << 7 | plain, 0.0, 14.0), "a comparison sampler is a depth test");
        assert!(!eligible(2 << 7 | plain, 0.0, 14.0), "a minimum-reduction sampler wants its footprint");
        assert!(!eligible(3 << 7 | plain, 0.0, 14.0), "and so does a maximum one");
        assert!(!eligible(plain, 3.0, 3.0), "a flat LOD range has no other mip to bias towards");
        assert!(!eligible(plain, 5.0, 4.0), "nor does an inverted one");
        assert!(!eligible(linear(false, false, false), 0.0, 14.0), "point both ways reads one texel");
        assert!(
            eligible(linear(true, false, true), 0.0, 14.0),
            "point magnification with linear minification is still filtering"
        );
        let aniso = 0x55;
        assert!(eligible(aniso, 0.0, 14.0), "anisotropic is not the point-sampling case");
    }

    /// The filter word is read the way this tree writes it: reduction in bits
    /// 7-6, the two filter choices in 5-4 and 3-2, anisotropy a whole pattern.
    #[test]
    fn the_filter_word_is_read_the_way_this_tree_writes_it() {
        // (With the filter bits of an ordinary bilinear sampler under them: a
        // bare reduction mode with nothing else set is also a point sampler, and
        // the two answers would be indistinguishable.)
        let linear = 0b010100;
        let bits = FilterBits::of(1 << 7 | linear);
        assert!(bits.comparison && !bits.reduction && !bits.point);
        let bits = FilterBits::of(2 << 7 | linear);
        assert!(!bits.comparison && bits.reduction && !bits.point);
        let bits = FilterBits::of(3 << 7 | linear);
        assert!(bits.reduction, "maximum reduction reads the same way");
        let bits = FilterBits::of(0x55);
        assert!(!bits.point, "anisotropic is 0x55, not two point filters");
        assert!(!bits.comparison && !bits.reduction, "and the anisotropic word is not a reduction mode");
        let bits = FilterBits::of(0b010100);
        assert!(!bits.point && !bits.comparison && !bits.reduction, "linear both ways, mip filtered, plain");
    }
}
