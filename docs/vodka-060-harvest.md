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
