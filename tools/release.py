#!/usr/bin/env python3
"""Build a larp-huang release: bump the version, compile it, package it, hash it.

    python tools/release.py 0.42
    python tools/release.py 0.42 --vendor C:\\path\\to\\Larp\\bin
    python tools/release.py 0.42 --update-only --tag

What it does, in order.

  1. Sets `[workspace.package] version` to the release (`0.42` becomes `0.42.0`,
     a `0.42.1` stays as it is; unfinished software lives under a zero major,
     each release is a step of the minor).
  2. Builds `cargo build --release -p larp` with `LARP_BUILD` set, so
     `larp_gpu::host::build_name()` reports the version in the window title and
     in the log instead of `dev`, and with `--remap-path-prefix` for this working
     tree, the cargo registry and the home folder, so the binary carries no build
     machine path. `env!("CARGO_MANIFEST_DIR")` is a literal string and remapping
     does not reach it, so any leftover absolute path to this tree is overwritten
     in the finished binary with an equal-length neutral one; it feeds only
     `larp_core::policy`, the check that no game output is written inside the
     source tree, which is inert in an installed binary either way. Pass
     `--no-patch` to fail instead, and build from a path that holds no name to
     need neither.
  3. Assembles `Larp/` in the shape of upstream's FULL package. The layer's own
     files come from this build, `bin\\larp.exe` and `bin\\shader-replace\\`. The
     vendor binaries, `bin\\D3D12\\`, `bin\\dlss\\`, `bin\\fsr\\` and the VC++ and
     SDL runtimes, are not in this repository, so they are taken from a working
     install named by `--vendor` (default: the `LARP_VENDOR` variable). Without
     them there is no FULL to make and the run stops, unless `--update-only`,
     which packages `larp.exe` and the replacements alone, the shape of
     upstream's UPDATE zip, for dropping over an install that has them.
  4. Writes `BUILD.txt` (and the two line `README.txt`), prints both SHA-256s,
     and with `--tag` leaves a signed-by-nobody `v<version>` tag on the commit.

Nothing is uploaded or pushed. The zip is not added to git, no binary or archive
belongs in this tree.
"""

import argparse
import datetime
import hashlib
import os
import re
import shutil
import subprocess
import sys
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXCLUDE_PERSONAL = ("vendor", "install", "cache", "logs", "data")


def sh(*args, check=True):
    return subprocess.run(args, cwd=ROOT, capture_output=True, text=True, check=check).stdout.strip()


def die(msg):
    print(f"release: {msg}", file=sys.stderr)
    raise SystemExit(2)


def cargo_version(release):
    parts = release.split(".")
    if len(parts) not in (2, 3) or not all(p.isdigit() for p in parts):
        die(f"version {release!r} is not N.N or N.N.N")
    if parts[0] != "0":
        print(f"release: note, {release} is not a 0.x version and this is unfinished software")
    return release if len(parts) == 3 else release + ".0"


def set_version(cargo_ver):
    path = os.path.join(ROOT, "Cargo.toml")
    text = open(path, encoding="utf-8").read()
    new, n = re.subn(r'(?m)^version = "[^"]*"(?=\s*$)', f'version = "{cargo_ver}"', text, count=1)
    if n != 1:
        die("no [workspace.package] version line in Cargo.toml")
    if new != text:
        open(path, "w", encoding="utf-8", newline="").write(new)
        sh("cargo", "update", "-w", "--offline", check=False)
    print(f"release: Cargo.toml at {cargo_ver}")


def remap_flags():
    home = os.path.expanduser("~")
    registry = os.path.join(home, ".cargo", "registry", "src")
    return [
        f"--remap-path-prefix={ROOT}=/larp-huang",
        f"--remap-path-prefix={os.path.dirname(registry)}=/cargo",
        f"--remap-path-prefix={registry}=/cargo/registry/src",
        f"--remap-path-prefix={home}=/build/home",
    ]


def personal_bytes():
    """The absolute paths that must not survive into a shipped binary."""
    return [p.encode() for p in (ROOT, os.path.expanduser("~")) if p]


def scrub(exe):
    """Overwrite any baked absolute path of this machine with a neutral one, same length."""
    data = open(exe, "rb").read()
    token = b"C:\\larp-huang\\release\\build\\"
    hits = 0
    out = bytearray(data)
    for needle in personal_bytes():
        for m in re.finditer(re.escape(needle), out, re.IGNORECASE):
            s, e = m.start(), m.end()
            fill = (token + b"-" * (e - s))[: e - s]
            out[s:e] = fill
            hits += 1
    if hits:
        open(exe, "wb").write(bytes(out))
    return hits


def leaked(exe):
    data = open(exe, "rb").read()
    return sum(len(re.findall(re.escape(n), data, re.IGNORECASE)) for n in personal_bytes())


def tuned_flags(args):
    """The `-C` flags this build is tuned by, beyond the remaps: one CPU generation,
    and profile-guided optimisation in one of its two directions.

    Both are opt-in per invocation and neither is a default, and the reason is the same
    for both: they make the binary faster on the machine they were made for and *unable
    to run* (a `v3` build takes an illegal instruction on a pre-AVX2 CPU) or quietly
    unrepresentative (a PGO build trained on someone's two-minute drive) on someone
    else's. A build that carries either says so in BUILD.txt and in the zip's name, so
    a tuned artifact cannot be handed out as the shippable one by mistake.
    """
    flags = []
    if args.cpu:
        flags.append(f"-Ctarget-cpu={args.cpu}")
    if args.pgo_instrument:
        out = args.pgo_out or os.path.join(ROOT, "pgo", "raw")
        os.makedirs(out, exist_ok=True)
        flags.append(f"-Cprofile-generate={out}")
    if args.pgo_use:
        flags.append(f"-Cprofile-use={merge_profile(args)}")
        flags.append("-Cllvm-args=-pgo-warn-missing-profile")
    return flags


def profdata():
    """The `llvm-profdata` that came with this rustc: merging with a different LLVM
    than the one that wrote the raw files is how a profile silently trains nothing."""
    sysroot = subprocess.run(["rustc", "--print", "sysroot"], capture_output=True, text=True).stdout.strip()
    for host in ("x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu"):
        for name in ("llvm-profdata.exe", "llvm-profdata"):
            at = os.path.join(sysroot, "lib", "rustlib", host, "bin", name)
            if os.path.exists(at):
                return at
    die("no llvm-profdata beside this rustc (rustup component add llvm-tools)")


def merge_profile(args):
    """Merges the collected `.profraw` into the one file the build reads, refusing a
    build that would claim PGO while trained on nothing - and on nothing *from this
    revision*, which is the way a tuned build ends up tuned for someone else's day."""
    raw_dir = args.pgo_out or os.path.join(ROOT, "pgo", "raw")
    raw = [os.path.join(raw_dir, f) for f in sorted(os.listdir(raw_dir))] if os.path.isdir(raw_dir) else []
    raw = [f for f in raw if f.endswith(".profraw")]
    if not raw:
        die(f"--pgo-use: no .profraw in {raw_dir}; build with --pgo-instrument, play, then merge")
    stamp = os.path.join(raw_dir, "REVISION")
    here = sh("git", "rev-parse", "--short", "HEAD")
    if os.path.exists(stamp):
        was = open(stamp, encoding="utf-8").read().strip()
        if was != here:
            die(f"--pgo-use: the profile was collected at {was}, this build is {here}; "
                "a profile trained on other code tunes for other code - collect it again")
    else:
        die(f"--pgo-use: {raw_dir} has no REVISION stamp from a --pgo-instrument build of this tree")
    merged = os.path.join(ROOT, "pgo", "merged.fdata")
    os.makedirs(os.path.dirname(merged), exist_ok=True)
    print(f"release: merging {len(raw)} .profraw into {merged}")
    r = subprocess.run([profdata(), "merge", "-o", merged, "-f", *raw], cwd=ROOT)
    if r.returncode:
        die("llvm-profdata merge failed")
    return merged


def tuned_says(args):
    """The BUILD.txt lines a tuned build owes whoever reads it next."""
    says = []
    if args.cpu:
        says.append(f"CPU: built for -Ctarget-cpu={args.cpu}; it takes an illegal instruction on older CPUs.")
    if args.pgo_instrument:
        says.append("PGO: this build COLLECTS a profile (it is slower); play it, then build --pgo-use.")
    if args.pgo_use:
        says.append(
            f"PGO: trained on the profile in {args.pgo_out or os.path.join(ROOT, 'pgo', 'raw')} "
            f"(collected at {open(os.path.join(args.pgo_out or os.path.join(ROOT, 'pgo', 'raw'), 'REVISION'), encoding='utf-8').read().strip()}); "
            "it is a build for the driving that made that profile."
        )
    return says


def tuned_suffix(args):
    bits = []
    if args.cpu:
        bits.append("cpu-" + args.cpu.replace("x86-64-", ""))
    if args.pgo_instrument:
        bits.append("pgo-collect")
    if args.pgo_use:
        bits.append("pgo")
    return ("-" + "-".join(bits)) if bits else ""


def build(args, release):
    flags = remap_flags() + tuned_flags(args)
    env = dict(os.environ, LARP_BUILD=release, RUSTFLAGS=" ".join(flags))
    if args.pgo_instrument:
        # The revision the profile belongs to, written beside the raw files the
        # instrumented binary will leave there: --pgo-use refuses a mismatch.
        raw_dir = args.pgo_out or os.path.join(ROOT, "pgo", "raw")
        os.makedirs(raw_dir, exist_ok=True)
        with open(os.path.join(raw_dir, "REVISION"), "w", encoding="utf-8") as f:
            f.write(sh("git", "rev-parse", "--short", "HEAD") + "\n")
    if (args.pgo_use or args.pgo_instrument) and os.environ.get("LARP_PROFILE") == "harvest":
        print("release: note, PGO with fat LTO (the harvest profile) is where a bad "
              "instrumentation build goes wrong; this one uses the release profile")
    print(f"release: building with LARP_BUILD={release} and {len(env['RUSTFLAGS'].split())} rustflags")
    r = subprocess.run(
        ["cargo", "build", "--profile" if os.environ.get("LARP_PROFILE") else "--release",
         *( [os.environ["LARP_PROFILE"]] if os.environ.get("LARP_PROFILE") else []),
         "-p", "larp", "--offline"],
        cwd=ROOT, env=env,
    )
    if r.returncode:
        die("cargo build failed")
    profile = os.environ.get("LARP_PROFILE") or "release"
    return os.path.join(ROOT, "target", profile, "larp.exe")


def replaces_personal(exe, no_patch=False):
    n = leaked(exe)
    if not n:
        return 0
    if no_patch:
        die(f"{n} build machine path(s) baked in the binary and --no-patch was given; "
            "build from a folder whose path holds no name")
    patched = scrub(exe)
    left = leaked(exe)
    if left:
        die(f"{left} path(s) survived the overwrite")
    print(f"release: neutralised {patched} baked path(s) in larp.exe")
    return patched


def sha256(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest().upper()


def since_base():
    for remote in ("upstream/main", "origin/main"):
        try:
            base = sh("git", "merge-base", "HEAD", remote)
        except subprocess.CalledProcessError:
            continue
        log = sh("git", "log", "--format=%h %s", "--no-merges", f"{base}..HEAD", "--reverse").splitlines()
        if log:
            return sh("git", "rev-parse", "--short", base), log, remote
    die("no upstream/main or origin/main to count commits from; fetch first")


# The launchers and the vendor binaries are not in this repository, upstream
# ships them in its packages and a `series-x.cmd` without `bin\launch.ps1` beside
# `larp.exe` does nothing at all, so a working install supplies both.
VENDOR_DIRS = ("D3D12", "dlss", "fsr")
VENDOR_FILES = ("msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll")
BIN_SCRIPTS = ("configure.ps1", "launch.ps1", "update-from-old-folder.ps1")
INSTALL_BIN = VENDOR_FILES + BIN_SCRIPTS
INSTALL_TOP = ("configure.cmd", "series-s.cmd", "series-x.cmd", "controls.example.ini",
               "options.ini", "harvest-owned.ps1", "OWNED-ADDONS.txt", "LICENSE.txt",
               "update-from-old-folder.cmd",
               "2b-Optional-Defender-Exclusion-RunAsAdmin.bat")


def vendor_root(args):
    v = args.vendor or os.environ.get("LARP_VENDOR") or os.environ.get("LARP_INSTALL")
    if not v:
        return None
    bin_ = v if os.path.basename(v).lower() == "bin" else os.path.join(v, "bin")
    return bin_ if all(os.path.isdir(os.path.join(bin_, d)) for d in VENDOR_DIRS) else None


def read_text(path):
    """A shipped script or ini as text, forgiving of the BOM PowerShell writes."""
    with open(path, encoding="utf-8-sig") as f:
        return f.read()


def check_replacements():
    """Stop a release that would ship another build's replacement containers.

    A container's bytes depend on the flags dxc ran with, and one of them is the
    `diagnostics` feature: with it on, the `RaytraceVBuffer_*` replacements carry
    their per-wave `rt_count` counters, which cost a wave an atomic add per
    counter, per ray-path, and run with how much glass is on the screen. The
    build records the flags of every container it writes
    (`apps/larp/build_support/dxc_cache.rs`), and this releases always builds
    plain, so a recorded container naming the counters is a diagnostics build's
    left in the folder. v0.45 shipped six of them and gave back the frame time
    71dcc2c took them out for.
    """
    out = os.path.join(ROOT, "target", "shader-replace.dxil-flags")
    if not os.path.isfile(out):
        die("target/shader-replace.dxil-flags is missing; cargo build writes it, and it is the only "
            "thing that says what flags the containers in target/shader-replace were compiled with")
    with open(out, encoding="utf-8") as f:
        rows = [line.rstrip("\n").split("\t", 1) for line in f]
    rows = [r for r in rows if len(r) == 2]
    if not rows:
        die(f"{out}: nothing is recorded in it, so nothing in target/shader-replace is accounted for")
    counted = [r[1].strip() for r in rows if "LARP_RT_COUNTS" in r[0]]
    if counted:
        die(f"{len(counted)} replacement containers were compiled with the diagnostics counters "
            f"(one is {counted[0]}); a release is built without them, so run the release build again")


def owned_addons(bin_):
    """The add-on ids the install a package is built from names in options.ini.

    They are the player's own, and a package carries them as it stands: `pack`
    copies `options.ini` verbatim, so `series-x.cmd` sets `LARP_OWNED` to the same
    ids on a machine that was just reinstalled, which is the whole point of naming
    them here. BUILD.txt says it because a package whose entitlements are only
    found by opening options.ini is a package someone publishes assuming it clean.
    """
    ini = os.path.join(os.path.normpath(os.path.join(bin_, "..")), "options.ini")
    m = re.search(r"(?m)^\s*owned_addons\s*=\s*(.*)$", read_text(ini))
    return [one.strip() for one in m.group(1).split(",") if one.strip()] if m else []


# What this fork asks for by itself, where upstream asks for nothing. A package
# that changes the picture or the world by default has to say so on the paper that
# ships with it: BUILD.txt is what somebody reads when the game "looks wrong" on a
# friend's PC, and a default that lives only in a commit message never gets read
# twice. Each line names the switch that turns it back off.
FORK_DEFAULTS = [
    "the title's vignette is left out; LARP_NO_VIGNETTE=0 or off puts it back,",
    "  or =tint for the darkening alone (2f742cd)",
    "the weather, stuck by a forced-weather lock in retail 1.0.2.1, is released;",
    "  LARP_WEATHER_FIX=0, off, false or no leaves it as the title has it (2fc564e)",
    "the endless instance-map lookup that freezes a render worker is bounded;",
    "  LARP_TINT_FIX=0, off, false or no leaves the title's own probe in place",
    "the fed graphics heap is written by the CPU straight into card memory, not",
    "  through the copy queue (from Vespera, 9b723de); LARP_FED_IN_PLACE=0 and",
    "  LARP_FED_UNLOCKED=0 put the copies back",
    "ray-traced shadows and reflections go through DLSS Ray Reconstruction",
    "  (rickestrickster's, on by default); LARP_DLSS_RR=0 or off puts the title's",
    "  own denoisers and plain DLSS Super Resolution back",
]


def check_owned_addons(root, bin_):
    """Stop a release whose package cannot carry the add-ons the player owns.

    `LARP_OWNED` (`crates/larp-hle/src/modules/xstore.rs`) is the only answer a
    durable licence gets offline, and a package is as good as the install it was
    packed from: `options.ini` needs an `owned_addons` key and `bin\\launch.ps1`
    needs to set the variable from it, after its own `LARP_*` cleanup block. An
    install missing either leaves every add-on the title asks about answering
    unowned, and nothing in the log says why: the store module never hears the
    name. `harvest-owned.ps1` ships beside `options.ini` for the same reason, so
    a fresh install can read its own ids out of one play log instead of losing
    them. The ids are the player's own; see docs/environment-variables.md.
    """
    ini, launch = os.path.join(root, "options.ini"), os.path.join(bin_, "launch.ps1")
    bad = []
    m = re.search(r"(?m)^\s*owned_addons\s*=\s*(.*)$", read_text(ini))
    if not m:
        bad.append(f"{ini}: no owned_addons key")
    elif m.group(1).strip():
        # The ids are the player's own, and they ride along in the package.
        print(f"release: packing the add-ons this install names: {m.group(1).strip()}")
        print("release: empty that line in the install a public package is built from")
    text = read_text(launch)
    if "owned_addons" not in text or "LARP_OWNED" not in text:
        bad.append(f"{launch}: never sets LARP_OWNED from owned_addons")
    if bad:
        die("; ".join(bad) + " - a release packed from this install would leave its "
                             "player's owned add-ons answering unowned")


def pack(args, release, exe, build_txt, readme_txt):
    out = os.path.abspath(os.path.join(
        ROOT, "..",
        f"larp-v{release}-windows-{'UPDATE' if args.update_only else 'FULL'}{tuned_suffix(args)}.zip"))
    bin_ = vendor_root(args)
    if not args.update_only and not bin_:
        die("no working install named by --vendor (or LARP_VENDOR) with D3D12, dlss and fsr; "
            "pass one, or pass --update-only to ship the layer alone")
    shader = os.path.join(ROOT, "target", "shader-replace")
    if not os.path.isdir(shader):
        die("target/shader-replace is missing; cargo build makes it")
    check_replacements()
    n = 0
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as z:
        def add(path, arc):
            nonlocal n
            z.write(path, arc)
            n += 1
        z.writestr("Larp/BUILD.txt", build_txt.encode())
        z.writestr("Larp/README.txt", readme_txt.encode())
        n += 2
        if bin_:
            root = os.path.normpath(os.path.join(bin_, ".."))
            gone = [f for f in INSTALL_TOP if not os.path.isfile(os.path.join(root, f))]
            gone += [f for f in BIN_SCRIPTS if not os.path.isfile(os.path.join(bin_, f))]
            if gone:
                die(f"the install at {bin_} has no " + ", ".join(gone))
            check_owned_addons(root, bin_)
            for f in INSTALL_TOP:
                add(os.path.join(root, f), "Larp/" + f)
        add(exe, "Larp/bin/larp.exe")
        # The whole tree, not just its top level: `heap-2097152/` and `nvidia-od/`
        # carry variants the layer needs, and a package without them silently puts
        # every install on the 1,000,000-slot heap ("if any installed replacement
        # lacks a usable wide variant", shaders/replace/README.md).
        for root, dirs, files in os.walk(shader):
            dirs.sort()
            for f in sorted(files):
                p = os.path.join(root, f)
                rel = os.path.relpath(p, shader).replace(os.sep, "/")
                add(p, "Larp/bin/shader-replace/" + rel)
        if bin_:
            for d in VENDOR_DIRS:
                for f in sorted(os.listdir(os.path.join(bin_, d))):
                    p = os.path.join(bin_, d, f)
                    if os.path.isfile(p):
                        add(p, f"Larp/bin/{d}/{f}")
            for f in INSTALL_BIN:
                add(os.path.join(bin_, f), "Larp/bin/" + f)
            for f in args.extra:
                p = f if os.path.isfile(f) else os.path.join(bin_, os.path.basename(f))
                if not os.path.isfile(p):
                    die(f"--extra {f}: nothing to include")
                add(p, "Larp/bin/" + os.path.basename(p))
    return out, n


def cache_impact():
    """How many replacement programs this build differs from the base on."""
    try:
        files = sh("git", "diff", "--name-only", "upstream/main..HEAD", "--", "shaders/replace").split()
    except subprocess.CalledProcessError:
        return "FULL (no upstream reference to compare)"
    n = len([f for f in files if f.endswith(".hlsl")])
    if not n:
        return "NONE (no replacement source changed)"
    return f"FULL for {n} replacement program(s), NONE for the rest"


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("release", help="version to publish, e.g. 0.42")
    ap.add_argument("--vendor", help="folder of a working Larp install to take the vendor binaries from")
    ap.add_argument("--update-only", action="store_true", help="layer only, no vendor binaries")
    ap.add_argument("--no-patch", action="store_true", help="fail on a baked machine path instead of overwriting it")
    ap.add_argument("--tag", action="store_true", help="tag the commit v<release> afterwards")
    ap.add_argument("--cpu", metavar="ARCH",
                    help="build for one CPU generation, e.g. x86-64-v3 (AVX2, what the other fork's "
                         "builds use): faster, and an illegal instruction on older CPUs, so BUILD.txt "
                         "and the zip's name both say which machine it is for")
    ap.add_argument("--pgo-instrument", action="store_true",
                    help="build the profile-collecting binary (slower: play it, then build --pgo-use)")
    ap.add_argument("--pgo-use", action="store_true",
                    help="build with the profile collected by --pgo-instrument, refusing a profile "
                         "from another revision or an empty one")
    ap.add_argument("--pgo-out", metavar="DIR", help="where the profile lives (default pgo/raw)")
    ap.add_argument("--extra", action="append", default=[], metavar="FILE",
                    help="an optional bin file to include beyond upstream's set, e.g. "
"%(prog)s --extra SDL3.dll; a name or a path, "
"%(prog)s once per file")
    args = ap.parse_args()

    release = args.release.lstrip("vV")
    cargo_ver = cargo_version(release)
    set_version(cargo_ver)
    exe = build(args, release)
    replaces_personal(exe, args.no_patch)
    base, log, remote = since_base()
    fork = sh("git", "remote", "get-url", "origin", check=False) or "this fork"
    built = datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ")
    title = "Grandpa Huang's secret sauce."

    kind = "UPDATE" if args.update_only else "FULL"
    lines = [
        f"larp-huang v{release} - Windows NVIDIA ({kind})",
        "",
        f"Fork: {fork}",
        f"Built from: {sh('git', 'rev-parse', '--short', 'HEAD')} on "
        f"{sh('git', 'rev-parse', '--abbrev-ref', 'HEAD')}, base {remote} at {base}",
        f"Built UTC: {built}",
        f"larp.exe SHA-256: {sha256(exe)}",
        f"Window title shows: LarpCity {release}",
        "Build note: compiled with --remap-path-prefix, no build machine path in the binary.",
        *tuned_says(args),
        f"Shader Cache Impact: {cache_impact()}",
        "",
        "Commits since the base",
    ]
    lines += [f"  {l}" for l in log]
    lines += ["", "Fork defaults that differ from upstream (each opt-out, each in the docs)"]
    lines += ["  " + one for one in FORK_DEFAULTS]
    bin_ = vendor_root(args)
    if bin_ and owned_addons(bin_):
        lines += [
            "",
            "Owned add-ons: the options.ini in here names these, and the launcher",
            "  sets LARP_OWNED from it, so a reinstall starts with them owned.",
        ]
        lines += [f"    {one}" for one in owned_addons(bin_)]
        lines += ["  See Larp\\OWNED-ADDONS.txt. Empty that line before publishing for anyone else."]
    lines += [
        "",
        "Install" if not args.update_only else "Install over an existing one",
        "  Extract, run configure.cmd once and point it at the game folder, then",
        "  series-x.cmd (16 GB and up of VRAM) or series-s.cmd. Once per machine, as",
        "  Administrator from Larp\\bin: .\\larp.exe nv-profile --mb 2048. Wait for the",
        "  compilation bar to reach 100% before touching input. No game files.",
        "",
    ]
    lines += [
        "Third party binaries",
        "  bin\\dlss\\ and bin\\fsr\\ are NVIDIA and AMD upscaler and frame generation",
        "  runtimes, bin\\D3D12\\ is Microsoft's D3D12 Agility SDK, the msvcp140 and",
        "  vcruntime140 DLLs are the Visual C++ runtime and SDL3.dll is SDL. All are",
        "  unmodified vendor files under their own licences; the layer itself is",
        "  GPL-3.0-or-later, LICENSE.txt.",
    ] if not args.update_only else [
        "Not included, and deliberately",
        "  No NVIDIA NGX, AMD FidelityFX, D3D12 Agility SDK, VC++ runtime or SDL3.",
        "  This replaces bin\\larp.exe and bin\\shader-replace\\ of an install that",
        "  already has them. The layer itself is GPL-3.0-or-later, LICENSE.txt.",
    ]
    build_txt = "\n".join(lines) + "\n"
    readme_txt = f"{title}\n\nLarp\\configure.cmd once, then series-x.cmd or series-s.cmd. No game files in\nhere, bring your own. GPL-3.0-or-later, see LICENSE.txt.\n"

    out, entries = pack(args, release, exe, build_txt, readme_txt)
    print(f"\nrelease: {out}")
    print(f"  {round(os.path.getsize(out) / 1048576, 1)} MB, {entries} entries")
    print(f"  zip SHA-256      {sha256(out)}")
    print(f"  larp.exe SHA-256 {sha256(exe)}")
    if args.tag:
        sh("git", "tag", f"-a", f"v{release}", "-m", f"v{release}", check=False)
        print(f"release: tagged v{release}; push it with git push origin v{release}")
    print("release: nothing was pushed and the zip is not in git, keep it that way")


if __name__ == "__main__":
    main()
