# Vodka v0.6.0: what to harvest from it, CPU and memory only

Source under review: <https://github.com/skuza-oss/vodka> at `88d765f7` (`main`,
2026-12-11), tagged **v0.6.0**. Reviewed against this tree at `76d44ae1`
(`main`, after the 60-commit LarpCity merge). 29 commits since the v0.5.2 review
recorded in [vodka-harvest.md](vodka-harvest.md); that file stays the record of
what was taken earlier (the 21 switch-gated features) and of what was refused and
why.

**Standing rule for this fork:** take their CPU and memory work, not their
rendering. Their shader changes have been refused repeatedly for visual
regressions, and v0.6.0 contains the strongest argument yet: they **reverted their
own Wave 4** (`d29b40a8` — OceanDrive LDS barrier elision, wave/load options, RT
accept-first-hit, compute cleanup). That is the vendor's own judgment on its
shader work, not ours.

---

## Take in this order

### 1. `settle_now` must not start device initialisation — 3 lines, we have the bug

- **Theirs:** `88d765f7`, `crates/larp-gpu/src/host.rs`. The function-static
  `HOST: OnceLock<Option<Host>>` moves to module scope, and `settle_now` reads
  `HOST.get().and_then(Option::as_ref)` instead of calling `host()`.
- **Ours:** `crates/larp-gpu/src/host.rs:5705` (`late()`) and the `settle_now`
  body at `:7811` — ours still calls `host()`, i.e. **the same shape as their
  pre-fix code**. Their comment says why that matters: *"Until the device is
  published no caller can have submitted flights. A CPU fence wait must not start
  (or block on) device initialization."*
- **Port:** lift the `OnceLock` out of `host()`, change the one call in
  `settle_now`. No cache-key effect, no new switch.
- **Verify:** a start with `LARP_CARD_TIMES=1` and the census
  (`LARP_DRAW_STAT=1`) — a CPU fence wait should never appear above device
  creation. Cheap and unambiguous.
- **Risk:** near zero. If the device was never created there was nothing to
  settle, which is exactly what the early return says.

### 2. GPU detile — the biggest CPU item on the list, and it is LarpCity's own

- **Theirs:** `crates/larp-gpu/src/detile_gpu.rs` (742 lines) behind
  `LARP_GPU_DETILE`, plus rework in `mips.rs`, `texheap.rs`, `host.rs`. Arrived in
  their *Wave 6B* (`682ed12c`), described there as **"port LarpCity #5479 GPU
  compute BC texture detiling"** — LarpCity's own PR that is **not in
  `upstream/main`** (checked: `git log --grep 5479 upstream/main` is empty), and
  we have **no** `detile_gpu.rs` and no `LARP_GPU_DETILE`.
- **Ours, and why our own tree already argues for it:** `crates/larp-gpu/src/mips.rs:56`
  — *"The bytes are detiled on the CPU: detiling on the card would save the CPU's
  second pass over them, not the buffer."* The CPU pass is documented as ours to
  remove; only the buffer is unavoidable.
- **Port:** take it from LarpCity's PR if it is reachable by then (cleaner
  provenance, no vendor shader baggage); otherwise lift `detile_gpu.rs` and the
  `mips`/`texheap` call sites. It needs: a compute program (their
  `shaders/replace/` entry, ours to review before it ships), a scratch arena whose
  lifetime is pinned until the read is retired — **their `host.rs` retirement text
  and `detile_gpu.rs` must be read together**, that is where a UAF would live —
  and the switch defaulting **off**, since it trades CPU time for card time and
  the card is what this frame is short of (see
  [visibility-four-frame.md](visibility-four-frame.md)).
- **Verify before believing it:** A/B with the census on, and read both sides —
  `bind_ms`/`submits` and the texture streaming lines on the CPU side, the
  cardzones totals on the GPU side. A detile that moves 5 ms from CPU to GPU is
  **not** a win on a GPU-saturated frame; it is a win only where the CPU is the
  limiter (world loads, streaming storms). Measure, then decide the default.
- **Risk:** medium. New module, new lifetime coupling between detile output and
  copy retirement.

### 3. Preload blocking dispatches and prior draws before cutscenes — small, cheap

- **Theirs:** `3db3d952`, `crates/larp-gpu/src/pipeline/make.rs` (+57 lines).
- **Ours:** same file; we already carry the drawn-pipeline residency and warm
  manifest work this sits on (`LARP_KEEP_DRAWN_PIPELINES`, `LARP_PRELOAD*`), so it
  is a delta, not a new subsystem.
- **Port:** as a delta onto our `make.rs`; expect conflict in the progress/hold
  block, where our one-shot "the progress panel is asked to show" log and upstream's
  `CacheCounts` now live.
- **Verify:** hitch diagnostics — the entry to a cutscene, with
  `LARP_STALL_S=5`.

### 4. Preload drawn and shadow-caster `graphics_no_depth` PSOs at startup

- **Theirs:** `7240810e`, `pipeline/created.rs` (+61) and `pipeline/make.rs` (+349).
- **Ours:** we already list drawn pipelines (`drawn-pipelines.txt`) and preload
  with `LARP_PRELOAD`, `LARP_PRELOADX`, `LARP_PRELOAD_THREADS`,
  `LARP_PRELOAD_CPU`, `LARP_PRELOAD_FLUSH_S`. Their addition is a **class** of
  pipeline (shadow casters, no-depth graphics PSOs) we do not preload.
- **Port:** take the classification and the extra preload set; keep our existing
  thread/flush knobs. Do not adopt their preloading wholesale over ours.
- **Risk:** medium — it competes for the same compile workers our commit brake
  (`LARP_PIPELINE_THROTTLE`, `throttle_asked`, `lane_may_compile`) manages. Test
  on a machine short of commit headroom, not only on a fat one.

### 5. `LARP_SUBMIT_AHEAD` — FIFO async submission, take only at the tip

- **Theirs:** `c0014e15` (*Wave 5*) added `crates/larp-gpu/src/submitahead.rs`
  (348 lines) from LarpCity #5706. **Their own follow-ups matter more than the
  feature:** `a446760e` (*Wave 8.1*) "fix execute_own copy-queue UAF
  (`0x887A0006`)" and `ddc2baa2` (#5707 post-cut, memcpy order, `objdirect` epoch
  races) are fixes to the same area.
- **Ours:** nothing equivalent; we run LarpCity's late submission (`late()`,
  `settle_now`, `retired_waiting`) and that is it.
- **Port:** only from the current tip, never from the Wave 5 commit, and only
  after reading `a446760e` and `ddc2baa2` as part of the change.
- **Why it could matter here:** the visibility-4 frame is ~5 µs of GPU timeline per
  command at ~10,000 commands a frame with the CPU ahead of a saturated GPU
  (see [visibility-four-frame.md](visibility-four-frame.md)). Deepening submission
  does not add card throughput, so **do not expect a win on that frame** — the
  gain is in submission-latency-bound moments (loads, streaming bursts). Say so in
  the PR body, whoever writes it.
- **Risk:** high. Device-removed (`0x887A0006`) territory.

### 6. Two small ones to judge by eye

- `f66e98a0` (*Wave 7*): **heapfeed sleep backoff**, `ABOVE_NORMAL` default "no
  MMCSS inversion", Fat LTO. Our counterpart to their priority work is
  `crates/larp-gpu/src/nvcompiler.rs` — `LARP_THROTTLE_NV_COMPILER` and
  `LARP_NV_COMPILER_PRIO`, both **off by default** here (they are listed by
  `larp harvest`, and our launcher pins `LARP_THROTTLE_NV_COMPILER='0'`). So the
  priority claim is ours to compare against that module, not to import blind; and
  `pipeline/make.rs` already raises a waiting pipeline maker (`boost_maker`,
  `worker_priority_boosts`) — read both before touching a default.
  The heapfeed backoff is genuinely new: find its wait in
  `crates/larp-gpu/src/heapfeed.rs` — note the `sleep(50 ms)` occurrences in that
  file are inside tests, not the target.
- `a446760e`: **"restore `MOST_PENDING_CLOSES=64`"** — a queue-depth constant.
  Diff it against our pending-close ceiling and take the number, not the wave.

---

## Do not take, with the reason on the record

| item | why not |
|---|---|
| Sparse alias-pool (#5693), streamed-texture heap compaction (#5691, `cab1ce00` gates it on VRAM pressure), direct VRAM writes (#5707) | Vendor memory-path work whose own history contains the corrections: `ab873b89` "fix #5693 copy-queue vs alias-pool tile-mapping race", `ddc2baa2` #5707 races. We would inherit both the feature and the discovery sequence. Our alias-pool and residency work comes from LarpCity (`LARP_RESIDENCY_PRIORITY`, `LARP_RESIDENCY_ALIAS_POOL`), where the invariant tests live. |
| `LARP_ALIAS_TILED`, `DRED=hw` | Their toggles for the same risky paths; take a knob only with the feature it gates. |
| Frame Warp / Reflex 2 / async reprojection (`3c70b8fa`, `a2075134`, `09a4fe7e`, `a1070b55`) | Rendering and latency-synthesis features; outside this fork's mandate, and they touch the pacer where our own rule is that the present path grows no second mutex. |
| Volumetric froxel marcher, OceanDrive LDS/wave opts, RT accept-first-hit (`58032494`, `c0014e15`'s shader half) | Shader work — and they reverted Wave 4 themselves (`d29b40a8`). |
| `21857178` "serialize replacement shader writes shared by test and release builds" | Build plumbing for their replacement set; ours is generated by `apps/larp/build.rs` with the recorded-flags guard in `tools/release.py`. |
| NSIS installer, uninstall file preservation, launcher/TS work (`bc76e826`, `cb3fe319`, `360e65aa`) | Product shape; this fork ships one binary and the launchers in `docs/launchers/`. |

## Notes for whoever picks this up

- Vodka's tree is a fork of LarpCity's: several items above are ports of LarpCity
  PRs (#5479, #5706, #5707, #5691, #5693). **Prefer the original PR** when it
  exists — same logic, no vendor coupling, and the tests come with it.
- `#5646`, `#5399`, `#266` ride inside their *Wave 1* (`ec760feb`) along with the
  sparse alias-pool. If mimalloc tuning or #5399 (shared upload arenas) is wanted,
  lift those commits individually — do not take Wave 1 whole.
- Anything landing in `mips.rs`, `texheap.rs`, `copyback`, `heapfeed` or
  `pipeline/host.rs` interacts with this fork's `LARP_DEFER_LISTS` stream and its
  COM pinning of recorded pointers (`thin.rs` `Call::pinned`): a call that captures
  an object must pin it, or the stream must stay inline for it. Read that rule in
  [vodka-harvest.md](vodka-harvest.md) before porting anything that defers work.
- Every item here gets **its own switch, off by default, one commit each**, with
  `cargo test --workspace`, the `legacy_windows_blobs_are_ignored_and_incomplete_identity_
  reuses_only_memory` invariant, and `cargo check --features diagnostics` green —
  and if it changes translation, its name goes in `larp_shader::SWITCHES` so no
  blob is reused across the change.

---

## Preparation: what the two trees actually hold, checked at `2d67e6d0`

Everything above was written from their changelog and a reading of both trees. This
section is the same items checked against the objects, on
`dev/vodka-060-harvest` (branched from `main` at `2d67e6d0`; vodka `88d765f7` =
their `v0.6.0`, fetched into this repo as remote `vodka`, so every claim below is a
`git show` away). Baseline on this branch: **38 suites, 2364 tests, 0 failures**
(`cargo test --workspace --offline`); the README's "1,930 tests" is stale.

### Two scope corrections, because they change the work

- **The "29 commits" are not 29 things to read.** `9ce1d887..88d765f7` contains their
  v0.5.3, v0.5.4 and v0.5.5 releases (`79a6612b`, `901ec6ca`, `8c65543e`) as well as
  the eight waves, and those releases pulled LarpCity's warm-manifest and preload set
  into their tree — their `pipeline/manifest.rs` does not exist at `9ce1d887` and is
  added by `8c65543e`. Comparing every `LARP_*` name in their sources at `88d765f7`
  (269) against ours (368), 51 names are new in that range and **21 of them are
  already ours** (`LARP_PRELOAD`, `LARP_PRELOADX`, `LARP_PRELOAD_THREADS`,
  `LARP_PRELOAD_CPU`, `LARP_PRELOAD_FLUSH_S`, `LARP_WARM_MANIFEST`,
  `LARP_PIPELINE_BLOBS*`, `LARP_KEEP_*`, `LARP_QUAD_PREWARM`, `LARP_TITLE_WATCHDOG`,
  `LARP_STACKS_AT_KILL`, `LARP_RESIDENCY_ALIAS_POOL`, …). Diff the variable sets, do
  not read the changelog.
- **`#5399` and `#5646` (their Wave 1) are already in our `main`** — upstream
  `0605797f` and `b99238c7`, both ancestors of `2d67e6d0`. The shared-upload-arena
  retirement the note above offers to lift individually is
  `retire_unique_upload_buffers` (`host.rs:21988`), and it is the very function the
  detile port hangs its scratch retirement beside.

### The original PRs are fetchable, and they fit us better than the ports

`git fetch --no-tags upstream pull/5479/head:pr/5479 pull/5706/head:pr/5706` works —
both are **still open** upstream, so no `upstream/main` contains them (`git log --grep
5479 upstream/main` is empty for a reason, not a missing sync).

- **#5479** (detile) is `detile_gpu.rs` 694 lines, `host.rs` +41, `mips.rs` +61,
  `lib.rs` +1 — and `git apply --check --3way` of `merge-base..pr/5479` onto this
  branch reports **`host.rs`, `lib.rs`, `mips.rs` all clean**. LarpCity's
  `mips_send` is our `mips_send` (`host.rs:9479`: `seen`, `shows`, `buffers`,
  `move_to`, `barriers`, `retire_unique_upload_buffers`). Vodka's Wave 6B instead
  rewove the same change through their wave-batched barrier code
  (`flush_wave`, `wave_state`, `wave_ops`, `ResolvedOp` — **none of which exist
  anywhere in our `larp-gpu`**, grep 0 hits), so porting from them means porting
  their batching or hand-translating the hunks. **Port #5479; take only vodka's own
  delta from it.**
- **Vodka's real contribution to detile is 156 lines of scratch-pool hardening**
  (`diff pr/5479:detile_gpu.rs 88d765f7:detile_gpu.rs`): the original keeps an
  unbounded `Mutex<Vec<Arc<Scratch>>>` and hands out a fresh 8 MiB buffer past
  `SCRATCH_BYTES`; vodka bounded it to `SCRATCH_ARENAS = 2` with a `creating` flag
  that lets the allocation run outside the lock and declines on overflow so the
  piece falls back to the CPU detile. Their reason is in the comment: an unbounded
  pool "allocate[d] default-heap buffers on storage workers, then release[d] them on
  the next burst. Driver work there can block command recording for hundreds of ms."
  Take that, and their two extra pool tests.
- **#5479 has no switch at all** — no `LARP_GPU_DETILE`, no env read; eligible mips
  are detiled on the card, full stop. The gate listed as theirs in item 2 is ours to
  write, off by default, as its own commit on top.
- **#5706** (submit-ahead) applies cleanly to `fence.rs`, `host.rs`, `lib.rs`,
  `pipeline/manifest.rs`, conflicts only in `queue.rs` (our `submit_cut` at
  `queue.rs:288` carries `sendprep::report` and `placeline::mover`) and in
  `docs/environment-variables.md`. Its `submitahead.rs` is 423 lines against vodka's
  348 because vodka adapted it to their smaller `queue.rs` (1315 lines; upstream's
  1948, ours 1953). **Our `queue.rs` is upstream's shape, not theirs.**

### Item by item, with the site that settles it

| item from above | verdict at this tip |
|---|---|
| 1 `settle_now` | **One line, not three.** Our `HOST` is *already* module scope (`host.rs:2730`) and we already have the helper they invented for the fix: `initialized` (`:2732`) and `host_if_initialized` (`:2738`), used by `cardmem.rs:166`, `cardzones.rs:1013`, `copystat.rs:766`, `hostmem.rs:410`. `settle_now` (`:7811`) calls `host()` at `:7815`; the change is `host()` → `host_if_initialized()`. Reuse the helper rather than their inline `HOST.get().and_then(Option::as_ref)` (AGENTS §3, shared helpers). Reachable from `fence.rs:210` and `queue.rs:1340`. |
| 2 GPU detile | **Absent from us entirely, and it lands from the original.** `mips.rs:56` says the CPU's second pass is ours to remove; our `Op` enum (`mips.rs:521`) is `Upload`/`Copy`/`Shows` with room for `GpuUpload`. The HLSL is an inline `cs_5_1` string through `host::compile` (`host.rs:4138`) — **not** a `shaders/replace/` entry, so `larp-shader` and `larp_shader::SWITCHES` are untouched: `Cache: NONE`, with a `RUNTIME_ONLY` row in `pipeline/manifest.rs` (as both trees did). Every helper it needs exists with the same name: `uav_buffer` + `Pool::Streamed` (`host.rs:19869`, `hostmem.rs:61`), `root_param_constants`/`_descriptor`/`root_signature_from_params` (`:4961`, `:4978`, `:4996`), `transition` (`:20187`), `texevents::upload_memory` (`texevents.rs:2627`), and `larp-formats`' `Layout{desc,block,thick,alignment,mips,addressable(),offset()}`, `Mip{width,height,pitch,rows,tail}`, `Desc{…}`, `Swizzle::xor()` (`texture.rs:108`, `:139`, `:164`, `:693`, `:710`, `:83`) match what `supports()` and `parameters()` read, so their `shader_addresses_match_layout_across_swizzles_and_mips` test cross-checks against our offset math as-is. One thing to check when it is wired: the detile runs on `small_list()`'s list (`host.rs:8775`), so it puts a compute root signature and PSO into a list that otherwise only copies, and that list is handed on alive by `keep_small` (`:523`) — confirm nothing downstream assumes its graphics state. |
| 3 pre-cutscene preload | **Blocked by item 4, so it goes second.** `3db3d952` calls `p.preload_tier()`, `p.mark_preload_drawn()` and the `TIER_*` constants, all introduced by `7240810e`. Our `lazy_pipelines` (`make.rs:1778`) and `created` (`:1785`) still have the exact pre-both shape. |
| 4 `graphics_no_depth` PSOs | Take the **classification** and nothing else from `7240810e`. Our `drawn-pipelines.txt` machinery is already ahead of theirs: `created.rs:66` `DRAWN_FILE`, `:206` `note_drawn`, `:601` `append_drawn`, `:813` `drawn()`, plus the torn-key guard at `:819` that theirs lacks. Their `LARP_PRELOAD_NO_DEPTH` needs no manifest row (it is covered by our `RUNTIME_ONLY_PREFIXES` `LARP_PRELOAD_`, `manifest.rs:97`). Our commit guard for this kind of retention is already in place (`world_load_admits`, `keep_world_load`, `quad_prewarm`). |
| 5 `LARP_SUBMIT_AHEAD` | **Defer, and say why in the PR body.** Three things the list did not count: it competes with open LarpCity **#1959** (`LARP_ASYNC_SUBMIT`, the same FIFO worker, default-on); we already carry our own half of the *other* design in this area, `host/sendprep.rs` (560 lines, `f9125f9e`, `LARP_SEND_AS_PREPARED`, report-only) from upstream **#3326** — which is also still open; and their `a446760e` UAF follow-up is **already our behaviour** (see the next row). Land it last or park it. |
| — `a446760e` copy-queue UAF | **Nothing to take.** Our submission calls `behind_copies(queue)` unconditionally (`host.rs:12158`); `git log -S 'if !own {'` shows that guard has not existed in our tree since `3bd694ac`, and `execute_own` (`:11593`) is a separate present-only path. The `DRED=hw` half is a genuine small gap: our `dred_on` (`:4552`) takes no `hw` word and so cannot enable breadcrumbs without the rest. |
| 6a heapfeed backoff | **Not applicable.** There is no `writers_done` in our `heapfeed.rs` (ours 3725 lines, theirs 4199): the generation-spin wait is theirs alone, from the sharded small-write path (`shards()`, `written_sharded`, `flush_sharded_batch`) we do not have. Our wait for in-flight bytes is a Condvar (`FLYING_DONE` `:354`, `wait_while` `:1523` and `:1595`), which a higher-priority submitter cannot starve, so the hazard their 1 ms sleep fixes does not exist here. Our counterpart to their unlocked-feed is `perf_flags::opt_fed_unlocked` (`:358`). |
| 6b `MOST_PENDING_CLOSES` | **No counterpart to take a number from**: the constant and `PENDING_CLOSES` are 0 hits in our tree. Our lists give their allocator back at `open_side` (`host.rs:12842`) under a per-side lease rather than parking closes against a ceiling. |

### Three CPU-side items the list missed

Found by diffing the two variable sets rather than the changelog. All three are
`LARP_*`-new in `9ce1d887..88d765f7`, all are CPU-side, none are in the take or the
do-not-take table.

- **`LARP_THIN_PRIORITY`** (their `list/thin.rs:690`) raises each translate worker to
  `THREAD_PRIORITY_ABOVE_NORMAL` and disables its power throttling. Our `thin_pool.rs:126`
  does the opposite on purpose and says so: *"Below the title's recording threads for the
  whole run: these threads exist to take work off them, not to compete with them for a
  core."* That is a contradiction of a written choice, not a missing feature: A/B it, and
  if it stays off, add it to `harvest::MASTER_EXEMPT` so `LARP_VODKA` cannot raise it.
- **`LARP_THIN_CORES`** (their `thin.rs:694`) calls `crate::host::frame_thread()`. In
  **both** trees that is the placement hook (`host.rs:2634` → `larp-hle`
  `placement.rs:267` `on_frame_thread`), not an affinity call, whatever the README word
  "fast cores" suggests. Our thin workers never call it, so under `LARP_CORES=fast`
  (the default) the six translate threads run unbound while the title's threads are
  bound to the better cores. Cheap switch, real question, ours to name.
- **`LARP_BG_ECORES`** (their `placement.rs:287`) offloads background decompression and
  in-world pipeline workers to E-cores. **Do not port**: our `LARP_CORES=fast|title|free`
  (`placement.rs:255`, with `better()` and the efficiency classes at `:156`, `:520`) already
  binds the title's and the frame threads' processors and leaves everything else —
  "the layer's pipeline workers, its writers and watchers" — on all of the process's
  processors, which is the same effect with a better model. Do check that the `thin`
  workers are inside that "everything else" claim, which the bullet above says they are not.

Their `LARP_THIN_THREADS` default is `(cpus / 2).clamp(2, 8)` with a quoted 6C/12T A/B
(6 translators 43.00 median FPS against 40.80 at 10); ours is a flat
`DEFAULT_WORKERS = 6` (`thin_pool.rs:43`) justified as "the title's own count". A
measurement, on this machine, before either number is defended.

Nowhere in either list, and not taken: `LARP_BARRIER_MERGE`, `LARP_SHED_DXIL`,
`LARP_HEAP_SCATTER`, `LARP_VIEW_SHAPES`, `LARP_KEPT_MIPS_MB`, `LARP_SWEEP`,
`LARP_COALESCE_SENDS`, `LARP_HITCH_MS`, `LARP_VSYNC`, `LARP_MOUSE_RAW_THREAD`,
`LARP_MFG_STREAMLINE_MOST`, `LARP_FRAME_WARP*`, `LARP_DLSS_KEEP_SR`,
`LARP_RR_PREWARM_SR`, `LARP_PIPELINE_BANNER`/`LARP_HIDE_PIPELINE_BANNER`,
`LARP_GAME_LANGUAGE`, `LARP_COMPACT_TEXTURES`, `LARP_HEAP_DIRECT`,
`LARP_OBJECT_DIRECT`, `LARP_ALIAS_DIRECT`, `LARP_ALIAS_TILED`,
`LARP_ALIAS_OVERLAP_LIMIT`. Several are the refused memory paths under other names;
`LARP_HEAP_SCATTER` and `LARP_VIEW_SHAPES` are still open items of
[vodka-harvest.md](vodka-harvest.md)'s own queue.

### Order I will land them in

| # | commit | gate beyond the tests |
|---|---|---|
| 0 | `settle_now` reads `host_if_initialized()` — one line, no switch, no cache key | a start with `LARP_CARD_TIMES=1 LARP_DRAW_STAT=1`: no CPU fence wait above device creation |
| 1 | LarpCity #5479, applied as fetched, plus vodka's bounded scratch pool and its two tests; **switch off by default**, new `harvest::FEATURES` row, `RUNTIME_ONLY` row, `docs/environment-variables.md` row | A/B with the census, both sides read: `bind_ms`/`submits` and the streaming lines against the `cardzones` totals. A detile that moves 5 ms from CPU to GPU is a loss on this frame ([visibility-four-frame.md](visibility-four-frame.md)); the win, if any, is world loads and streaming storms |
| 2 | item 4's `graphics_no_depth`/shadow-caster class only, onto our `make.rs` tiers, our thread and flush knobs unchanged | a machine short of commit headroom, not only a fat one: it competes with `LARP_PIPELINE_THROTTLE`, `throttle_asked`, `lane_may_compile` |
| 3 | item 3's cutscene preload, as a delta on top of #2 | `LARP_STALL_S=5` over a cutscene entry |
| 4 | `thin` worker priority and placement, as two knobs to be **decided by A/B**, both under `MASTER_EXEMPT` unless they win | medians over an alternating route, `frame-report` p99; say plainly if it loses and keep the switch off |
| 5 | #5706, ported from the PR ref with the `queue.rs` conflict resolved by hand — last, and parked rather than rushed if the copy-queue ordering cannot be argued from our own `behind_copies` and lease rules | `LARP_D3D12_DRED=1`, debug layer, and a minimise/restore/background pass; `0x887A0006` territory |

One trap worth repeating for the A/B rows: a new `LARP_*` variable that is **not** in
`pipeline/manifest.rs`'s `RUNTIME_ONLY` joins the warm-manifest identity
(`affects_blobs`, `:613`), so each side of the A/B throws the manifest and rebuilds
tens of thousands of pipeline descriptions. A knob being measured has to be listed as
runtime-only first, or the measurement measures compiles.

