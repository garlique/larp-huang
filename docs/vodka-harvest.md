# VODKA harvest plan (`dev/vodka-harvest` vs `main`)

Source under review: <https://github.com/skuza-oss/vodka> at `f57e5a4` (v0.5.1, 2026-12-10),
134 commits, git root `ce75e9b "base: upstream cnf src_3 (67a25de)"`.

This branch exists so that `main` (known-good, measured) can be driven against
`dev/vodka-harvest` and judged by eye and by frame. Every item below is therefore
**switch-isolated**: nothing lands without an off switch, and each item says which
one, so a bad one is turned off in `launch.ps1` without a rebuild and without
touching the others.

## 0. Method, and what it says about their numbers

- No shared commits with either `larpcity/larp` or this fork: all comparison was
  tree-to-tree. Their root is the CNF stock import, like ours (`85b5b41`, `1c2a608`).
- They are **behind upstream and behind us**: `older_meet` and `maps_card_memory`
  (our fed-heap-in-place `9b723de6`) do not exist in their tree; against ours their
  `audio.rs` is −2007, `apu.rs` −1049, `dstorage.rs` −843 lines, i.e. months of the
  upstream shadow/streamed/wcheap/audio hardening (`#5538`, `#5561`, `#5591`, `#5534`)
  is not in their tree. **A tree merge would be a regression machine. Only surgical
  ports, one PR each.**
- They are Windows-only by construction: `is_amd` appears in **0** of their files
  (ours: 3), and their Wine/vkd3d/Proton surface is smaller than ours. Any port that
  touches a shared path keeps the existing `is_amd()` / `on_wine()` gates; we do not
  break `amd-test` / `linux-test`, but that is no longer a reason to skip an item.
- Their benchmark baselines are their own previous build and `cnf v2`, on RTX 3070 +
  6C/12T in the city — the scenario their deferred-list rewrite (`list/thin.rs`)
  helps most. `#3758` (CFG simplification), `#4434` (cold-compile dedup),
  `#2811` (`USER_ZERO`), `#3033`, `#3951`, `#3135`, the DualSense set
  (`#840`/`#1380`/`#1525`/`#1672`) are **upstream PRs we already ship**, so they are
  not evidence for those bullets. The RTX 50 white-cutscene "fix" repairs
  `narrow_raw_loads`, an optimization pass that **does not exist in our tree at all**
  (`0` hits ours, `opt.rs:5889` theirs).
- Verified as genuinely theirs (absent from ours *and* upstream): `PacketCursor`,
  `heap_index_kinds`, `fold_uniform_wave_reads`, `fold_simple_diamonds`,
  `coalesce_sends`, `DONE_WAITERS`, MXCSR FTZ/DAZ, pager `backoff`, `list::thin`,
  `sendprep`, `placeline`, `cullfirst`, `cold_skip`, `setnames`, `renderopt`,
  `mip_bias`, `xess`/`xefg`, `population`, `mouselook`, `native_actions`.

## 1. Measurement protocol (what a "win" means here)

Per item, before it can be called a keep, record on the same machine, same route, same
`settings.ini`, warm cache except where the item is about cold start:

| What | How |
| --- | --- |
| CPU frame prep / `preparing` | `LARP_CARD_TIMES=1` lines, and `tools/queue-report/queue_timing.py` |
| Frame time p99 and 1 % low | `tools/frame-report/frame_report.py` over a fixed 120 s drive, and `tools/measure/analyze.py` |
| Hitch behaviour | the same route twice; count stalls from `stall`/`loopreport` lines |
| Cold shader translate wall time | `larp translate --jobs 8 <same path>` before and after |
| VRAM / RAM | `F9` panel rows + `heap_events`, plus commit headroom from the startup report |
| Picture | the F10 screenshot pair, and the hair/glass/interior scenes from the 0.41–0.46 saga |
| GPU validity | Debug Layer / DRED (`LARP_D3D12_DRED=1`) on any item that changes barriers, heaps or submissions |

Cache class is stated per item; anything touching `crates/larp-shader/`, `shaders/`,
`shader_cache.rs`, `pipeline/` or `descriptor/` is batched into the `Cache: FULL/PARTIAL`
milestone, not pushed as if it were free.

## 2. Tier A — small, self-contained, low regression risk

### V-01 NVIDIA shader heap applied at start, not by hand — **highest value in the whole review**
- **Them:** `crates/larp-gpu/src/nvprofile.rs` (430 lns), called from `host.rs:1654
  crate::nvprofile::apply()` before the host device is made. NVAPI DRS
  (`CreateSession`/`FindApplicationByName`/`GetSetting`/`SetSetting`/`SaveSettings`);
  a hand-made profile is **kept and used**, the bit is OR'd onto the value the profile
  already has, and the database is saved **only when something changed** — every start
  after the first reads and writes nothing. Writes need admin: `-137
  NVAPI_INVALID_USER_PRIVILEGE` is expected outside an elevated prompt, so the same
  steps are also a CLI command that `configure.cmd` runs elevated once. Nothing under
  Wine, nothing on a non-NVIDIA driver. Honest gap they state: whether a write lands in
  the process that made it is unknown, so a write line says the next start has it.
- **Us:** `apps/larp/src/nvprofile.rs` (Darner port, **5 tests**, same `0x001ABC0F`,
  `PROFILE = "Larp (shader heap)"`, `SIZES_MB = [1024, 2048]`, `-137` classified in
  `write_failed`), plus NVAPI plumbing in `crates/larp-gpu/src/nvapi.rs`. We only do it
  when the user runs `larp.exe nv-profile --mb 2048` as Administrator — which is why
  FAQ #5 and #6 are a Profile Inspector ritual and why `0x887A0005` on 8 GB cards is a
  recurring report. Theirs has **0 tests**; ours is the better base.
- **Port:** add a read-mostly `apply()` in `crates/larp-gpu/src/nvprofile.rs` (share the
  setting/DRS code with the CLI rather than copying), call it from `device.rs`/`host.rs`
  before `D3D12CreateDevice`, `LARP_NO_SHADER_HEAP_APPLY=0`-style opt-out named in
  `FORK_DEFAULTS`, INFO line either way, no-op on `on_wine()` and where NVAPI init fails.
- **Tests:** parse/find/merge over a fake profile store (keep-a-hand-made-value,
  OR-onto-existing, no-write-when-already-set, `-137` returns "needs admin" not panic).
- **Cache:** NONE. **Risk:** low (a driver-settings write; must never clobber). **Effort:** S/M.

### V-02 Title thread priority policy + MMCSS (their 0.5.1 audio-crackle hotfix)
- **Them:** `placement.rs:598-655` — `SetThreadPriority` is **hooked for the title**:
  requests are capped to `ABOVE_NORMAL` on ≤12 logical CPUs (MiniXS `#501`) *while
  unconditionally preserving `>= THREAD_PRIORITY_TIME_CRITICAL`* so the title's real-time
  mixer is never clamped; `SetProcessPriorityBoost(disable)` is refused by default
  (`LARP_PRIORITY_BOOST`); `apu.rs:272-281` and `dsp.rs:152-157` pin Opus decode and FFT
  convolution reverb at `HIGHEST`; `audio.rs:408-427` asks `TIME_CRITICAL` + MMCSS
  `"Pro Audio"` for the XMA thread; `host.rs:5819-5890` gives `larp-relay`/`larp-land`
  MMCSS `"Games"` on >12T and `ABOVE_NORMAL` on ≤12T, resolved out of `avrt.dll` with a
  drop guard. Their own v0.5.0 shipped the wrong version of this (cap clamped the mixer)
  and the hotfix is the correction — read it as a map of the failure modes.
- **Us:** **no `SetThreadPriority` hook anywhere and no MMCSS anywhere** (0 hits for
  `TIME_CRITICAL`/`HIGHEST`/`avrt`/`MMCSS`). We only lower our own threads
  (`host.rs:1687`, `pipeline/blobs.rs:864`, `pipeline/make.rs:2270` NORMAL/BELOW_NORMAL,
  `dstorage.rs:662`, `audio.rs:1340` `LARP_XMA_PRIORITY`).
- **Port:** the hook goes in `crates/larp-hle/src/modules/placement.rs` (affinity side
  already lives there) and needs the import-registry entry; MMCSS helpers next to
  `larp-gpu/src/host.rs`'s thread helpers; re-derive the ≤12T threshold from our own
  `placement::cores()` rather than `available_parallelism()` so it reads the same CPU
  topology twice. One switch per behaviour, named in the docs.
- **Tests:** clamp table (cap applies to +2..+14, never to `TIME_CRITICAL`, never to a
  lowering), `off`/`none` handling, boost-keep parsing — all read-apart-from-environment
  in our `switch` idiom (`larp-core/src/switch.rs`), like `weather::disabled_by` does.
- **Cache:** NONE. **Risk:** low-med (a wrong policy is exactly their 0.5.1 audio
  crackle — this needs an in-game listen, not just tests). **Effort:** M.

### V-03 Denormal flushing (FTZ|DAZ) on title threads
- **Them:** `placement.rs:349-370`, `MXCSR 0x8000|0x0040`, on unless `LARP_DENORMALS=keep`.
- **Us:** 0 hits. Our audio path (`audio_mix_unlock`, `spatial_audio_init` in
  `apps/larp/src/run.rs:260-261`) is the natural neighbour.
- **Port:** set on the threads we place for the title, log once. Careful: this is a
  *numerical* change to the title's float work — keep it opt-out-able and never apply it
  to the render threads.
- **Cache:** NONE. **Risk:** med (physics/animation determinism). **Effort:** S.

### V-04 Sampler mip bias for upscaled output (`LARP_MIP_BIAS`)
- **Them:** `mip_bias.rs` (389 lns): `auto` = NVIDIA DLSS Programming Guide 3.5
  `NativeBias + log2(render/display) − 1`, applied to samplers made through
  `CreateSampler`/`CreateSamplerX`, only while an upscaler is active; `auto-soft` = the
  guide's bound (`log2(ratio)`); a plain number = that offset. Correctly spares
  comparison, min/max-reduction, flat-LOD and point samplers, clamps the sum to the
  D3D12 range, and stacks on the title's own `manual_mip_bias`.
- **Us:** `manual_mip_bias` is only a settings key (`larp-game/src/settings.rs:252`);
  nothing touches `MipLODBias` for the upscaler ratio. Opt-in, so no default risk, and it
  is a `goal:visual-accuracy` item (blurry/shimmery detail at Performance scales).
- **Port:** find our `CreateSampler` implementation in `larp-gpu/src/descriptor*`/
  `device` path, add the offset, and reuse `dlss::dispatch`/`resetting` for the ratio
  exactly where they use it; needs a unit test per sampler kind.
- **Cache:** PARTIAL (sampler state feeds static-sampler/PSO blob naming — verify before
  claiming otherwise). **Risk:** low (opt-in). **Effort:** M.

### V-05 Never drop the title's culling dispatches (`LARP_CULL_FIRST`)
- **Them:** `cullfirst.rs` (112 lns) + `pipeline.rs:112 cull: crate::cullfirst::on() &&
  crate::cullfirst::of_container(stage, bytes)`: the depth-pyramid, count-init and
  `*_BatchCull*` program hashes are pinned out of `LARP_SKIP_PIPELINES` and waited for
  however long they take, because a dropped one leaves indirect mesh draws reading **last
  frame's counts** — trees, grass and props flicker in and out. Ported from DILIH's
  `cullwatch`.
- **Us:** nothing equivalent; we have `LARP_PIPELINE_WAIT_MS`, `LARP_KEEP_DRAWN_PIPELINES`
  (drawn-pipeline residency) and `LARP_LAZY_PIPELINES`-adjacent skipping.
- **Port:** the hash/name list into `larp-game` (where program-name tables live), the
  "never skip, always wait" flag into `pipeline::make` alongside the existing
  watchdog-fed wait path. This is the item most likely to trade flicker for a hitch —
  measure `preparing` and stall counts.
- **Cache:** NONE (no translator change). **Risk:** med (hitches). **Effort:** S/M.

### V-06 Streaming-refusal backoff
- **Them:** the pager stops re-asking in a tight loop when the VRAM budget is full
  (claimed to free a whole core in the city on 8 GB).
- **Us:** `backoff` appears nowhere; `cardmem.rs` drives streaming pressure (upstream
  `#5690` is still open upstream for the every-frame case). Worth a read of our
  refusal path for a spin.
- **Port:** a capped exponential/`WaitOnAddress` backoff in the refusal branch, plus a
  counter so the effect is visible rather than believed.
- **Cache:** NONE. **Risk:** low. **Effort:** S.

### V-07 EcoQoS: keep Windows from putting our work in the slow lane
- **Them:** v0.4.2 `runtime.rs` + `pipeline/make.rs` — the process opts out of
  `PROCESS_POWER_THROTTLING_EXECUTION_SPEED` as well as `..._IGNORE_TIMER_RESOLUTION`,
  and `larp-pipelines-*` workers opt out of `THREAD_POWER_THROTTLING_EXECUTION_SPEED` and
  hold `NORMAL` during bulk compile/loading (`HOLD`, `AT_PHASES`), dropping to
  `BELOW_NORMAL` once gameplay starts, so Alt-Tab stops starving pipeline builds.
- **Us:** `runtime.rs:203-209` handles **only** `IGNORE_TIMER_RESOLUTION`; our worker
  priority exists (`make.rs:2270 set_own_thread_priority`, `boost_maker`) but no
  per-thread throttling state.
- **Port:** extend the existing `SetProcessInformation` call, add the thread-state call
  beside `set_own_thread_priority`, drive the switch-off from where we already know the
  phase changed.
- **Cache:** NONE. **Risk:** low. **Effort:** S.

### V-08 Bounded card wait (`LARP_CARD_WAIT=off|report|watchdog`)
- **Them:** `host/cardwait.rs` (89 lns) — a bounded wait with a report mode and a
  watchdog mode around `WaitForSingleObject` on the card.
- **Us:** we *observe* card waits (`copystat::card_waited`, `stall::Doing::CardWait`,
  `LARP_WAIT_SPIN_US` capped at 200 µs) but never bound one.
- **Port:** keep ours; adopt only the `report` mode idea (a named, bounded wait with a
  count) rather than a new wait path — least chance of a pacing change.
- **Cache:** NONE. **Risk:** med if it changes a wait. **Effort:** S.

### V-09 Pipeline-worker count from commit headroom (`LARP_PIPELINE_WORKERS`)
- **Them:** `#129` — bulk compile workers are throttled automatically when Windows
  commit headroom runs low, with an explicit override.
- **Us:** we have the automatic 4 GiB headroom guard (FAQ #1) and
  `LARP_HOST_RAM_FLOOR_MB`, `LARP_PIPELINE_BLOBS_MEMORY_MB`; the **explicit worker count**
  is what's missing. Cheap A/B lever for 16 GB machines.
- **Cache:** NONE. **Risk:** low. **Effort:** S.

### V-10 Stall and crash forensics
- **Them:** thread-stack capture at 20 s (before the title's 30 s watchdog kills us),
  `0xC0000005` watchdog-exit classification, pagefile-OOM (`os error 1455`) named as
  itself, `RT-HOST` noise off stderr.
- **Us:** `LARP_STACKS_AT_KILL`, `apps/larp/src/trap.rs`, `zip-logs`, DRED
  (`LARP_D3D12_DRED`), `startup_report`, `advisor`. Compare the classification tables and
  take only the rows we lack (1455, the 20 s capture timing).
- **Cache:** NONE. **Risk:** low. **Effort:** S.

### V-11 Display sleep and zombie window
- **Them:** `SetThreadExecutionState` while playing; exit cleanly when the game window
  handle is destroyed externally (`#96`, `#121`).
- **Us:** 0 hits for `SetThreadExecutionState`. Both are small; the second matters for our
  F10/launcher UX reports. **Cache:** NONE. **Risk:** low. **Effort:** S.

### V-12 XMA sequential frame cursor
- **Them:** `larp-formats/src/xma.rs:80 PacketCursor` carries the within-packet frame
  index across sequential reads (their claim: O(N²) → O(1)); ported from upstream `#3828`.
- **Us:** `xma.rs:223` computes `at` from `first_frame_bit` per read. **Verify whether our
  decode of a packet walk is actually quadratic** before touching it; we have
  `LARP_XMA_PRIORITY`/`LARP_XMA_STREAMS`/`LARP_AUDIO_LOCK` and upstream `#515` decoupling.
- **Cache:** NONE (audio). **Risk:** low-med (audio artefacts; we have XMA fixtures).
- **Effort:** S/M.

### V-13 Non-uniform heap handles feeding `getDimensions`
- **Them:** `size_view_handle` in `lower.rs`, `heap_index_kinds` in `opt.rs`,
  `fold_uniform_wave_reads` (their `#1723` AMD `amdxc64.dll` crash fix, later bounds-fixed
  by `walk live blocks and bounds-check funcs`).
- **Us:** `size_view_handle` exists (1 file); `heap_index_kinds` and
  `fold_uniform_wave_reads` do **not**. This is an AMD-crash motivation, but keeping
  uniform and non-uniform descriptor-handle kinds apart is a correctness property that
  also protects the NVIDIA path — check whether our fold can already merge the two kinds.
- **Cache:** FULL/PARTIAL (translator). **Risk:** med. **Effort:** M. Take the two
  bounds-check fixes as tests regardless.

## 3. Tier B — the performance architecture; real work, needs the A/B

### V-14 `list::thin` — deferred, thread-translated command lists
- **Them:** `list/thin.rs` (1677 lns) + `list/thin/adapt.rs`: a title list call only
  appends its arguments (and copies of what they point at) to a word stream; our threads
  replay the stream onto a back list the title never sees, starting while the title is
  still recording (every `CHUNK` words), many lists at a time, with **batch stealing and
  priority promotion** of `thin::submitted`, and the submission waits for its lists
  (`crate::queue` takes our lists in their place). Their profile (12/07, 6 recorder
  threads ~55 % busy, 72 % inside larp+driver, submitter 66 % waiting on the phase) is the
  argument, and it is the actual source of the "+27 % city" claim — their own docs
  contradict themselves on the default (`thin.rs:1` says `LARP_DEFER_LISTS=1`,
  `thin.rs:77` says "Default ON … +6.8 % city FPS").
- **Us:** `larp-gpu/src/list.rs` + `list/wait_tests.rs`; recording is synchronous on the
  title's thread. This is the largest structural difference between the trees.
- **Port:** not a copy — a staged port. (1) the recorder/word-stream data model with
  tests only, no call sites; (2) one list kind behind `LARP_DEFER_LISTS=0`; (3) `auto`
  policy from `adapt.rs`; (4) stealing/promotion last, since it interacts with the
  frame-gen pacer that upstream just reworked (`#5629`, `#5673` — serialized GRAPHICS
  submissions and Present across pacer and submit threads, which is exactly the code this
  would have to respect).
- **Gate:** must land *after* the `dlssfg` pacer merge in this branch, and re-checked
  against `fence.rs`/`queue.rs` ordering. **Cache:** NONE by itself (no translator).
- **Risk:** high (ordering, descriptor lifetimes, device removal). **Effort:** XL.
- **Oracle note:** this is the item worth a whole weekend of A/B; if it does not show on
  our machine, the "+27 %" story is their CPU topology, not ours.

### V-15 `host::sendprep` — split one submission at dependency-closed boundaries
- **Them:** 756 lns; `LARP_SEND_AS_PREPARED` default live, `_PARTS` (2–3 groups),
  `_MIN_WEIGHT`, zero-alloc `quick_weight`; a cut keeps unknown title writes and setup
  syncs in group 0, later preparations must not read what an earlier one reads nor consume
  an earlier group's flights, duplicate title lists share the original batch.
- **Port order:** after V-14 (it consumes its recording), with DRED + Debug Layer from the
  first build. **Cache:** NONE. **Risk:** high. **Effort:** L.

### V-16 Fed-heap sharding and coalescing
- **Them:** 8 shards with `SHARD_SCRATCH_CAP` 1 MiB and a **global `SEQ` per buffered
  small write so cross-shard coalescing keeps exact last-writer-wins order**
  (`heapfeed.rs:238-304`), `LARP_HEAP_GAP`/`LARP_HEAP_SCATTER` (2 KB/1 MB gap coalescing),
  `coalesce_sends` excluding `execute_own`.
- **Us:** single-lock `heapfeed.rs` **plus** our in-place GPU-upload-heap feed
  (`9b723de6`, `older_meet` generation bookkeeping, `LARP_FED_IN_PLACE`/`LARP_FED_UNLOCKED`)
  **plus** upstream `#936` write coalescing. On a card where our in-place path is open the
  copies disappear anyway, so sharding is only interesting where it is closed — measure
  that case separately (older/consumer cards, small BAR).
- **Do not** let their scratch ordering rules meet our `older_meet` without a test for
  last-writer-wins across both. **Cache:** NONE. **Risk:** med-high (data races on the
  fed heap = wrong geometry). **Effort:** L.

### V-17 Finer dirty granularity (`LARP_DIRTY_4K`)
- **Them:** `watch.rs:112` keeps `(last_ask, prev_ask, mask_4k)` per 64 KiB page from
  `GetWriteWatch` (`shadow.rs:3366` runs refreshes off it, skipping unchanged 2 MiB
  chunks); on by default.
- **Us:** already `GetWriteWatch`-based (`watch.rs:384 ask_kernel`, journal
  `written: BTreeMap<page, asking>`, `ahead`/`ask_once` range memoisation,
  `vmcalls::Vm::Watch*` accounting). Their win is a **memoised 4 KiB mask to avoid the
  syscall**, ours is memoised ranges. Compare before choosing; do not run both.
- **Related, same area, better isolated:** their `shadow/cold_skip.rs` (391 lns) keeps a
  per-2 MiB-chunk monotonic write mark per journal shard and skips a whole chunk in O(1)
  while the mark has not moved — that is the direct answer to the cost our own notes
  measured ("an unwatched copy's whole buffer is what cost some 30 ms a frame, and 14 GB a
  frame"). **Cache:** NONE. **Risk:** med-high (this is the shadow journal upstream just
  hardened in `#5538`/`#5561`/`#5591`). **Effort:** L. **Oracle value:** very high.

### V-18 Descriptor and record layout fast paths
- **Them:** `descriptor/setnames.rs` (229, `LARP_VIEW_SHAPES`: compact record = ring slot
  + epoch, slot reused after 300 idle frames, stale records resolve to no view,
  `LARP_VIEW_SHAPES_FRAMES`, `LARP_VIEW_STRIPES`), `byte_views` SRV cache (~2 500
  SRVs/frame), zero-copy standing descriptor table fast path, `HostList` MRU + dirty mask,
  SoA `Memo16`, `own_table_cache`, `tables_done`, minimal-span `SetRoot32BitConstants`.
- **Us:** a parallel family already exists — `LARP_BYTE_VIEWS`, `LARP_FAST_HEAP_TABLES`,
  `LARP_DESCRIPTOR_STRIPES`, `LARP_OPT_COPY_BATCH`, `LARP_OPT_LIST_REUSE`,
  `LARP_OPT_SKIP_UNTOUCHED_LISTS`, `LARP_ROOT_CONSTANTS_FIRST`, `LARP_OWNERLESS_VIEWS`,
  `LARP_CVV`. So the honest question per item is "is theirs a better version of something
  we already do", not "new capability". Exception: **`setnames`' slot+epoch naming of
  placed per-frame views** has no counterpart in our 8.7 k-line `descriptor/` and is the
  one to evaluate seriously.
- **Cache:** PARTIAL/FULL if a blob key moves. **Risk:** med-high. **Effort:** M–L each.

### V-19 Lock-free / zero-syscall sweeps
- **Them:** lock-free `HostHeap::make_from`, `resource::hosted`, `WAITING_LEN`,
  `DONE_WAITERS` (`#4037`), zero-clone `rt::live`, zero-syscall `rt::read` and
  `bvh::arena_entry`, `WaitOnAddress` fence waits (`#4477`), `used_pipeline` zero-alloc,
  `fast stage::quick`, `tex` early-ahead, O(log N) `drivercache` VAS scan, LRU
  `shape_number`.
- **Us:** we already have the fence-wait detour with the 25 ms `WaitOnAddress` timeout
  (`#5602` merged), `LARP_WAIT_SPIN_US`, thread-affine reset allocators (`#5573`), our own
  `drivercache.rs` (Nikz port, 313 lns, with the narrower `is_driver_cache` reading and a
  `K32QueryWorkingSetEx` test — **keep ours, theirs is GIMZZY's variant with 0 tests**).
- **Take:** the specific micro ports one at a time where our code is visibly doing the
  walk they removed. **Cache:** NONE. **Risk:** med (atomics and ordering). **Effort:** M.

### V-20 SIMD copies and texture work
- **Them:** 128-byte unrolled AVX2 `safecopy`, multi-threaded row-band detile for
  ≥16 MiB textures (≤4 threads), `LARP_TEX_BLOCK_MB`, 2-level O(1) XMA VLC +
  `quant_table()`, `LARP_ARENA_KEEP` (256 MB arena page retention).
- **Us:** upstream `#1436`/`#1716` macro-tile and strip copies, our own volume-layout fix
  (`73cf63d8`, which beat both builds on detile: 256×256×64 e1 2866 → 472 µs), AVX2 BCPack
  rANS lanes (`253004b0`), and `Layout` tests pinning 834 242 addresses. **So check before
  taking anything that touches `larp-formats` — we are ahead there.**
- **`LARP_ARENA_KEEP`** is the interesting new one (page retention across submissions).
- **Cache:** NONE. **Risk:** med. **Effort:** M.

### V-21 Async compute and direct alias copies
- **Them:** `LARP_ASYNC_COMPUTE` on by default in 0.5.0, `LARP_ALIAS_DIRECT` (same-family
  aliased textures copied on the GPU), `LARP_COALESCE_SENDS`.
- **Us:** `async_compute_enabled` is an **Untested settings bool**
  (`larp-game/src/settings.rs:594`) and `subrender.rs:185 async_compute: Site` patches a
  title flag — i.e. we flip the title's switch but do we give it a real second queue and
  the barrier discipline? That is the thing to answer, and it gates V-15's payoff.
- **Cache:** NONE. **Risk:** high (cross-queue barriers, device removal). **Effort:** L.

### V-22 VRAM management for 8 GB cards
- **Them:** "8 GB VRAM shield" — cold-residency tuning plus **removing an illegal
  `SetResidencyPriority` call on placed mip textures** that produced `0x887A0001` at
  Alt-Tab/~85 % VRAM; `cardmem/placeline.rs` (152, `LARP_PLACE_MOVE`: revisit large
  read-only shadows that fell back to system memory, `PER_FRAME` 64 MiB budget).
- **Us:** `residency.rs` (its own header line 25 already notes D3D12 wants committed
  resources, and its test asserts zero `SetResidencyPriority` errors) — **verify our call
  sites never pass a placed resource**; if they do, their fix is a straight crash fix and
  goes to `main` immediately. `placeline` has no counterpart.
- **Cache:** NONE. **Risk:** low-med. **Effort:** S–M.

### V-23 NVIDIA driver shader-compiler throttling
- **Them:** `LARP_THROTTLE_NV_COMPILER` and `LARP_NV_COMPILER_PRIO`
  (`pipeline/make.rs:1564`, `:1746`) plus **ToolHelp32 enumeration of the driver's
  "D3D Background Thread"** workers so they can be deprioritised — one commit says the
  compiler-priority work fixed a 3.9 s stall.
- **Us:** `throttle` appears nowhere in `larp-gpu`. Direct hit on `goal:shader-compile-speed`
  and on warm-up hitches, and Windows/NVIDIA-only by nature, so it's in our lane.
- **Cache:** NONE. **Risk:** med (it touches threads we don't own; must fail soft when
  ToolHelp32 names nothing). **Effort:** M.

### V-24 Build configuration
- **Them:** Fat LTO with `x86-64-v3` codegen, "build ID in the binary" markers,
  `LARP_BUILD` naming, a release script that refuses to package an executable from another
  build (they needed this after v0.4.14 shipped the wrong `vodka.exe`).
- **Us:** `lto = "thin"`, our own `tools/release.py` (writes `BUILD.txt` with both hashes
  and the base commit, `--remap-path-prefix`, refuses a lost `owned_addons`, refuses
  diagnostics-flagged containers). Their build-ID guard idea is already ours in spirit.
- **Take:** A/B `lto = "fat"` + `codegen-units = 1` (+ consider a separate
  `x86-64-v3` profile, **not** the default: it faults machines without AVX2, and our
  releases are one binary for everyone). **Cache:** NONE (no translator input), but the
  binary changes for everyone. **Risk:** low for LTO, high for `-v3` as a default.
- **Effort:** S (measurement is the work).

### V-25 Translator passes and cache-key hygiene
- **Them:** OceanDrive `fold_simple_diamonds` + 4-lane descriptor loads, `meshexact`,
  `interphigh`, `f16native` (`LARP_F16_NATIVE`), `meshcounts`, plus tests
  (`emit/widen_tests.rs`, `tests/scalar_scc.rs`, `tests/shadow_atlas.rs`).
- **Us:** none of these. Every one of them moves `larp_shader::sources()` →
  **`Cache: FULL`** for every user, on an NVIDIA-only origin, with wave64/AMD unexamined.
  They must be individually measured by `larp translate --jobs 8` wall time **and** DXIL
  byte diff, and each must state its wave32/wave64 effect. Parked behind the
  `Cache: FULL` milestone.
- **The one cheap win here:** their `shader_cache.rs:70-71` feeds translator sources into
  the hash **with comments and inconsequential whitespace stripped, so a comment-only edit
  never invalidates a cache**. That directly reduces the churn `AGENTS.md` and
  `docs/releases.md` worry about. **Trap to respect:** a naive `//`/`/* */` strip that also
  cuts inside a string or byte literal (`"http://…"`, paths, shader source templates) makes
  *different* sources hash *equal* — which is silent stale-DXIL reuse, the worst failure
  mode this repo has. If we take it: a real comment/string/raw-string scanner, a property
  test that two sources differing only inside a literal never collide, and a test that any
  code change does change the key. Expect one final FULL invalidation when it lands.
- **Effort:** M for the hashing (with tests), L+ per pass.

### V-26 NVIDIA upscaler extras
- **Them:** DLSS INT8 through the Streamline proxy (`LARP_DLSS_INT8`, `LARP_DLSS_INT8_FG`)
  and the recorded operational fact that **MFG Unlocker and DLSS INT8 crash together**
  (`streamline.rs:411`, they refuse to load both).
- **Us:** 0 `int8` hits; `mfg.rs` + `LARP_MFG_UNLOCKER_DLL` (2×–6× on Ada/Blackwell) and
  `LARP_SLFG_*`, `slfg/`, `LARP_STREAMLINE_VERIFY`.
- **Take:** the *interlock* knowledge now (guard our MFG loader against an INT8 proxy);
  evaluate INT8 as its own item with `scripts/get-runtimes.ps1`-style pinned-download
  provenance, since we cannot ship NGX/Streamline binaries ourselves.
- **Cache:** NONE. **Risk:** med (two runtime DLLs fighting). **Effort:** M.

## 4. Tier C — picture and product decisions

| ID | Their work | Our state | Read |
| --- | --- | --- | --- |
| V-27 | **RCAS/CAS HDR-safe sharpening replacing NIS** (`sharpen.rs`, `LARP_SHARPENER=rcas\|cas`, default 0.2, HDR hue-preserving Reinhard wrapper, live from F10/settings) | we ship NIS (`crates/larp-gpu/src/nis/NIS_Main.hlsl`, `NIS_Scaler.h`) | Their argument (NIS dark halos, shimmering midtones, bloom blowups) is exactly what our new HDR tone mapping (`3bd96867`) can expose. Worth an A/B against NIS on the same HDR scene. Cache: PARTIAL (replacement/emit). |
| V-28 | **They reversed their Ray Reconstruction denoiser bypass**: stopped auto-disabling the title's shadow/reflection denoisers under RR because it caused red/salmon car-window blotches, stationary shadow grain and **−16 % to −34 %** in reflective scenes; `LARP_TITLE_DENOISERS=0\|reflections` left opt-in | ours: `c0e54812` keeps both bypasses **opt-in** (`LARP_DLSS_RR_SHADOW_DENOISER`, `LARP_DLSS_RR_SKIP_HOLEFILL`) and `dlssrr.rs` already records the same reasoning from rickestrickster (hole-fill/NaN clamp skipping → black flicker, preset F starved) | Independent corroboration of our opt-in choice. **Do not default them on.** Add their GPU-cost number to the note. |
| V-29 | RR transparency: `DLSS.Input.Bias.Current.Color.Mask` with a computed `R8_UNORM` bright-specular fallback | ours: `LARP_DLSS_RR_REACTIVE`, `LARP_DLSS_RR_TRANSPOSE`, `LARP_DLSS_RR_ENV_BRDF`, `LARP_DLSS_RR_SPEC_MV` | Diff `rr.rs`/`rr/convert.rs` against our `dlssrr.rs` for mask handling only. Two RR paths must not coexist. |
| V-30 | Borderless letterbox/pillarbox on 16:10 and 21:9 (window sized to the picture, bars hide on minimize, follow monitor/DPI changes, `LARP_BORDERLESS_STRETCH=1`), not applied under Wine | ours: `67862a3f` sizes the swap chain from the client area in monitor pixels and `planes::record` fits each plane aspect-kept with black bars; `LARP_STRETCH` | Same intent, different mechanism. Compare on a 16:10 and a 21:9 panel; keep whichever handles DPI changes. |
| V-31 | DLAA (1.0, Series X only) and Ultra Quality (0.77, 1472×832 at 1080p) | ours: `MaxQuality`/`UltraQuality`/`DLAA` strings exist (`dlss.rs:672-686`), `LARP_TEST_663_UPSCALER_SCALE` | Verify parity of the *clamping* (hidden on Series S, clamped to Quality) and add the tests they imply. |
| V-32 | Live **crowd / traffic / draw-distance** CPU sliders (`population.rs` multiplies the title's `f32` density getters, cap 1.5, `LARP_CROWD_DENSITY`, `LARP_TRAFFIC_DENSITY`, needs `hooks::Population` sites) | nothing; our settings/F10 have no population keys | Real CPU lever on 6-core users; needs per-build RVA work in `larp-game/src/hooks.rs` and a refusal path for other builds, like `tintfix.rs`/`weather.rs` do. |
| V-33 | 20 FPS cap option, Allow Tearing (`LARP_NO_TEARING`), Subrender Workers clamped 5–8 | ours: `LARP_WALK_SCALE`, subrender bitmask already capped; tearing partly (`LARP_NO_TEARING` = 1 hit) | Cheap parity items; only take what's genuinely missing. |
| V-34 | Live mid-game prompt auto-switch (Scaleform live icon movie), PC key caps, PlayStation/Xbox icons | ours: `larp-game/src/prompts*` + `#3135` ported + vector mouse/stick icons (`#5539`), `LARP_PROMPTS=auto` | We are at parity or ahead. Skip. |
| V-35 | Native Windows HID DualSense/DS4 without SDL3 | ours: `gameinput/playstation.rs`, `ps5_trigger.rs`, `haptics.rs`, `touchpad.rs`, `LARP_SDL_PATH` fallback | Verify our SDL-less path works; likely already done. |
| V-36 | `mouselook.rs` (1398), `native_actions.rs` (1315), `gameinput/mnk.rs`, per-seat driving/boats/aircraft auto-centre | ours: `controls-and-input.md` + `controls.ini` + `LARP_KEYBOARD_DRIVING`, `LARP_VEHICLE_AUTO_CENTER`, `LARP_LMB_MELEE`, `LARP_FLIGHT_MOUSE`, `LARP_MAP_*`, `LARP_WHEEL_*` | Ours is larger and configurable; do not swap. Mine their `mnk.rs` only for missing bindings. |
| V-37 | Built-in VI-Ultrawide (`larp-ultrawide`, 6 files, third-party by outcome) | ours: `apps/larp/src/hooks.rs ultrawide_output` hook | Third-party license/provenance check first (`CREDITS.txt`); decide on demand. |
| V-38 | PC Setup page (pagefile, shader-heap profile, GPU choice, HAGS, driver, remappers, overlays, RAM/disk, per-VRAM settings, one-click apply), LarpCity save import | ours: `apps/larp/src/advisor.rs`, `docs/launchers/*.bat`, V-01 if it lands | If V-01 lands, most of their PC Setup's teeth go away. Revisit after. |
| V-39 | `mods\` DLL/ASI loader | ours: `apps/larp/src/mods.rs` (already includes the MFG loader) | Parity. Skip. |
| V-40 | `SetThreadExecutionState`, zombie window exit, Series S 4K back-buffer sizing (`+0x247af2d`) | ours: `larp-loader/src/hooks.rs:71` and `apps/larp/src/hooks.rs:265,403` already handle `+0x247AF2D` | Parity on the assert; take V-11. |

## 5. Explicitly declined (with the reason, so nobody re-litigates it)

- **Intel XeSS SR + XeSS FG** (`xess.rs` 685, `xefg.rs` 610, `LARP_XESS*`, jaxe port) —
  we are Windows/NVIDIA; it replaces our swap chain and pacing with Intel's and needs
  Intel SDK DLLs we cannot ship.
- **Their `streamline.rs` as a whole** (1241) — we have `slfg/`, `dlssfg.rs`, `mfg.rs`,
  `reflex.rs`, `LARP_STREAMLINE_VERIFY`; take only the INT8/MFG interlock note (V-26).
- **Their `rr.rs`** — we ship rickestrickster's `dlssrr.rs`. One Ray Reconstruction path.
- **Their `drivercache.rs`** — ours (Nikz port) has the narrower `is_driver_cache` and a
  working `K32QueryWorkingSetEx` test; theirs has 0 tests.
- **Vendored `third-party/libdeflate-1.27` and `larp-opus`** (`LARP_DEFLATE_SRC`,
  `LARP_OPUS_SRC`, `LARP_INFLATE`) — we chose pure-Rust `zlib-rs`/`opus-pure`; adding C
  builds is supply-chain surface against `goal:security-ci`. Benchmark `zlib-rs` levels first.
- **The Tauri launcher** (`launcher/src-tauri`, webfont/UI work) — we ship `.cmd`/`.ps1`
  plus `larp.exe` subcommands; a GUI app is a different product and a different attack
  surface.
- **Their `narrow_raw_loads`** — the pass does not exist in our tree; instead **record the
  invariant** (never move a load forward to its first used component;
  `LuminanceMinMaxDownsampleInitCS 5e436c09d90ed218` reads its floor as the third float of
  a three-float load at cb +64) in `shaders/replace/README.md`-style notes before anyone
  adds such a pass.
- **`LARP_*` sprawl** — 93 switches exist there and not here. Each ported item keeps one
  switch, our `switch`-module word parsing, a docs row, and an opt-out line in
  `FORK_DEFAULTS` if it is on by default. Nothing lands default-on without this branch's
  own A/B numbers.
- **Their retired foliage/mesh replacements** (`adc5c689`, `89a62261`, `a6a6702e`,
  `b7a81f5b` retired after a meshlet mix-up) and the 13 retired graphics-stage
  replacements — different replacement sets; check our `shaders/replace` (172 files) for
  those four hashes before assuming either tree is right.

## 6. Suggested order on this branch

1. **V-01 → V-02 → V-03 → V-07 → V-09 → V-11** — the Windows/NVIDIA quality-and-stability
   block: nothing touches the translator, all of it is small, and all of it is measurable by
   ear and by frame.
2. **V-22** (`SetResidencyPriority` on placed mips — a crash fix if our call sites are
   guilty) and **V-23** (driver compiler throttling) as soon as the read of our code is done.
3. **V-04 → V-05 → V-06 → V-12 → V-17(`cold_skip`) → V-20(`LARP_ARENA_KEEP`)** — medium, isolated.
4. **V-25 hashing** (comment-insensitive source key) — with the literal-collision test.
5. **V-24** build A/B (`lto=fat`, `codegen-units=1`).
6. **V-14 `thin` → V-15 `sendprep` → V-16 sharding → V-21 async compute**, in that order,
   each on its own switch, all after the `dlssfg` pacer merge already in `main`.
7. Tier C only when the owner asks for the look, not as a side effect of a perf branch.

Rule for the whole branch: one commit per item, each switch independently off-able in
`launch.ps1`, so a bisect on `dev/vodka-harvest` can attribute a change in the picture or
a frame time to one item. Any item that cannot say which of its numbers it improved is
parked, not merged forward.
