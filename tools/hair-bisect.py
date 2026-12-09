#!/usr/bin/env python3
r"""Find which commit took the hair shadows, with your eyes as the answer.

    python tools/hair-bisect.py --good 85b5b41 --bad HEAD
    python tools/hair-bisect.py --good 85b5b41 --bad HEAD \
        --paths crates/larp-shader crates/larp-gpu/src/rt.rs crates/larp-gpu/src/bvh.rs shaders/replace

What it does, in a worktree of its own so your checkout never moves:

  1. `git bisect start <bad> <good>` (optionally limited to the paths that can reach a
     raytraced shadow, which cuts the steps by most of the CI and docs churn).
  2. Every round: builds `cargo build --release -p larp` at the commit git picked, with
     `LARP_BUILD=bisect-<sha>` so the log says which build you were looking at, and puts
     `bin\larp.exe` and `bin\shader-replace\` of the install in its `--install` folder.
     The containers are copied too, because a build of an old revision ships old
     containers and testing a mixture of the two finds nothing.
  3. Asks one question: does the character's shadow have hair in it? `g` good (hair
     there), `b` bad (bald), `s` skip (couldn't tell), `q` stop where you are.
  4. At the end prints the first commit that lost the hair, and restores your tip build
     into the install (`--no-restore` to leave the last test in).

Nothing is pushed, no tag, no branch is touched. Ctrl-C at any point leaves the bisect
state where it was; run it again with the same arguments to continue.
"""

import argparse
import datetime
import os
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def sh(*args, cwd=None, check=True):
    return subprocess.run(args, cwd=cwd or ROOT, capture_output=True, text=True, check=check).stdout.strip()


def say(msg):
    print(msg, flush=True)


def die(msg):
    print(f"bisect: {msg}", file=sys.stderr)
    raise SystemExit(2)


def worktree(path, start=None):
    """A worktree at `path`, created at `start` (or the current HEAD) if it is not there."""
    if os.path.isdir(path):
        return path
    sh("git", "worktree", "add", "--detach", path, *([start] if start else []))
    return path


def install(target, built, label):
    """The built program and its containers into an install's `bin`."""
    exe = os.path.join(built, "target", "release", "larp.exe")
    shaders = os.path.join(built, "target", "shader-replace")
    if not os.path.isfile(exe):
        die(f"{exe} is missing; the build did not produce it")
    if not os.path.isdir(shaders):
        die(f"{shaders} is missing; the build does not compile the replacements")
    bin_ = os.path.join(target, "bin")
    if not os.path.isdir(bin_):
        die(f"{bin_} is not an install's bin folder; pass --install pointing at the Larp folder")
    shutil.copy2(exe, os.path.join(bin_, "larp.exe"))
    dst = os.path.join(bin_, "shader-replace")
    if os.path.isdir(dst):
        shutil.rmtree(dst)
    shutil.copytree(shaders, dst)
    say(f"bisect: installed {label} ({os.path.getsize(exe)} bytes, "
        f"{sum(len(f) for _, _, f in os.walk(shaders))} replacement files) into {bin_}")


def build(work, sha):
    env = dict(os.environ, LARP_BUILD=f"bisect-{sha[:9]}", LARP_DXC_JOBS=os.environ.get("LARP_DXC_JOBS", "12"))
    started = datetime.datetime.now()
    r = subprocess.run(["cargo", "build", "--release", "-p", "larp", "--offline"], cwd=work, env=env)
    if r.returncode != 0:
        die(f"the build of {sha[:9]} failed; answer `s` to skip this commit, or fix the build")
    say(f"bisect: built {sha[:9]} in {int((datetime.datetime.now() - started).total_seconds())} s")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--good", default="85b5b41", help="a revision where the shadow had hair (default: the stock import)")
    ap.add_argument("--bad", default="HEAD", help="a revision that is bald (default: HEAD)")
    ap.add_argument("--install", default=r"C:\Users\dpandza\CL", help="the Larp folder to test in")
    ap.add_argument("--work", default=os.path.join(os.path.dirname(ROOT), "larp-bisect"), help="worktree to bisect in")
    ap.add_argument("--paths", nargs="*", default=[], help="limit the walk to these paths")
    ap.add_argument("--restore", dest="restore", action="store_true", default=True)
    ap.add_argument("--no-restore", dest="restore", action="store_false")
    ap.add_argument("--start", action="store_true", help="start the bisect even if one is already running")
    ap.add_argument("--one", action="store_true", help="build and install the commit picked, then stop")
    ap.add_argument("--verdict", choices="gbs", help="feed one answer (g hair, b bald, s skip) and name the next commit")
    args = ap.parse_args()

    work = worktree(args.work)
    if sh("git", "rev-parse", "--is-inside-work-tree", cwd=work) != "true":
        die(f"{work} is not a worktree")
    state = os.path.join(sh("git", "rev-parse", "--git-dir", cwd=work).split("\n")[0], "BISECT_LOG")
    state = state if os.path.isabs(state) else os.path.join(work, state)
    if os.path.isfile(state):
        say("bisect: a bisect is already running there; continuing it (pass --start to begin again)")
    else:
        good = sh("git", "rev-parse", args.good, cwd=work)
        bad = sh("git", "rev-parse", args.bad, cwd=work)
        cmd = ["git", "bisect", "start", bad, good] + args.paths
        say("bisect: " + " ".join(cmd))
        sh(*cmd, cwd=work)

    if args.one or args.verdict:
        if args.verdict:
            out = sh("git", "bisect", {"g": "good", "b": "bad", "s": "skip"}[args.verdict], cwd=work)
            say("        " + (out.splitlines()[-1] if out else ""))
            if "first bad commit" in out:
                return
        sha = sh("git", "rev-parse", "HEAD", cwd=work)
        say(f"bisect: at {sha[:9]}  " + sh("git", "log", "-1", "--format=%s", cwd=work))
        build(work, sha)
        install(args.install, work, f"bisect {sha[:9]}")
        say(f"bisect: look at the shadow, then --verdict g (hair) or b (bald). "
            f"Or run it without --one/--verdict to answer them yourself.")
        return

    n = 0
    while True:
        sha = sh("git", "rev-parse", "HEAD", cwd=work)
        subj = sh("git", "log", "-1", "--format=%s", cwd=work)
        n += 1
        say(f"\nbisect: step {n} at {sha[:9]}  {subj[:78]}")
        if not build_and_install(work, args.install, sha):
            break
        say("        Start the game, put the camera on a character's shadow, then:")
        try:
            ans = input("        g = hair in the shadow, b = bald, s = skip, q = stop > ").strip().lower()[:1]
        except EOFError:
            ans = "q"
        if ans == "g":
            out = sh("git", "bisect", "good", cwd=work)
        elif ans == "b":
            out = sh("git", "bisect", "bad", cwd=work)
        elif ans == "s":
            out = sh("git", "bisect", "skip", cwd=work)
        else:
            say("bisect: stopped; the state is kept, run the same command again to continue")
            return
        say("        " + out.splitlines()[-1] if out else "")
        if "first bad commit" in out:
            found = [line for line in out.splitlines() if "first bad commit" in line]
            say("\n" + "=" * 72)
            say(found[-1].strip() if found else out)
            say("=" * 72)
            break

    tip = sh("git", "rev-parse", "HEAD")
    if args.restore:
        say(f"\nbisect: building your tip {tip[:9]} to put back in the install")
        sh("git", "checkout", "--detach", tip, cwd=work)
        build(work, tip)
        install(args.install, work, f"tip {tip[:9]}")
    sh("git", "bisect", "reset", cwd=work, check=False)
    say("bisect: done. Answer the question above for the commit it names and the fix is a one-liner in it.")


def build_and_install(work, install_, sha):
    build(work, sha)
    try:
        install(install_, work, f"bisect {sha[:9]}")
    except SystemExit as e:
        say(str(e))
        return False
    return True


if __name__ == "__main__":
    main()
