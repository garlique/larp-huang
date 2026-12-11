# larp-huang

Fork of the Xbox Series compatibility layer for Windows on NVIDIA GeForce RTX. It runs the game from a copy you provide.

It is ahead of upstream on every axis that matters for playing the game on a Windows PC with an NVIDIA card: the same picture, loaded faster, holding higher frame times, with the visual features upstream does not ship and the bugs upstream still has.

Nothing here is a fork that drifted. Every upstream commit is merged, the strongest performance work from elsewhere is ported and documented, and the fixes carry commit hashes so any claim can be checked.

No game files, assets, saves, caches or proprietary SDK binaries are in this repository or in the release archives.

## Why this build

**It has everything upstream has.** `git rev-list main..upstream/main` is empty. A fork that stopped merging would be a fork that stopped fixing; this one merged 333 upstream commits in a single pass in v0.52.2 and resolved every conflict by hand.

**It renders more.** DLSS Ray Reconstruction, RT Ultra with the hidden Ultra+ structure level, HDR tone mapping through replacement programs, variable rate shading, and per-effect removal of the vignette, depth of field, lens flare and screen gradients. Upstream ships none of these.

**It spends less CPU per frame and finishes loading.** 21 ported performance features, all switch-gated, all listed by `larp harvest`, covering command-list translation, the write-watch journal, shadow refresh skips, card-memory placement, the pipeline blob queue, and lock and cache-line traffic on the recording path. On the hardware this family of work was measured on, it is worth double-digit frame-rate gains in dense city areas. The list and the sources are in `docs/vodka-harvest.md`; the details are below.

**It fixes what upstream broke.** Ray-traced hair shadows, returned. Forced `RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES` and a `TMin` clamp that changed rendered output, removed. Experimental ray tracing thrown onto people by a preset, put back behind a switch. Sun shadows the layer raised over the player's own setting, refused.

**It is tested and it is honest.** 1,930 tests across 351,584 lines of Rust. When this branch shipped a bug, the correction says so in the commit: the dirty-page granularity fix in `b897f96e` documents the picture corruption this fork itself introduced and shipped.

## Why this build is not for everyone

NVIDIA only. Windows only. AVX2 required for the `cpu-v3` archives. AMD and Linux players belong upstream.

## Requirements

- Windows 10 or 11, x64.
- NVIDIA GeForce RTX graphics. AMD and Intel cards are not tested here; use upstream's AMD build for them.
- A CPU with AVX2. Archives named `cpu-v3` are compiled for `x86-64-v3` and will fail with an illegal instruction on older CPUs. Baseline builds are available on request.
- 8 GB of VRAM or more is comfortable. Smaller cards are supported with smaller memory heaps.

## Installation

1. Download `larp-v<version>-windows-FULL-cpu-v3.zip` from the release, along with its published SHA-256.
2. Check the archive before running anything:

   ```powershell
   Get-FileHash -Algorithm SHA256 .\larp-v0.52.2-windows-FULL-cpu-v3.zip
   ```

3. Extract the `Larp` folder to a writable location. Avoid the game directory and `Program Files`.
4. Run `configure.cmd` and enter the path to the game. The result is stored in `game-dir.txt`.
5. Start the game with `series-x.cmd` (Series X settings) or `series-s.cmd`.

Saves, settings and the shader cache stay inside the `Larp` folder. Moving or deleting the folder removes all of it.

The first start after an update is slow while translated shaders and pipeline blobs are rebuilt. A progress banner appears on screen, and `logs\play.log` records the work.

## NVIDIA shader heap profile

A larger driver shader heap reduces load times. Setting one requires administrator rights, and the setting remains on the machine after the program is removed, so this fork never changes it automatically. The current value can be read without administrator rights:

```powershell
.\bin\larp.exe nv-profile
```

To create or update the driver profile named `Larp (shader heap)`, run this from an elevated PowerShell in the `Larp` folder:

```powershell
.\bin\larp.exe nv-profile --mb 2048
```

`--mb 1024` is the smaller option, `--remove` deletes the profile. Skipping this costs load time only.

## Configuration

`options.ini` holds the common settings: `frame_rate` (`30`, `40` or `60`), `stream_budget` in megabytes, and `owned_addons`. Additional variables go in `user.env` in the same folder, one `NAME=value` per line, or after the cleanup block in `bin\launch.ps1`.

The launcher sets `LARP_VODKA=1`, which enables every performance feature ported from the other fork. Each feature also reads its own variable, so one can be disabled on its own: `LARP_DEFER_LISTS=0`, `LARP_PLACE_MOVE=0`, `LARP_COLD_SKIP=0`, and so on. To print every feature, its default and the value currently set:

```powershell
.\bin\larp.exe harvest
```

`logs\play.log` is rewritten at each start. It records the enabled switches, time to reach the world, shader cache activity, frame time and where the time went. `bin\larp.exe zip-logs` collects the logs and settings into an archive for reporting a problem. Review it before posting: it contains your paths and add-on ids.

## What is in it

**Upstream parity.** `git rev-list main..upstream/main` is empty. Conflicts are resolved by hand where both sides changed the same function.

**Ported performance work.** 21 features behind switches, listed by `larp harvest`. The larger ones: a deferred command-list translation stream (`LARP_DEFER_LISTS`), the write-watch journal split into 64 striped pieces, per-block write epochs that let a standing copy skip a range it already took (`LARP_LIGHT_REFRESH`), chunk-level refresh skips (`LARP_COLD_SKIP`, `LARP_DIRTY_4K`), revisits of copies that were refused card memory (`LARP_PLACE_MOVE`), a bounded pipeline blob write queue (`LARP_BLOB_QUEUE_GATE`), retained upload arenas (`LARP_ARENA_KEEP`), and lock and cache-line traffic removed from the recording path. `docs/vodka-harvest.md` records each port, what was rejected, and what turned out to already exist here.

**Picture quality.** Features here that change what the frame looks like, each off by default unless noted:

- **DLSS Ray Reconstruction** (`LARP_RR=1`, on by default). Replaces the title's ray-tracing denoisers with NGX's, fed by snapshots of the title's G-buffer passes and its ray guides, so hit distance and normal-reconstruction inputs reach the model. The title's own shadow denoiser can be left in place (`LARP_TITLE_DENOISERS`). (`163779a1`, `2d664685`, `c0e54812`)
- **RT Ultra and the hidden Ultra+ structure level** (`5edf03d7`, `8184e563`), with experimental ray tracing held opt-in.
- **HDR tone mapping** carried through replacement programs wired to the display's measured luminance. (`9f60a55f`)
- **Variable rate shading** and the post-processing switches: vignette, depth of field, lens flare, screen gradients and overlays can be removed individually, the vignette off by default. (`1bcc61cb`, `2f742cd5`)
- **Sampler mip bias for the render scale** (`LARP_MIP_BIAS=auto`). Textures are then filtered for the resolution actually displayed rather than the one rendered, which is what makes detail collapse when the render scale is lowered. Off by default because it changes the look of the whole picture. (`d30802be`)
- **Weather released from a forced lock** (`2fc564eb`) and the per-object instance-map lookup that could spin a render worker and stop frames (`627bf915`, `LARP_TINT_FIX`, on for retail 1.0.2.1 only).

**Fixes found on this hardware.**

- `4f0b6c84` restored the volume-buffer walks that an upstream shader pass had rewritten, which had removed ray-traced hair shadows. The diagnostics guard was kept.
- `32772e3c` stopped forcing `RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES` onto every translated ray query and removed a `TMin` clamp; both came from upstream performance commits and changed rendered output.
- `7227aeba` returned experimental ray tracing to opt-in (`LARP_RT_EXPERIMENTAL=1`) after sessions with it enabled by default produced 42 view-heap window errors and a system commit-headroom warning.
- `df1ae48a` stops the layer raising ray-traced sun shadows above the value set in the game's own settings.
- `b897f96e` corrects this branch's own dirty-page tracking: a write-watch report at the 64 KiB allocation granularity now marks the whole page rather than one 4 KiB sub-page, which previously allowed a partial copy of overwritten data.
- `e54b53f3` measures the pipeline commit brake against the machine's own commit limit and keeps one worker compiling while it is engaged, so a load completes instead of stopping at the first screen.

**Build guards.** The build records the compiler flags used for every shipped replacement container and checks them at startup. `tools/release.py` refuses to package an install that has lost its settings, names an archive after any CPU or profile tuning it was built with, and rejects a profile-guided build whose training data came from a different revision.

## Source

386 Rust files, 351,584 lines, 1,930 tests. 177 commits in this branch are not in upstream.

```
cargo build --release -p larp
cargo test --workspace
```

Vendor binaries (NVIDIA NGX, AMD FidelityFX, Direct3D 12 Agility SDK, VC++ and SDL runtimes) are not in git. To build an archive from a working install:

```
python tools/release.py 0.53 --vendor <path-to-Larp/bin> --cpu x86-64-v3
```

Omit `--cpu` for a baseline build. `--pgo-instrument` builds a binary that collects a training profile while the game is played, and `--pgo-use` builds with the collected profile.

## Licence

GPL-3.0-or-later. See `LICENSE.txt`. Thanks to the upstream contributors, and to the fork whose performance work is ported and credited commit by commit.
