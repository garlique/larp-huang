//! The host's own shader-compiler threads, kept off the frame while the title
//! is being played (`LARP_THROTTLE_NV_COMPILER`, off; `LARP_NV_COMPILER_PRIO`
//! for what to put them at).
//!
//! A pipeline this layer has never made is not compiled only by our workers.
//! Both D3D12 and the NVIDIA driver run pools of their own for the compile
//! inside `CreateGraphicsPipelineState`: D3D12's background pool (which names its
//! threads `D3D Background Thread N`) and the driver's compiler (`nvgpucomp64.dll`)
//! behind a worker pool of its own (`nvwgf2umx.dll`). Nothing in this process
//! starts those threads or knows how many there are, and they inherit the
//! priority of whoever created them - which, for a pipeline first met by a render
//! worker mid-drive, is that render worker. So a handful of threads no larp log
//! line names can sit at a frame thread's priority doing a compile while the frame
//! thread waits for the compile: the visible cost is a hitch with no thread of
//! ours in it to blame.
//!
//! While the title stands at its menu with a batch to get through
//! ([`crate::pipeline::make::holding_input`]) the answer is the other way round,
//! and that is why this is one switch with two answers rather than a demotion: in
//! the hold those threads are the work we want finished, so they are set to
//! `NORMAL`; in play they are set to [`priority_in_play`] (below normal unless
//! told otherwise), so a pipeline met for the first time at a corner costs a
//! compile behind the frame instead of across it.
//!
//! Off by default, on purpose and not because it is unproven: the fork this came
//! from ships it opt-in after measuring multi-second stalls from having it on,
//! which is what priority inversion looks like when one of our lists waits
//! synchronously inside `CreateGraphicsPipelineState` on a driver thread that has
//! just been demoted. Two things follow from that and are held to here: nothing in
//! this module ever sets one of those threads above `NORMAL` ([`parse_priority`]
//! clamps the raise away), and every hold restores `NORMAL`, so a demotion cannot
//! outlive the batch that asked for it. `LARP_THROTTLE_NV_COMPILER=1` is the A/B.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::ProcessStatus::{K32GetModuleInformation, MODULEINFO};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetThreadDescription, OpenThread, SetThreadPriority,
    THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_LIMITED_INFORMATION,
};

/// Whether the sweep runs at all. Off where nobody asked, for the reason in the
/// module's text.
fn asked_for() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::harvest::on("LARP_THROTTLE_NV_COMPILER", false))
}

/// What a driver compile thread is put at while the title is being played
/// (`LARP_NV_COMPILER_PRIO`, below normal).
fn priority_in_play() -> i32 {
    static PRIO: OnceLock<i32> = OnceLock::new();
    *PRIO.get_or_init(|| {
        let said = std::env::var("LARP_NV_COMPILER_PRIO").ok().filter(|v| !v.trim().is_empty());
        let prio = parse_priority(said.as_deref());
        if said.is_some() {
            tracing::info!(
                prio,
                said = ?std::env::var("LARP_NV_COMPILER_PRIO").ok(),
                "driver compile threads: while the title is played the host's own compiler threads go here"
            );
        }
        prio
    })
}

/// A priority to put one of those threads at, from `value`: a number Windows
/// takes, clamped to `-15..=NORMAL`, below normal for anything else.
///
/// The top of the range is `NORMAL` and not "whatever was asked": the point of
/// the play-time answer is that these threads must not out-rank the threads
/// waiting on them, and a value that raises them above the waiters is exactly
/// the stall the module's text is about.
fn parse_priority(value: Option<&str>) -> i32 {
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return THREAD_PRIORITY_BELOW_NORMAL;
    };
    match raw.parse::<i32>() {
        Ok(prio) => prio.clamp(THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL),
        Err(_) => THREAD_PRIORITY_BELOW_NORMAL,
    }
}

/// What the threads are told in each phase: the hold raises them to normal, the
/// played title puts them where it was told. Said apart from the sweep so the two
/// answers of one switch are something a test can hold.
fn wanted_for(holding: bool, in_play: i32) -> i32 {
    if holding { THREAD_PRIORITY_NORMAL } else { in_play }
}

/// A sweep at most this often, and at once whenever the phase changes: a sweep
/// walks every thread of the process and opens each one, so a phase that has not
/// changed is not looked at again for [`EVERY`].
const EVERY: u64 = 5;
static LAST_MS: AtomicU64 = AtomicU64::new(0);
/// 0 never swept, 1 the last sweep was for a held title, 2 for a played one.
static LAST_FOR: AtomicU8 = AtomicU8::new(0);
static START: OnceLock<Instant> = OnceLock::new();

/// What D3D12 calls the threads of its own background compile pool.
const D3D_BACKGROUND: &str = "D3D Background Thread";

/// The driver's compiler, and the driver module its pool runs out of: a thread
/// that starts inside one of these is that work, whatever it is named.
const DRIVER_MODULES: [&str; 2] = ["nvgpucomp64.dll", "nvwgf2umx.dll"];

/// How many threads have to start at one address in the wider driver before that
/// address is read as a worker pool: one thread out of a driver's code is a
/// callback, three of them are a pool.
const POOL_AT_LEAST: usize = 3;

/// Puts the host's own shader-compile threads where this phase of the run wants
/// them. Called from the pipeline progress thread, which already wakes often
/// enough to notice a hold ending.
pub(crate) fn sweep(holding: bool) {
    if !asked_for() {
        return;
    }
    let now_ms = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    let for_now = u8::from(!holding) + 1;
    let same = LAST_FOR.load(Relaxed) == for_now;
    if same && now_ms.saturating_sub(LAST_MS.load(Relaxed)) < EVERY * 1000 {
        return;
    }
    let first = LAST_FOR.swap(for_now, Relaxed) == 0;
    LAST_MS.store(now_ms, Relaxed);

    let wanted = wanted_for(holding, priority_in_play());
    let Some(targets) = compile_threads() else { return };
    if targets.is_empty() {
        return;
    }
    let mut moved = 0;
    for id in targets {
        // SAFETY: a thread of this process, asked only for the rights to read and
        // set its priority; the handle is closed whatever the calls do.
        let thread: HANDLE = unsafe {
            OpenThread(THREAD_QUERY_LIMITED_INFORMATION | THREAD_SET_LIMITED_INFORMATION, 0, id)
        };
        if thread.is_null() {
            continue;
        }
        // SAFETY: `thread` is ours to set and `wanted` is in the range Windows
        // takes ([`parse_priority`] clamps it). A thread that has since left
        // refuses the call, which costs a count and nothing else.
        if unsafe { SetThreadPriority(thread, wanted) } != 0 {
            moved += 1;
        }
        // SAFETY: opened two lines above and never kept.
        unsafe { CloseHandle(thread) };
    }
    if moved > 0 {
        tracing::info!(
            moved,
            wanted,
            held = holding,
            asked = !first,
            "driver compile threads: the host's own shader-compile threads put here"
        );
    }
}

/// Every thread of this process that is a shader-compile worker of D3D12 or of
/// the driver, by id. `None` where the host will not let this process list its
/// own threads, which leaves every thread exactly as the host made it.
fn compile_threads() -> Option<Vec<u32>> {
    // SAFETY: this process's own id, used only to compare with each entry's.
    let me = unsafe { GetCurrentProcessId() };
    // SAFETY: a snapshot of this machine's threads, read and closed here.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        return None;
    }
    let mut mine = Vec::new();
    let mut entry: THREADENTRY32 = // SAFETY: zeroed is a valid THREADENTRY32; sized below.
        unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
    // SAFETY: `snapshot` is open and `entry` is sized.
    while unsafe { Thread32First(snapshot, &mut entry) } != 0 {
        if entry.th32OwnerProcessID == me && entry.th32ThreadID != 0 {
            mine.push(entry.th32ThreadID);
        }
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        // SAFETY: as above.
        if unsafe { Thread32Next(snapshot, &mut entry) } == 0 {
            break;
        }
    }
    // SAFETY: opened by us, above.
    unsafe { CloseHandle(snapshot) };

    let [compiler, driver] = module_ranges();
    let mut found = Vec::new();
    let mut starts: Vec<(usize, u32)> = Vec::new();
    for id in mine {
        // SAFETY: a thread of this process, for the right to ask about it.
        let thread: HANDLE = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id) };
        if thread.is_null() {
            continue;
        }
        if named_compile_thread(thread) {
            // SAFETY: ours, opened just above.
            unsafe { CloseHandle(thread) };
            found.push(id);
            continue;
        }
        if let Some(at) = start_address(thread) {
            starts.push((at, id));
        }
        // SAFETY: ours, opened above.
        unsafe { CloseHandle(thread) };
    }

    // (The driver's compiler is its own work one thread at a time; the wider
    // driver only counts as a pool when several threads start at the same place.)
    let pool = |at: usize| starts.iter().filter(|(other, _)| *other == at).count();
    for (at, _) in &starts {
        let in_compiler = compiler.is_some_and(|(lo, hi)| *at >= lo && *at < hi);
        let in_driver_pool =
            driver.is_some_and(|(lo, hi)| *at >= lo && *at < hi) && pool(*at) >= POOL_AT_LEAST;
        if in_compiler || in_driver_pool {
            found.extend(starts.iter().filter(|(other, _)| other == at).map(|(_, id)| *id));
        }
    }
    found.sort_unstable();
    found.dedup();
    Some(found)
}

/// Where the two modules the compile threads start in are mapped, asked for at most
/// once each: a found range is kept for the rest of the run, because `GetModuleHandleW`
/// and `K32GetModuleInformation` take the loader lock - and the shader and driver work
/// this module exists to rank is exactly what holds it. An unfound one is asked for
/// again, because the driver loads its compiler late: that is the only way this costs
/// the loader lock more than twice in a run.
fn module_ranges() -> [Option<(usize, usize)>; 2] {
    static CACHE: std::sync::Mutex<[Option<(usize, usize)>; 2]> = std::sync::Mutex::new([None, None]);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    for (slot, name) in cache.iter_mut().zip(DRIVER_MODULES) {
        if slot.is_none() {
            *slot = module_range(name);
        }
    }
    *cache
}

/// Starts, once, the thread that runs [`sweep`].
///
/// Its own thread, and not the pipeline progress thread's: the sweep asks Windows
/// where every thread of this process started, and that query takes the loader lock.
/// Run from the thread that holds the title at its menu and asks for the progress
/// panel, one such wait stopped a load from ever ending and took the panel with it.
pub(crate) fn start() {
    if !asked_for() {
        return;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("larp-nvcompiler".into())
            .spawn(|| loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                sweep(crate::pipeline::holding_input());
            });
        if let Err(e) = spawned {
            tracing::warn!(
                error = %e,
                "driver compile threads: no thread to put them where the phase wants them (LARP_THROTTLE_NV_COMPILER)"
            );
        }
    });
}

/// Whether the host says this thread is one of D3D12's background compile
/// workers. Only the threads D3D12 names itself are recognised by name; a driver
/// thread that says nothing is found by where it started.
fn named_compile_thread(thread: HANDLE) -> bool {
    let mut described: *mut u16 = std::ptr::null_mut();
    // SAFETY: `thread` is ours to ask. The string it hands back is ours to free,
    // which happens below on every path that got one.
    if unsafe { GetThreadDescription(thread, &mut described) } < 0 || described.is_null() {
        return false;
    }
    // SAFETY: a NUL-terminated UTF-16 string of unknown length; its end is found
    // by reading to the NUL, and the read is stopped well short of that in case
    // the host wrote one without the other.
    let mut length = 0;
    while length < 512 && unsafe { *described.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: `length` units were just read as non-zero from this buffer.
    let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(described, length) });
    // SAFETY: the buffer GetThreadDescription allocated for the caller.
    let freed = unsafe { LocalFree(described as *mut _) };
    let _ = freed;
    name.starts_with(D3D_BACKGROUND)
}

/// Where a thread was started, to ask which module's code it came out of.
///
/// `NtQueryInformationThread` is not a documented Win32 export, so it is looked
/// up rather than linked: a host that will not give it answers `None`, and the
/// thread is left exactly as the host made it.
fn start_address(thread: HANDLE) -> Option<usize> {
    type Query = unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;
    static NT: OnceLock<Option<Query>> = OnceLock::new();
    // ThreadQuerySetWin32StartAddress.
    const WIN32_START_ADDRESS: u32 = 9;
    // (Parenthesised because `?` binds tighter than `*`: asking the once-resolved
    // answer "is there one" is the whole of the guard.)
    let query = (*NT.get_or_init(|| {
        let ntdll = "ntdll.dll\0".encode_utf16().collect::<Vec<u16>>();
        // SAFETY: a module every Windows process has loaded, for a lookup only.
        let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
        if module.is_null() {
            return None;
        }
        // SAFETY: an export lookup. The host hands back a function pointer of
        // its own type; the one written here is the documented signature of this
        // call, and nothing is called until the answer is used.
        unsafe {
            GetProcAddress(module, c"NtQueryInformationThread".as_ptr().cast())
                .map(|found| std::mem::transmute::<_, Query>(found))
        }
    }))?;
    let mut at = 0usize;
    let mut said = 0u32;
    // SAFETY: `thread` is ours to ask; `at` and `said` are ours to hand over, and
    // the length says how big `at` is.
    let status = unsafe {
        query(
            thread,
            WIN32_START_ADDRESS,
            &raw mut at as *mut c_void,
            std::mem::size_of::<usize>() as u32,
            &mut said,
        )
    };
    // (STATUS_SUCCESS is zero; every other answer - access denied, an
    // unimplemented class - leaves the thread alone.)
    (status == 0 && at != 0).then_some(at)
}

/// Where a module's code lies in this process, to ask whether a thread started
/// inside it. `None` for a module that is not loaded, which is the ordinary
/// answer on a machine with another vendor's driver.
fn module_range(name: &str) -> Option<(usize, usize)> {
    let wide = name.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    // SAFETY: a name we own, and a handle used only for the size query below; a
    // module this process has already loaded is not unloaded under us.
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if module.is_null() {
        return None;
    }
    let mut info: MODULEINFO = // SAFETY: zeroed is a MODULEINFO; the call fills it.
        unsafe { std::mem::zeroed() };
    // SAFETY: a module of this process and a struct of the size the call asks
    // for. `GetCurrentProcess` is the pseudo handle for this process.
    if unsafe {
        K32GetModuleInformation(
            GetCurrentProcess(),
            module,
            &mut info,
            std::mem::size_of::<MODULEINFO>() as u32,
        )
    } == 0
    {
        return None;
    }
    let low = info.lpBaseOfDll as usize;
    Some((low, low.saturating_add(info.SizeOfImage as usize)))
}

#[cfg(test)]
mod tests {
    use super::{
        D3D_BACKGROUND, POOL_AT_LEAST, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_LOWEST,
        THREAD_PRIORITY_NORMAL, parse_priority, wanted_for,
    };

    /// One switch, two answers, and the hold's is not a demotion: while the title
    /// waits on a batch the host's compile threads are the work, so the play-time
    /// value is not consulted at all.
    #[test]
    fn a_held_title_raises_the_drivers_threads_and_a_played_one_lowers_them() {
        assert_eq!(wanted_for(true, THREAD_PRIORITY_BELOW_NORMAL), THREAD_PRIORITY_NORMAL);
        assert_eq!(wanted_for(false, THREAD_PRIORITY_BELOW_NORMAL), THREAD_PRIORITY_BELOW_NORMAL);
        assert_eq!(wanted_for(false, THREAD_PRIORITY_NORMAL), THREAD_PRIORITY_NORMAL, "asked for, given");
        assert_eq!(wanted_for(true, THREAD_PRIORITY_LOWEST), THREAD_PRIORITY_NORMAL, "a hold never lowers");
    }

    /// `LARP_NV_COMPILER_PRIO` takes a priority and never one above normal: this
    /// exists so a driver thread stops out-ranking the thread waiting on it, and a
    /// value that raises it is the stall the module's text is about.
    #[test]
    fn the_play_priority_is_a_priority_and_never_above_normal() {
        assert_eq!(parse_priority(None), THREAD_PRIORITY_BELOW_NORMAL, "unset");
        assert_eq!(parse_priority(Some("")), THREAD_PRIORITY_BELOW_NORMAL, "empty, as every switch reads it");
        assert_eq!(parse_priority(Some(" -1 ")), -1, "cmd keeps the spaces");
        assert_eq!(parse_priority(Some("-15")), THREAD_PRIORITY_LOWEST, "the bottom of what Windows takes");
        assert_eq!(parse_priority(Some("0")), THREAD_PRIORITY_NORMAL, "normal is the top this will set");
        assert_eq!(parse_priority(Some("2")), THREAD_PRIORITY_NORMAL, "a raise is clamped back, not honoured");
        assert_eq!(parse_priority(Some("99")), THREAD_PRIORITY_NORMAL, "so is a bigger one");
        assert_eq!(parse_priority(Some("-99")), THREAD_PRIORITY_LOWEST, "and a smaller one");
        assert_eq!(parse_priority(Some("below")), THREAD_PRIORITY_BELOW_NORMAL, "a word is not a priority");
    }

    /// The two ways a thread is recognised: D3D12's own name for its pool, and the
    /// count that makes a driver's code into a pool rather than a callback.
    #[test]
    fn the_names_and_the_pool_count_it_recognises() {
        assert!(D3D_BACKGROUND.starts_with("D3D Background Thread"), "what D3D12 names its pool");
        assert!(
            "D3D Background Thread 7".starts_with(D3D_BACKGROUND),
            "the numbered form the host gives"
        );
        assert!(!"D3D12 Queue Thread".starts_with(D3D_BACKGROUND), "a queue thread is not a compile thread");
        assert!(!"larp-pipelines-3".starts_with(D3D_BACKGROUND), "nor is one of ours");
        assert!(POOL_AT_LEAST > 1, "one thread out of a driver's code is a callback, not a pool");
    }
}
