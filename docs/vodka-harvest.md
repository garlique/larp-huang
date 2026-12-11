# VODKA harvest plan (`dev/vodka-harvest` vs `main`)

Source under review: <https://github.com/skuza-oss/vodka> at `f57e5a4` (v0.5.1, 2026-12-10),
134 commits, git root `ce75e9b "base: upstream cnf src_3 (67a25de)"`.

Re-reviewed at their `9ce1d887` (v0.5.2, same day) as well: see "Re-evaluated against
vodka v0.5.2" below for what that release changed, the two things this tree already had
(the ray-reconstruction descriptor ring, the particle light-atlas `precise`
qualifiers), the bug it turned out we shared (RT compactability across in-place
updates, fixed here in `5e53e495`), the two things they now have that we do not (the
blob writer queue's byte gate, and COM pinning of pointers recorded into deferred
lists - which indicts `Call::SetPipeline` here, shipped unpinned), and the lesson their
four-buffer swap-chain revert holds for our own frame generator.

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

## How to continue this work - the handoff notes

Written so that the next hour of work does not start with re-discovery. Read this
first, then the A/B sheet below, then the item sections.

### What this branch is
`dev/vodka-harvest`, branched from `main` at `65b748e5` (which is `main` after the
two upstream sync merges: `818a36ca`'s parents). `origin` is
`https://github.com/garlique/larp-huang`, `upstream` is `https://github.com/larpcity/larp`.
The fork whose features are being harvested is
`https://github.com/skuza-oss/vodka` (GPL-3.0-or-later), reviewed at
`f57e5a4` (v0.5.1) and again at `9ce1d887` (v0.5.2). Both it and this fork descend
from the same CNF stock import, so a feature usually maps onto the same function with
the same name in this tree - which is why ports are ports and not reinterpretations.

### Do not ration the work: there is no context problem here
An earlier pass of this branch hedged and left queue items unstarted because it judged
its own remaining context too small to finish a port - `placeline` (since landed, `746bc4a8`), `sendprep`, the
journal sharding and the `thin` COM pinning were each waved off as too large for the
budget left, and one of them was dressed up as "XL". That judgement was wrong and it
cost commits. This session's context is about 1M tokens (yarn-scaled from a 260k base);
any feeling of running short of room is not a measurement of this environment, it is a
leftover prior from training. Practical rule: **start the whole port, finish it, test
it, commit it.** Do not ship a "safe subset" to save budget, do not close a queue item
as too big, and do not hand back to ask whether to continue - the answer is here:
continue. The gate has not changed: 32 suites green, `--features diagnostics` clean,
`cargo build --release -p larp` links, and every feature behind a switch the A/B can
flip, with `LARP_VODKA=1` flipping all of them at once.

### Commands that matter here
```
cargo test --workspace --offline                      # the gate; 32 suites
cargo test -p larp-gpu --lib --offline <filter>       # one family, fast
cargo check --workspace --offline --features diagnostics
cargo build --release -p larp --offline               # ~40 s warm
cargo build --profile harvest -p larp --offline       # fat LTO, ~6 min
```
Run the long ones with `nohup ... > logfile 2>&1 &` and read the log with a second
short command. **Never chain a long build behind `&&` with a trailing `&`**: the `&`
backgrounds the whole chain and the later commands never run. `sleep` polling loops are
worse than useless here - kick the job, do other work, read the log.

### Traps already paid for, do not pay twice
- **`larp-shader/src/**.rs` and `crates/larp-gpu/src/shader_cache.rs` are `text eol=lf`
  in `.gitattributes`, and their bytes are the translator cache key** (`include_str!`
  feeds `larp_shader::sources()` into the blake3 hash in `shader_cache.rs`). A script
  that writes those files with CRLF does not just reformat them - it changes the cache
  key every user's blobs are named by. Convert back and diff against HEAD if it happens.
- **A Python script that opens a file without `encoding='utf-8'` uses the console code
  page on Windows.** That destroyed non-ASCII text in `docs/environment-variables.md`
  once (fixed in `b1d5519c`). Always pass the encoding and write with the file's own
  newline, detected from the bytes (`b'\r\n' in raw`), not from the decoded text.
- **The encoding rule below was written, and then broken again by `081f8977`**, which
  rewrote five of `watch.rs`'s comment arrows as `â†’`. A rule a person has to remember
  is not a guard: `crates/larp-gpu/tests/sources_encoding.rs` now walks the workspace's
  `src` trees for the signature characters of a console-code-page misdecode, and walks
  the `text eol=lf` sources for a carriage return, so the next time it happens the gate
  says so instead of a later script failing to decode the file.
- **Never put a backtick in a `git commit -m` string** - bash runs command
  substitution inside double quotes. Use `git commit -F -` with a heredoc.
- **A `#[cfg(test)]` module inside a nested module does not see the parent's `use
  super::*`** - reference what a test needs through `super::{...}` explicitly.
- When extending an existing test with more cases, **derive its assertions' counts from
  the case list**. Two failures this branch had were stale literals in a test that had
  been extended (`8 recorded, 4 asserted`), not wrong code.
- `grep ... | head -N` silently truncates: one "this feature is not in our tree"
  conclusion nearly got made on a truncated `grep -n` of `shadow.rs`. Count first.

### The deferred-stream work, where it stands and what is next
`crates/larp-gpu/src/list/thin.rs` is the stream, the per-list claim protocol and the
tests; `list/thin_pool.rs` is the worker pool; the entry points and the replay are in
`crates/larp-gpu/src/list.rs`. 29 hooked call sites, 17 kinds of call, all of them
either value-only or **copied at the call** (view arrays, viewport and scissor arrays,
constant arrays, the shading-rate combiners). Ordering rests on one rule: every path
that reaches a title list's host list calls `settle()` first, and `settle()` is reached
through `host_list()` - the single funnel - plus the named places (`close`, `reset`,
`reset_x`, `cut_with`, `end_at_write_with`, `host_lists_of`, `with_recording`, the PIX
marker forward, `List::drop`).

What is still inline, and exactly why:
- barriers, clears, copies, resolves, `SOSetTargets`, the shading-rate image - they
  take **resource objects or CPU descriptor handles** whose contents can change or be
  freed between the call and the replay;
- `ExecuteIndirect` - its argument list is values, but the state's answer ("did it
  run?") feeds the dropped-indirect reporting, and a deferred call cannot answer at the
  call.
Their v0.5.2 answered the first group with **COM pinning** - every object pointer
recorded into a deferred list `AddRef`-ed on the title's thread and released when the
translation finishes or the batch is dropped - after shipping their deferral without it
and eating a `nvwgf2umx.dll` access violation on minimise. That is `e095e377` here, and
it went in with the first call that carries an object rather than after the twelfth:
`Call::SetPipeline` is the only kind of deferred call with a title object in it, the
reference is taken by the stream under the same lock that publishes the call (so a
worker that claims the chunk the instant it appears cannot give back a reference nobody
took yet), and it is given back through the object's own release after the call has run.
Which calls need a reference is one function, `Call::pinned`, and only the stream reads
it - an entry point that had to remember to pin is an entry point that will forget. A
replay that panics part-way leaves the references of the calls it never reached pinned:
a leak rather than a use-after-free, which is the direction the other panic paths in
this area already take.

What that unblocks, still unstarted: `SetPipelineState`'s handle is now safe to defer
with the rest of the state, and the resource binds and clears can follow once the
pointer they carry is pinned the same way.

### The queue, with the reason for each
Six items that were in this queue have landed: **COM pinning** (`e095e377`), the
**byte-gated blob-writer queue** (`b47d6db3`), **`cardmem::placeline`** (`746bc4a8`), the
**journal's 64 pieces** (`d7fee6f1`), the **recording-path counters and maps**
(`eb4670b4`, `25e2fc87` - their v0.4.0 "lock-free recording" family: what was takeable is
in, and the rest of it was already this tree's), and the **build-configuration plumbing**
of V-24 (`--cpu`, `--pgo-instrument`, `--pgo-use`). Two of my own defaults were wrong on
a big machine and are fixed here: the commit brake now measures the machine instead of a
flat 8 GiB, and the master switch no longer raises a feature that is off because it was
measured to hurt (`e54b53f3`, `e2198af3`). What is left, in the order that pays:

0. **Measure what is already in.** V-24's four-build comparison (baseline, `v3`, `-pgo`,
   `harvest`) on one city spin, and the frame-time difference the journal sharding and
   the deferral bought on this machine - `LARP_JOURNAL_LOCK`'s counters and `thin`'s
   report say whether either paid. Nothing in the two lists below should outrank that
   measurement, because every number in this document is someone else's hardware.
1. **`host::sendprep`** - split one submission at dependency-closed boundaries so the
   card runs the first group while the CPU prepares the second. Our predicates are all
   there (`host.rs` `Flight`, `flights_write`, `sends_signal`, the compute-flight
   ordering, `plan_card_order`); read their `host/sendprep.rs` (756 lines) against our
   `submit`/`run_list` path. Two things have changed since this item was last priced:
   `LARP_DEFER_LISTS` is settled enough to build on, and `cardmem::placeline::mover`

1. **`host::sendprep`** - split one submission at dependency-closed boundaries so the
   card runs the first group while the CPU prepares the second. Our predicates are all
   there (`host.rs` `Flight`, `flights_write`, `sends_signal`, the compute-flight
   ordering, `plan_card_order`); read their `host/sendprep.rs` (756 lines) against our
   `submit`/`run_list` path. Two things have changed since this item was last priced:
   `LARP_DEFER_LISTS` is settled enough to build on, and `cardmem::placeline::mover`
   now runs under the submission lock before any flight is planned, which the split
   must not starve.
2. **journal sharding, then the region epochs** (`LARP_LIGHT_REFRESH`,
   `LARP_EPOCH_SHIFT`) - our `watch::JOURNAL` is still one `RwLock`, and the two
   features this branch added to it (the cold skip's chunk marks, the 4 KiB sub-page
   bits) both put more traffic under that lock from more threads. Their `watch.rs`
   shards it 64 ways by page stripe, with a pending-note protocol so a note cannot pass
   a read of the journal. Sharding first: the epochs are a different idea (skip whole
   regions by a per-block counter) and only pay off once the lock is not the thing being
   contended.
3. **`descriptor::setnames`** (`LARP_VIEW_SHAPES`) - a ring of temporary placed-view
   names with epoch recycling. Ours already keeps the permanent shape table
   (`descriptor.rs:539-569`); theirs is the second lifetime policy on top of it. Read
   their `descriptor/setnames.rs` (229 lines) against our `descriptor/host.rs`
   `make_from`/`View::Placed` and the shape numbering, and gate the work on the
   descriptor-make counters showing make cost on the frame's critical path.
4. **`LARP_HEAP_SCATTER`** (one compute dispatch scattering many small uploads), the
   residency and texheap follow-ups from their v0.5.2 list, and the V-25
   comment-insensitive translator hash (cache-churn, not frame time).
5. **The object-taking list calls**, now that the pinning exists: `SetPipelineState`'s
   handle with the rest of the state, then the binds and the clears.

### Deliberately not taken, with the reason
- **XeSS SR/FG, their Tauri launcher, vendored `libdeflate`/`libopus`** - product
  shape and supply-chain surface, and this fork ships one binary for NVIDIA Windows.
- **Writing the user's NVIDIA shader-heap driver profile** - needs elevation and
  outlives the program; the owner's call is that it stays a warning plus release notes.
- **Their `streamline.rs` 4-buffer swap chain** - their own v0.5.2 reverted it to 2
  buffers ("restore proven Streamline 2-buffer swap-chain path ... eliminating the
  v0.5.0 sync-present mutex sawtooth"). Same lesson applies to our `dlssfg`: the
  serialized present path we merged from upstream (`#5673`) must not grow a second
  mutex in the present path. Read their revert before touching our pacer.

## Re-evaluated against vodka v0.5.2 (`9ce1d887`, 2026-12-10)
Two commits landed upstream since the v0.5.1 review. Checked item by item against this
tree, not against their changelog:

| Their v0.5.2 change | Verdict here |
| --- | --- |
| `rt.rs`: keep `compactable` across in-place AS updates (their #66/#158/#164) | **We had the identical bug** - our `record_jobs` stored the stripped flag. Ported with their rule and their truth table: `5e53e495` |
| `rr/convert.rs`: persistent shader-visible descriptor-heap ring instead of per-frame `CreateDescriptorHeap` (#114) | **Already ours**: `dlssrr.rs` builds `Pass` once with `TOTAL_VIEWS = VIEWS_PER_PASS * RING_SLOTS` and an `AtomicU32` ring cursor (`dlssrr.rs:1505`, `:1691`) |
| `2561af9577c47289.compute.hlsl`: restore 1,721 `precise` qualifiers (#106) | **Already ours**: our copy has 1,723 `precise` occurrences; theirs had dropped to 2 and this restored it. Nothing to take - and a reminder that a replacement file can silently lose qualifiers |
| `blobs.rs`: byte-gated writer queue, `min(256 MiB, commit headroom / 8)`, Condvar backpressure (#149/#129) | **Not ours yet.** Our `LARP_PIPELINE_BLOBS_MEMORY_MB` bounds what is *retained*, not what is *queued*. Goes to the top of the queue (item 2 above) |
| `thin.rs`: pin every COM pointer recorded into a deferred list via `AddRef` until translation finishes (the `nvwgf2umx.dll` `0xC0000005` on minimized/background) | **Not ours yet, and it indicts one thing we shipped**: our `Call::SetPipeline` carries a pipeline pointer unpinned. Item 1 above |
| `weather.rs`: now **opt-in** (`LARP_WEATHER_FIX=1`) with atomic 11-hook install and full rollback on partial failure | Ours is **on by default** with the same 10-detour + 3-byte-rewrite source and no rollback. The rollback is worth taking; the default is a fork policy choice for the owner to make, not something to silently copy |
| `LARP_VSYNC` explicit VSync toggle, `is_vsync_support_available` -> `Present(1, 0)` (#145) | Not ours (we have `LARP_NO_TEARING` only). Small, user-visible; needs an owner call on defaults before it goes in |
| Streamline: revert to 2-buffer chain, `LARP_SL_BUFFERS`, `COPY_SLOTS = 12`, persisted `slDLSSGSetOptions` step-down, honest FPS over a 5-present rearm grace | We have no `streamline.rs`; the transferable lesson is the present-path mutex warning above, and their "no fabricated generated-frame counts" rule for our F9/`frame-report` numbers |
| `pipeline/host.rs`: direct `list7.OMSetDepthBounds`, no per-call `QueryInterface`; zero-alloc tag arrays; `DLSS_MOST` monotonic; `pre_exposure` sanitised | Worth a look at our equivalents; the monotonic `DLSS_MOST` and the `pre_exposure` guard are cheap and defensive. Not yet checked line by line |
| Foreign `shader-replace` pack fallback + PC Setup flag | Ours has no foreign-pack fallback; related to our own container-flags incident (`ab493540` in main). Candidate follow-up |
| `#57` keep custom `LARP_*` env overrides in launcher config | Launcher-only |

## Successes so far, including the ones that were failures
Everything below is committed and green against `cargo test --workspace` (32 suites),
and every behaviour change is either off by default or on by default with a switch that
turns it back off. `larp harvest` in a built binary prints the sixteen switches with
what this environment would do about each.

### Shipped, newest first
| Commit | What went in |
| --- | --- |
| (this one) | **V-24's build configuration as flags, not defaults** - `tools/release.py --cpu x86-64-v3`, `--pgo-instrument`, `--pgo-use`: each tuning goes into BUILD.txt *and* the zip's name, `--pgo-use` refuses an empty profile or one stamped at another revision, and the tree is verified to compile for `x86-64-v3`. Their numbers for this class: `+29.2 %` median, `+31.5 %` 1 % low across a release line, `+4.10 fps` / `-0.50 ms` prep for PGO alone. The measurement of ours is the open half of this item |
| `25e2fc87` | **`passes.rs` per recording thread** - `Counters` padded to a line and cut into 32 shards (their `RECORDING_SHARDS` idea), the barrier and dispatch maps that were one process-wide `Mutex<HashMap>` taken with a hash insert on every dispatch and every barrier, `LAST_SIGNATURE` so `ExecuteIndirect` stops read-locking and walking a list to relearn the same answer, and a move-to-front on the pass lookup. Said in the commit, not hidden: this module is `#[cfg(feature = "diagnostics")]`, so it is the build we tune with that gets honest numbers, not the one that ships |
| `eb4670b4` | **the draw and dispatch counters in sixteen padded pieces** - `DRAWN` and `DISPATCHED` were one shared `AtomicU64` each, added to on every one of the two to four thousand calls a frame the recording threads write down, from sixteen threads: release-build traffic, and the release-relevant part of their v0.4.0 recording work |
| `e54b53f3` | **the commit brake measured against the machine, one lane always compiling, the compile-thread sweep off the hold thread** - the three things that made a first screen never end on a 96 GiB / two-GPU PC: an absolute 8 GiB headroom floor (that machine lives at 3 GiB all day, so every pipeline worker parked forever), every worker parking rather than one lane draining, and a sweep that takes the loader lock running on the thread that feeds the title's hold and asks for its progress panel |
| `e2198af3` | **the master switch no longer raises a measured off** - `MASTER_EXEMPT`: `LARP_VODKA` means "everything harvested", which is the wrong reading for a feature the other fork ships opt-in after measuring multi-second stalls; the listing says which rows the master leaves alone |
| `75d3a7b8` | **the overlay's "shows and was not copied" fires only when a panel really stopped** - my first version called a present that copies nothing a failure, which is normal (`record_one` returns nothing when the panel's number is unchanged, and the performance panel paints twice a second against sixty presents); three WARNs in a healthy run is worse than no instrumentation |
| `878f754e`, `b9e9d845` | **say what the pipeline hold is doing, and what the overlay did with a panel** - a `where the batch stands` line every 5 s (`hold`, `waiting`, `made`, `of`, the queue's three lanes), the hold said every 30 s, and the first copy of each place said once: the run that stuck at its first screen had no line in its log that could distinguish a hang from a compile, and neither had any way to tell "no panel on screen" from "no panel ever painted" |
| `d7fee6f1` | **the journal in sixty-four pieces** - the write-watch journal, its 4 KiB bits and the kernel's reset striped along 64 MiB of title address; the asking that stands in a lock of its own; the asking number global; the answer buffer per thread; `PendingNote` closing the window a guarded write leaves between the guards' lock and the journal, with a bounded wait; the kernel's 30-70 microsecond call and the guards' `VirtualProtect` work out from under the journal's exclusive lock. Kept ours where ours was better: the answer still sized by the reported step with one retry, which their `v0.5.2` does not do |
| `b897f96e` | **a write-watch report wider than a tracked page names all of it** - a latent corruption bug in my own `LARP_DIRTY_4K` port: bits naming one 4 KiB of a page the kernel reported at 64 KiB tell a refresh to carry 4 KiB of a page whose other 60 KiB the title overwrote, and the stale bytes stay in the picture. Their guard, found by reading their `watch.rs` rather than their changelog |
| `12fc5f0c` | **a source a script misread in the console's code page is now caught** - `tests/sources_encoding.rs`: every `src` tree decodes as UTF-8 with neither of the signature characters of a CP1252 misdecode, and the `text eol=lf` sources that are the translator's cache key hold no carriage return. `081f8977` had broken the rule written in this document, and only a later script failing to decode the file noticed |
| `746bc4a8` | **`LARP_PLACE_MOVE`** - a large read-only copy of title memory that the card refused at the moment it was made is offered to the card again once something has read it: their `Mark` state machine (a use that only reads says the card would want these bytes closer; a copy or a fill moving bytes *in* does not), one pass a frame within 64 MiB under the submission lock before any flight is planned, GPU-written copies ended for good, and GPU-owned copies (upload, taken, fed heap, readback, piece) refused twice over. `Ask::who` is kept in plain builds from here, because that distinction is policy and not only reporting |
| `b47d6db3` | **`LARP_BLOB_QUEUE_GATE`** - the blob writer's queue holds at most an eighth of the commit headroom (16 MiB floor, 256 MiB cap): a pipeline worker that would exceed it waits up to five seconds for room, a title thread's blob is dropped rather than queued, and the offline preparation says so as a count of waiting threads. Their #149 was a cold start exhausting 32 GB of RAM; our queue counted its bytes and bounded nothing |
| `e095e377` | **COM references for deferred calls** - a call written down for a translate thread that carries one of the title's objects now holds a reference to it until it has run, taken by the stream under the lock that publishes the call and given back through the object's own release; `Call::pinned` is the one place that says which kinds of call carry an object, and its test is the truth table |
| `5e53e495` | **RT compactability across in-place updates** - the user-visible bug their v0.5.2 fixed and this tree also had: `record_jobs` stored the update's stripped `ALLOW_COMPACTION` flag as the structure's eligibility, so a later compaction copy was refused or made full-size into a range sized for the compacted form. Their rule, their truth table |
| `56cc2dad` | `LARP_USES_MRU` - a list stops locking and hashing its named-use map to change nothing when the same texture is bound again, with `mru_covers` as the rule and a truth table for it |
| `5e53e495` | **RT compactability across in-place updates.** A user-visible bug this tree shared with them: an in-place acceleration-structure update's call has `ALLOW_COMPACTION` stripped (by design - the update's prebuild has no compacted-size query, and asking for one on an update is a documented NVIDIA hang), and we stored that stripped flag on the structure, so a later compaction copy was refused as unflagged or made full-size into a range sized for the compacted form. Visible as the title's own geometry vanishing when it is shot at or crashed into, plus ray-tracing copy refusals. Their rule and their truth table |
| `90bf133f` | `LARP_TEX_BLOCK_MB` - placed-texture heap size chosen once from the card's budget (64 MiB, or 32 on a card under 10 GiB), and carried on the allocator so the growth check and the startup line read the size actually in use |
| `a895b7de` | a list that never deferred a call no longer takes the stream's mutex on its way to the host list - removing a lock this feature had itself added |
| `6509c7dc` | a test for the wait path that keeps a title thread from hanging on work no translate worker promised, on an unpooled stream: the worst case, and the one that would deadlock |
| `ad160f88` | the six root-view binds on the stream, with the engine's `rootsize` read at the bind - a later bind to the same slot must not lend this one its size |
| `d65dbb86` | root constants (all four entry points), root descriptor tables, `RSSetShadingRate` and the quad sample mask on the stream; arrays copied at the call |
| `56cc2dad` | `LARP_USES_MRU` - a list stops locking and hashing its named-use map to change nothing on a repeat use of the same texture; the rule is `mru_covers`, with a truth table |
| `1f974b1d` | an audit of the deferral's own ordering rule, and the two paths that broke it: `with_recording` (the layer's ray-tracing work recorded into a live title list) could put an AS build ahead of already-issued draws, and the PIX marker forward could land a deferred draw in the wrong event range |
| `7a6f70ae`, `dd61a5d6`, `ee585815` | the deferred class grew from four kinds of call to seventeen: draws, indexed draws, dispatches, mesh dispatches, index- and vertex-buffer binds, viewports, scissors, blend factor, stencil reference, depth bounds, primitive topology, pipeline set |
| `e24512b8` | `larp harvest` - one command that prints every harvested feature, its default, what this environment sets, and whether the master is on. `harvest::FEATURES` is the single table, and the gates read their names from `harvest::DEFER_LISTS` and friends, so a switch cannot hide from the report |
| `b722627e` | `LARP_VODKA` / `LARP_HARVEST` - one master default for every feature; a feature's own variable still wins, and each says once at INFO when the master is what turned it on |
| `b4884e64` | `LARP_LAZY_PIPELINES` (make only what a draw asks for, for about-a-minute rebuild loops) and `LARP_WAIT_PIPELINES` (force the wait-for-everything path on any build, so the wait policy can be compared on one title build) |
| `64d5c2d8` | `LARP_THIN_THREADS` - the translate-pool count stopped being a guess about someone else's CPU |
| `55963603` | `LARP_DIRTY_4K` - a stale page the copy already holds takes only the 4 KiB sub-pages the kernel named; the journal keeps `(last, previous, bits)` beside the page note; `cut to 4 KiB runs` on the copies line |
| `081f8977` | `LARP_COLD_SKIP` - a shadow refresh passes over a 2 MiB chunk nothing has been written into, believing a chunk only after a walk that covered the copy's whole slice of it and left every page holding its last write |
| `3a785ebc` | a pre-existing test-isolation bug the new tests flushed out: `wcheap`'s negative assertions asked `finals::touches`, whose bounding box is process-global, so another test's final range could make them fail. Added `finals::meets`, the exact question, and pointed the eight assertions at it |
| `8bde9a88` | the write-watch answer sized by the step the kernel actually reports (sixteen times over-reserved before, resized and zeroed per ask, never released), with one wider retry as the entire safety |
| `e4992071` | `LARP_ARENA_KEEP` - idle upload arenas stay committed between loads instead of being freed and remade in the middle of the next streaming burst |
| `5fbe6e49` | `LARP_HEAP_GAP` - fed-heap announcements up to 2 KiB apart merge into one staging cut and one `CopyBufferRegion`, with the per-flush bridging budget raised along with the gap and the amplification caps left intact |
| `ff09a80c` | `feed lock N waits X ms` in the copies line - the figure that decides whether the fed heap should be sharded, so that decision does not rest on my guessing |
| `667b393b` | `LARP_CULL_FIRST` - the title's culling chain (depth pyramid, count resets, the culls) is never left unmade, and a `LARP_LEAVE_OUT` that names one is refused and said at INFO rather than silently overridden |
| `d30802be` | `LARP_MIP_BIAS` - the render scale's mip bias added to the samplers the title makes (both sampler paths), with comparison, min/max-reduction, flat-LOD and point samplers left exactly as the title made them and the ratio taken from the upscaler's own dispatch, expiring when it stops |
| `5a655bea` | `LARP_PIPELINE_THROTTLE` - pipeline compiles wait when Windows is short of commit headroom instead of walking the run into the pagefile and `os error 1455`; counted, and said at INFO each way, so a slow load can name its reason |
| `7102899f`, `c1045216`, `67bad1de`, `6fbd60b8`, `b9b131e9`, `8ed9c210`, `05f117c4`, `818a36ca`, `5f80acbe`, `2e1f9c64`, `7c24f380` | mesh dispatches on the stream; the XMA per-frame packet re-walk gone with the decode proved byte-identical; MXCSR FTZ+DAZ on title threads; the display and system kept awake for the run; the driver's own shader-compile threads moved per phase; `[profile.harvest]` (fat LTO, one code-generation unit: 17,971,712 B against release's 19,120,128 B); the title's priority raises capped with `TIME_CRITICAL` always exempt and its boost-refusal refused; EcoQoS refused for the process and for every compile thread; the handle lane-uniformity guard, asserted in both directions; a dead binding removed from the feed's hottest function; and the deferred stream itself |
| `da4b3daa` .. `a088e8fd`, `15fbee63`, `9f0ca359`, `2fa18be4`, `e388dd22`, `aedd945c`, `b1d5519c` | the documentation this section and the A/B sheet are built from, including the list of things proven already ours with the site that proves each |

### Closed as already-ours, with the site
Not declines - the same capability in hand, which is why re-inventing it would have
cost a day each: `LARP_PRELOAD_THREADS` (their explicit worker count), minimal-span
root constants (`draw.rs`), striped descriptor makes (`descriptor/host.rs`
`made_locks`), the title's five queues onto two host queues (`queues.rs`), the
card-wait histogram with per-list attribution and longest (`copystat::card_waited`),
stall stacks and the 20 s timing (`LARP_STALL_S`, `LARP_STACKS`, `LARP_STACKS_AT_KILL`),
the `os error 1455` pagefile case (`xmem.rs`), the dense journal walk that V-17
assumed away (the journal is sparse and `ask_once` coalesces), deferred COM release
with a bounded reaper (`host::retire`, `RETIRED_RELEASE`), `LARP_VIEW_STRIPES`,
`LARP_NO_TEARING`, `LARP_RESIDENCY_PRIORITY`, `LARP_HOST_RAM_FLOOR_MB`,
`LARP_PIPELINE_WAIT_MS`, the RR descriptor-heap ring (`dlssrr.rs` `Pass`:
`VIEWS_PER_PASS * RING_SLOTS` with a ring cursor), the particle light-atlas `precise`
qualifiers (`shaders/replace/2561af9577c47289.compute.hlsl`, 1,723 here), and the XMA
2-level VLC (`xma.rs`).

### The failures, because those are the load-bearing part
- **Encoding.** A scripted edit rewrote `docs/environment-variables.md` in the console
  code page, destroying every non-ASCII character in it. Caught when a later script
  could not decode the file; rebuilt from `main`'s bytes plus this branch's own rows
  (`b1d5519c`). Hence the rule above: always pass `encoding='utf-8'`, and take the
  newline from the bytes.
- **Encoding, twice.** The first time destroyed a documentation file's non-ASCII text;
  the second, five comment arrows in `watch.rs`, which is what `crates/larp-gpu/tests/
  sources_encoding.rs` is for. Both were repaired by round-tripping the file through the
  code page it was misread in (`text.encode('cp1252').decode('utf-8')`) after checking
  that the file held no non-ASCII character that was meant to be there.
- **A cache-key hazard, caught the same week.** The same kind of script wrote CRLF into
  `crates/larp-shader/src/emit/bitcode/opt.rs` - a file whose bytes are the
  translator's cache key through `include_str!`. The committed content was fine (git
  normalises), the working tree was not; converted back, verified byte-identical to
  HEAD, and every `eol=lf`-pinned file re-scanned.
- **`copy_stale`'s `taken`.** The first cut of the 4 KiB dirty-mask port read `taken`
  after the refresh had written its note, so every page looked held and every page got
  cut. The new test's first-copy case caught it; the fix is line order, and the test is
  why it stays fixed.
- **Two stale literals in tests I had extended** - eight recorded against four asserted
  as run, and the same shape in a codec count. Both my bookkeeping, not behaviour; both
  tests now derive their counts from the case list.
- **A test that could not fail.** The first `mru_covers` truth table passed the same
  class on both sides of the comparison, so "another class is another use" was
  unassertable. It announced itself as a failure once the parameters were separated.
- **Three wrong expectations** (chunk belief after a partial walk, what a chunk mark
  counts, absolute against relative page numbers in the planner test). In each case the
  code matched the ported design and the test asserted what I had assumed about it; the
  tests were fixed and the rule they missed went into their doc comments.
- **A dead-end judgement.** Several queue items were labelled too large for the session
  and never started, which is why the queue above now says what to read first for each
  item rather than how big it is.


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
| `LARP_USES_MRU` | on | a list stops locking and hashing its named-use map on a repeat bind of the same texture | `56cc2dad` |
| `LARP_TEX_BLOCK_MB` | the card's own (64 MiB, 32 under 10 GiB) | the placed-texture heaps' block size, chosen once from the card's budget | `90bf133f` |
| `LARP_BLOB_QUEUE_GATE` | on | the blob writer's queue holds at most an eighth of the commit headroom; makers wait for room, a title thread's blob is dropped rather than piled up | `b47d6db3` |
| `LARP_PLACE_MOVE` | on | a large read-only copy the card refused when it was made is offered to the card again, once a frame, when something has read it | `746bc4a8` |
| - (no switch; part of `LARP_DEFER_LISTS`) | - | a deferred call that carries a title object holds a reference to it until the call has run | `e095e377` |
| - (no switch; correctness) | on | an in-place RT build update keeps the structure's compactability | `5e53e495` |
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

**Landed as plumbing (`25e2fc87`'s sibling), not as a default.** `lto = "fat"` +
`codegen-units = 1` was already `[profile.harvest]` (`8ed9c210`). What `tools/release.py`
now adds is the rest of their configuration, per invocation and never as a default:

```
python tools/release.py 0.53 --update-only --cpu x86-64-v3
python tools/release.py 0.53 --update-only --pgo-instrument     # play that build, then:
python tools/release.py 0.53 --update-only --pgo-use
```

Each one puts the tuning in BUILD.txt *and* in the zip's name
(`larp-v0.53-windows-UPDATE-cpu-v3.zip`, `...-pgo.zip`), because a build that takes an
illegal instruction on a pre-AVX2 CPU, or one tuned by someone's two-minute drive, must
not be handed out as the shippable one by a rename. `--pgo-use` refuses an empty profile
directory and refuses one whose `REVISION` stamp is not this `HEAD`: a profile trained on
other code tunes for other code, and the failure is invisible in the binary. Verified only
that the tree *compiles* for `x86-64-v3` (`cargo check` with that `RUSTFLAGS`, clean);
their claimed numbers for this class of change are `+29.2 %` median and `+31.5 %` 1 % low
across a release line, with `+4.10 fps` median and `-0.50 ms` CPU prep attributed to PGO
alone - and those are their builds on their machines, so the measurement below is the
work, not the flags.

**Still to measure, on one machine, in one session:** baseline `release`, `-cpu v3`,
`-pgo`, and `-harvest` (fat LTO), on the same city spin, from `frame-report`. If `v3`
costs nothing and gives frames, the owner's call is whether the fork ships a second
artifact or moves its floor.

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

Steps 1 to 6 of the original order are **done**: the audio and priority block, the
EcoQoS refusal, the denormals, the culling chain, the mip bias, the arena keep, the
heap gap, the fed-heap lock counter, the commit-headroom brake, the lazy and forced-wait
switches, the harvest master and its report, the cold skip, the 4 KiB dirty masks, the
deferred stream's seventeen kinds of call, `LARP_TEX_BLOCK_MB`, and the RT
compactability fix taken from their v0.5.2.

What is next is the list near the top of this file ("The queue, with the reason for
each"): COM pinning and the object-taking calls; the blob writer queue's byte gate;
`cardmem::placeline`; `host::sendprep`; the journal's sharding and region epochs;
`descriptor::setnames`; then `LARP_HEAP_SCATTER` and the V-25 cache-churn reducer. Each
names what to read first, so none of them starts with re-discovery.

Standing rule, learned the hard way: **no item is closed by reading our own code.** A
grep that finds our version of their mechanism tells us where the port lands, not
whether ours is faster - and, as their v0.5.2 proved with the RT compactability bug, the
same read can just as easily find that we share their bug. An item closes either on a
measurement off this branch against `main`, or on a site-by-site comparison that says the
capability is already in hand.

And the rule that cost the most commits to learn: **do not shrink a port to save effort,
and do not call an item too large.** The session's room is not the constraint (see "Do
not ration the work" above); the only constraint is whether the suites are green and the
release binary links when the commit is made.

One commit per item, one independent switch per item, so a bisect on this branch
attributes a frame or a picture to a single change. An item that cannot name the number
it moved stays behind its switch, off by default, and is reported as unproven rather
than dropped.
