# larp-huang

Fork of the Xbox Series compatibility layer for Windows on NVIDIA GeForce RTX. Bring your own game. It is ahead of upstream on every axis that matters for playing the game on a Windows PC with an NVIDIA card. Better image, loads faster, holding higher frame times, with the visual features upstream does not ship and the bugs upstream still has.


## Why this build

**It has everything upstream has and then 50k lines on top handling all sorts of shit larpcity doesn't.** Personal fixes of larpcity/larp regressions, added features. Merged community features from vodka (minus their dogshit rendering regressions which I deem unacceptable, half of the magic of GTA VI is the visuals) and others, while carefully preserving and improving fidelity (vodka nukes it in favor of framerate with a draw distance of 5 meters). DLSS Ray Reconstruction, RT Ultra with the hidden Ultra+ structure level, RenoDX HDR tone mapping through replacement programs, variable rate shading, removal of the vignette, depth of field, lens flare and screen gradients. Weather fix, ultimate content unlock. Upstream ships none of these.

**It spends less CPU per frame (but dont expect miracles, work in progress) and finishes loading faster**, covering command-list translation, the write-watch journal, shadow refresh skips, card-memory placement, the pipeline blob queue, and lock and cache-line traffic on the recording path. On the hardware this family of work was measured on, it is worth double-digit frame-rate gains in dense city areas.

**It fixes what upstream broke (they broke a lot of shit)**, raytraced hair shadows on higher raytraced settings, cloud rendering was corrected to be in line with cnf (massive regression on larpcity's part), generally bringing the visual fidelity closer to what it is on console and surpassing it if you have the HW to push it (this game is mostly CPU and mem/pcie bound). Forced `RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES` and a `TMin` clamp that changed rendered output, removed. Experimental ray tracing can be enabled if you want the extra oompf.

## Why this build is not for everyone

NVIDIA and Windows only. AMD and Linux players belong upstream or elsewhere. I'd love to help, but I don't have an AMD GPU.

## Requirements

- Windows 10 or 11, x64.
- NVIDIA GeForce RTX graphics. AMD and Intel cards are not tested here; use upstream's AMD build for them.
- A CPU with AVX2 if you want to use the AVX2-utilizing build.
- 8 GB of VRAM or more is comfortable. Smaller cards are supported with smaller memory heaps.

## Installation

1. Download from the release, along with its published SHA-256.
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

A larger driver shader heap reduces load times and avoids inevitable crashes (DO THIS!). Setting one requires administrator rights, and the setting remains on the machine after the program is removed, so this fork never changes it automatically. The current value can be read without administrator rights:

```powershell
.\bin\larp.exe nv-profile --mb 2048
```

`--mb 1024` is the smaller option, `--remove` deletes the profile. Skipping this leads to crashes.

## Configuration

`options.ini` holds the common settings: `frame_rate` (`30`, `40` or `60`), `stream_budget` in megabytes, and `owned_addons`. Additional variables go in `user.env` in the same folder, one `NAME=value` per line, or after the cleanup block in `bin\launch.ps1`.

The launcher sets `LARP_VODKA=1`, which enables every performance feature ported from the other fork. Each feature also reads its own variable, so one can be disabled on its own: `LARP_DEFER_LISTS=0`, `LARP_PLACE_MOVE=0`, `LARP_COLD_SKIP=0`, and so on. To print every feature, its default and the value currently set:

```powershell
.\bin\larp.exe harvest
```

`logs\play.log` is rewritten at each start. It records the enabled switches, time to reach the world, shader cache activity, frame time and where the time went. `bin\larp.exe zip-logs` collects the logs and settings into an archive for reporting a problem. Review it before posting: it contains your paths and add-on ids.

## Source

386 Rust files, 351,584 lines, 1,930 tests. 177 commits in this branch are not in upstream.

```
cargo build --release -p larp
cargo test --workspace
```

Vendor binaries (NVIDIA NGX, AMD FidelityFX, Direct3D 12 Agility SDK, VC++ and SDL runtimes) are not in git. To build an archive from a working install:

```
python tools/release.py 0.5x --vendor <path-to-Larp/bin> --cpu x86-64-v3
```

Omit `--cpu` for a baseline build. `--pgo-instrument` builds a binary that collects a training profile while the game is played, and `--pgo-use` builds with the collected profile.

## Licence

GPL-3.0-or-later. See `LICENSE.txt`. Thanks to the upstream contributors, and to the fork whose performance work is ported and credited commit by commit.
