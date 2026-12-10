# CLI Commands & Environment Variables Reference

---

## 1. CLI Subcommands (`larp.exe`)

Use the global `--lang <TAG>` option to choose the display language for a command, for example `larp.exe --lang fr config`. An explicit tag takes precedence over `LARP_LANGUAGE`. Use `auto` for the system language.

| Command | Description |
|---|---|
| `larp.exe inspect <PE> [--imports] [--exports]` | Shows a PE image's headers, sections, imports, TLS, and build ID; the optional switches list imported or exported functions. |
| `larp.exe census [PATH ...] [--strict] [--missing]` | Summarises import coverage under the supplied paths, defaulting to `LARP_GAME_DIR`; `--strict` excludes host pass-through and `--missing` lists uncovered imports. |
| `larp.exe lib-exports <LIB> [--list]` | Lists export pairs described by an import library; `--list` prints every pair instead of counts per DLL. |
| `larp.exe shader-info <PATH ...> [--verbose] [--disasm]` | Finds shader containers in files or directories (including uncompressed engine archives); `--disasm` also prints decoded native instructions and implies `--verbose`. |
| `larp.exe translate <PATH ...> [--validate] [--pipelines] [--list] [--jobs <N>]` | Translates shader containers and SGD5 files; `--validate` checks DXIL, `--pipelines` also creates host D3D12 pipelines, and `--jobs` sets worker threads (default: logical core count). |
| `larp.exe run "<game_exe>" --execute [--console series-x\|series-s] [--stream-budget <MB>] [--card-budget <MB>]` | Runs the title (normally invoked via `series-s.cmd` / `series-x.cmd`). `--stream-budget` caps memory for streamed textures and geometry. `--card-budget` caps the GPU memory budget used by the layer at the lower of the requested and system budgets. Each accepts 1 to 1,048,576 MiB and overrides its saved setting. |
| `larp.exe nv-profile` | Shows the current NVIDIA driver shader heap (`0x001ABC0F`) setting for `larp.exe` (no Admin needed). |
| `larp.exe nv-profile --mb 2048` *(or `1024`)* | Creates/updates the `"Larp (shader heap)"` NVIDIA driver profile (run from **Administrator** PowerShell/CMD). |
| `larp.exe nv-profile --remove` | Removes the `"Larp (shader heap)"` NVIDIA profile (requires Administrator). |
| `larp.exe startup-report` | Prints startup timings without opening the game. Uses the newest `logs/play.log` in the current folder, the executable folder, or the package root above `bin/`. Use `--log FILE` only for an archived log or a custom location. See [startup troubleshooting](setup-and-quickstart.md#startup-timings). |
| `larp.exe zip-logs` | Bundles the `*.log` and `*.txt` files from `logs/` and `bin/logs/` (kept under those paths in the archive, so two `play.log` files stay apart), `options.ini`, `BUILD.txt`, `controls.ini`, `crashes.log`, `settings.ini`, and the text files beside the compiled pipelines (`static-samplers.txt`, `quad-pipelines.txt`, `drawn-pipelines.txt`, from `LARP_PIPELINE_CACHE_DIR` or `pipelines\` under the cache) into `larp-logs-<timestamp>.zip`. The zip goes to `Larp\logs\` when that folder exists, otherwise to the package root (`Larp\`). Common profile paths in text are masked. Review the archive before sharing. |
| `larp.exe config` | Displays active `LARP_GAME_DIR`, `LARP_CACHE_DIR`, and `LARP_DATA_DIR` paths. |

`larp.exe config` also checks that the cache and data folders are outside the source tree. See [FAQ #12](faq.md#12-where-are-the-cache-and-data-folders-and-can-i-move-them) for moving them.

---

## 2. Environment Variables (`LARP_*`)

The bundled `series-s.cmd` and `series-x.cmd` launchers clear inherited `LARP_*` variables. In the Windows NVIDIA [v1.3.1-rc.1](https://github.com/larpcity/larp/releases/tag/v1.3.1-rc.1) and rc.2 packages, create `Larp\user.env` beside `options.ini` and put one `NAME=value` setting per line (for example, `LARP_D3D12_DRED=1`). The launcher reads `user.env` after applying `options.ini`, then runs `user.ps1` from the same folder if present.

The Windows NVIDIA v1.3.0 launcher ignores both files. To override a variable on that version, set it after the cleanup block in `Larp\bin\launch.ps1` and reapply the edit after updating that script. Running `larp.exe run` directly inherits the shell environment.

### Owned Add-ons (`owned_addons` in `options.ini`)

`options.ini` carries one key that is neither a picture setting nor a budget: **`owned_addons`** — the store ids of the add-ons (durables) you bought on your own console account, separated by commas. `bin\launch.ps1` turns it into `LARP_OWNED`, XStore answers a licence question about a named add-on as owned and about every other id as not owned, and nothing is ever granted by pattern. Left empty, as a fresh install starts it, nothing is owned.

To learn the ids your own copy asks for, play once and run `harvest-owned.ps1` in the `Larp\` folder: it lists every add-on id `logs\play.log` says the title asked about, each with the answer it got, and changes nothing. `\.\harvest-owned.ps1 -apply` writes the ids answered not-owned into `options.ini` and keeps `options.ini.bak` first. A package built by `tools\release.py` ships that script and refuses to pack an install that has lost the key, so a reinstall keeps the wiring; the ids come from the install it was packed from, so empty the line before publishing a package for someone else.

> [!NOTE]
> These are licence *answers*, nothing more: larp installs and mounts no package of its own, so an add-on's own files have to be in the title's folder already. An in-game **download** or **install** offered by an add-on's own screen cannot work here.

### Input, Mouse & DualSense
| Variable | Values | Default | Description |
|---|---|---|---|
| `LARP_CONTROLS` | `auto`, `mnk`, `pad` | `auto` | `mnk` forces PC Mouse & Keyboard mode; `pad` disables Raw Input mouse capture; `auto` uses KB+M until a gamepad is used. |
| `LARP_SDL_PATH` | Folder containing `SDL3.dll` | Folder containing `larp.exe` | Sets where the optional SDL controller backend looks for its DLL. See the [controller guide](controls-and-input.md) for SDL and native DualSense support. |
| `LARP_CONTROLS_INI` | `<path>` | unset (searched) | Explicit `controls.ini` to load. Unset, it is searched at the Larp root and in `data\7952987A\`, beside `larp.exe`, then in the working directory. |
| `LARP_MOUSE_SENS` | float (e.g. `1.0`, `1.5`) | `1.0` | Mouse look sensitivity multiplier (can also be set in `controls.ini`). |
| `LARP_MOUSE_INVERT_Y` | `0`, `1` | `0` | Inverts vertical mouse look when `1`. |
| `LARP_WHEEL_SCROLL_INVERT` | `0`, `1` | `0` | Inverts scroll-wheel weapon/radio cycling direction. |
| `LARP_VEHICLE_AUTO_CENTER` | `1`/`on`, `auto`, `0`/`off` | `1` (on) | `0` keeps the vehicle camera where you left it (no auto-center); `auto` holds it free for 1.5 s after mouse motion, then auto-centers smoothly (build 1.0.2.1). Also `vehicle_auto_center` in `controls.ini`. |
| `LARP_KEYBOARD_DRIVING` | `0`, `1` | `1` in Classic PC, `0` otherwise | At the wheel, W / S are gas / brake, A / D steer, Space is the handbrake, and Shift / Ctrl lean (build 1.0.2.1). Also `keyboard_driving` in `controls.ini`. |
| `LARP_PROMPTS` | `auto`, `playstation`, `keys`, `xbox` | `auto` | In-game button icon style. `auto` with `LARP_CONTROLS=auto` follows the last device used (key caps for keyboard/mouse, PlayStation symbols for a DualSense/DS4, otherwise Xbox), switching prompts already on screen; with `LARP_CONTROLS=mnk`/`pad` it is chosen once at start (key caps with `mnk` or when no controller is connected, PlayStation symbols if a DualSense/DS4 is connected, otherwise Xbox); `keys` = PC keyboard key caps. |
| `LARP_DS_TRIGGERS` | `0`/`off`, `1`/`on`, `2`, `3` | auto (active while a PS pad is connected, including late-connected pads) | `1` forces the title's native PS5 adaptive triggers (`ps5_trigger`), dynamic light bar, R2 vehicle throttle notch, and PS5 rumble curve (build 1.0.2.1); `0` disables all hooks; `2` fixed strong test; `3` PS5 preset demo. Triggers are automatically released (`0x05`) and motors stopped on exit. |
| `LARP_DS_TRIGGER_STRENGTH` | `strong`, `medium`, `weak`, `off` | `strong` | Live adaptive-trigger force intensity scaling, matching the console trigger effect intensity setting. Also adjustable live in `F10 → Controls`. |
| `LARP_DS_TRIGGER_RUMBLE` | `wall` | dynamic vibration (`0x26`) | Scalar trigger rumble fallback style: default uses dynamic 28–80 Hz vibration (`0x26`); set `wall` for rigid feedback (`0x21`). |
| `LARP_DS_LIGHTBAR` | `#RRGGBB`, `off`, `blue`, `red`, `amber`, `magenta`, `white` | dynamic (title-controlled) | Overrides the DualSense LED lightbar with a fixed color (or `off` to disable the LED); leave unset to follow the title's live PS5 light bar (police lights, character colors). Also adjustable live in `F10 → Controls`. |
| `LARP_DS_TOUCHPAD` | `0`/`off`, `map`, `1`/`on`/`auto`, `split` | `auto` (map pan/pinch + gameplay D-pad swipes) | PlayStation capacitive touchpad features over native HID (DualSense USB `0x01`/BT `0x31` and DualShock 4 USB `0x01`/BT `0x11`). `auto`/`on`: world-map 1-finger pan and 2-finger pinch-zoom (build 1.0.2.1) plus gameplay 4-direction D-pad swipes; `map`: map pan/pinch only; `split`: also maps right-half touchpad clicks to `Menu` while left-half clicks stay `View`; `0`/`off`: disables capacitive gestures (physical click stays `View`). |
| `LARP_DS_HAPTICS` | `0`/`off`, `1`/`on` | auto (starts when a PS pad is connected, including late-connected pads) | Routes the title's `PadHaptics` mixer submix to channels 3–4 (the actuators) of the 4-channel USB DualSense audio endpoint via WASAPI (build 1.0.2.1). Channels 1–2 are zeroed, so the DualSense built-in speaker stays silent. Also toggleable in `F10 → Controls`. |
| `LARP_HAPTICS_GAIN_DB` | float dB, `-24` to `+24` | `8.0` | Gain in dB applied to the `PadHaptics` USB actuator stream; a value outside the range is clamped to it. Also adjustable live (`0` to `+14 dB`) in `F10 → Controls`. |
| `LARP_HAPTICS_LOG` | `0`, `1` | `0` | Logs `PadHaptics` mixer frame rates, drops, and peak levels every 5 seconds. |
| `LARP_PAD_EFFECTS_LOG` | `0`, `1` | `0` | Logs PS5 R2 vehicle throttle notch state transitions. |

### Display, HDR, Upscaling & Frame Generation
| Variable | Values | Default | Description |
|---|---|---|---|
| `LARP_RESOLUTION` | `<WxH>`, `4k`/`2160p`, `1440p`, `1080p`, `936p`, `720p` | title default | Selects the output size at startup (`3840x2160`, `2560x1440`, `1920x1080`, `1664x936`, `1280x720`; lowers Series X VRAM usage below 4K while auto-patching the UI pool). On retail build 1.0.2.1, `3440x1440` and `5120x1440` enable native ultrawide output. `LARP_NATIVE_OUTPUT` and `LARP_NATIVE_SIZE` take precedence, in that order. |
| `LARP_DISPLAY_MODE` | `windowed`, `borderless` (`fullscreen`/`exclusive`/`borderless-fullscreen` also accepted, all as borderless) | `windowed` | Enters borderless — a frameless window covering its monitor — at startup. `fullscreen` is not a separate exclusive mode: it posts the same borderless switch as `borderless`. |
| `LARP_FRAME_RATE` | `30`, `40`, `60`, or `<1..1000>` | unset (title's own) | Frame-rate cap the title aims for (the frame interval it asks for and the least step of its game clock). Wins over `settings.ini`. |
| `LARP_NO_TEARING` | `1`, `on`, `true` | unset (off) | Disables `DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING` and `DXGI_PRESENT_ALLOW_TEARING` even when the OS/driver supports them. Use when focused borderless/direct-flip presentation shows a tear band; leave unset when relying on VRR. Does not change the frame-rate cap. |
| `LARP_DARK_TITLE` | `auto`, `1`, `0` | `auto` | Applies Windows 10/11 dark title bar (`auto` follows system theme). |
| `LARP_SKIP_INTRO` | `0`, `1` | `0` | Skips the intro movie at start (the 3840x2160, 450-frame first movie), straight to the menu. No later movie is skipped. |
| `LARP_SKIP_BINK` | `0`, `1`, `all` | `0` | Skips Bink movies: `1` those that play once (logos, intros), `all` the looping ones too (menu backgrounds, which then stay dark). Movies looked up by `GetProcAddress` are not wrapped. |
| `LARP_EXPOSURE` | `-2.0` .. `+2.0` | `0.0` | Live brightness offset in EV (also adjustable live in the `F10` menu). The `F10` menu's choices step by `0.25` between `-1.0` and `+1.0` and by `0.5` beyond; the variable takes any value in range, e.g. `0.1`. |
| `LARP_HDR` | `0`, `1` | `0` | Enables native HDR10 (`DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`) when Windows HDR is on. |
| `LARP_HDR_MAX_NITS` | `200..10000` | EDID | Overrides display peak luminance reported to the title in HDR10 mode. |
| `LARP_HDR_PAPER_WHITE` | `80..500` | `150` | SDR HUD / UI brightness in nits when `LARP_HDR=1`. |
| `LARP_MFG_UNLOCKER` | `0`, `1` *(or `true`, `on`)* | `0` | Enables the built-in native MFG unlocker (`2x`–`6x` on RTX 40 Ada with DLSS-G 310.1+/310.7+ / OTA `.bin` and RTX 50 Blackwell) and loads an external `winmm.dll` / `MFGUnlocker.dll` from `<exe>\mfg\`, `<exe>\..\mfg\`, `%LOCALAPPDATA%\larp\{mfg,mfg-unlocker}\`, `%LOCALAPPDATA%\darner\{mfg,mfg-unlocker}\`, or `<exe>\winmm.dll` before D3D12/Streamline init if present (also the `F10` **MFG Unlocker** toggle). With `LARP_FG_BACKEND` unset, picks `streamline` automatically when both an external unlocker DLL and Streamline files are found; skips loading the external DLL if Streamline files are missing to avoid NGX `0xBAD00001`. On RTX 20/30, an external unlocker's NGX detours can break DLSS SuperSampling (`0xBAD00004`, `#818`/`#1080`) while Streamline FG still works; a one-shot warning is logged. Setup: [setup-and-quickstart.md](setup-and-quickstart.md#6-mfg-unlocker-and-streamline-dlss-frame-generation). |
| `LARP_DLSS_LOG` | `0`, `1` | `0` | For `1`, include NVIDIA NGX library log messages in `play.log` at info level (also works in ordinary release builds). |
| `LARP_MFG_UNLOCKER_DLL` | `<path>` | unset | Explicit path to an external MFG Unlocker DLL (`winmm.dll` or `MFGUnlocker.dll`). Setting this alone enables loading even without `LARP_MFG_UNLOCKER=1` and warns if the path is missing. |
| `LARP_CVV` | `0`, `1`, `off`, `on` | `0` (`off`) | Opt-in NVIDIA NVAPI CPU-Visible VRAM (CVV) for NVIDIA GPUs with Resizable BAR / expanded BAR1 (> 256 MiB) when D3D12 `GPU_UPLOAD` is unavailable (e.g. RTX 20 Turing or Windows 10 / pre-24H2 RTX 30/40/50; also toggleable in `F10` -> `nvapi_cvv`, applies on next start). |
| `LARP_UPSCALER` | `off`, `dlss`, `fsr`, `dittosr` (or `0`..`3`, in that order) | unset: DLSS where ready, else FSR where ready, else the title's own | What answers the title's upscaler (wins over `settings.ini`). `off`/`0` leaves the title's own upscaler unhooked. |
| `LARP_UPSCALER_SCALE` | `native`, `ultra quality`, `quality`, `balanced`, `performance`, `ultra performance`, or `0.33` .. `1.0` | `performance` (`0.5`) | Render size while DLSS, FSR or DittoSR upscales, each side as a part of the output's: `native` 1, `ultra quality` 0.77, `quality` 0.667, `balanced` 0.58, `performance` 0.5, `ultra performance` 0.333 (any case). Wins over `upscaler_mode` in `settings.ini` (the `F10` row is then fixed). A value it cannot read is warned about in the log and not used. |
| `LARP_SHARPENING` | `off`, or `<0..1>` | `off` (`0`) | Sharpening of the upscaled picture: FSR's own under FSR, NVIDIA Image Scaling's under DLSS, none with the title's own upscaler. |
| `LARP_FRAME_GENERATION` | `off`, `2x`..`6x` (or `0`..`6`) | `off` | Pictures generated between the title's frames: the numbers map `0` off, `1`/`2` → 2x, `3` → 3x, `4` → 4x, `5` → 5x, `6` → 6x. Needs DLSS, FSR or DittoSR upscaling (and see `LARP_FRAME_GENERATOR` for what generates them). |
| `LARP_REFLEX` | `off`, `on`, `boost` | `on` | NVIDIA Reflex low-latency mode: the driver starts each frame's game tick as late as the card can take the frame; `boost` also holds the card at its highest clock. (Distinct from `LARP_REFLEX_SLEEP` below.) |
| `LARP_TEXTURE_DETAIL` | `full`, `1 level down`, `2 levels down` (or `0`, `1`, `2`) | `full` (`0`) | Streamed textures one or two levels coarser than the title asks for, at every distance — for a card whose memory fills. |
| `LARP_HUD_PLACEMENT` | `centered`, `screen edges` | `centered` | Experimental radar placement on native ultrawide output. |
| `LARP_HUD_SCALE` | `50%`, `75%`, `100%`, `125%`, `150%` | `100%` | Experimental radar size, anchored at the bottom left. |
| `LARP_FRAME_GENERATOR` | `dlss`, `fsr`, `mvfg`, `ditto` (or `1`..`4`, in that order) | unset: DLSS where it can generate, else FSR | What generates the frames between the title's (also the `F10` **Frame generator** row; the variable wins over it): NVIDIA DLSS frame generation, AMD FSR's, MVFG (the layer's own, any card) or DittoSR's. A generator named here is not replaced when it fails: frame generation then stays off for the run. |
| `LARP_FG_HUDLESS` | `0`, `off`, `false`, `no` to disable | on | Frame generation excludes the title's interface (DLSS-G `HUDLess` / FSR `HUDLessColor`) by capturing the frame before the UI composite. Set to `0` only if that capture misbehaves; frame generation then works as before it existed. |
| `LARP_FG_PACE_MADE` | `0` to disable | on | Frame generation paces the shown frames from when the GPU has made the first generated one, not from the title's present. Before, the generated frame reached the screen a generation's GPU time late while the title's own frame kept its slot, so the gaps alternated short and long (judder at an even frame count). `0` restores the old timing. |
| `LARP_FG_MIDFRAME` | `0`, `1` | on under Wine, off on Windows | Closed-loop GPU-work-midpoint pacing for 2x frame generation on the single graphics queue: when GPU-bound, inserts the waiting title picture halfway through the next frame's graphics command-list submissions and self-calibrates the split point from GPU fence completion intervals so generated and real presents land evenly instead of pairing on single-queue drivers (e.g. RADV `queueCount=1`). `0` disables; `1` opts in on native Windows. |
| `LARP_FG_BACKEND` | `ngx`, `streamline` (`sl`) | `ngx` | Backend of DLSS frame generation. `ngx` is larp's own path (Windows and Wine alike). `streamline` is opt-in: NVIDIA Streamline (`sl.interposer.dll` + `sl.dlss_g`/`sl.reflex`/`sl.pcl`/`sl.common`, `nvngx_dlssg.dll`) is loaded before the device, the direct queue and swap chain are made through its proxies, and DLSS-G generates and paces frames at each present; Reflex then goes through Streamline. Without it, nothing of Streamline is loaded (except when it is picked for `LARP_MFG_UNLOCKER`, see there; setting this variable, to `ngx` too, always wins over that pick). Anything missing: a warning and the plain present. |
| `LARP_STREAMLINE_DIR` | `<path>` | first holding `sl.interposer.dll` of `<exe>\streamline`, `<exe>\dlss`, `LARP_DLSS_PATH` | Streamline's folder (`LARP_FG_BACKEND=streamline`, or the automatic pick for `LARP_MFG_UNLOCKER`). |
| `LARP_STREAMLINE_VERIFY` | `0` to skip | on | Authenticode signature check of `sl.interposer.dll` before it is loaded (Streamline backend only). |
| `LARP_STREAMLINE_LOG` | `<folder>` | unset | Streamline's own verbose log in that folder (Streamline backend only). |
| `LARP_SL_BUFFERS` | `2..8` | `4` | Back buffers of the swap chain while Streamline owns it (Streamline backend only). |
| `LARP_SLFG_NO_CAMERA` | `0`, `1` | `0` | Streamline backend only. `1` gives DLSS-G identity clip-to-clip transforms and a camera at the origin instead of the title's camera, as v1.2.5 to v1.3.0-rc.1 did (#590). For comparing only: with it, a driven car's bumper and wheels can flicker in generated frames (#3838). The log's `Streamline: the first frame with depth and motion vectors tagged` line says `camera=true` when the title's camera is used. |
| `LARP_DLSS_PATH` | `<folder>` | unset (`dlss\` beside `larp.exe` if present; the launchers set `bin\dlss`) | The model folder: where NGX looks for DLSS's models (`nvngx_dlss.dll`, and `nvngx_dlssg.dll` for DLSS frame generation) after `larp.exe`'s own folder. Also one of the folders Streamline is looked for in (`LARP_STREAMLINE_DIR`). When Streamline is used, this folder is also passed to Streamline as a plugin/NGX search path, so `nvngx_dlss.dll` can stay here rather than being copied into the Streamline folder (#1080, #1250). |
| `LARP_DLSS_PRESET` | `A`..`O` (or `0`..`15`; `0` is NGX's default) | `M` | The DLSS model preset asked of NGX (its render-preset hint), e.g. `K`, `L` or `M` for the transformer models (with a recent `nvngx_dlss.dll`). NVIDIA's SDK header marks `A`..`I`, `N` and `O` as removed, deprecated or reverting to the DLL's default, so `J`..`M` are the useful ones. Applies to every quality mode (DLAA to Ultra Performance). Read once at startup, so a change needs a restart. Unset or blank asks `M`; any other value (an unknown letter, a negative number, a number above `15`) also asks `M`, with one warning in the log naming the value. |
| `LARP_FSR_PATH` | `<folder>` | unset (`fsr\` beside `larp.exe`) | Folder holding FSR's `amd_fidelityfx_loader_dx12.dll` for AMD FSR upscaling/frame generation. Unset with no `fsr\` folder beside `larp.exe`, FSR is unavailable. |
| `LARP_FSR_FG_VERSION` | version string or prefix (e.g. `3.1`, `3.1.6`, `4.0`) | unset (runtime newest, with automatic fallback to older offered providers on creation failure) | AMD FidelityFX frame-generation provider override (ignored by DittoSR). Selects the newest offered FG provider whose version equals or starts with `<value>.`, falling back to the unpinned runtime default if the pinned provider fails creation. When unset, if the default provider fails context creation (e.g. `FidelityFX 6` on 4.0.1 under RADV/Proton), larp automatically retries older offered FG providers in descending version order. |
| `LARP_REFLEX_SLEEP` | `0`, `off`, `false`, `no` to disable | `1` (on) | Controls whether `reflex::tick_begin()` calls the driver's pre-tick Reflex CPU sleep. Setting `0` skips only the pre-tick sleep while keeping Streamline Reflex and PCL frame markers active for DLSS Frame Generation. Not a free throughput switch: skipping the pre-tick sleep can keep ~1 additional frame queued on the host, trading input-to-photon latency for copy/graphics queue overlap (observed under Linux Proton / vkd3d-proton; native Windows untested). |
| `LARP_DITTOSR_PATH` | `<folder>` | `dittosr\` beside `larp.exe` | Folder holding DittoSR's `amd_fidelityfx_dx12.dll` (and its `dittosr.ini`): the upscaler `dittosr` and the frame generator `ditto` in the `F10` menu. DittoSR's frame generation is given the frame without the interface and the interface is put back over its frames unmoved (off with `LARP_FG_HUDLESS=0`). |
| `LARP_MOUSE_CAMERA` | `direct`, `1`, `native` / `stick`, `0`, `off` | `direct` (when MnK is on) | Direct 1:1 mouse camera (no stick deadzone/smoothing, automatic fallback in menus/wheels/non-1.0.2.1 builds), ported from Darner. Set to `stick` or `0` to restore right-stick mouse emulation; `LARP_MOUSE_CAMERA_SENS` sets radians per mouse count (default `0.0015`). |
| `LARP_WALK_KEY` | key name(s), e.g. `G` | unset (no walk key) | Hold to walk: the left stick is shortened to `LARP_WALK_SCALE`. `walk` in `controls.ini` wins. |
| `LARP_WALK_SCALE` | `0.1`-`0.95` | `0.4` | Left-stick length while the walk key is held (`walk_scale` in `controls.ini`). |
| `LARP_LMB_MELEE` | `0`, `1` | `0` | On foot and unarmed, LMB also presses X (melee); never with a weapon. Needs build 1.0.2.1 (`lmb_melee`). |
| `LARP_ADS_SENS` | `0.1`-`2.0` | `1.0` | Look sensitivity multiplier while aiming a weapon on foot, stick and direct camera (`ads_sensitivity`). Needs build 1.0.2.1. |
| `LARP_STICK_DRAG_RANGE` | `50`-`5000` | `400` | Mouse counts from center to a full stick for the puzzle drag keys (`stick_drag_range`; keys `left_stick_drag` / `right_stick_drag`). |
| `LARP_FLIGHT_MOUSE` | `1` to enable | off | In an aircraft's pilot seat, with flight keys bound (`flight_*`), the mouse flies pitch / roll instead of turning the camera (`flight_mouse`). Needs build 1.0.2.1. |
| `LARP_MAP_MOUSE` | `0` to disable, `wheel` for the wheel only | on (mouse & keyboard) | Mouse on the world map: click = waypoint, drag = pan, wheel = zoom, right click = back. `wheel`: the mouse stays captured on the map (no cursor; moving it does nothing there), the map is moved with the keys, each wheel notch zooms as a trigger press does, and the buttons keep their usual pad buttons (LMB / RMB are the triggers, which zoom too). |
| `LARP_WHEEL_RADIAL_PANELS` | `0`, `1` | `0` (off) | When `1` (or `wheel_radial_panels = 1` in `controls.ini`), scrolling the mouse wheel while the radial wheel is open steps panels (`LB` / `RB`) instead of sending D-pad Left / Right (#5304). |
| `LARP_FIRST_PERSON` | `0`, `1` | `0` | The title's own first-person view (also the `F10` `first_person` row and `F7` in game). Game build 1.0.2.1 only. |
| `LARP_PERF_OVERLAY` | `mini` or `small` (small panel); `1`, `medium` or any other value (medium panel); `0`, `off` or blank (no panel) | off | Shows the performance panel (frame rate/time and the layer's counters) from the start; `F9` toggles it in game. Case and surrounding spaces are ignored. Set and not blank, it fixes the `F10` menu's start panel row; blank, the row's saved choice is used. |
| `LARP_STRETCH` | `0`, `1` | `0` (off) | `1` stretches the picture to the window instead of keeping its aspect with black letter/pillar-box bars on non-16:9 windows. |

| `LARP_VRS` | `1`, `on`, `true` | unset (the title's shading-rate calls are dropped) | Answers the console's `RSSetShadingRate` and `RSSetShadingRateImage` on a host with variable rate shading **tier 2**: the base rate and the two combiners go through as the title set them, 4x rates clamp to 2x where the host offers no additional rates, and a rate image of the console's 8x8 tiles is downsampled to the host's tiles (16x16 on NVIDIA) keeping the **finest** rate of each block, so no region is shaded coarser than the title asked. A card without tier 2 says so in the log and the calls stay dropped, which is what every build did before. From DropItLikeItsHot/larp-dilih (GPL-3.0-or-later). |
| `LARP_FED_IN_PLACE` | `0`, `off` | **on** | The title's graphics heap is fed by writing its announced bytes straight into the card's own memory, where the host gives the CPU such a heap (`GPU_UPLOAD`, a large BAR); its `CopyBufferRegion` records go from one per announced range to none. Where the heap is not of that type, or the driver will not give one, the copy queue is used instead and upstream's coalescing of small writes applies. From Vespera (GPL-3.0-or-later). |
| `LARP_FED_UNLOCKED` | `0`, `off` | **on** | Those bytes are taken with the feed's lock let go, so other announcements go on while they cross the bus; the ordering the lock was giving is kept by hand over in-flight ranges and frame flips. From Vespera. |
| `LARP_DLSS_RR` | `0`, `off`, `false`, `no` | **on** | Ray-traced shadows and reflections go through NVIDIA DLSS Ray Reconstruction (`nvngx_dlssd.dll`, in `bin\dlss\`) instead of the title's own denoisers: the layer captures the G-buffer the title renders - the six-target opaque pass, the pre-transparency specular hit distance, the ray noise-reduction input - and hands it to the guide. Where a guide or the camera is not there the frame falls back to plain DLSS Super Resolution and the log says which. `LARP_DLSS_RR_HIT_DIST`, `_RT_NR`, `_SPEC_MV`, `_GUIDE_FILTER`, `_RAW_RT` and `_SHADOW_BYPASS` pick the parts. From rickestrickster's fork (GPL-3.0-or-later). || `LARP_NO_VIGNETTE` | `0`/`off` to keep it, `tint` for the darkening alone | **`1`: the vignette is left out** | This fork leaves the title's vignette, the darkening toward the screen's edges, out by default. In the twelve builds of its final composite (source `97148495`, `PS_Composite` and its NMB / Noise / DM / MaskedLUTs variants) the test of the vignette's strength is made to skip the tint — the path the title itself takes at strength 0 (`emit::by_hash::NO_VIGNETTE`) — and the guard of the radial edge colour (constants from `0x210`, also in `PS_LateComposite`) always skips it (`emit::postfx`). Set `0` or `off` for the title's own look, or `tint` to drop the darkening and keep the radial edge colour (a player reported focus mode's waves missing with the whole thing out; unconfirmed, so `tint` is the thing to try first). Nothing else in the picture changes. From DropItLikeItsHot/larp-dilih (GPL-3.0-or-later), after Darner PR #483; the default is this fork's own. |
| `LARP_NO_SCREEN_GRADIENT` | `1` | unset | Leaves out the dark screen edges: the composite's six colour gradients (the timecycle's `postfx_grad_*`, darkest at night) become multiplies by 1, in the composite and in the local-exposure grid's copy; the six builds with a displacement map, whose shape the finder does not match, are covered by hash instead. Same origin as `LARP_NO_VIGNETTE`. |
| `LARP_NO_SCREEN_OVERLAY` | `1` | unset | Leaves out the full-screen texture the composite blends over the picture: the blend is always skipped, as with a weight of 0. Same origin. |
| `LARP_NO_LENS_FLARE` | `1` | unset | Leaves out lens flares: `PS_CalculateGhosts` loads its two element counts as 0 and the sixteen star-streak passes load their direction masks as 0 — the game's own path with no elements. By hash, ours rather than Darner's (their patch comes from a project with no licence). Same origin. |
| `LARP_NO_DOF` | `1` | unset | Leaves out depth of field: each circle-of-confusion clamp (`med3 coc, ±23`) becomes `coc = 0`, so everything is in focus. Same origin. |
| **All five above** | | | The console code is patched before translation and **only** where a program has exactly the shape looked for; anything else is translated as it is. `emit::rules_for` digests the patched code, so only a program a switch really changes takes a cache key of its own, and only with that switch on. One consequence regardless: adding `emit::postfx` to `larp_shader::sources()` moves the translator's identity, so the first start after this build re-translates from cold with every switch off. |
### Audio
| Variable | Values | Default | Description |
|---|---|---|---|
| `LARP_DSP_REVERB` | `0`, `1` | `1` | Set `0` to bypass the CPU convolution reverb. Convolution streams pass their dry input through with the DSP command's gain ramp; useful for comparing audio stutter, but changes the sound. |
| `LARP_XMA_PRIORITY` | `-2` to `2` (Windows thread priority offset; clamped) | `1` (above normal) | Priority of the XMA audio decoder thread. Unset, it runs above normal. `0` keeps it at normal priority, for a CPU with enough cores that the decoder should stay out of the way of everything else. If the thread does not start, `play.log` says so and there is nothing to wake. |

### Mods, AMD Workarounds, Performance & Diagnostics
| Variable | Values | Default | Description |
|---|---|---|---|
| `LARP_GAME_DIR` | `<folder>` | unset | The user's dump of the title. An empty value is as unset. |
| `LARP_ALIAS_SHARE` | `0`, `off`, `false`, `no` / `1`, `on`, `true`, `yes` | auto (`1` when DXGI local budget < 10 GiB, else `0`) | Controls whether host copies of the title's render-target alias pool share heap memory. Sharing saves ~1–1.5 GiB of VRAM on 8–10 GiB cards, but can cause green/red fringes where water meets objects (#5320) or green/yellow blocks in Focus on Series S (#4307). Set `0` to give each alias-pool target its own memory when those artifacts appear. |
| `LARP_CACHE_DIR` | `<folder>` | unset (`%LOCALAPPDATA%\larp\cache`) | Root for all derived data (translated shaders, pipeline cache, images). An empty value is as unset; the launchers set it next to `larp.exe`. |
| `LARP_DATA_DIR` | `<folder>` | unset (`%LOCALAPPDATA%\larp\data`) | Root for persistent local storage — what titles write and must keep (saves, settings), kept separate from the cache, which may be deleted at any time. An empty value is as unset; the launchers set it next to `larp.exe`. |
| `LARP_NO_MODS` | `0`, `1` | `0` | Skips loading `.dll`/`.asi` files from `mods\` when `1`. |
| `LARP_BCPACK_SCALAR` | `1`, `on`, `true` | unset (AVX2 where the CPU has it) | Runs the `bcpack` rANS lanes one symbol at a time instead of 16 of them at once under AVX2. Read once, before the first decode. Nothing about the bytes it produces changes: `avx2_lanes_are_the_scalar_lanes` runs both lane sets over every layout, both table sets, block counts from 1 to 3,000 and bit-corrected, truncated and random streams, and `fast_decode_is_the_decoders` decodes records end to end. |
| `LARP_DRIVER_CACHE_TRIM` | `<seconds>`, `0` | `30` | How often the thread that takes the NVIDIA driver's mapped shader-cache views (`%LOCALAPPDATA%\NVIDIA\DXCache\*.nvph`) out of this process's working set looks, once per view and never again. The driver maps its whole disk cache in at start and never releases it, and those shared file pages sit in the working set while Windows pages the layer's own memory out. `0` leaves them in. |

|
 
`
L
A
R
P
_
T
H
R
O
T
T
L
E
_
N
V
_
C
O
M
P
I
L
E
R
`
 
|
 
a
n
y
 
s
w
i
t
c
h
 
w
o
r
d
 
|
 
o
f
f
 
|
 
P
u
t
s
 
t
h
e
 
h
o
s
t
'
s
 
*
o
w
n
*
 
s
h
a
d
e
r
-
c
o
m
p
i
l
e
 
t
h
r
e
a
d
s
 
w
h
e
r
e
 
t
h
i
s
 
r
u
n
 
w
a
n
t
s
 
t
h
e
m
.
 
D
3
D
1
2
 
(
`
D
3
D
1
2
C
o
r
e
.
d
l
l
`
,
 
t
h
r
e
a
d
s
 
n
a
m
e
d
 
`
D
3
D
 
B
a
c
k
g
r
o
u
n
d
 
T
h
r
e
a
d
 
N
`
)
 
a
n
d
 
t
h
e
 
N
V
I
D
I
A
 
d
r
i
v
e
r
 
(
`
n
v
g
p
u
c
o
m
p
6
4
.
d
l
l
`
,
 
a
n
d
 
a
 
p
o
o
l
 
i
n
s
i
d
e
 
`
n
v
w
g
f
2
u
m
x
.
d
l
l
`
)
 
c
o
m
p
i
l
e
 
p
i
p
e
l
i
n
e
s
 
o
n
 
t
h
r
e
a
d
s
 
l
a
r
p
 
n
e
v
e
r
 
c
r
e
a
t
e
d
 
a
n
d
 
c
a
n
n
o
t
 
c
o
u
n
t
,
 
a
n
d
 
t
h
o
s
e
 
t
h
r
e
a
d
s
 
i
n
h
e
r
i
t
 
t
h
e
 
p
r
i
o
r
i
t
y
 
o
f
 
w
h
o
e
v
e
r
 
m
a
d
e
 
t
h
e
m
 
-
 
s
o
 
a
 
p
i
p
e
l
i
n
e
 
m
e
t
 
f
o
r
 
t
h
e
 
f
i
r
s
t
 
t
i
m
e
 
m
i
d
-
d
r
i
v
e
 
c
a
n
 
h
a
v
e
 
a
 
d
r
i
v
e
r
 
t
h
r
e
a
d
 
c
o
m
p
i
l
i
n
g
 
a
t
 
a
 
f
r
a
m
e
 
t
h
r
e
a
d
'
s
 
p
r
i
o
r
i
t
y
 
w
h
i
l
e
 
t
h
e
 
f
r
a
m
e
 
t
h
r
e
a
d
 
w
a
i
t
s
 
f
o
r
 
i
t
,
 
w
h
i
c
h
 
i
s
 
a
 
h
i
t
c
h
 
w
i
t
h
 
n
o
 
l
a
r
p
 
t
h
r
e
a
d
 
i
n
 
i
t
.
 
W
i
t
h
 
t
h
i
s
 
o
n
:
 
d
u
r
i
n
g
 
t
h
e
 
h
o
l
d
 
a
t
 
t
h
e
 
m
e
n
u
 
(
w
h
e
n
 
t
h
o
s
e
 
c
o
m
p
i
l
e
s
 
a
r
e
 
t
h
e
 
w
o
r
k
)
 
t
h
e
y
 
a
r
e
 
s
e
t
 
t
o
 
n
o
r
m
a
l
,
 
a
n
d
 
o
n
c
e
 
t
h
e
 
t
i
t
l
e
 
i
s
 
p
l
a
y
e
d
 
t
h
e
y
 
a
r
e
 
d
r
o
p
p
e
d
,
 
s
o
 
a
 
f
i
r
s
t
-
t
i
m
e
 
c
o
m
p
i
l
e
 
c
o
s
t
s
 
a
 
f
r
a
m
e
-
b
e
h
i
n
d
 
i
n
s
t
e
a
d
 
o
f
 
a
 
f
r
a
m
e
-
a
c
r
o
s
s
.
 
*
*
O
f
f
 
b
y
 
d
e
f
a
u
l
t
 
o
n
 
p
u
r
p
o
s
e
*
*
:
 
t
h
e
 
f
o
r
k
 
t
h
i
s
 
c
a
m
e
 
f
r
o
m
 
m
e
a
s
u
r
e
d
 
m
u
l
t
i
-
s
e
c
o
n
d
 
p
r
i
o
r
i
t
y
-
i
n
v
e
r
s
i
o
n
 
s
t
a
l
l
s
 
w
i
t
h
 
i
t
 
o
n
,
 
f
r
o
m
 
a
 
l
i
s
t
 
o
f
 
o
u
r
s
 
w
a
i
t
i
n
g
 
s
y
n
c
h
r
o
n
o
u
s
l
y
 
i
n
s
i
d
e
 
`
C
r
e
a
t
e
G
r
a
p
h
i
c
s
P
i
p
e
l
i
n
e
S
t
a
t
e
`
 
o
n
 
a
 
d
r
i
v
e
r
 
t
h
r
e
a
d
 
i
t
 
h
a
d
 
j
u
s
t
 
d
e
m
o
t
e
d
 
-
 
w
h
i
c
h
 
i
s
 
w
h
y
 
n
o
t
h
i
n
g
 
h
e
r
e
 
e
v
e
r
 
s
e
t
s
 
o
n
e
 
o
f
 
t
h
e
m
 
a
b
o
v
e
 
n
o
r
m
a
l
,
 
a
n
d
 
w
h
y
 
e
v
e
r
y
 
h
o
l
d
 
r
e
s
t
o
r
e
s
 
n
o
r
m
a
l
.
 
T
u
r
n
 
i
t
 
o
n
 
t
o
 
A
/
B
 
i
t
.
 
|
 
`
L
A
R
P
_
N
V
_
C
O
M
P
I
L
E
R
_
P
R
I
O
`
 
|
 
`
-
1
5
`
�
`
0
`
 
|
 
`
-
1
`
 
(
b
e
l
o
w
 
n
o
r
m
a
l
)
 
|
 
W
h
a
t
 
`
L
A
R
P
_
T
H
R
O
T
T
L
E
_
N
V
_
C
O
M
P
I
L
E
R
`
 
p
u
t
s
 
t
h
e
 
d
r
i
v
e
r
'
s
 
c
o
m
p
i
l
e
 
t
h
r
e
a
d
s
 
a
t
 
w
h
i
l
e
 
t
h
e
 
t
i
t
l
e
 
i
s
 
p
l
a
y
e
d
.
 
A
 
n
u
m
b
e
r
 
c
l
a
m
p
e
d
 
t
o
 
t
h
a
t
 
r
a
n
g
e
:
 
n
o
r
m
a
l
 
i
s
 
t
h
e
 
t
o
p
 
i
t
 
w
i
l
l
 
s
e
t
,
 
b
e
c
a
u
s
e
 
t
h
e
 
p
o
i
n
t
 
i
s
 
t
h
a
t
 
t
h
e
s
e
 
t
h
r
e
a
d
s
 
m
u
s
t
 
n
o
t
 
o
u
t
-
r
a
n
k
 
t
h
e
 
t
h
r
e
a
d
s
 
w
a
i
t
i
n
g
 
o
n
 
t
h
e
m
,
 
a
n
d
 
a
 
v
a
l
u
e
 
a
b
o
v
e
 
n
o
r
m
a
l
 
i
s
 
t
h
e
 
s
t
a
l
l
 
d
e
s
c
r
i
b
e
d
 
o
n
e
 
r
o
w
 
a
b
o
v
e
.
 
A
n
y
t
h
i
n
g
 
t
h
a
t
 
i
s
 
n
o
t
 
a
 
n
u
m
b
e
r
 
r
e
a
d
s
 
a
s
 
b
e
l
o
w
 
n
o
r
m
a
l
.
 
|
| `LARP_TITLE_PRIORITY_MAX` | `-15`…`15`, `off`, `none` | `+1` (Above normal) on a host of 12 logical processors or fewer; no cap on a bigger one | What the title's own threads may raise themselves to. The console gives the title about 8 of its 12 processors and every worker of it asks to be Above normal there; on a 6-core desktop CPU those same requests put the title's render, streaming and translate workers ahead of the thread that hands work to the card, which then waits for a core while the card waits for it - the frame gets slower as more of the title's threads get "faster". A raise past the cap is answered at the cap; a lowering is passed through untouched, and anything at or above `TIME_CRITICAL` (the title's real-time audio mixer) is always passed through, because clamping that is what crackling with no log line is. `off` removes the cap for an A/B. |
| `LARP_DENORMALS` | `keep`, `flush` | unset (flush) | Gives every title thread the console's denormal handling: MXCSR's flush-to-zero and denormals-are-zero bits, set once as the thread starts. The console's audio and physics hardware costs nothing for a float below about 1.2e-38; x86-64 hands those to a microcode assist, so a mixing bus that has settled into tiny residuals or a physics joint at rest spends its budget on numbers that are to every purpose zero - which is the shape of a long session's slow crackle and of frames that get worse the longer the game has been up, with no log line to point at. `keep` leaves the title's own handling alone, for an A/B or for a title that uses subnormals as data. Per thread: nothing of ours is touched, and the rounding mode and exception masks stay as they were. |
| `LARP_PRIORITY_BOOST` | `allow`, `drop`, `0` | unset (boosts kept) | The title asks Windows to turn off the process' priority boosts (a console title has no power management to speak of, so it costs nothing there and is usually a framework's leftover "I will pace myself"). Here the wake boosts are what get the process running again on time, so the ask is refused and answered with `success` without passing it on: a fixed frame rate on Windows is paced by the timer that wakes it. `allow` (or `0`, `drop`) lets the title have its way. |
| `LARP_OWNED` | `<store id>,<store id>` | unset (none owned) | The add-ons (durables) you own on your own console account, named as the store names them. XStore answers a durable licence question with: valid if its store id is named here, not valid otherwise. Case and the spaces around an id are not asked about; an unset or empty value answers as before, that you own no add-ons, and no id is ever granted by pattern or to every id the title asks. To learn the ids a start asks for, search `logs\play.log` for `store: durable licence asked` (said once per id, with the answer). **The licence answer only**: larp installs and mounts no package, so an add-on's own files have to be in the title's folder already. |
| `LARP_WEATHER_FIX` | `0`, `off`, `false`, `no` | **on** (retail 1.0.2.1 only) | Fixes the title's stuck weather: a timed weather transition leaves a permanent forced-weather lock, the day-0 pattern wraparound and the title's empty weather-reset stub both go wrong, a save whose season fell behind the story never catches up, and weather frozen by a finished script stays frozen. This installs the seven fixes before any title thread runs (`apps/larp` `weather.rs`), and finds the seasonal equivalences and cycle/subseason hashes at runtime from the title's own loaded `SetEntry` / `CycleEntry` / `DayPattern` tables - no title data is embedded. Free-roam release never runs during a mission. Anything other than the four words above leaves it on; on a build with no weather hook table it does nothing at all. From sov87's `larp-weather-fix` (GPL-3.0-or-later). |
| `LARP_TINT_FIX` | `0`, `off`, `false`, `no` | **on** (retail 1.0.2.1 only) | Stops the title's per-object lookup in the frame's instance map from probing for a key it does not hold for ever: with no test for an empty slot and no bound, a stale object (an entry gone while the object stayed in a view's list - the house-repairs task completing is one way) keeps a render worker spinning and no frame begins again. The probe's step to the next group is made to test the group for an empty slot first and return through the function's own exit; the object draws nothing for that view and frame, which is what the title does for an item without its bin. Only `0x80` reads as empty, so a deleted mark (`0xFE`) is stepped over rather than ending the search early. Both writes check the stock bytes and the build, and refuse with a line otherwise. `LARP_VIEW_FINISH_GUARD=1` bounds the same lookup another way; both may be on. Placement from DelusionFix (GPL-3.0-or-later), over larpcity/larp #553. |
| `LARP_PATCH_INSERTQ` | any switch word | on | On a CPU without SSE4a (Intel), each `insertq` the title runs becomes, where it first faults, a call to native code doing its work, instead of an exception emulated at every execution. `0` emulates every execution (for comparison). |
| `LARP_ALLOW_NO_RT` | any switch word | off | On a GPU with no DirectX ray tracing (DXR tier 0.0), larp stops when it makes its GPU device, with `host device: unsupported GPU` (exit code 78). On starts the title anyway with host ray tracing off; expect stalls or a crash in 3D scenes. Tier 1.0 GPUs run without it, with a warning (host ray tracing needs 1.1). |
| `LARP_TITLE_MEMORY` | `title`, `process` | `process` | What `XMemGetWorkingSetStatistics` tells the title it uses. `process`: everything the process has committed (larp's own memory included). `title`: only the title's own memory (its `XMemVirtualAlloc` reservations' committed pages, its default-allocator blocks and its physical pages); the `title memory:` info line then shows both. Another value is taken as `process`, with a warning. |
| `LARP_HOST_NAME` | `<file name>` (e.g. `host.exe`) | unset | From the start of `run --execute` until the mods are loaded (a `winmm.dll` proxy beside `larp.exe`, MFG Unlocker, `mods\`; a library loaded early, such as NVIDIA's, can pull the proxy in on its own), the process' main module goes by this file name, in the same folder, for mods that only start in a host program they know (`GetModuleFileNameW(NULL)` in their `DllMain`). Put back right after, so larp's own path is unchanged. `winmm.dll` is delay-loaded, so a proxy beside `larp.exe` is loaded by full path at that point instead of at process start; the log and the run summary name the `winmm.dll` in use. |
| `LARP_AGILITY` | `0` | unset (Agility SDK 1.620 from `bin\D3D12\`) | `0` runs on Windows' own D3D12 runtime instead of the bundled Agility SDK; buffer views then fall back to by-element. Without a `bin\D3D12\D3D12Core.dll`, or with one of another version, larp also asks Windows for that runtime or version. For bisecting `0x887A0005`. |
| `LARP_TRAINER` | `0`, `1` | `0` | Maps Z-ROX shared controller-hold page at `0x5A52_4F58_0000`. |
| `LARP_AMD_GLASS_PREPASS` | `0`, `1` | `0` | Keeps breakable-glass shader `cad3ecfdcdcf2a7d` on AMD GPUs when `1` (skipped by default on AMD to prevent `amdxc64` crash). |
| `LARP_LEAVE_OUT` | `<hash1>,<hash2>` (optional `0x` prefix) | unset | Comma-separated 16-hex-char shader hashes whose pipelines should be skipped. Invalid non-empty entries are ignored and logged. |
| `LARP_PRELOAD_THREADS` | `low`, `medium`/`med`, `high`, `max`/`full`, `<1..32>` | by processors and memory | Worker thread count for background shader/pipeline compilation. Unset: 75% of the logical processors (2 to 24), and one per logical processor (2 to 24) while the game is held at its menu for the first compilation; both capped by installed memory (4 workers up to 16 GB, 6 up to 24 GB, 12 up to 32 GB, 16 up to 64 GB, 24 above). The named modes scale with the logical processors: `low` ¼ (min 1), `medium` ½ (min 2), `high` ¾ (clamped 2–24), `max` all (clamped 2–32); a number is clamped 1–32. A value here sets one count for both phases and is **not** memory-capped. `LARP_PRELOAD_CPU` is read as a fallback when this is unset. Each worker adds about 0.5 GB to `larp.exe` while compiling. |
| `LARP_PIPELINE_HOLD_PRIORITY` | `below`, `normal` | `below` | Priority of the compilation workers while the game is held at its menu. `normal` competes with everything else running on the PC for the whole first compilation, for a gain of about 3% in the one measured pair of runs; after the hold the workers are always below normal. |
| `LARP_PRELOAD` | `0`, `1` | `0` | Pipeline preload run: makes the pipelines earlier runs listed, saves the list and blobs, then exits before any input, so the next start's menu hold is short. `LARP_PRELOAD_FLUSH_S` (default `120`) is the longest wait for the blob writer before exiting; the run leaves as soon as every blob is written. |
| `LARP_QUAD_PREWARM` | `0`, `1` | `0` | Also prewarms the quad sample mask variant (the dithered fade-in) of every pipeline that can take it, not only those an earlier run's draw asked a variant of; an unseen variant is otherwise not ready at its first fade-in draw, which is then drawn whole with its base pipeline until the workers have made it (by default) or waits for it to be compiled on the draw thread (0.3-1.8 s each, `LARP_QUAD_VARIANT_WAIT=1`). The prewarmed variants are kept resident like every quad mask variant made (paused below 4 GiB of Windows commit headroom), so they cost RAM. Opt-in because guessing variants caused real creations on warm starts (#109). |
| `LARP_WORKER_STACK_MB` | `0`, `<1..1024>` | `64` under Wine, Rust default elsewhere | Stack size of the pipeline worker threads. Under Wine, vkd3d-proton's DXIL to SPIR-V translation can recurse past the 2 MiB default. Reserved, not committed. `0` = Rust default (2 MiB). |
| `LARP_GUARD_HOT` | `<ms>`, `0` | `20` under Wine, `0` elsewhere | A guarded memory block the title writes again within this time of its guarding stays unguarded that long and is re-copied at each refresh instead. Fewer write faults and protection changes, which are far more costly under Wine. `0` = off. |
| `LARP_WINE_NO_SPARSE` | `0`, `1` | `1` under Wine, `0` elsewhere | No reserved (tiled) buffers: ray tracing structure memory, the positions pool and streamed geometry buffers are made whole. Works around an NVIDIA driver GPU VA mapping failure under Proton + vkd3d-proton (`intermapRegisterDmaMapping: Failed to insert new mapping node`) that took the whole PC down. `0` = keep reserved buffers. |
| `LARP_PIPELINE_CACHE_DIR` | `<folder>` | unset (`pipelines\` under `LARP_CACHE_DIR`) | Folder for the compiled pipeline cache only (`blobs-windows-v1-*`, `created-pipelines.bin`, `created-shaders.bin`, `quad-pipelines.txt`), e.g. on another drive; everything else stays under `LARP_CACHE_DIR`. Created if missing. Also `pipeline_cache_dir = <folder>` in `data\<title id>\settings.ini`; the variable wins over the file. A folder that cannot be created (or is inside the larp source tree) is reported with one warning and the default is used. Moving the folder does not move existing files: copy them, or the pipelines are compiled again. |
| `LARP_PIPELINE_BLOBS` | `0`, `1` | `1` | `0` keeps no compiled pipelines on disk (`pipelines\blobs-*`) and loads none from there: every pipeline is compiled anew each run, while the lists of earlier runs' pipelines are kept. A workaround for corruption from cached blobs under Wine with Mesa RADV (#732). |
| `LARP_WARM_MANIFEST` | `0`, `off`, `false`, `no` to disable; `verify` | on | Keeps `warm-manifest-v1.bin` beside the compiled pipelines (`pipelines\blobs-*\`): for each pipeline compiled in an earlier run of the same build, the name of its file there, so the next start skips a pipeline whose file is already on disk without translating its shaders first. Only used with the compiled pipelines kept on disk (`LARP_PIPELINE_BLOBS=1` and a folder for them). Another larp build, driver, D3D12 runtime, replacement shaders, translation setting, or any other `LARP_`/`VKD3D_` setting except runtime-only ones (`LARP_LOG`, `LARP_PRELOAD*`, `LARP_KEEP_*`, `LARP_QUAD_PREWARM`, ...) starts a new manifest by itself. `verify` translates each such pipeline anyway, warns of any entry naming a different file, and replaces it. |
| `LARP_PIPELINE_BLOBS_MEMORY_MB` | `<MiB>`, `0` to disable | `1024` | Cap on the compiled pipelines kept in memory for the current run when there is no folder for them on disk (the native adapter or driver identity is unavailable); the oldest are dropped first and compiled again if asked for. `0` keeps none. Has no effect while they are kept on disk. |
| `LARP_PIPELINE_WAIT_MS` | `<ms>` (e.g. `8`) | `0` (off) | Opt-in per-frame wait budget (ms) for non-lasting graphics pipelines to eliminate shader-compilation hitches while driving. |
| `LARP_QUAD_VARIANT_WAIT` | `1` | off | A draw waits for its quad mask variant being made, as before. Off: drawn with its base pipeline until the workers have made it (a few frames, the first time), instead of the title's thread making it (up to seconds). |
| `LARP_KEEP_WORLD_LOAD` | `0`, `1` | `0` (off) | Opt-in. `1` keeps the pipelines the title creates during its world's load (after the menu's hold, before its render phases are built). Without it, one nothing has asked for yet is made and released, or skipped, and the world's first frames make it again at its draws (139 in the first second of one run, a 1.6 s frame at world entry). Only while larp's detour of the title's render-phase build is placed (it closes the window); the window also closes 10 minutes after the hold. At most 256 are kept, and none once Windows commit headroom falls below 4 GiB (the floor that also pauses `LARP_KEEP_DRAWN_PIPELINES` and the quad mask variants' retention). |
| `LARP_KEEP_DRAWN_PIPELINES` | `0`, `off`, `false`, `no` to disable | `1` (on) | Keeps only the graphics pipelines that actual draws asked for in earlier runs (`drawn-pipelines.txt`) resident in RAM at startup to eliminate first-use hitches without requiring 64 GB RAM. Automatically pauses retention if Windows commit headroom falls below 4 GiB, and is disabled during `LARP_PRELOAD=1` runs. |
| `LARP_KEEP_GRAPHICS_PIPELINES` | `0`, `1` | `0` (off) | Keeps warmed graphics pipelines in system RAM to reduce first-use hitches. Enable only with **64 GB or more of installed system RAM** and sufficient Windows commit headroom. The page file and memory committed by other processes affect that headroom. The log reports current commit and the limit at startup, warns below 64 GiB of startup headroom, and checks every 30 seconds for headroom below 8 GiB during play. Set `keep_graphics_pipelines = on` under `[layer]` in `data\<title id>\settings.ini` for a persistent setting. The environment variable takes precedence when set. Restart to apply. |
| `LARP_LANGUAGE` | `auto`, `en`, `de`, `fr`, `es`, `it`, `pl`, `pt-BR`, `ru`, `tr`, `zh-CN`, `zh-TW` | `auto` (OS UI) | UI/overlay/CLI language (also switchable live in the `F10` menu or via `--lang`). |
| `LARP_LOG` | `<filter>` (e.g. `larp_loader=trace,info`) | unset (`info` in release builds; `info,larp=debug` in diagnostics builds) | Tracing log filter for `play.log`; falls back to `RUST_LOG` when unset. In a release build the filter is capped at info level however it is set. |
| `LARP_CARD_TIMES` | `0`, `1` | unset (off) | `1` records GPU timestamps and logs time by kind of work in `play.log`. The timestamps can increase frame time. Leave this unset when measuring normal FPS. See the [frame-report guide](../tools/frame-report/README.md) for comparing captures. |
| `LARP_WAIT_SPIN_US` | Integer microseconds, capped at 200 | `0` (off) | Polls briefly before blocking on title single-object waits with a nonzero timeout. Alertable waits bypass polling. A longer spin uses more CPU and can extend a finite wait. |
| `LARP_DSTORAGE_WORKERS` | `<1..64>` (clamped) | logical processors (`available_parallelism()`, 4 if undetermined), capped by installed memory (`4` up to 16 GiB, `6` up to 24 GiB, `12` up to 32 GiB, `16` up to 64 GiB, `24` above, `8` if unknown) | Worker thread count for DirectStorage decompression (unset default shares RAM safely alongside concurrent pipeline compilation and staging buffers; explicit values are not RAM-capped). |
| `LARP_DSTORAGE_STAGING_MB` | `<16..512>` (clamped) | `32` (the title's requested size when unset) | DirectStorage staging buffer size in MiB for fast NVMe drives. |
| `LARP_STALL_S` | Whole seconds (`0`, `1`, `2`, ...; surrounding spaces ignored) | `20` | Seconds without a new frame before the stall watcher logs every thread that is waiting, on what, and the state of larp's locks; logged again, with every thread's stack, at three times that. `0` turns the watcher off. A negative number or anything that is not a whole number means `20`. In every build; it does not start a new warm manifest. |
| `LARP_STACKS_AT_KILL` | `0`, `1` | `0` | `1` prints every thread's stack when the title's 30 s watchdog kills the run (write to address 0, `+0x23cf683`), to name what the frame loop was stuck in. |
| `LARP_TITLE_WATCHDOG` | `0` | unset (left alone) | `0` tells the title's 30 s watchdog to quit (1.0.2.1 only), so a long stall is not ended as a crash at `+0x23cf683`. A real hang then stays a hang. |
| `LARP_GPU_TIMING` | `0`, `1` (and the other words `LARP_D3D12_DEBUG` takes) | `0` | `1` turns late submission off, in every build: each submission is sent to the card, waited for and copied back before the next one is prepared, which is slower but keeps the title and the card in step (for telling whether a fault needs late submission). In a diagnostics build each list is also run and timed on its own, and slow ones are logged with their commands, which is where the named per-program ray-tracing line comes from. In a build without that feature it only serialises submissions: the frame gets slower and `LARP_CARD_TIMES` then reports nothing, so it is the wrong switch for asking where the card's time goes. `0` and the other off words leave late submission on. |
| `LARP_CARD_TIMES` | anything but `0` or empty | off | Sums the card's time by what ran and prints it behind the frame line, once a second, over the frames presented since ([`cardzones`](https://github.com/larpcity/larp/blob/main/crates/larp-gpu/src/cardzones.rs)): per queue the total and how many kinds of work it holds, the heaviest forty as ms a frame with their stretches a frame and longest stretch, dispatches under their program and draws under their pipeline's programs, then the time between lists with what the queue stood behind, and the draws summed by the program of their last stage, which is where one pixel program that sits in many light pipelines finally shows up. Nothing takes GPU timestamps otherwise. Two things the numbers hold: a stretch runs to the next mark, so it also holds the clears, copies and barriers recorded after the work it is named for, and both queues share the card, so a stretch holds what the other queue took from it. The copy queue's lists take no timestamps and why is written at the head of that file, so its cost appears only as the host queues waiting behind it. INFO, which a release build logs. |
| `LARP_SHADER_NAMES` | `<file>` | unset | A file of `hash<TAB>name` lines, read once, so a program is named in the `LARP_CARD_TIMES` lines and in the profiler's zones instead of printing its sixteen hexadecimal digits. A hash the file does not name is printed as it always was. Nothing in the layer writes the file; the names live in the headers of `shaders/replace/*.hlsl` and in `WALKERS` in [`bvh.rs`](https://github.com/larpcity/larp/blob/main/crates/larp-gpu/src/bvh.rs), which lists the programs that walk structures. |
| `LARP_MEMORY_ORPHANS` | `0`, `1` | `0` | Experimental (#468): releases the host copies of buffers the game has freed that only the address table of memory-reading shaders still holds, once idle for 8 frames, instead of keeping them until all 1,023 numbers are in use. Not yet checked in play; the `memory:` lines in the log (once a minute) show what it lets go. |
| `LARP_HOST_RAM_FLOOR_MB` | `<MiB>`, `0` | `768` | Least free physical RAM (MiB) for making a new card-side shadow copy; below it copies stay on the host instead. `0` = off. Uploads that return host memory are never gated. |
| `LARP_NO_ADVISOR` | `0`, `1` | `0` | Silences startup NVIDIA shader heap and XMP/EXPO RAM speed warnings. |
| `LARP_D3D12_DEBUG` | `0`, `1` (also `off`/`false`/`no`/empty and `on`/`true`/`yes`; case and surrounding whitespace ignored; any other value turns it on with a warning) | `0` | Enables the Windows D3D12 debug layer (requires Graphics Tools optional feature). The offline translator's own device (`larp translate`, `larp-shader`) still turns the layer on for any value, `0` included, until #1443. |
| `LARP_D3D12_DRED` | `0`, `1` (and the other words `LARP_D3D12_DEBUG` takes) | `0` | Device-removed data: on a device removal the log names the command each list stopped at and the faulting GPU address. Small CPU cost. |
| `LARP_NAME_OBJECTS` | `0`, `1` (and the other words `LARP_D3D12_DEBUG` takes) | `0` | Names the host's D3D12 objects, for a report taken outside larp such as NVIDIA Nsight's crash-dump monitor (under vkd3d-proton the names reach the driver only with `debug_utils` in `VKD3D_CONFIG`). `LARP_D3D12_DRED` names them too. |
| `LARP_RT_WHOLE` | `0`, `1` (and the other words `LARP_D3D12_DEBUG` takes) | `0` | Makes ray tracing's structure memory and the positions' pool whole buffers even where the device has tiled resources, for a frame capture whose replay maps the buffers itself. Under Wine `LARP_WINE_NO_SPARSE` already does this. |
| `LARP_HEAP_SWEEP` | `0`, `1` (and the other words `LARP_D3D12_DEBUG` takes) | on | Diagnostics builds: whether the pass over the view heap's buffer slots examines, as well, a `SWEEP_PASSES`th of the slots no event named - the validator that says whether those events missed a change (`HEAP_SWEEP_FOUND`). `0` leaves them unexamined, so the frame time of a diagnostics build is the pass's and not the validator's: one run's pass looked at 5,216 slots of the sweep's share out of 5,993, and found nothing in any category. The report line then says the events went unchecked, so a clean sweep read from such a build proves nothing. |
| `LARP_CAPTURE_WORLD` | `0`, `1` (and the other words `LARP_D3D12_DEBUG` takes) | `0` | With `LARP_CAPTURE=<folder>` (presented frames saved as PNG files): also saves every 16th frame until the first frame of 500 draws or more, then the 2nd, 6th, 30th and 80th frame after it and every 8th (`LARP_CAPTURE_WORLD_EVERY=<n>`: every nth). |
| `LARP_DUMP_TARGETS` | `0`, `1` (and the other words `LARP_D3D12_DEBUG` takes) | `0` | Diagnostics builds, with `LARP_CAPTURE=<folder>`: dumps the render targets of every frame `LARP_CAPTURE_FRAMES` lists, not only of a frame asked for with the capture key or a file named `now` in the folder. |
| `LARP_PIX` | `0`, `1` (and the other words `LARP_D3D12_DEBUG` takes) | `0` | Loads Microsoft PIX's capture libraries (`WinPixGpuCapturer.dll` and `WinPixTimingCapturer.dll` of the newest version under `%ProgramFiles%\Microsoft PIX`) before the device is made, so PIX can attach to the running process. Compiled pipelines kept on disk are kept apart from those of runs without it. |
| `LARP_PIX_MARKERS` | `0`, `off`, `false`, `no`, `1`, `on`, `true`, `yes`, `log`, `all` (case and surrounding whitespace ignored; unknown values warn and fall back to default) | auto (forwards when PIX is attached via `LARP_PIX` or PIX launch, off otherwise) | Controls decoding and forwarding of Xbox `SetMarker`/`BeginEvent`/`EndEvent`/`InsertGpuMarker` calls to the host D3D12 list/queue. When unset or empty, `LARP_PIX` (or launching under PIX with `WinPixGpuCapturer.dll` / `WinPixTimingCapturer.dll` attached) forwards markers by default. `1`/`on`/`true`/`yes` forces forwarding without PIX attached (useful for RenderDoc/Nsight or manual profiling), `log` logs marker names via `tracing` without forwarding, `all` both forwards and logs, and `0`/`off`/`false`/`no` disables decoding and forwarding even when PIX is attached. Single-atomic check in release builds when off. |
| `LARP_BYTE_VIEWS` | `0` | unset (on where supported) | `0` makes every buffer view by element instead of `ID3D12Device15::TryCreateShaderResourceView` byte-offset views. For bisecting `0x887A0005`. |
| `LARP_SHADER_OPT` | Decimal or `0x` hex bitmask | All passes | Selects cleanup passes on translated shaders. Use `0` to disable all passes when isolating a translation problem. |
| `LARP_SHADER_LOOP_LIMIT` | Positive 32-bit integer, decimal or `0x` hex | Per-stage limits | Diagnostics builds can override the translated loop iteration limit. Unset, invalid, `0` or `1048576` selects the stage defaults (128 for pixel, 256 for vertex or mesh, 4096 for compute). |
| `LARP_LOOP_REPORT` | `1` to enable, `0` to disable | Off | In a diagnostics build, logs the shader hash and loop offset when a translated loop hits its iteration limit. Any set value other than the literal `0` enables it. |
| `LARP_MESH_EDGE_FLAGS` | `1` to enable | Off | Reads each mesh primitive corner as a 9-bit vertex index plus an edge flag. By default all 10 bits form the index. |
| `LARP_DXIL` | Path to `dxil.dll` | Newest installed x64 Windows SDK validator, then DLL search path | Overrides the validator library used by `larp.exe translate <path> --validate`. |
| `LARP_SHADER_REPLACE` | `<folder>`, `0` | `bin\shader-replace` | Folder of replacement shaders; `0` runs every shader as translated (no folder needed). For bisecting `0x887A0005`. |
| `LARP_NVIDIA_SHADOW_REPLACE` | `auto`, `1`/`o3`, `od`, `0` | `auto` | Controls `191ecaed66eea3b1` (`CS_ShadowRenderTiledCascades`) on Windows NVIDIA. `auto` uses `-O3` on Ada/Ampere/Turing (`#1201`) and selects the `nvidia-od` `-Od` sidecar on Blackwell `616.00..620.99` to avoid `ptxas` OOM (`#249`/`#1215`); `1`/`o3` forces `-O3`, `od` forces `-Od`, `0` skips the replacement. |
| `LARP_HOST_FLOAT` | `0`/`off`, `1`/`on`, bitmask `1..7` | `0` (off) | Opt-in NVIDIA-only float lowering fast-paths (`1` / `on` enables `0b111`; bit `0` = native `FMax`/`FMin`, bit `1` = `legacy_mul` normal non-zero constant shortcut, bit `2` = `med3` clamp for two non-NaN constants). Gated strictly to DXGI `VendorId == 0x10de` at runtime (no-op on AMD/Intel) and folded into `shader_cache.rs` `build()` so `=0` and `=1` shader caches stay isolated. |
| `LARP_HOST_NVIDIA` | `1`/`on`/`true`, `0`/unset | unset (`false`) | Manual CLI-only override for offline `larp translate` (e.g. testing `LARP_HOST_MAX_WAVE=32` with `LARP_HOST_FLOAT=1` without a live GPU). Not a runtime GPU-detection substitute; `larp-gpu` always checks DXGI `VendorId == 0x10de`. |
| `LARP_OWNERLESS_VIEWS` | `<n>`, `0` | `1048576` | How many view-table entries with no resource to free them are kept. A placed view that no longer fits a shape record becomes one, and nothing else frees it: about 15,000 a second once the shapes are full, 16.7 GB after 70 minutes, and the frame time doubles. `0` keeps them all, as before. The oldest past the cap are dropped. A slot still naming a dropped entry reads as no view until the title writes that slot again. Every five minutes the log has a `views' table:` line with the shapes used, these entries kept, and how many placed views found the shapes full since the last line; a warning marks when the shapes first fill and when the cap is first reached. |
| `LARP_KEPT_MIPS_MB` | `<MiB>` | one twenty-fourth of the card's target, bounded between 128 and 512 MiB | Overrides the ceiling for unused mip textures. `0` disables the cache. The card's budget can still cause earlier eviction. A smaller cache may reread textures when an area is revisited. |
| `LARP_FAST_HEAP_TABLES` | `0`/`off` to disable (takes effect on restart) | on | Fast-path `(list.id(), heaps)` cache check in `draw::State::heap_buffers` and `view_shifts`. |
| `LARP_OPT_COPY_BATCH` | `0`/`off` to disable (takes effect on restart) | on | Unifies disjoint `pieces_send` + `small_send` + `heapfeed` copies into one `copy_send`, sorts/coalesces contiguous copies, and orders overlapping runs on one `ID3D12GraphicsCommandList7` with a `COPY_DEST` global enhanced barrier. |
| `LARP_DESCRIPTOR_STRIPES` | `0`, `1`, `2` (restart required) | `0` | Controls the locks that serialize writes to descriptor slots. Mode `0` and unrecognized values keep 64 locks selected by the low slot bits. Both experimental modes hash the slot and scale the lock count with heap size, starting at 64. Mode `1` caps it at 1,024 locks (64 KiB per heap). Mode `2` caps it at 16,384 (1 MiB). These modes may help when different slots contend for the same lock. Access to the same slot still serializes. See the [contention benchmark](../tools/descriptor_locks.rs). |
| `LARP_OPT_VIEW_MIRROR` | `0`/`off` to disable (takes effect on restart) | on | Skips redundant `null_for` D3D12 calls via per-slot `null_kind`, shadows `strides` to avoid no-op WC GPU memory flushes, and uses a lock-free `is_buffer` bitset in `HostHeap::note_buffer` (on top of the striped `HostHeap::made`). |
| `LARP_OPT_LIST_REUSE` | `0`/`off` to disable (takes effect on restart) | on | Skips redundant `HostList::clear()` in `HostList::reset()` on already-released lists, guards empty `own_back()`, and batches `SPARE_STATES`/`IDLE` locks in `list::recycle()`. |
| `LARP_OPT_RELEASE_HELD` | `0`/`off` to disable (takes effect on restart) | on | Skips contending on `RELEASING` during speculative `queue::release_held` calls (`try_lock` + `RECHECK` handoff), and drops completed release-only COM uploads/shadows on a bounded low-priority `larp-reaper` thread. |
| `LARP_OPT_FENCE_WAIT` | `0`/`off` to disable (takes effect on restart) | on | Detours the title's busy-wait fence wait (`+0x4FB0AD0`, build 1.0.2.1 BLAKE3 `b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93`) to a 64-iteration spin followed by `WaitOnAddress` (1 ms timeout), woken by `WakeByAddressAll` in `fence::set`. Falls back to the original wait on null `obj`/`desc`, non-zero descriptor `context`, custom comparator, null or unaligned fence address, or `u64::MAX`; skipped on other builds. |
| `LARP_RESIDENCY_PRIORITY` | `0`, `off`, `false`, `no` to disable (takes effect on restart) | on | Sets tiered WDDM residency priorities (`ID3D12Device1::SetResidencyPriority`): `HIGH` for committed render targets, depth-stencil buffers, frame-generation/sharpening surfaces, and card buffer heaps; elevated (`NORMAL`–`HIGH` midpoint) for committed UAV textures, shader-writable card buffers, and CPU-visible VRAM (`GPU_UPLOAD` / NVAPI CVV); untouched `NORMAL` for read-only streamed textures; `LOW` for system-memory upload/read-back/shared heaps so WDDM evicts cold textures and staging memory before hot frame targets on 6–12 GiB GPUs. |
| `LARP_AUDIO_LOCK` | `1` to enable, `0`/`off` to disable | off | Locks APU heap pages (XMA input and rings) in the process's working set, up to 1 GiB, so a long session that has paged most of larp's committed memory out does not make a burst of new voices wait on those pages and miss the mixer's deadline. |
| `LARP_DXC_JOBS` | `<1..16>` | `min(cores, 4)` | Build-time worker cap for parallel `dxc` replacement shader compilation in `apps/larp/build.rs`. Every source goes through the pool, largest first; each `dxc` peaks near 260 MB, so the default stays near 1 GB. |
| `LARP_FSR_AUTO_EXPOSURE` | `0`, `off`, `false`, `no` to disable | title / FSR default | Experimental AMD FSR-only override: clears `FFX_UPSCALE_ENABLE_AUTO_EXPOSURE` when creating the FSR context. Unset preserves the title's flags. Ignored by DLSS and DittoSR. |
| `LARP_FSR_PRE_EXPOSURE` | positive finite float (e.g. `0.25`) | title default | Experimental AMD FSR-only override for `DispatchUpscale::pre_exposure`. Invalid, zero, negative, NaN and infinite values are ignored. Ignored by DLSS and DittoSR. |
| `LARP_TEXTURE_AT_CACHE` | `1`, `on`, `true`, `yes` to enable | `0` (off) | Caches up to 16,384 canonicalized `(address, desc)` lookups per thread in `resource::texture_at`. Repeated hits avoid the `PLACED_TEXTURES` mutex at a cost of up to ~1 MiB per recording thread. Tested on RTX 5090 under Linux (Proton / vkd3d-proton) and native Windows D3D12. The Windows run showed no consistent 1% low improvement in a GPU-bound scene. [Windows measurements](https://github.com/gamingwithhomie/larp/pull/1279#issuecomment-7464163000) |
| `LARP_COPY_MEMO` | `1`, `on`, `true`, `yes` to enable | `0` (off) | Opt-in per-list 64-slot thread-local weak memo (`Weak<Shadow>`) for repeated `shadow::find` lookups within a command list's `draw::State::bind` scope (invalidated on list close/reset, stage sequence, or frame change, without pinning idle streaming windows above `Arc::strong_count == 1`). Tested only on Linux (Proton / vkd3d-proton) with NVIDIA GeForce RTX 5090; native Windows D3D12, AMD, and Intel are not yet validated. |
| `LARP_HEAP_COALESCE` | `0`, `off`, `false`, `no` to disable | `1` (on) | Temporary rollback switch (scheduled for removal after v1.2.x validation): disables small (`<= 4 KiB`) fed-heap write coalescing before upload staging. |
