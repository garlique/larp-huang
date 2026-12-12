//! Which of the host's processors the title runs on.
//!
//! The console is uniform: eight cores of one kind with two hardware
//! threads each, seven of them the title's, which are the fourteen
//! processors its masks count. The title places its threads by those
//! numbers with `SetThreadGroupAffinity`, its only placement call (the five
//! recording threads share 8 to 12). On the console that only keeps groups
//! of threads apart; it says nothing about which of a host's cores are the
//! better ones, and a host has kinds: cores with a larger shared cache, or
//! cores of a faster class.
//!
//! `LARP_CORES` says what is done:
//! - `fast`, the default: the threads that run the title are bound to the
//!   host's better cores ([`better`]), with the layer's threads that do a
//!   frame's work beside them, and the title's masks are not passed on: the
//!   host's scheduler spreads those threads over those cores. Every other
//!   thread runs on all the processors the process was started with, so
//!   that compiles and writes do not take processors from the title's
//!   threads while the others idle: the layer's pipeline workers, its
//!   writers and watchers, the emulated console units (storage, XMA), and
//!   the host libraries' threads (the host D3D12's, the card driver's, the
//!   host's thread pool). The process itself is not bound: a thread's mask
//!   must lie inside its process's. A new thread starts with its process's
//!   mask, not its creator's (on Windows; Wine's server does the same), so
//!   each thread is bound by itself, before it runs anything of its own:
//!   - the title's main thread first thing (`spawn_main`'s start, [`title_thread`]);
//!   - every thread a title image creates: the title's `CreateThread` is
//!     this module's, which creates it suspended and binds it ([`CreateThread`]);
//!   - the layer's threads that run title code (the task queues' workers,
//!     delayed deliveries and completions, input callbacks, suspend
//!     routines) as each starts ([`title_thread`]);
//!   - the layer's frame threads as each starts (`larp_gpu::on_frame_thread`).
//!
//!   A mask a title image gives a thread with `SetThreadAffinityMask` (the
//!   video library's, for its own threads: one console processor) is not
//!   passed on either ([`SetThreadAffinityMask`]): it would take the thread
//!   off those cores, or put it on one processor of them.
//!
//!   A thread the card driver starts from the host's own side under Proton
//!   is not a Windows thread: it takes its creator's mask (Linux), which is
//!   all of the process's processors unless a bound thread created it. A host
//!   whose cores are all alike to the process binds nothing. A CPU whose
//!   fastest cores sit under several third-level caches of one size (a
//!   symmetric multi-CCD part) counts as all alike: binding the title to one
//!   CCD gave more long frames while streaming (#1802).
//! - `ccd`: as `fast`, but on such a CPU the title's threads are bound to the
//!   first CCD that holds all of the console's processors (the placement of
//!   #1223, for CPU-bound runs that gain from one shared cache).
//! - `title`: the process is not bound, and a mask of console processors is
//!   translated: each console processor is one host core, taken in the
//!   host's order, and the thread may run on every hardware thread of the
//!   cores its mask names. (The call as it was put the five recording
//!   threads on two cores and a half on Windows, which numbers a core's two
//!   hardware threads next to each other: the other hardware thread of a
//!   recording thread's core busy for 76 to 84% of its running time, kernel
//!   traces.) A host that cannot give each console processor
//!   a core of its own gets no placement.
//! - `free`: nothing is bound and no mask is passed on.
#![allow(non_snake_case)]
// Title code calls this through its import table, passing pointers the real
// API would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};

use crate::modules::files::host;
use crate::{HleModule, hle_export};

/// `GROUP_AFFINITY`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GroupAffinity {
    mask: usize,
    group: u16,
    reserved: [u16; 3],
}

/// Processors the console gives a title, numbered from 0.
const CONSOLE_PROCESSORS: usize = 14;

/// Why the host has no core for each console processor.
#[derive(Clone, Copy)]
enum NoCores {
    /// The host would not describe its cores.
    NotTold,
    /// Its processors are in more than one group: a thread's mask names
    /// processors of one group only.
    Groups,
    /// It has this many cores of its fastest kind, fewer than the console
    /// has processors.
    Few(usize),
}

/// The host's cores of its fastest kind in the host's order, as the mask of
/// each core's processors: the first [`CONSOLE_PROCESSORS`] of them, one
/// for each console processor.
fn cores() -> &'static Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    static CORES: OnceLock<Result<[u64; CONSOLE_PROCESSORS], NoCores>> = OnceLock::new();
    CORES.get_or_init(|| {
        let cores = host_cores();
        match &cores {
            Ok(cores) => tracing::info!(
                "thread placement: a console processor is a host core; console processors 0 to {} are the host's \
                 processors {}",
                CONSOLE_PROCESSORS - 1,
                cores.iter().map(|&core| listed(core)).collect::<Vec<_>>().join(", ")
            ),
            Err(why) => tracing::info!(
                "thread placement: the host has no core for each of the console's {CONSOLE_PROCESSORS} processors \
                 ({}); the title's placement of its threads is not passed on",
                match why {
                    NoCores::NotTold => "it would not describe its cores".to_owned(),
                    NoCores::Groups => "its processors are in more than one group".to_owned(),
                    NoCores::Few(cores) => format!("it has {cores} cores of its fastest kind"),
                }
            ),
        }
        cores
    })
}

/// `RelationProcessorCore`.
const CORE: u32 = 0;
/// `RelationCache`.
const CACHE: u32 = 2;

/// The host's description of itself by `relation`
/// (`GetLogicalProcessorInformationEx`): of each entry, its bytes.
fn described(relation: u32) -> Option<Vec<Vec<u8>>> {
    let describe = host!("kernel32.dll", "GetLogicalProcessorInformationEx": extern "system" fn(u32, *mut u8, *mut u32) -> i32);
    let mut len = 0u32;
    describe(relation, std::ptr::null_mut(), &mut len);
    // (In 8-byte words: the entries hold 8-byte masks.)
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    if len == 0 || describe(relation, words.as_mut_ptr().cast(), &mut len) == 0 {
        return None;
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take(len as usize).collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let size = word(&bytes, at + 4, 4) as usize;
        if size < 8 || at + size > bytes.len() {
            return None;
        }
        if word(&bytes, at, 4) as u32 == relation {
            entries.push(bytes[at..at + size].to_vec());
        }
        at += size;
    }
    Some(entries)
}

/// The `n` bytes of `bytes` at `at` as a number.
fn word(bytes: &[u8], at: usize, n: usize) -> u64 {
    bytes[at..at + n].iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b))
}

/// The host's cores: of each, its efficiency class and its processors.
fn classed_cores() -> Result<Vec<(u8, u64)>, NoCores> {
    /// A `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` of a core with one group:
    /// relationship and size, flags, efficiency class, 20 reserved bytes,
    /// the group count at 30, the group's mask at 32 and its number at 40.
    const ENTRY: usize = 48;
    let mut found = Vec::new();
    for entry in described(CORE).ok_or(NoCores::NotTold)? {
        if entry.len() < ENTRY {
            return Err(NoCores::NotTold);
        }
        if word(&entry, 30, 2) != 1 || word(&entry, 40, 2) != 0 {
            return Err(NoCores::Groups);
        }
        found.push((entry[9], word(&entry, 32, 8)));
    }
    Ok(found)
}

/// The processors under the largest L3 cache(s), restricted to the fastest core class.
///
/// On symmetric multi-CCD CPUs the equally sized L3 domains are unioned (the
/// cores are all alike), unless `one_domain` (`LARP_CORES=ccd`): then the
/// lowest-numbered domain is picked when it can provide all console
/// processors; otherwise the union is kept.
fn largest_cache_mask(caches: &[(u64, u64)], fast: u64, one_domain: bool) -> u64 {
    let largest = caches
        .iter()
        .filter(|(_, mask)| *mask & fast != 0)
        .map(|(size, _)| *size)
        .max();
    let Some(largest) = largest else {
        return 0;
    };
    let mut masks: Vec<u64> = caches
        .iter()
        .filter(|(size, mask)| *size == largest && *mask & fast != 0)
        .map(|(_, mask)| *mask & fast)
        .collect();
    masks.sort_unstable();
    masks.dedup();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if one_domain
        && masks.len() > 1
        && let Some(mask) = masks
            .iter()
            .copied()
            .find(|mask| mask.count_ones() >= CONSOLE_PROCESSORS as u32)
    {
        return mask;
    }
    masks.into_iter().fold(0, |all, mask| all | mask)
}

/// The host's better cores, as a mask of their processors: of its cores of
/// the fastest class, those under the largest third-level cache where cache
/// sizes differ (or, with `LARP_CORES=ccd`, one sufficiently large domain
/// when equal-sized L3 caches span multiple CCDs); otherwise all of that class. `None` where the host
/// does not describe its cores or has several processor groups.
fn better() -> Option<u64> {
    /// A cache's entry: its level at 8, its size at 12, its processors'
    /// mask at 40 and their group at 48.
    const ENTRY: usize = 56;
    let cores = classed_cores().ok()?;
    let fastest = cores.iter().map(|core| core.0).max()?;
    let fast = cores.iter().filter(|core| core.0 == fastest).fold(0, |all, core| all | core.1);
    // (size, the processors under it) of each third-level cache over them.
    let caches: Vec<(u64, u64)> = described(CACHE)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.len() >= ENTRY && entry[8] == 3 && word(entry, 48, 2) == 0)
        .map(|entry| (word(entry, 12, 4), word(entry, 40, 8)))
        .filter(|cache| cache.1 & fast != 0)
        .collect();
    let under = largest_cache_mask(&caches, fast, mode() == Mode::Ccd);
    Some(if under & fast != 0 { under & fast } else { fast })
}

/// What `LARP_CORES` asks for (the module's text).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Fast,
    /// `fast`, with one CCD picked on a symmetric multi-CCD CPU.
    Ccd,
    Title,
    Free,
}

/// The mode, read when first asked ([`start`]).
fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(std::env::var_os("LARP_CORES").as_deref());
        if mode == Mode::Free {
            tracing::info!("thread placement: LARP_CORES=free; nothing is bound");
        }
        mode
    })
}

/// `LARP_CORES` (`fast`, `title` or `free`), as [`larp_core::switch::word`]
/// reads it: anything else is [`Mode::Fast`].
fn parse_mode(value: Option<&std::ffi::OsStr>) -> Mode {
    match larp_core::switch::word_in("LARP_CORES", value, &["fast", "ccd", "title", "free"]) {
        Some("ccd") => Mode::Ccd,
        Some("title") => Mode::Title,
        Some("free") => Mode::Free,
        _ => Mode::Fast,
    }
}

/// Reads the mode and, in [`Mode::Fast`], which processors threads are
/// bound to, and has the layer's frame threads bound as they start. Called
/// once, before any title code runs.
pub fn start() {
    if bound_to().is_some() {
        larp_gpu::on_frame_thread(frame_thread);
        #[cfg(feature = "diagnostics")]
        larp_gpu::on_report(report);
    }
}

/// The processors the title's threads and the layer's frame threads are
/// bound to (the module's text): in [`Mode::Fast`] the host's better cores
/// within the process's processors, where they are fewer than those;
/// otherwise none, and nothing is bound.
fn bound_to() -> Option<usize> {
    static BOUND: OnceLock<Option<usize>> = OnceLock::new();
    *BOUND.get_or_init(|| if matches!(mode(), Mode::Fast | Mode::Ccd) { chosen() } else { None })
}

fn chosen() -> Option<usize> {
    let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
    let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
    let (mut allowed, mut system) = (0usize, 0usize);
    if get(process, &mut allowed, &mut system) == 0 {
        tracing::warn!("thread placement: the host would not say the process's processors; nothing is bound");
        return None;
    }
    let Some(better) = better() else {
        tracing::info!("thread placement: the host does not describe its cores in one group; nothing is bound");
        return None;
    };
    // (Inside what the process was started with.)
    let wanted = better & allowed as u64;
    if wanted == 0 || wanted == allowed as u64 {
        tracing::info!(
            processors = listed(allowed as u64),
            "thread placement: the host's cores are all alike to the process; nothing is bound"
        );
        return None;
    }
    tracing::info!(
        bound = listed(wanted),
        free = listed(allowed as u64),
        "thread placement: the title's threads and the layer's frame threads are bound to the host's better cores \
         as each starts; every other thread (pipeline compiles, the layer's writers, storage and XMA, the host \
         libraries' threads) runs on all of the process's processors"
    );
    Some(wanted as usize)
}

/// Whose a bound thread is.
#[derive(Clone, Copy)]
enum Side {
    Title,
    Layer,
}

/// Threads bound so far: the title's, the layer's frame threads; and binds
/// the host refused.
static BOUND_THREADS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Binds `thread` to [`bound_to`]'s processors, if any.
fn bind(thread: *mut c_void, side: Side) {
    let Some(mask) = bound_to() else { return };
    let set = host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize);
    if set(thread, mask) == 0 {
        if BOUND_THREADS[2].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "thread placement: the host refused to bind a thread; it runs on all of the process's processors"
            );
        }
        return;
    }
    BOUND_THREADS[side as usize].fetch_add(1, Relaxed);
}

fn current_thread() -> *mut c_void {
    host!("kernel32.dll", "GetCurrentThread": extern "system" fn() -> *mut c_void)()
}

/// Binds the calling thread, one that runs title code, where the title's
/// threads run (the module's text). Called first by such a thread.
pub fn title_thread() {
    bind(current_thread(), Side::Title);
    flush_denormals();
}

/// MXCSR's flush-to-zero (bit 15, on results) and denormals-are-zero (bit 6,
/// on inputs) bits.
#[cfg(target_arch = "x86_64")]
const FTZ_DAZ: u32 = 0x8000 | 0x0040;

/// Whether this thread was told to flush denormals, said once.
#[cfg(target_arch = "x86_64")]
static DENORMALS_FLUSHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Gives a title thread the console's denormal handling.
///
/// The console's audio and physics paths run on hardware where a denormal - a
/// float smaller than about 1.2e-38 - costs the same as any other number. On
/// x86-64 it can cost a microsecond, because the arithmetic unit hands the
/// result to a microcode assist: a mixing bus that has settled into tiny
/// residuals, or a physics joint at rest, then spends its budget on numbers
/// that are, to every purpose, zero. That is the shape of a long-running
/// session's slow audio crackle and of a frame that gets worse the longer the
/// game has been up, with nothing in a log to point at.
///
/// Both bits together, as the console's ABI has them: inputs read as zero and
/// results underflow to zero. Nothing else about the rounding mode moves, and
/// the change is per-thread, so a thread of ours that wants true subnormals
/// (none does today) is free to clear them again.
///
/// `LARP_DENORMALS=keep` leaves the title's own handling alone, for an A/B or
/// for a title that really does use subnormals as data.
fn flush_denormals() {
    #[cfg(target_arch = "x86_64")]
    if !keeps_denormals() {
        // (MXCSR has no stable accessor that is not these two intrinsics: this
        // toolchain deprecates them in favour of writing the two instructions in
        // assembly, and two bits of a thread's own control word are not worth
        // hand-written asm in a compatibility layer.)
        #[allow(deprecated)]
        // SAFETY: MXCSR is this thread's own control word, and the two bits set
        // here only ever push denormals to zero; the read keeps every other
        // field (the rounding mode and the exception masks) as it is.
        unsafe {
            std::arch::x86_64::_mm_setcsr(std::arch::x86_64::_mm_getcsr() | FTZ_DAZ);
        }
        if !DENORMALS_FLUSHED.swap(true, Relaxed) {
            tracing::info!(
                "thread placement: title threads flush denormals (FTZ and DAZ), as the console's hardware does; LARP_DENORMALS=keep leaves the title's own handling"
            );
        }
    }
}

/// `LARP_DENORMALS` as read from `value`: `keep` (or a word that means it)
/// leaves the hardware's default subnormal handling alone, anything else -
/// including unset - flushes. Read apart from the environment, so the default
/// is a test rather than a test that owns the process' environment.
fn parse_keeps_denormals(value: Option<&std::ffi::OsStr>) -> bool {
    match larp_core::switch::word_in("LARP_DENORMALS", value, &["keep", "flush"]) {
        Some("keep") => true,
        Some("flush") => false,
        // (Unset or empty, and any word that is not one of the two after the
        // warning `word_in` already gave: the console's behaviour is the one
        // every session so far has been balanced for.)
        _ => false,
    }
}

/// Whether this run leaves denormals to the title.
fn keeps_denormals() -> bool {
    static KEEP: OnceLock<bool> = OnceLock::new();
    *KEEP.get_or_init(|| parse_keeps_denormals(std::env::var_os("LARP_DENORMALS").as_deref()))
}

/// [`title_thread`] for a thread of the layer's that does a frame's work
/// (`larp_gpu::on_frame_thread`).
fn frame_thread() {
    bind(current_thread(), Side::Layer);
}

/// The report's line, when threads were bound since the last one.
#[cfg(feature = "diagnostics")]
fn report() {
    static SAID: Mutex<[u64; 3]> = Mutex::new([0; 3]);
    let now: [u64; 3] = std::array::from_fn(|i| BOUND_THREADS[i].load(Relaxed));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if *said == now {
        return;
    }
    *said = now;
    tracing::debug!(
        "thread placement: bound to the better cores so far: {} title threads, {} of the layer's frame threads; \
         {} binds refused",
        now[0],
        now[1],
        now[2]
    );
}

/// `CREATE_SUSPENDED`.
const CREATE_SUSPENDED: u32 = 4;

fn resume_created_thread(
    thread: *mut c_void,
    flags: u32,
    resume: impl FnOnce(*mut c_void) -> u32,
    close: impl FnOnce(*mut c_void),
) -> bool {
    if flags & CREATE_SUSPENDED != 0 {
        return true;
    }
    if resume(thread) == u32::MAX {
        close(thread);
        false
    } else {
        true
    }
}

/// A title image's new thread, bound where the title's threads run (the
/// module's text) before it runs: created suspended, bound, then let go
/// unless the title asked for it suspended.
pub extern "system" fn CreateThread(
    attributes: *const c_void,
    stack: usize,
    start: *const c_void,
    parameter: *mut c_void,
    flags: u32,
    id: *mut u32,
) -> *mut c_void {
    let create = host!("kernel32.dll", "CreateThread": extern "system" fn(*const c_void, usize, *const c_void, *mut c_void, u32, *mut u32) -> *mut c_void);
    if bound_to().is_none() {
        return create(attributes, stack, start, parameter, flags, id);
    }
    let thread = create(attributes, stack, start, parameter, flags | CREATE_SUSPENDED, id);
    if thread.is_null() {
        return thread;
    }
    bind(thread, Side::Title);
    if !resume_created_thread(
        thread,
        flags,
        |thread| host!("kernel32.dll", "ResumeThread": extern "system" fn(*mut c_void) -> u32)(thread),
        |thread| {
            host!("kernel32.dll", "CloseHandle": extern "system" fn(*mut c_void) -> i32)(thread);
        },
    ) {
        tracing::warn!("thread placement: ResumeThread failed; closing the suspended title thread");
        return std::ptr::null_mut();
    }
    thread
}

/// A title image's mask for a thread: in [`Mode::Fast`] not passed on (the
/// module's text; the answer is the mask the thread is taken to have, the
/// better cores); in the other modes the host's call as it is.
pub extern "system" fn SetThreadAffinityMask(thread: *mut c_void, mask: usize) -> usize {
    static SAID: std::sync::Once = std::sync::Once::new();
    match bound_to() {
        Some(bound) => {
            SAID.call_once(|| {
                tracing::debug!(
                    asked = listed(mask as u64),
                    "thread placement: a title image places a thread with SetThreadAffinityMask; not passed on"
                )
            });
            bound
        }
        None => host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize)(thread, mask),
    }
}

fn host_cores() -> Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    // (efficiency class, the core's processors)
    let found = classed_cores()?;
    // On a host with two kinds of core, the faster kind (the higher class).
    let fastest = found.iter().map(|core| core.0).max().ok_or(NoCores::NotTold)?;
    let mut masks: Vec<u64> = found.iter().filter(|core| core.0 == fastest && core.1 != 0).map(|core| core.1).collect();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if masks.len() < CONSOLE_PROCESSORS {
        return Err(NoCores::Few(masks.len()));
    }
    Ok(std::array::from_fn(|k| masks[k]))
}

/// The processors of `mask` as text: "8-12", "0-7, 13".
fn listed(mask: u64) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut n = 0;
    while n < 64 {
        if mask >> n & 1 == 0 {
            n += 1;
            continue;
        }
        let first = n;
        while n < 64 && mask >> n & 1 == 1 {
            n += 1;
        }
        out.push(if n - 1 == first { format!("{first}") } else { format!("{first}-{}", n - 1) });
    }
    out.join(", ")
}

/// What the layer does with a mask the title places a thread with, in
/// [`Mode::Title`].
enum Placed {
    /// A mask of console processors: these host processors.
    Host(u64),
    /// A mask of console processors on a host with no core for each: the
    /// thread is not placed.
    Dropped,
    /// Not console processors (no processor, or one past the console's:
    /// the title's mask of "all", which it makes from the host's own
    /// count): to the host as it is.
    AsItIs,
}

fn placed(mask: u64) -> Placed {
    if mask == 0 || mask >> CONSOLE_PROCESSORS != 0 {
        return Placed::AsItIs;
    }
    match cores() {
        Ok(cores) => Placed::Host(
            (0..CONSOLE_PROCESSORS).filter(|k| mask >> k & 1 == 1).fold(0, |host, k| host | cores[k]),
        ),
        Err(_) => Placed::Dropped,
    }
}

/// Says each mask of console processors the title places threads with once,
/// with what became of it.
fn said(mask: u64, host: Option<u64>, done: bool) {
    static SAID: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.contains(&mask) {
        return;
    }
    said.push(mask);
    match host {
        Some(host) => tracing::debug!(
            console = listed(mask),
            host = listed(host),
            accepted = done,
            "thread placement: the title places a thread on console processors; it runs on the host's"
        ),
        None => tracing::debug!(console = listed(mask), "thread placement: the title places a thread on console processors; not passed on"),
    }
}

/// The title's placement of a thread: not passed on, or translated from the
/// console's processors to the host's, by the mode (the module's text).
pub extern "system" fn SetThreadGroupAffinity(
    thread: *mut c_void,
    affinity: *const GroupAffinity,
    previous: *mut GroupAffinity,
) -> i32 {
    let set = host!("kernel32.dll", "SetThreadGroupAffinity": extern "system" fn(*mut c_void, *const GroupAffinity, *mut GroupAffinity) -> i32);
    if affinity.is_null() {
        return set(thread, affinity, previous);
    }
    // SAFETY: the title passes a `GROUP_AFFINITY`.
    let asked = unsafe { affinity.read_unaligned() };
    let placed = if mode() == Mode::Title { placed(asked.mask as u64) } else { Placed::Dropped };
    match placed {
        Placed::AsItIs => set(thread, affinity, previous),
        Placed::Host(mask) => {
            // (The group as the title has it: it reads the thread's own
            // first, and the cores are all of group 0.)
            let host = GroupAffinity { mask: mask as usize, ..asked };
            let done = set(thread, &host, previous);
            said(asked.mask as u64, Some(mask), done != 0);
            done
        }
        Placed::Dropped => {
            said(asked.mask as u64, None, true);
            if previous.is_null() {
                return 1;
            }
            // What the thread has, as the call would have told it.
            let get = host!("kernel32.dll", "GetThreadGroupAffinity": extern "system" fn(*mut c_void, *mut GroupAffinity) -> i32);
            get(thread, previous)
        }
    }
}

/// The ceiling `LARP_TITLE_PRIORITY_MAX` leaves unset on a host of at most this
/// many logical processors; a bigger host has the cores to spare and is left
/// alone.
const SMALL_HOST: usize = 12;

/// The highest priority a title thread may raise itself to, `None` for no
/// ceiling.
///
/// The console gives a title about 8 of its 12 processors, and every one of the
/// title's own workers asks to be above normal there, where the competition is
/// bounded by the machine it was balanced for. On a desktop CPU of six cores the
/// same requests put the title's render, streaming and translate workers ahead
/// of the thread that hands work to the card, and that thread then waits for a
/// core while the card waits for it: the frame gets slower as more of the title's
/// threads get "faster". So a raise above `ABOVE_NORMAL` is answered at
/// `ABOVE_NORMAL` on a small host, and a lowering is passed through untouched -
/// what the title wants to de-prioritise is the title's business.
///
/// `LARP_TITLE_PRIORITY_MAX=<-2..15>` names the ceiling, `off` or `none` removes
/// it (for an A/B, or for a machine whose owner knows better than this rule).
fn ceiling() -> Option<i32> {
    static MAX: OnceLock<Option<i32>> = OnceLock::new();
    *MAX.get_or_init(|| {
        let max = parse_ceiling(std::env::var_os("LARP_TITLE_PRIORITY_MAX").as_deref(), logical());
        tracing::info!(
            ceiling = max.map_or_else(|| "none".to_owned(), |c| c.to_string()),
            logical = logical(),
            "thread placement: the title's priority raises are capped here (LARP_TITLE_PRIORITY_MAX=off removes the cap)"
        );
        max
    })
}

/// The host's logical processors, as the ceiling reads it.
fn logical() -> usize {
    std::thread::available_parallelism().map_or(SMALL_HOST, |n| n.get())
}

/// `LARP_TITLE_PRIORITY_MAX` as read from `value`, on a host of `logical`
/// processors: `off`/`none` for no ceiling, a number for that one (clamped to
/// what Windows takes), and unset for +1 on a host of [`SMALL_HOST`] or fewer
/// and none above it. Read apart from the environment, so the default is a test
/// and not a test that owns the process' environment.
fn parse_ceiling(value: Option<&std::ffi::OsStr>, logical: usize) -> Option<i32> {
    use windows_sys::Win32::System::Threading::{
        THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_IDLE, THREAD_PRIORITY_TIME_CRITICAL,
    };
    let Some(raw) = value else {
        return if logical <= SMALL_HOST { Some(THREAD_PRIORITY_ABOVE_NORMAL) } else { None };
    };
    let said = raw.to_string_lossy();
    let said = said.trim();
    if said.is_empty() || said.eq_ignore_ascii_case("off") || said.eq_ignore_ascii_case("none") {
        return None;
    }
    match said.parse::<i32>() {
        // (Idle to time-critical: the whole range Windows takes. A ceiling at
        // the bottom of it is not a raising of anything - `capped` only ever
        // answers a raise, so a lower ceiling caps more of them.)
        Ok(asked) => Some(asked.clamp(THREAD_PRIORITY_IDLE, THREAD_PRIORITY_TIME_CRITICAL)),
        Err(_) => {
            tracing::warn!("LARP_TITLE_PRIORITY_MAX: {said:?} is not a number, off or none; read as no ceiling");
            None
        }
    }
}

/// What the title's own request becomes under [`ceiling`]: a raise is capped,
/// a lowering and anything real-time are not.
///
/// The real-time exemption is the part that must not be guessed at. A title's
/// audio mixer asks for `TIME_CRITICAL` because it has a deadline in
/// milliseconds and no thread below it knows that; a ceiling that caught it
/// turns a smooth mix into crackles that no log line names. So anything at or
/// above `TIME_CRITICAL` is passed through whoever asked, and the ceiling only
/// ever answers a raise of an ordinary worker.
fn capped(asked: i32, ceiling: Option<i32>) -> i32 {
    use windows_sys::Win32::System::Threading::THREAD_PRIORITY_TIME_CRITICAL;
    if asked >= THREAD_PRIORITY_TIME_CRITICAL {
        return asked;
    }
    match ceiling {
        Some(max) if asked > max => max,
        _ => asked,
    }
}

/// The title setting a thread's priority: passed on, with a raise capped by
/// [`ceiling`] (the module's text).
pub extern "system" fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32 {
    let set = host!("kernel32.dll", "SetThreadPriority": extern "system" fn(*mut c_void, i32) -> i32);
    let asked = capped(priority, ceiling());
    if asked != priority && STATED_CAP.fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            asked,
            given = priority,
            "thread placement: the title raised a thread past the ceiling; it got the ceiling (see LARP_TITLE_PRIORITY_MAX)"
        );
    }
    set(thread, asked)
}

/// Whether the title may take the process's wake boosts away
/// (`LARP_PRIORITY_BOOST=allow`, or `0`, to let it).
fn keeps_boosts() -> bool {
    static KEEP: OnceLock<bool> = OnceLock::new();
    *KEEP.get_or_init(|| {
        parse_boost(std::env::var_os("LARP_PRIORITY_BOOST").as_deref())
    })
}

/// `LARP_PRIORITY_BOOST` as read from `value`: boosts kept unless the value
/// asks for them to go.
fn parse_boost(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .map(|raw| {
            let said = raw.to_string_lossy();
            let said = said.trim();
            !(said.eq_ignore_ascii_case("allow") || said.eq_ignore_ascii_case("drop") || said == "0")
        })
        .unwrap_or(true)
}

/// The title turning off the process's priority boosts: refused, by default.
///
/// A console title has no power management to speak of, so asking for boosts off
/// costs it nothing there and is usually a leftover of a framework's own
/// "I will pace myself" call. Here it is the difference between Windows waking
/// the process on a timer and not: a layer that has just been told to run at a
/// fixed frame rate, on a machine where the timer is what wakes it, sleeps past
/// the frame instead. The refusal is one line and reversible by
/// `LARP_PRIORITY_BOOST=allow`.
pub extern "system" fn SetProcessPriorityBoost(process: *mut c_void, disable: i32) -> i32 {
    let set =
        host!("kernel32.dll", "SetProcessPriorityBoost": extern "system" fn(*mut c_void, i32) -> i32);
    if disable != 0 && keeps_boosts() {
        if STATED_BOOST.fetch_add(1, Relaxed) == 0 {
            tracing::info!(
                "thread placement: the title asked for the process's wake boosts off; they were kept (LARP_PRIORITY_BOOST=allow lets it have its way)"
            );
        }
        return 1;
    }
    set(process, disable)
}

/// How much of each refusal above has been said at INFO: once each, because a
/// title that sets priorities does it every few frames.
static STATED_CAP: AtomicU64 = AtomicU64::new(0);
static STATED_BOOST: AtomicU64 = AtomicU64::new(0);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "placement",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-processtopology-*",
            "api-ms-win-core-processthreads-*",
        ],
        exports: vec![
            hle_export!(SetThreadGroupAffinity),
            hle_export!(SetThreadAffinityMask),
            hle_export!(CreateThread),
            hle_export!(SetThreadPriority),
            hle_export!(SetProcessPriorityBoost),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CONSOLE_PROCESSORS, CREATE_SUSPENDED, Mode, capped, largest_cache_mask, parse_boost,
        parse_ceiling, parse_keeps_denormals, parse_mode, resume_created_thread,
    };
    use std::ffi::c_void;
    use std::ffi::OsStr;
    use windows_sys::Win32::System::Threading::{
        THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_IDLE,
        THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL,
    };

    /// A small host caps the title's raises at ABOVE_NORMAL; a big one has the
    /// cores, and a named ceiling or `off` decides for itself.
    #[test]
    fn a_small_host_caps_the_titles_raises_and_a_big_one_does_not() {
        let ceiling = |v: &str, logical| parse_ceiling(Some(OsStr::new(v)), logical);
        assert_eq!(parse_ceiling(None, 12), Some(THREAD_PRIORITY_ABOVE_NORMAL), "unset, 12 or fewer");
        assert_eq!(parse_ceiling(None, 6), Some(THREAD_PRIORITY_ABOVE_NORMAL));
        assert_eq!(parse_ceiling(None, 24), None, "unset on a host with cores to spare");
        assert_eq!(ceiling("off", 4), None);
        assert_eq!(ceiling("NONE", 4), None);
        assert_eq!(ceiling("", 4), None, "empty is off, as every switch reads it");
        assert_eq!(ceiling("2", 4), Some(2), "a named ceiling");
        assert_eq!(ceiling(" 3 ", 4), Some(3), "cmd keeps the space");
        assert_eq!(ceiling("99", 4), Some(THREAD_PRIORITY_TIME_CRITICAL), "clamped to what Windows takes");
        assert_eq!(ceiling("-99", 4), Some(THREAD_PRIORITY_IDLE), "and at the bottom too");
        assert_eq!(ceiling("nonsense", 4), None, "a word that is not one reads as no ceiling");
    }

    /// The cap answers a raise, never a lowering, and never the real-time
    /// threads: an audio mixer held below its request crackles, and nothing in
    /// a log would say why. The ceiling is passed in, so this says the same
    /// thing on a 6-core machine and a 24-core one.
    #[test]
    fn the_cap_answers_raises_only_and_never_a_realtime_thread() {
        let ceiling = Some(THREAD_PRIORITY_ABOVE_NORMAL);
        let cap = |asked| capped(asked, ceiling);
        assert_eq!(cap(THREAD_PRIORITY_TIME_CRITICAL), THREAD_PRIORITY_TIME_CRITICAL);
        assert_eq!(cap(THREAD_PRIORITY_TIME_CRITICAL + 1), THREAD_PRIORITY_TIME_CRITICAL + 1);
        assert_eq!(cap(THREAD_PRIORITY_HIGHEST), THREAD_PRIORITY_ABOVE_NORMAL, "a raise stops at the ceiling");
        assert_eq!(cap(THREAD_PRIORITY_NORMAL), THREAD_PRIORITY_NORMAL, "at and below the ceiling, as asked");
        assert_eq!(cap(THREAD_PRIORITY_ABOVE_NORMAL), THREAD_PRIORITY_ABOVE_NORMAL, "the ceiling itself");
        assert_eq!(cap(-1), -1, "a lowering is the title's business");
        assert_eq!(cap(THREAD_PRIORITY_IDLE), THREAD_PRIORITY_IDLE, "even the lowest one");
        assert_eq!(
            capped(THREAD_PRIORITY_IDLE, Some(THREAD_PRIORITY_ABOVE_NORMAL)),
            THREAD_PRIORITY_IDLE,
            "a ceiling never raises a thread, whatever its value"
        );
        assert_eq!(capped(THREAD_PRIORITY_HIGHEST, None), THREAD_PRIORITY_HIGHEST, "no ceiling: as asked");
    }

    /// The console's denormal handling is the default, and `keep` is the only
    /// word that takes it away: a flush that cannot be turned off cannot be
    /// measured, and a subnormal-using title would have no way to say so.
    #[test]
    fn denormals_are_flushed_unless_they_are_asked_to_be_kept() {
        let keeps = |v: &str| parse_keeps_denormals(Some(OsStr::new(v)));
        assert!(!parse_keeps_denormals(None), "unset: the console's handling");
        assert!(!keeps(""), "empty is as unset");
        assert!(!keeps("flush"));
        assert!(keeps("keep"));
        assert!(keeps("KEEP"), "case, as every switch reads it");
        assert!(keeps(" keep "), "and cmd's trailing space");
    }

    #[test]
    fn wake_boosts_are_kept_unless_the_title_asks_twice_for_them_off() {
        let boost = |v: &str| parse_boost(Some(OsStr::new(v)));
        assert!(parse_boost(None), "unset keeps them");
        assert!(boost("1"), "a value that does not ask for them off keeps them");
        assert!(!boost("allow"));
        assert!(!boost("0"));
        assert!(!boost(" DROP "));
    }

    /// A 5950X / 7950X / 9950X: two CCDs of 8 cores (16 processors) under
    /// two 32 MiB caches.
    const FIRST: u64 = 0xffff;
    const SECOND: u64 = 0xffff_0000;

    #[test]
    fn cores_mode_reads_each_word_whatever_its_case() {
        let mode = |v: &str| parse_mode(Some(OsStr::new(v)));
        assert_eq!(parse_mode(None), Mode::Fast, "unset");
        assert_eq!(mode("fast"), Mode::Fast);
        assert_eq!(mode("title"), Mode::Title);
        assert_eq!(mode("free"), Mode::Free);
        assert_eq!(mode("FREE"), Mode::Free);
        assert_eq!(mode(" Title\r"), Mode::Title);
        assert_eq!(mode("ccd"), Mode::Ccd);
        assert_eq!(mode(" CCD\r"), Mode::Ccd);
    }

    #[test]
    fn cores_mode_reads_empty_and_other_values_as_fast() {
        let mode = |v: &str| parse_mode(Some(OsStr::new(v)));
        for value in ["", " ", "fre", "freely", "1"] {
            assert_eq!(mode(value), Mode::Fast, "{value:?}");
        }
    }

    #[test]
    fn failed_resume_closes_the_new_thread() {
        let thread = std::ptr::NonNull::<c_void>::dangling().as_ptr();
        let mut closed = std::ptr::null_mut();
        assert!(!resume_created_thread(
            thread,
            0,
            |_| u32::MAX,
            |handle| closed = handle,
        ));
        assert_eq!(closed, thread);
    }

    #[test]
    fn caller_suspended_threads_are_not_resumed_or_closed() {
        let thread = std::ptr::NonNull::<c_void>::dangling().as_ptr();
        assert!(resume_created_thread(
            thread,
            CREATE_SUSPENDED,
            |_| panic!("a caller-suspended thread must stay suspended"),
            |_| panic!("a caller-suspended thread must stay open"),
        ));
    }

    #[test]
    fn symmetric_l3_domains_are_all_alike_by_default() {
        // #1802: binding the title to one CCD gave more long frames.
        assert_eq!(
            largest_cache_mask(&[(32, SECOND), (32, FIRST)], FIRST | SECOND, false),
            FIRST | SECOND
        );
    }

    #[test]
    fn symmetric_l3_domains_choose_one_console_sized_domain_with_ccd() {
        assert_eq!(
            largest_cache_mask(&[(32, SECOND), (32, FIRST)], FIRST | SECOND, true),
            FIRST
        );
    }

    #[test]
    fn symmetric_l3_domains_smaller_than_console_keep_the_union() {
        let first = 0x0fff;
        let second = 0x0fff_0000;
        for one_domain in [false, true] {
            assert_eq!(
                largest_cache_mask(&[(32, first), (32, second)], first | second, one_domain),
                first | second
            );
        }
    }

    #[test]
    fn symmetric_l3_tie_uses_the_exact_console_processor_threshold() {
        let fourteen = (1u64 << CONSOLE_PROCESSORS) - 1;
        let second_fourteen = fourteen << 16;
        assert_eq!(
            largest_cache_mask(&[(32, second_fourteen), (32, fourteen)], fourteen | second_fourteen, true),
            fourteen
        );

        let thirteen = (1u64 << (CONSOLE_PROCESSORS - 1)) - 1;
        let second_thirteen = thirteen << 16;
        assert_eq!(
            largest_cache_mask(&[(32, second_thirteen), (32, thirteen)], thirteen | second_thirteen, true),
            thirteen | second_thirteen
        );
    }

    #[test]
    fn unequal_l3_sizes_keep_the_largest_domain() {
        // An X3D part: the stacked-cache CCD, in either mode.
        for one_domain in [false, true] {
            assert_eq!(
                largest_cache_mask(&[(32, FIRST), (96, SECOND)], FIRST | SECOND, one_domain),
                SECOND
            );
        }
    }

    #[test]
    fn a_single_largest_l3_domain_keeps_existing_selection() {
        let larger_cache = 0x0fff;
        let smaller_cache = 0xffff_0000;
        for one_domain in [false, true] {
            assert_eq!(
                largest_cache_mask(&[(96, larger_cache), (32, smaller_cache)], larger_cache | smaller_cache, one_domain),
                larger_cache
            );
        }
    }

    #[test]
    fn selected_l3_mask_is_limited_to_the_fastest_class() {
        let first = 0xffff;
        let fastest = 0x00ff;
        assert_eq!(largest_cache_mask(&[(96, first)], fastest, false), fastest);
    }

    #[test]
    fn no_l3_cache_data_returns_an_empty_mask() {
        assert_eq!(largest_cache_mask(&[], u64::MAX, false), 0);
    }
}
