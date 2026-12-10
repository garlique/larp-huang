# VODKA harvest plan (`dev/vodka-harvest` vs `main`)

Source under review: <https://github.com/skuza-oss/vodka> at `f57e5a4` (v0.5.1, 2026-12-10),
134 commits, git root `ce75e9b "base: upstream cnf src_3 (67a25de)"`.

This branch exists so that `main` (known-good, measured) can be driven against
`dev/vodka-harvest` and judged by eye and by frame. Every item is **switch-isolated**:
nothing lands without an off switch, so a bad one is turned off in `launch.ps1` without a
rebuild and without touching the others.

Revision 3. The goal of this branch is one thing: **their frame rate.** Every performance
mechanism they have goes in, each behind its own switch, and every one of them is judged on
our hardware against `main` — not judged by reading.

Revision 2 dropped three items (V-06, V-21, V-22) on the static argument that our tree
already had the capability. **That argument is withdrawn.** "We already create a compute
queue" and "our residency calls are legal" say nothing about whether the CPU time goes
where it should or whether our priority choices are right on an 8 GB card at 85 % VRAM. All
three are live again, as measurement work with a switch at the end, and every other item
carries the exact function it lands in.

Only V-01 changed by decision rather than by evidence: we do not write the user's NVIDIA
driver profile, because that needs administrator rights and outlives the program. That one
stays a warning on the paper that ships.

## Landed on this branch - the A/B sheet

`larp harvest` prints the same list from the binary, with what the current
environment sets, so this table and the tool cannot disagree: `harvest::FEATURES` is
the single list, and each gate reads its name from `harvest::DEFER_LISTS` and friends.
`LARP_VODKA=1` is the default-on for all of them; a feature's own variable still wins.

| Switch | Default | What it does | Commit |
| --- | --- | --- | --- |
| `LARP_VODKA` / `LARP_HARVEST` | off | the default for every row below | `b722627e` |
| `LARP_DEFER_LISTS` (+ `LARP_DEFER_BACKLOG`, `LARP_THIN_THREADS`) | off | value-only list calls written down to a per-list stream, six of our threads translating them while the title records | `7c24f380`, `7102899f`, `2fa18be4` |
| `LARP_COLD_SKIP` | on | a shadow refresh passes over a 2 MiB chunk nothing was written into | `081f8977` |
| `LARP_DIRTY_4K` | on | a stale page the copy holds takes only the 4 KiB sub-pages the kernel named | `55963603` |
| `LARP_CULL_FIRST` | on | the title's culling chain is never left unmade | `667b393b` |
| `LARP_MIP_BIAS` (`auto`, `auto-soft`, a number) | off | samplers carry the render scale's mip bias | `d30802be` |
| `LARP_THROTTLE_NV_COMPILER` (+ `LARP_NV_COMPILER_PRIO`) | off | the host's own compile threads moved per phase | `b9b131e9` |
| `LARP_PIPELINE_THROTTLE` | on | compiles brake when Windows is short of commit headroom | `5a655bea` |
| `LARP_LAZY_PIPELINES` | off | make only what a draw asks for, for a fast rebuild loop | `b4884e64` |
| `LARP_WAIT_PIPELINES` | off | force the wait-for-everything path on any build | `b4884e64` |
| `LARP_ARENA_KEEP` | 256 MiB | idle upload arenas stay committed between loads | `e4992071` |
| `LARP_HEAP_GAP` | 2048 B | how far apart two fed-heap announcements may be and still merge | `5fbe6e49` |
| - (no switch) | on | the write-watch answer sized by the kernel's reported step | `8bde9a88` |
| - (no switch) | on | display and system kept awake for the run | `6fbd60b8` |
| - (no switch) | on | MXCSR FTZ+DAZ on title threads (`LARP_DENORMALS=keep` to undo) | `67bad1de` |
| - (no switch) | on | the title's priority raises capped, its boost refusal refused | `05f117c4` |
| - (no switch) | on | EcoQoS refused, process and every compile thread | `818a36ca` |
| - (no switch) | byte-identical | a voice stops re-walking its XMA packet per frame | `c1045216` |
| `--profile harvest` | - | `lto = "fat"`, `codegen-units = 1` (17,971,712 B vs 19,120,128 B) | `8ed9c210` |

Closed without a port, on evidence, with the site that proves it already ours: the
explicit worker count (`LARP_PRELOAD_THREADS`), minimal-span root constants
(`draw.rs:2324`), striped descriptor makes (`descriptor/host.rs` `made_locks`), the
title's compute queues (`queues.rs`), the card-wait report (`copystat::card_waited`),
stall stacks and the 20 s timing (`LARP_STALL_S`, `LARP_STACKS`), the 1455 pagefile
case (`xmem.rs`), the dense journal walk V-17 assumed away, deferred COM release
(`host::retire`, `RETIRED_RELEASE`, the reaper), `LARP_VIEW_STRIPES`, `LARP_NO_TEARING`.

Still to take, each needing its own careful pass: the pointer-argument snapshots that
let the rest of the list calls be deferred (`IASetVertexBuffers`, viewport arrays,
barrier arrays, render-target handle lists), `descriptor::setnames`' ring of temporary
view names, `cardmem::placeline`'s revisit of spilled read-only shadows, `host::sendprep`'s
split submission, and the journal's own sharding.


## 0. Method, and what it says about their numbers

- No shared commits with `larpcity/larp` or this fork: all comparison is tree-to-tree.
  Their root is the CNF stock import, like ours (`85b5b41`, `1c2a608`).
- They are **behind upstream and behind us**: `older_meet` and `maps_card_memory` (our
  fed-heap-in-place `9b723de6`) do not exist there; against ours their `audio.rs` is
  −2007, `apu.rs` −1049, `dstorage.rs` −843 lines, i.e. the upstream audio/shadow/streamed
  hardening (`#5534`, `#5538`, `#5561`, `#5591`) is absent. **Tree merges are out. Surgical
  ports only, one PR each.**
- Windows-only by construction: `is_amd` in **0** of their files (ours: 3). Ports touching
  a shared path keep the existing `is_amd()` / `on_wine()` gates.
- Their benchmark baselines are their own previous build and `cnf v2`, RTX 3070 + 6C/12T in
  the city — the one scenario their deferred-list rewrite helps most. `#3758`, `#4434`,
  `#2811`, `#3033`, `#3951`, `#3135` and the DualSense set (`#840`/`#1380`/`#1525`/`#1672`)
  are upstream PRs **we already ship** — verified: `fence.rs`/`queue.rs` `FenceRef`,
  `dstorage.rs` `ReOpenFile`, `pipeline/samplers.rs` static-sampler priming,
  `runtime.rs` power throttling, `residency.rs`, `apps/larp/src/mods.rs`.
- Genuinely theirs (absent from ours *and* upstream, re-verified): `PacketCursor`,
  `heap_index_kinds`, `fold_uniform_wave_reads`, `fold_simple_diamonds`, `coalesce_sends`,
  `DONE_WAITERS`, MXCSR FTZ/DAZ, `list::thin`, `host::sendprep`, `cardmem::placeline`,
  `cullfirst`, `shadow::cold_skip`, `descriptor::setnames`, `renderopt`, `mip_bias`,
  `nvprofile::apply`, title-thread `SetThreadPriority` hook + MMCSS, `population`.

## 1. Measurement protocol (what a "win" means here)

Per item, same machine, same route, same `settings.ini`, warm cache unless the item is
about cold start.

| What | How |
| --- | --- |
| CPU frame prep / `preparing` | `LARP_CARD_TIMES=1`, `tools/queue-report/queue_timing.py` |
| p99 / 1 % low | `tools/frame-report/frame_report.py` over a fixed 120 s drive; `tools/measure/analyze.py` |
| Hitches | same route twice; stall counts from `stall` / `loopreport` |
| Cold shader translate | `larp translate --jobs 8 <same path>` before/after |
| VRAM / RAM | `F9` rows + `heap_events` + the startup report's commit headroom |
| Picture | F10 screenshot pair; the hair / glass / interior scenes from the 0.41–0.46 saga |
| GPU validity | Debug Layer + `LARP_D3D12_DRED=1` for anything touching barriers, heaps, submissions |

Cache class per item. Anything touching `crates/larp-shader/`, `shaders/`,
`shader_cache.rs`, `pipeline/` or `descriptor/` is batched into the `Cache: FULL/PARTIAL`
milestone.

## 2. Tier A — small, self-contained, land first

### V-01 · Shader-heap: louder warning, no driver write *(re-scoped by owner)*
We do **not** write the user's NVIDIA driver profile: it needs administrator rights, it
outlives the program, and it stays after the program is gone. That is the user's call.
- **Us, already:** `apps/larp/src/advisor.rs` check 1 detects the default 512 MiB
  `0x001ABC0F` and prints the exact command with the full `larp.exe` path quoted (four
  tests cover the quoting), and `apps/larp/src/nvprofile.rs` (Darner port, 5 tests,
  `-137` classified in `write_failed`) does the write when the user chooses to.
- **The gap this leaves is only surfacing.** Work: (a) raise the advisor line from startup
  log to the first thing the user sees (startup report and the `[advisor]` banner text in
  `docs/troubleshooting-and-crashes.md`), and (b) put it in the paper the build ships with:
  a warnings block in `tools/release.py`'s `BUILD.txt` beside `FORK_DEFAULTS` (that
  function already exists and already prints lines nobody reads twice — the same lesson as
  `docs/releases.md`'s cache labels).
- **Cache:** NONE. **Risk:** none (text). **Effort:** S.
- Their `nvprofile::apply()` at `host.rs:1654` stays documented as the alternative we
  deliberately rejected, so nobody "discovers" it again in six months.

### V-02 · Title thread-priority hook + MMCSS *(their 0.5.1 audio-crackle hotfix)*
- **Them:** `placement.rs:598-655` — hooked `SetThreadPriority` for the title: capped to
  `ABOVE_NORMAL` on ≤12 logical CPUs while **unconditionally** preserving
  `>= THREAD_PRIORITY_TIME_CRITICAL` so the real-time mixer is never clamped;
  `SetProcessPriorityBoost(disable)` refused by default (`LARP_PRIORITY_BOOST`);
  `apu.rs:272-281` / `dsp.rs:152-157` pin Opus decode and FFT reverb `HIGHEST`;
  `audio.rs:408-427` asks `TIME_CRITICAL` + MMCSS `"Pro Audio"` for the XMA thread;
  `host.rs:5819-5890` gives the submit/land threads MMCSS `"Games"` on >12T,
  `ABOVE_NORMAL` on ≤12T, resolved from `avrt.dll` with a drop guard. Their v0.5.0 shipped
  it wrong (the cap clamped the mixer) and 0.5.1 is the correction — read it as the map of
  the failure modes.
- **Us, verified:** no `SetThreadPriority` anywhere in `larp-hle`, no MMCSS, no `avrt`.
  Our `placement.rs:561-570` is exactly the right host: `HleModule { exports: vec![
  hle_export!(SetThreadGroupAffinity), hle_export!(SetThreadAffinityMask), hle_export!(
  CreateThread)] }`, and `registry.rs:56 lookup(dll, name)` is what binds a title import —
  so the port is *one more export* whose body clamps and forwards through
  `host!("kernel32.dll", "SetThreadPriority")`. Our own lowering paths stay as they are
  (`host.rs:1687`, `pipeline/blobs.rs:864`, `pipeline/make.rs:2270`, `dstorage.rs:662`).
- **Do:** derive the ≤12T threshold from our own `placement::cores()` (the same CPU
  topology the affinity code reads) rather than a second `available_parallelism()`; keep the
  cap, the TIME_CRITICAL exemption, and the boost-keep as three separately-named switches.
- **Tests:** clamp table (never clamps ≥ +15, never clamps a lowering, caps +2…+14),
  `off`/`none`/empty parsed through our own switch idiom, read apart from the process
  environment the way `weather::disabled_by` and `tintfix::disabled_by` do.
- **Cache:** NONE. **Risk:** low-med — a wrong policy *is* their 0.5.1 crackle; needs an
  in-game listen, not just tests. **Effort:** M.

### V-03 · Denormal flushing (MXCSR FTZ|DAZ) on title threads
- **Them:** `placement.rs:349-370`, `0x8000 | 0x0040`, on unless `LARP_DENORMALS=keep`.
- **Us, verified:** 0 MXCSR hits. Natural home is the same module as V-02, applied where we
  already bind a thread to a console processor (`placement.rs:341 current_thread`,
  `:406 CreateThread`), and **never** to a render or submit thread.
- **Risk:** med — this changes the title's float behaviour (denormals only, but that
  includes the physics/audio mixers). Opt-in until the A/B says otherwise.
- **Cache:** NONE. **Effort:** S.

### V-04 · Sampler mip bias for upscaled output (`LARP_MIP_BIAS`)
- **Them:** `mip_bias.rs` (389): `auto` = DLSS Programming Guide 3.5
  `NativeBias + log2(render/display) − 1` while an upscaler is active; `auto-soft` = the
  guide's bound (`log2(ratio)`); a number = that offset. Spares comparison, min/max
  reduction, flat-LOD and point samplers; clamps to the D3D12 range; stacks on the title's
  own bias.
- **Us, verified:** the port points are `descriptor.rs:1744 create_sampler` (13-word
  desc) and `:1751 create_sampler_x` (27-word) → `sampler.rs:55 MipLODBias: self.bias`.
  **Hard constraint found in the dry run:** `pipeline/samplers.rs:249 MipLODBias:
  f32::from_bits(w[4])` is the *static sampler* table, and its places are hashed into PSO
  blob names — biasing those would rebuild every pipeline. Title-created samplers only.
  `manual_mip_bias` is a settings key (`larp-game/src/settings.rs:252`); the render/display
  ratio is available where `dlss::dispatch`/`resetting` already reads it.
- **Cache:** NONE if the static table is untouched; PARTIAL the moment it is not.
  **Risk:** low (opt-in). **Effort:** M.

### V-05 · Never drop the title's culling dispatches (`LARP_CULL_FIRST`)
- **Them:** `cullfirst.rs` (112) + `pipeline.rs:112 cull: cullfirst::on() &&
  cullfirst::of_container(stage, bytes)`: depth-pyramid, count-init and `*_BatchCull*`
  hashes are pinned out of the skip and waited for however long they take, because a dropped
  one leaves indirect mesh draws reading **last frame's counts** (trees, grass, props
  flicker). From DILIH's `cullwatch`.
- **Us, verified:** the skip we would have to pin against is real and named:
  `pipeline/make.rs:1324` (`LARP_SKIP_PIPELINES`), `make.rs:2539`
  (`LARP_LEAVE_OUT=<hash>[,...]`), `super::skipped_shader(...)` at `make.rs:1332`, and the
  already-existing "waited for where the watchdog is fed" path in the same file. Program
  name tables live in `larp-game`.
- **Trade to measure:** flicker for hitches — watch `preparing` and stall counts; our
  drawn-pipeline residency (`LARP_KEEP_DRAWN_PIPELINES`) may already cover most of these
  hashes from launch 2 on, which would shrink this to "never skip them on a cold cache".
- **Cache:** NONE. **Risk:** med. **Effort:** S/M.

### V-06 · Streaming-refusal backoff — **live again (the static reason for dropping it was not a reason)**
The dry run found no spin loop in our `cardmem.rs` / `mips.rs` / `texheap.rs` — but that is
not the same as "we do not burn a core here". Two possibilities and they look identical in a
profile of our own threads:
1. our refusal returns to the title and **the title's** thread spins on our wait, so the
   burned core is real and invisible to this grep;
2. our path really waits (`stall`, `Condvar`, the fence) and there is nothing to back off.
**Do:** profile a 6 GB (or `--stream-budget 2000`) drive with `LARP_CARD_TIMES=1` plus a
thread-cold list, find what a saturated streaming budget actually costs us, and take their
backoff mechanism if the answer is a hot thread. If it is not, the item closes on a number
rather than on a grep.
**Effort:** S to answer, S–M to land.

### V-07 · EcoQoS: the execution-speed half
- **Them:** v0.4.2 — process opts out of `PROCESS_POWER_THROTTLING_EXECUTION_SPEED` as well
  as `..._IGNORE_TIMER_RESOLUTION`, and `larp-pipelines-*` workers opt out of
  `THREAD_POWER_THROTTLING_EXECUTION_SPEED`, so Windows 11 EcoQoS stops parking them and
  Alt-Tab stops starving the pipeline build.
- **Us, verified:** `runtime.rs:203-214` already calls `SetProcessInformation(
  ProcessPowerThrottling, …)` with **`ControlMask = IGNORE_TIMER_RESOLUTION` only** — so
  this is literally adding `| PROCESS_POWER_THROTTLING_EXECUTION_SPEED`. The worker half
  lands beside `pipeline/make.rs:2137` (`larp-pipelines-{i}` builder); our priority hold
  already exists (`make.rs:2207 LARP_PIPELINE_HOLD_PRIORITY=normal|below`,
  `set_own_thread_priority`, `boost_maker`), so only the per-thread throttling state is new.
- **Cache:** NONE. **Risk:** low. **Effort:** S. **Best first commit on this branch.**

### V-08 · ~~Bounded card wait~~ — **the report half is already ours, and better**
`copystat::card_waited` histograms every submission's card wait into under-2/2-8/8-32/
over-32 ms buckets, attributes them by which lists ran, keeps the longest one, and
`stall::Doing::CardWait` names the wait in the stall report — more than their `report`
mode. The `watchdog` half would replace a wait, which is a pacing change: not taken,
and not needed until a profile shows an unbounded card wait costing a frame.

### The original V-08 note
- **Them:** `host/cardwait.rs` (89): a bounded `WaitForSingleObject` with a report mode.
- **Us, verified:** we measure card waits (`copystat.rs:285 card_waited`,
  `host.rs:11860`, `stall.rs:42 Doing::CardWait`, `LARP_WAIT_SPIN_US` capped at 200 µs) but
  bound none. **Take the `report` shape only** (a named, counted, bounded wait) — replacing a
  wait is a pacing change and the pacer was just reworked upstream (`#5629`, `#5673`).
- **Cache:** NONE. **Risk:** med. **Effort:** S.

### V-09b · the commit-headroom brake — **landed (`5a655bea`, `LARP_PIPELINE_THROTTLE`)**
The part of their `#129` that was not already here: the low-headroom sample now brakes
the workers (they stop taking a compile, counted and said each way) instead of only
warning.

### V-09a · ~~`LARP_PIPELINE_WORKERS`~~ — **already ours, under another name**
The dry run said the explicit worker count was the gap. It is not:
`worker_count()` (`pipeline/make.rs:2040-2058`) already reads `LARP_PRELOAD_THREADS`
(or `LARP_PRELOAD_CPU`) and takes `low`, `medium`, `high`, `max` **or a plain number**,
applied to both the steady and the hold count. Their `LARP_PIPELINE_WORKERS` is the same
dial. Adding a second name for it is the env-var sprawl `AGENTS.md` refuses, so this
closes with nothing to port — the name to use in §1 measurements is `LARP_PRELOAD_THREADS`.

### V-10 · ~~Stall and crash forensics~~ — **already ours, in a sharper form**
`LARP_STALL_S` already defaults to **20 s** (their number), `LARP_STACKS=<s>[,<s>…]`
takes several timeouts and dumps every thread's stack, and `LARP_STACKS_AT_KILL=1`
dumps on the watchdog's first write. Their `0xE06D7363` row has no place in our table:
`KNOWN_ENDS` is keyed by the title's **assert RVAs** with per-site advice (nine entries,
from the UI render-target pool assert at `+0x247AF2D` to the streaming deadlock check),
which says more than an exception code would. Nothing to port.

### The original V-10 note
- **Them:** thread stacks captured at 20 s (before the title's 30 s watchdog),
  `0xC0000005`-watchdog classification, pagefile OOM named as `os error 1455`, `RT-HOST`
  noise off stderr.
- **Us:** `LARP_STACKS_AT_KILL`, `crash.rs`, `trap`, `zip-logs`, `LARP_D3D12_DRED`,
  `aftermath.rs`. Diff the classification tables; take only the rows we lack (1455 and the
  20 s timing), in `crash.rs`/`ziplogs.rs`.
- **Cache:** NONE. **Risk:** low. **Effort:** S.

### V-11 · Display sleep and zombie window
`SetThreadExecutionState` while playing (0 hits ours) and a clean exit when the window
handle dies externally. Land in the window/present path (`dxgi.rs`/`frame.rs`) with the
state released on exit like `LARP_DS_*` releases its triggers.
**Cache:** NONE. **Risk:** low. **Effort:** S.

### V-12 · XMA sequential frame cursor — **CONFIRMED in our tree**
The dry run found the quadratic walk: `larp-formats/src/xma.rs:220 next_frame` starts at
`index * PACKET_BITS + HEADER_BITS + header.first_frame_bit` and steps frame by frame
`while at < start`, so reading frame *n* of a packet re-walks *n* frames. Their
`PacketCursor` (`xma.rs:80`) carries the index across sequential reads.
- **Do:** add the cursor to our decode loop and a test that a 40-frame packet reads in one
  walk, plus the existing fixtures' byte-equality (their two tests came over unchanged in
  their tree, which is the model).
- **Cache:** NONE (audio). **Risk:** low-med (audio artefacts; we have XMA references:
  `LARP_XMA_REFERENCE`, `LARP_XMA_STREAMS`, `LARP_AUDIO_LOCK`). **Effort:** S/M.

### V-13 · Non-uniform heap handles feeding `getDimensions`
- **Them:** `size_view_handle` in `lower.rs`, `heap_index_kinds` in `opt.rs`,
  `fold_uniform_wave_reads` (+ a later bounds-fix commit "walk live blocks and bounds-check
  funcs").
- **Us, verified:** `size_view_handle` exists; `heap_index_kinds` and
  `fold_uniform_wave_reads` do not — i.e. we have no pass that reasons about the two handle
  kinds, so we cannot have their AMD `amdxc64.dll` bug, but we also have no defence if a
  future fold merges them. **Take it as two invariant tests over our current folds** plus
  the bounds-check lesson, not as a new pass.
- **Cache:** PARTIAL/FULL if any emitted DXIL moves. **Risk:** med. **Effort:** M.

## 3. Tier B — the performance architecture; needs the A/B to be believed

### V-14 · `list::thin` — **stage 1 landed (`7c24f380`, `LARP_DEFER_LISTS`)**
Landed as far as it is sound without snapshotting pointer arguments: the stream, the
claim/wait protocol, six workers, the `host_list` settle choke point, five value-only
call families (draw, indexed draw, dispatch, dispatch-x, mesh dispatch), the backlog
refusal, and 6 tests on the protocol. Default off.
**Next stages, in order:** (1) argument snapshots — a viewport array, a barrier array,
an RTV/DSV handle list and a root-32-bit-constant span each get a byte copy appended
to the stream, which is what lets the pointer-taking calls join; (2) `SetPipelineState`
after resolving the title object to its host pipeline at record time (the object itself
could be released before our thread runs the call); (3) `adapt`-style policy on which
lists are worth deferring (a list with three calls is a loss); (4) done: the translate threads run below the title's recorders
(`pipeline::set_own_below_normal`, the helper the pipeline workers already used).

### The original V-14 note
- **Them:** `list/thin.rs` (1677) + `thin/adapt.rs`: a title list call only appends its
  arguments (and copies of what they point at) to a word stream; our threads replay it onto a
  back list the title never sees, starting while the title records (every `CHUNK` words),
  many lists at once, with batch stealing and priority promotion of `thin::submitted`; the
  submission waits for its lists. Their profile: 6 recorder threads ~55 % busy, 72 % inside
  larp+driver, submitter 66 % waiting on the phase. Their docs contradict themselves on the
  default (`thin.rs:1` "…`LARP_DEFER_LISTS=1`" vs `:77` "Default ON … +6.8 % city FPS").
- **Us, measured for scope:** `crates/larp-gpu/src/list.rs` is 3265 lines with **73
  `extern "system" fn` list methods**, and its header records the decision this reverses:
  *"Each list records onto a host command list as its methods are called (decision 0007)"*.
  So this is not a file port: it is 73 call sites + the decision record + `crate::queue`.
- **Stage it:** (1) recorder/word-stream model with tests, no call sites; (2) one method
  behind `LARP_DEFER_LISTS=0`; (3) the methods in draw order, batch by batch; (4) `auto`
  policy from `adapt.rs`; (5) stealing/promotion last, because it interacts with the pacer
  upstream just rewrote (`#5629`, `#5673` serialize GRAPHICS submissions and Present across
  the pacer and submit threads — that is the code this must respect, in this branch, after
  the merge already in `main`).
- **Cache:** NONE on its own. **Risk:** high (ordering, descriptor lifetimes, device
  removal). **Effort:** XL. **Oracle value:** this is the item worth the weekend; if it does
  not show on our machine, the "+27 %" is their CPU topology, not ours.

### V-15 · `host::sendprep` — split a submission at dependency-closed boundaries
- **Them:** 756 lns, `LARP_SEND_AS_PREPARED` live by default, `_PARTS`, `_MIN_WEIGHT`,
  zero-alloc `quick_weight`; cuts keep unknown title writes and setup syncs in group 0,
  later preparations may not read what an earlier one reads nor consume an earlier group's
  flights, duplicate title lists share the original batch.
- **Us, verified:** the "late flight path" they lean on exists here — `host.rs:5654 struct
  Flight`, `:6005 Run(Flight)`, `:5195` *"the thread goes on to the next one while the card
  runs"*, plus `flights_write` (`:6228`) for the write-dependence question and
  `sends_signal`/compute-flight ordering (`:5868`, `:9448`, `:9502`). Those are the
  predicates a cut has to prove, and they are already named.
- **Order:** strictly after V-14; DRED + Debug Layer from the first build.
- **Cache:** NONE. **Risk:** high. **Effort:** L.

### V-16 · Fed-heap sharding
- **Them:** 8 shards, `SHARD_SCRATCH_CAP` 1 MiB, and a **global `SEQ` on each buffered small
  write so cross-shard coalescing keeps exact last-writer-wins order**
  (`heapfeed.rs:238-304`), plus `LARP_HEAP_GAP` / `LARP_HEAP_SCATTER` (2 KB/1 MB gap
  coalescing) and `coalesce_sends` excluding `execute_own`.
- **Us, verified:** `heapfeed.rs` runs on `Mutex`/`Condvar` (single lock) **and** already has
  our in-place GPU-upload-heap feed (`IN_PLACE` counters at `heapfeed.rs:271`, `9b723de6`,
  with `older_meet` generation bookkeeping) **plus** upstream `#936` write coalescing. Where
  the in-place path is open, the copies disappear and sharding buys nothing — so measure the
  case where it is *closed* (no `GPUUploadHeapSupported`, small BAR, `LARP_FED_IN_PLACE=0`).
- **Gate:** no shard lands unless a test proves last-writer-wins across shards *and* against
  `older_meet`. **Cache:** NONE. **Risk:** med-high. **Effort:** L.

### V-17 · `shadow::cold_skip` — **what the mechanism actually is here, and what landed instead**
The dry run of this one changed the item. Their cold_skip skips a *dense per-page
walk* of the refresh range. Our journal does not do that walk: `written` is a sparse
`BTreeMap<page, asking>` (`watch.rs:34`), `writes_into` returns only the pages with a
note, and `ask_once` already coalesces one kernel ask per submission
(`watch.rs:274`) — which is the memo their chunk marks are for. Porting the marks
would be a second memo over a walk we do not have.

What we *were* doing wrong, and now fixed (`8bde9a88`), is in the same instruction:
the answer buffer was reserved at one entry per 4 KiB while the kernel answers one
per allocation granularity — 16× the room, two megabytes resized and zeroed per
64 MiB ask, and `found` never shrinks. The step is now remembered from the API's own
report and the ask is sized by it, with one wide retry as the whole safety.

**Remaining gate, on numbers we already collect:** if a diagnostics drive shows
`C::WatchUs` dominating `C::Checked`/`C::Unchanged` even at the right size, then
there is a per-page cost to skip after all and the chunk marks come back as their own
item with that profile attached. Until then the marks stay unported — not dismissed,
waiting on the run.
(Their 391 lns: per journal shard a monotonic mark per 2 MiB chunk, and a copy
remembers the mark from the last walk that found the chunk wholly fresh. Our
`copy_stale` (`shadow.rs:3242`) and `copy_stale_pieces` (`:3146`) walk
`for page in first..=last` over the *asked* range against that sparse list, so the
skippable work is bounded by what was asked, not by the copy — see the item above.
Their `LARP_DIRTY_4K` mask memo is the same problem from the other end: pick one, and
only after the profile.)

### V-18 · `descriptor::setnames` — the *temporary* half of a table we already keep
- **Them:** 229 lns: a lock-free ring of placed-view records, slot + epoch, a slot reusable
  after 300 idle frames, a reader suspended across a recycle caught by re-checking the epoch,
  and one reserved shape number (`FRAMED_SHAPE = SHAPES - 1`) marking a record named by the
  ring (`LARP_VIEW_SHAPES`).
- **Us, found in the dry run:** the *permanent* half is already ours. `descriptor.rs:539-569`
  is "view of placed memory: its address and the number of its shape", with "the shapes by
  number, in pages made as the numbers reach them… a record's shape is read with no lock".
  Their file imports `super::{KIND_SHIFT, PLACED, PLACED_ADDRESS_BITS, View}`, which is this
  tree's vocabulary, so the ring would bolt onto the table we have rather than replace it.
  Which is also why it is not a drop-in: it is a second lifetime policy (idle-frame reuse,
  epoch recycling) over the same records, and a record that resolves to a stale slot is a
  wrong resource bound to a draw — the exact class `#5538`/`#5561` were about.
- **Gate, not a guess:** land it only behind a profile that shows placed-view *creation*
  (not resolution — resolution is already lock-free here) costing real frame time: the
  counters to read are the descriptor make path's own (`descriptor/host.rs`, `make_from`)
  and `C::RecordCalls`/`C::RecordNs`. If making the views is not on the frame's critical
  path, the ring buys an epoch bug and nothing else.
- **Cache:** PARTIAL/FULL (placed-view shapes feed blob naming). **Risk:** med-high.
  **Effort:** M.

### V-19 · Lock-free / zero-syscall sweeps
- **Them:** lock-free `HostHeap::make_from`, `resource::hosted`, `WAITING_LEN`,
  `DONE_WAITERS`, zero-clone `rt::live`, zero-syscall `rt::read`, `bvh::arena_entry`,
  `used_pipeline`, `stage::quick`, early tex-ahead, O(log N) drivercache VAS scan, LRU
  `shape_number`.
- **Us, mapped:** the same functions exist to be made lock-free —
  `descriptor/host.rs:1682 make_from`, `resource.rs:1757 hosted`,
  `barriers.rs:1250 submitted` / `dlssfg.rs:1001 submitted`, and our `WAITING` condvar at
  `dlssfg.rs:1464` (their `DONE_WAITERS` analogue). We already have the `WaitOnAddress`
  fence-wait with the 25 ms timeout (`#5602`), `LARP_WAIT_SPIN_US`, thread-affine reset
  allocators (`#5573`), and our own `drivercache.rs` (Nikz port, 313 lns, `is_driver_cache`
  narrowed, `K32QueryWorkingSetEx` test — **keep ours; theirs has 0 tests**).
- **Rule:** one micro-port per commit, only where ours demonstrably still does the walk
  theirs removed, each with its own counter. **Cache:** NONE. **Risk:** med. **Effort:** M.

### V-20 · SIMD and texture work
- **Take:** `LARP_ARENA_KEEP` (256 MB arena page retention across submissions) — no
  counterpart here, cheap to test.
- **Do not** take their multi-threaded row-band detile without a measurement: our volume
  layout is *ahead* (`73cf63d8` beat both v1.2.0 and v1.2.2 on every detile case, e.g.
  256×256×64 e1 2866 → 472 µs) and `Layout::offset` is pinned over 834 242 addresses.
  `LARP_TEX_BLOCK_MB` is a knob, not a win.
- **Cache:** NONE. **Risk:** med. **Effort:** S–M.

### V-21 · ~~Async compute~~ — **already ours; one log line left**
`queues.rs` says it outright: the title's one graphics and four compute queues run on
two host queues, graphics on `GRAPHICS` and its compute queues on `COMPUTE`, with the
cross-queue fences, the `sends_signal`/compute-flight ordering, the "non-RT compute still
overlaps freely" rule and per-queue ms in the frame line. The capability their changelog
advertises is not a gap. What remains is one question to answer from a log, not a port:
whether the title's `async_compute_enabled` (`settings.rs:594`, `subrender.rs:185`) is
actually set in a run, since a title that never marks work async will not fill that queue
no matter how many host queues exist.

### The original V-21 note
We do create a second queue (`host.rs:3202`, `:3243 queues: [queue, compute]`, the
cross-queue fences at `:5305`/`:5868`/`:9448`/`:9502`, the overlap rule at `:5900`, per-queue
timings at `:2246-2257`) — and I have **no evidence that our GPU time is balanced across
them.** They ship a default-on async compute as part of the city CPU pack, so the burden of
proof is ours: read the two queue times off `LARP_CARD_TIMES` on the same drive and see
whether the compute queue is idle while the graphics queue is the frame.
**Do:** (a) instrument what reaches `compute` today (whose lists, what fraction of a frame's
work); (b) if the title's compute is not there, route it — `async_compute_enabled`
(`larp-game/src/settings.rs:594`) and `subrender.rs:185 async_compute: Site` are the switches
in the title, and the layer's list→queue choice is the port site;
(c) `LARP_ASYNC_COMPUTE` on this branch, off-switch in `launch.ps1`.
**Risk:** high (cross-queue barriers, device removal). **Effort:** M–L. **Oracle value:**
high — this and V-14/V-15 are where a CPU-bound city frame is actually won.

### V-22 · VRAM placement and residency — **live again, both halves**
The legality point stands (ours calls `SetResidencyPriority` on committed resources and heaps
only — `residency.rs:24`, sites at `dlssfg.rs:861`, `heaps.rs:260`, five in `host.rs`,
`mvfg.rs:293`, test at `:329`), so there is no crash to copy. **That says nothing about
whether our priority choices are the fast ones.** Their "8 GB VRAM shield" is a placement
*policy*: cold-residency tuning that keeps the card from swapping what the frame reads.
**Do:**
1. take `cardmem/placeline.rs` (152, `LARP_PLACE_MOVE`) — revisits large read-only shadows
   that fell back to system memory on a 64 MiB/frame budget; no counterpart here, and
   a shadow that lives in system memory is a bus trip per read;
2. A/B our `residency.rs` tiers against theirs on an 8 GB card with
   `--stream-budget 2000`: same drive, read `heap_events`, the F9 VRAM rows and the stall
   count, and keep the policy that drives fewer page-ins. `LARP_RESIDENCY_PRIORITY=0` is
   already the knob for the bottom of the range;
3. if we lose, the fix is their tier assignment, not our call sites.
**Cache:** NONE. **Risk:** med (moving resources costs time too). **Effort:** M.

### V-23 · NVIDIA driver shader-compiler throttling
- **Them:** `LARP_THROTTLE_NV_COMPILER`, `LARP_NV_COMPILER_PRIO`, and **ToolHelp32
  enumeration of the driver's "D3D Background Thread"** workers so they can be deprioritised;
  one of their commits says this removed a 3.9 s stall.
- **Us, verified:** `throttle` appears nowhere in `larp-gpu`; ToolHelp32 is unused. It is
  Windows/NVIDIA-only by nature — precisely this fork's lane — and it pairs with the
  `drivercache.rs` DXCache working-set trim we already run.
- **Land:** beside `pipeline/make.rs`'s worker control (same place V-07 and V-09 land), fail
  soft when the enumeration names nothing, and never touch a thread we cannot name.
- **Cache:** NONE. **Risk:** med. **Effort:** M.

### V-24 · Build configuration A/B
`Cargo.toml` today: `lto = "thin"`, no `codegen-units`, `debug = "line-tables-only"`, plus
`[profile.diag]`/`[profile.tracy]`; `.cargo/config.toml` carries only the Tracy client env.
Test `lto = "fat"` + `codegen-units = 1` behind a profile, same binary shape, measured with
§1. **Not** `x86-64-v3` as a default: we ship one binary to everyone and it faults CPUs
without AVX2 — if it ever comes in, it comes in as a separate artifact with its own name.
**Cache:** NONE (no translator input), but every user's binary changes. **Effort:** S (the
measurement is the work).

### V-25 · Comment-insensitive translator source hash
- **Them:** `shader_cache.rs:70-71` feeds each translator source to the hash with comments
  and inconsequential whitespace stripped, **so a comment-only edit never invalidates the
  translation cache**.
- **Us, verified single insertion point:** `crates/larp-gpu/src/shader_cache.rs:60-64`
  `for source in larp_shader::sources() … chain([include_str!("shader_cache.rs")]) {
  hash.update(len); hash.update(bytes) }`, with `sources()` being `include_str!` of every
  translator file (`larp-shader/src/lib.rs:68`). Directly reduces the churn `AGENTS.md` and
  `docs/releases.md` are written around — most of our "Cache: PARTIAL" rows are comment and
  doc edits.
- **The trap, and it is the whole item:** a strip that cuts inside a string, byte or raw
  literal (`"http://…"`, a path, an embedded HLSL template) makes **different sources hash
  equal** — stale DXIL served silently, which is the worst failure this repo can have.
  Required: a literal-aware scanner (line, block, nested block, `///` doc comments, `"…"`,
  `b"…"`, `r#"…"#`), a property test that two sources differing **only inside a literal**
  still hash differently, a test that a code change always changes the key, and one final
  FULL invalidation declared in the release notes.
- **Cache:** FULL once. **Risk:** med (with tests, low). **Effort:** M.

### V-26 · DLSS INT8 and the MFG interlock
- **Them:** `LARP_DLSS_INT8` / `LARP_DLSS_INT8_FG` through the Streamline proxy, and the
  recorded fact at `streamline.rs:411`: **MFG Unlocker and DLSS INT8 crash together; they
  refuse to load both.**
- **Us:** 0 INT8 hits; `mfg.rs` + `LARP_MFG_UNLOCKER_DLL`/`LARP_MFG_UNLOCKER`
  (`apps/larp/src/mods.rs` loads it), `slfg/`, `LARP_SLFG_*`, `LARP_STREAMLINE_VERIFY`.
- **Take now:** the interlock — a guard so our MFG loader refuses to run alongside an INT8
  proxy, with a line saying which one won. **Defer:** INT8 itself (needs NVIDIA runtimes we
  cannot ship; only ever a download step with a pinned SHA-256).
- **Cache:** NONE. **Risk:** low for the guard. **Effort:** S (guard) / M (INT8).

## 4. Out of scope — not considered as items (owner's call)

Product/look items (RCAS-vs-NIS sharpening, their second RR path, borderless letterboxing
mechanics, DLAA/Ultra Quality parity, population sliders, `mouselook`/`native_actions`,
VI-Ultrawide, PC Setup, prompt switching, 20 FPS cap / tearing toggles) and the declined list
(XeSS/XeFG, their `streamline.rs`, `rr.rs`, `drivercache.rs`, the Tauri launcher, vendored
`libdeflate`/`libopus`, `narrow_raw_loads`, and the 93-switch sprawl) are **excluded from
this branch**. If one is wanted later it comes in as its own issue, not as a side effect of a
perf branch.

Two facts from that material stay on the record because they are evidence, not features:
1. They **reversed** the automatic disabling of the title's shadow/reflection denoisers under
   Ray Reconstruction after measuring −16 % … −34 % in reflective scenes plus red car-window
   blotches. That corroborates this fork keeping `LARP_DLSS_RR_SHADOW_DENOISER` and
   `LARP_DLSS_RR_SKIP_HOLEFILL` opt-in (`c0e54812`): add their numbers to the note in
   `dlssrr.rs`, change nothing.
2. Their RTX 50 white-cutscene "fix" repairs `narrow_raw_loads`, which does not exist here.
   Before anyone ever adds a wide-load narrowing pass, the invariant goes into
   `shaders/replace/README.md`'s rules list: *a load is never moved forward to its first used
   component* — `LuminanceMinMaxDownsampleInitCS` (`5e436c09d90ed218`) reads its luminance
   floor as the third float of a three-float load at cb +64.

## 5. Order on this branch

| Step | Items | Why here |
| --- | --- | --- |
| 1 | **V-07** (V-09 turned out to be `LARP_PRELOAD_THREADS`, already ours) | the two-line EcoQoS change; it makes everything after measurable |
| 2 | **V-02**, V-03, V-12 | the audio/stutter block (our biggest user-facing gap, all with zero translator risk) |
| 3 | V-01, V-10, V-11 (half landed: the awake claim) | text and small diagnostics, no risk |
| 4 | V-05, V-04, V-20 (`ARENA_KEEP`), V-26 (guard) | isolated, switch-off-able, each with its own number |
| 5 | **V-17**, then V-18 | the shadow-journal and descriptor pair, on one profile |
| 6 | V-23, V-24 | compiler throttling and build A/B |
| 7 | **V-14** → V-15 → V-16 | the deferred-list machinery, staged, after the pacer merge |
| 8 | **V-21**, **V-22**, V-06 | the three measurement packages: queue balance, residency policy, budget-saturation cost — each answered with a profile, then landed or closed on the number |

Standing rule for this branch, learned the hard way in revision 2: **no item is closed by
reading our own code.** A grep that finds our version of their mechanism tells us where the
port lands, not whether ours is faster. An item closes only on a measurement off this branch
against `main`, or on a profile that shows the cost is not there.

One commit per item, one independent switch per item, so a bisect on this branch attributes a
frame or a picture to a single change. An item that cannot name the number it moved stays
behind its switch, off by default, and is reported as unproven rather than dropped.
