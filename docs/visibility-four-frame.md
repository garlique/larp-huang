# The visibility-4 frame: what was measured, and what was wrong

The title's object-distance / visibility setting at 4 costs about **53 ms of
graphics-queue time a frame (~19 fps)** on an RTX 4090 at a 2560x1440 render size,
against ~37 fps at 1. This page records what was measured on that frame, and — the
part that saves the next person time — the explanations that were tested and
**died**, with the number that killed each one.

Everything below comes from the layer's own instrumentation (`LARP_DRAW_STAT`,
`LARP_CARD_TIMES`, `tools/…/cmdcost`) on one machine, unless said otherwise. Read
the table of dead theories first: every one of them looked plausible, two were
chased across whole builds, and one of them broke the picture.

## The dead theories, and what killed them

| theory | verdict | the measurement that killed it |
|---|---|---|
| Unrejected overdraw: the hot foliage programs run with depth-func `ALWAYS`, so nothing is rejected early; forcing `LESS_EQUAL` would reclaim it | **wrong, and harmful** | `LARP_Z_ALWAYS_TO_LESS=1` measured **0 fps and no change in the card's per-program time** (13.4 → 11.5-13.8 ms, inside the run-to-run spread), and it **broke the picture**: traffic-light glows drew on top of the walls that occlude them. The title depends on the last layer drawn owning the depth on those passes. `ALWAYS` is load-bearing, not an oversight. |
| Command count / launch overhead: ~10,000 indirect commands a frame each pay a fixed driver cost | **wrong by ~300x** | `cmdcost` on the same 4090: **262,144** degenerate commands, `direct_1` 0.33 ms (~1.3 ns each), `indirect_1` 3.99 ms (~15 ns each). 10,000 commands is worth ~0.15 ms, not 53. |
| Coalescing / batching adjacent indirect calls | **wrong: ~1% to gain** | The census's merge ceiling (`indirect_could_merge_pct`): **40-140 mergeable calls per frame out of 9,200-10,900**. The title's calls are not contiguous runs of one pipeline. |
| Render-target store bandwidth | **minor** | The hot mesh+pixel programs write `3 rt`, 4 bytes each = **12 B/px**: ~44 MB a pass, ~113 passes ≈ 5 GB/frame ≈ **~5 ms of the 53**. Real, not the story. |
| Sampler filter cost (console anisotropic settings) | **dead** | Census `aniso_1_2_4_8_16_bad`: every sampler this layer declares is **at ratio 1** (39/0/0/0/0/0 in one window, rest all 1s). The title's 8:1 table entries are not what these passes bind. `LARP_MAX_ANISO` was built for this and is inert on this workload. |
| Per-pixel shader cost (our translation doubles ops per pixel: bindless resolution, f16 unpacking, select chains) | **not the frame's problem** | Player-run DLSS A/B: each lower render step bought **~3 fps** — cost is close to independent of pixels shaded. (The static reading of the translated shader is still true — ~500 ops where the console has 399 — it just isn't what the frame is waiting on.) |
| Our CPU preparation gating the GPU | **not gating** | Steady-state card clock: `the submitting thread stood waiting for the card 0.0 ms`, `the card about 99-100% busy by this count`, `between lists` only **1.3-1.9 ms**. CPU is ahead of a saturated GPU. Aggregate `bind_ms` 29-58 ms spread over `rec_threads=9`, `rec_busiest_pct≈13-14%` — no thread is the gate. |
| "216 descriptor tables per program in our root signature" | **misread, retracted** | Those entries are the console's binding records (`RootParam` with `base_register`/`sgprs`), and 216 exceeds D3D12's 64-root-parameter limit, so they cannot be our root parameters. The claim was used to argue for a signature redesign; it doesn't stand. |

## What the frame actually is

Fits over 10 synchronised windows (32x range in command volume):

```
queue_ms ~ draws+dispatches/frame :  ~5.0 us per command   intercept ~1.5 ms   r  = +0.94
queue_ms ~ mesh-shader groups/frame: ~5.8 us per group      intercept ~7.0 ms   r  = +0.84
queue_ms ~ bind_ms (our CPU prep) :   1.32 ms per ms        intercept ~7.4 ms   r  = +0.93   (collinear, see below)
queue_ms ~ kinds                  :  ~0                                            r  = -0.02
```

Those predictors are **collinear with scene complexity** — commands, mesh groups,
PSO switches and our own preparation all grow together, so no single one of them is
isolated by this data, and `r²≈0.8` for several of them is not causation. What the
set supports: the frame is ~5 us of GPU work per unit of the title's visibility-4
geometry, the GPU is saturated, the CPU is ahead of it, and no term in it is launch
overhead, bandwidth, filtering, or rejected pixels.

## My own instrumentation bugs, because they cost runs

- The census read `indirect_total` three times; `take()` empties, so the second and
  third reads were **0**, and the merge ceiling printed as `10500%`. Fixed, plus a
  test (`every_counter_a_window_reports_is_read_once`) that pins the rule.
- The render-target / effective-depth report was keyed inside `mesh_pipeline`, where
  the only name in scope is the **blob** name, not the `[mesh …, pixel …]` key the
  census uses — so every vertex+pixel pipeline reported and every **mesh** pipeline
  (all the hot ones) silently reported nothing.
- The first `LARP_Z_ALWAYS_TO_LESS` patched the depth state read from the **console
  record**, but these programs' state reaches the driver by another route, so 54,200
  "remaps" fired and the hot pipelines still reported `ALWAYS`. A run was spent on a
  patch that wasn't wired to anything.
- The first depth-state report sat on the graphics path only, while the hot programs
  are **mesh+pixel**, so the census printed verdicts for the wrong set.

## Capture tools on this workload (both unusable here)

- **RenderDoc 1.47**: three attempts, all `DXGI_ERROR_UNSUPPORTED` at `Present`
  (0x887A0005 then removal reason 0x887A0004). RenderDoc's own issues cover SM 6.6
  `ResourceDescriptorHeap`/`SamplerDescriptorHeap` binding (baldurk/renderdoc#2981,
  labelled unresolved), which is exactly how this layer models the console's dynamic
  descriptors.
- **PIX on Windows 2612.02**: attaches and injects (`WinPixGpuCapturer.dll` loads
  before the device), but taking a capture stalled the queue — `card wait: ended
  after all what="the relay" ms=27510` — and the **title** then faulted
  (`larp-image-….dll+0x23cf683`, write to null). Same class of outcome as RenderDoc:
  instrumenting the device from outside does not survive this layer's queue depth.
- `LARP_RT_WHOLE` / `LARP_WINE_NO_SPARSE` (the documented capture-replay switches)
  did not change either outcome.
- `pixtool.exe` in 2612.02 rejects its own documented `--command-line` flag, so
  CLI-driven capture is not available either.

## What this branch is worth

- `LARP_DRAW_STAT` (levels 1 and 2): per-frame calls by kind with what they carry,
  our per-draw cost split into bind / inputs / targets, bind internals, thread
  spread, the effective depth function and render-target formats per pipeline, the
  sampler-ratio distribution, and the indirect-merge ceiling. Off by default, no
  cache-identity consequence. This is what produced every number above.
- `LARP_PROGRAM_DUMP`: writes a named program's console container out of the running
  layer, which is how the three hot programs were read at all.
- `cmdcost` (`cargo test --release -p larp-gpu --lib -- --ignored --nocapture cmdcost`):
  the command-cost curve, on whatever GPU the machine has, no game needed.
- The three switches built to test the theories above — `LARP_LIVE_QUADS`,
  `LARP_MAX_ANISO`, `LARP_Z_ALWAYS_TO_LESS` — were **built, measured, and not kept**.
  Each produced its verdict (no effect, inert, and one real visual regression) and
  then came back out, because a switch that measures a dead theory is a footgun with
  a cache identity attached. The verdicts are this page; the switches are not here.
  Their code lives in the git history of the branch they were tried on.

## If this is picked up again

The remaining levers are all either **ours to trim** or **paid in fidelity**, and
they are not equivalent:

1. `layer: DLSS-RR G-buffer unpack` is **4.0 ms a frame and entirely ours** — one
   dispatch, and by far the largest item on this machine that no one but us wrote.
2. The per-effect removals this fork already ships (vignette, DOF, lens flare,
   gradients) are the template for trading a small look change for GPU time.
3. Geometry volume itself — LOD/instance reduction for far detail (`lod_scale`,
   `LARP_CULL_FIRST`) — is the only lever that touches the ~5 us x N term, and it
   costs exactly the far detail this setting exists to provide.

Do not spend another week on: coalescing, batching, depth rejection (this is the
one with a visual cost attached, not just a null), sampler ratios, target formats,
launch overhead, or CPU submission gating. Each has a measurement against it here,
and the two switches that could have tested the depth and filter theories are
deliberately absent so nobody has to re-derive that from a flag.
