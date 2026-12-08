#!/usr/bin/env python3
"""build.py: reproducible build of Hyprland, Quickshell and their dependencies (FeatheryOne).

Source of truth: versions.lock (exact commit, flags, patches and check of each
component) + patches/. The clones in ~/src/hyprland-build/<repo> only serve as a store
of git objects: the build happens in a clean worktree at .worktrees/<name>-<commit>, with
the patches applied from the files. That way a change that only exists loose in the
clone (with no .patch file) shows up in `verify` instead of vanishing in a `git checkout`.

  verify [--summary] [NAMES...] lock x clones x installed (changes nothing)
  plan [NAMES...]               shows the steps the build would run
  build NAMES... [--install | --destdir DIR] [--jobs N]
                                builds in the worktree; --install takes a Timeshift snapshot
                                (featheryone-snapshot create pre-build) and installs with sudo;
                                --destdir installs into a test folder, without sudo
  lock-refresh NAMES...         records the clone's current commit/tag in the lock (after an update)
  clean [NAMES...]              deletes the build worktrees (Hyprland takes ~3 GB; the build recreates it)

Lock order = build order (dependencies first). Caelestia shell and CLI appear in the
lock only as a record: desktop-auto-update is what updates both.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path

BD = Path(__file__).resolve().parent
LOCK = BD / "versions.lock"
PATCHES = BD / "patches"
WORKTREES = BD / ".worktrees"
SNAPSHOT = "/usr/local/bin/featheryone-snapshot"
ENV = dict(os.environ)
for var, val in (("PKG_CONFIG_PATH", "/usr/local/lib64/pkgconfig:/usr/local/lib/pkgconfig:/usr/local/share/pkgconfig"),
                 ("CMAKE_PREFIX_PATH", "/usr/local"), ("LD_LIBRARY_PATH", "/usr/local/lib64"),
                 ("PATH", "/usr/local/bin")):
    ENV[var] = val + (":" + ENV[var] if ENV.get(var) else "")


def load_lock() -> dict:
    return json.loads(LOCK.read_text())


def save_lock(lock: dict) -> None:
    tmp = LOCK.with_suffix(".tmp")
    tmp.write_text(json.dumps(lock, ensure_ascii=False, indent=2) + "\n")
    tmp.replace(LOCK)


def sh(cmd, cwd=None, check=True, capture=False, env=None) -> subprocess.CompletedProcess:
    print("  $", " ".join(map(str, cmd)), flush=True) if not capture else None
    return subprocess.run(list(map(str, cmd)), cwd=cwd, check=check, text=True, env=env or ENV,
                          capture_output=capture)


def git(repo: Path, *args, check=False) -> str:
    r = subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True)
    if check and r.returncode:
        raise RuntimeError(f"git {' '.join(args)} in {repo}: {r.stderr.strip()}")
    return r.stdout.strip()


def select(lock: dict, names: list[str]) -> list[dict]:
    comps = lock["components"]
    if not names:
        return comps
    by = {c["name"]: c for c in comps}
    missing = [n for n in names if n not in by]
    if missing:
        raise SystemExit(f"component(s) not in the lock: {', '.join(missing)}")
    return [c for c in comps if c["name"] in names]      # keep the lock order


def stack_applied(repo: Path, stack: list[str]) -> dict[str, bool]:
    """Which patches of the stack are in the clone's working tree. The stack is applied in order to a
    temporary index starting from HEAD (stacked patches touch the same lines, so none can be checked
    on its own), and the files of each patch must match the working tree."""
    result = dict.fromkeys(stack, False)
    index = repo / ".git" / "build-py-verify.index"
    env = dict(os.environ, GIT_INDEX_FILE=str(index))
    try:
        if subprocess.run(["git", "-C", str(repo), "read-tree", "HEAD"], env=env,
                          capture_output=True).returncode != 0:
            return result
        for p in stack:
            if subprocess.run(["git", "-C", str(repo), "apply", "--cached", str(PATCHES / p)],
                              env=env, capture_output=True).returncode != 0:
                break
            result[p] = True
        for p in stack:
            for f in patch_files(PATCHES / p) if result[p] else ():
                want = subprocess.run(["git", "-C", str(repo), "ls-files", "-s", "--", f], env=env,
                                      capture_output=True, text=True).stdout.split()
                path = repo / f
                have = subprocess.run(["git", "-C", str(repo), "hash-object", "--", f],
                                      capture_output=True, text=True).stdout.strip() if path.is_file() else ""
                if (want[1] if len(want) > 1 else "") != have:
                    result[p] = False
    finally:
        index.unlink(missing_ok=True)
    return result


def patch_files(patch: Path) -> set[str]:
    return {line[6:].strip() for line in patch.read_text(errors="replace").splitlines() if line.startswith("+++ b/")}


# ------------------------------------------------------------------ verify

def check_installed(c: dict) -> tuple[bool, str]:
    chk = c.get("check") or {}
    if "pkgconfig" in chk:
        r = subprocess.run(["pkg-config", "--modversion", chk["pkgconfig"]], capture_output=True, text=True, env=ENV)
        got = r.stdout.strip() or "missing"
        return got == chk["version"], f"pkg-config {chk['pkgconfig']} = {got} (expected {chk['version']})"
    if "command" in chk:
        try:
            out = subprocess.run(chk["command"], capture_output=True, text=True, timeout=20, env=ENV)
            text = (out.stdout + out.stderr).strip()
        except (OSError, subprocess.TimeoutExpired) as e:
            return False, f"{chk['command'][0]}: {e}"
        ok = chk["expect"] in text
        return ok, f"{chk['command'][0]} {'contains' if ok else 'does NOT contain'} {chk['expect'][:12]}"
    if "path" in chk:
        ok = Path(chk["path"]).exists()
        return ok, f"{chk['path']} {'exists' if ok else 'does NOT exist'}"
    return True, "no check"


def verify_one(c: dict) -> tuple[list[str], list[str], list[str]]:
    ok, warn, err = [], [], []
    if c.get("status") == "managed":
        ok.append(f"managed by {c.get('managed_by', '?')}")
        return ok, warn, err
    if c.get("status") == "cloned-only":
        warn.append("cloned only, not installed (outside the build)")
        return ok, warn, err
    for p in c.get("patches", []):
        if not (PATCHES / p).is_file():
            err.append(f"missing patch: patches/{p}")
    if c["source"] == "git":
        repo = BD / c["dir"]
        if not (repo / ".git").exists():
            warn.append(f"missing clone ({c['dir']}): the build clones from {c['url']}")
        else:
            head = git(repo, "rev-parse", "HEAD")
            (ok if head == c["commit"] else err).append(
                f"clone at {head[:10]}" + ("" if head == c["commit"] else f" != lock {c['commit'][:10]}"))
            changed = set(filter(None, git(repo, "diff", "--name-only", "HEAD").splitlines()))
            declared = set()
            stack = [p for p in c.get("patches", []) if (PATCHES / p).is_file()]
            applied = stack_applied(repo, stack)
            for p in stack:
                declared |= patch_files(PATCHES / p)
                (ok if applied[p] else warn).append(
                    f"patch {p} {'applied' if applied[p] else 'not applied'} in the clone")
            loose = sorted(changed - declared)
            if loose:
                err.append("local change WITHOUT a patch file: " + ", ".join(loose))
    elif c["source"] == "tarball":
        f = BD / c["file"]
        if f.exists():
            digest = hashlib.sha256(f.read_bytes()).hexdigest()
            (ok if digest == c["sha256"] else err).append(f"tarball sha256 {'matches' if digest == c['sha256'] else 'DIFFERENT'}")
        else:
            warn.append(f"missing tarball: the build downloads it from {c['url']}")
    good, msg = check_installed(c)
    (ok if good else err).append("installed: " + msg)
    return ok, warn, err


def cmd_verify(names: list[str], summary: bool) -> int:
    lock = load_lock()
    total = {"ok": 0, "warn": 0, "err": 0}
    for c in select(lock, names):
        ok, warn, err = verify_one(c)
        state = "ERROR" if err else ("warning" if warn else "ok")
        total["err" if err else "warn" if warn else "ok"] += 1
        if not summary:
            print(f"{c['name']:<28} {state}")
            for x in err:
                print(f"    ERROR {x}")
            for x in warn:
                print(f"    ! {x}")
            for x in ok:
                print(f"    · {x}")
    print(f"{total['ok']} ok, {total['warn']} with warnings, {total['err']} with errors (lock {lock.get('updated', '?')})")
    return 1 if total["err"] else 0


# ------------------------------------------------------------------ build

def worktree_for(c: dict) -> Path:
    return WORKTREES / f"{c['name']}-{c.get('commit', c.get('sha256', 'x'))[:10]}"


def prepare_source(c: dict) -> Path:
    wt = worktree_for(c)
    if c["source"] == "git":
        repo = BD / c["dir"]
        if not (repo / ".git").exists():
            sh(["git", "clone", "--quiet", c["url"], repo])
        if not git(repo, "cat-file", "-t", c["commit"]):
            sh(["git", "-C", repo, "fetch", "--tags", "--quiet", "origin"])
        if wt.exists():
            sh(["git", "-C", wt, "checkout", "--quiet", "--detach", c["commit"]])
            sh(["git", "-C", wt, "reset", "--quiet", "--hard"])
            sh(["git", "-C", wt, "clean", "-ffdxq"])           # only inside .worktrees/
        else:
            WORKTREES.mkdir(exist_ok=True)
            sh(["git", "-C", repo, "worktree", "add", "--quiet", "--detach", wt, c["commit"]])
        if c.get("submodules"):
            sh(["git", "-C", wt, "submodule", "update", "--init", "--recursive", "--quiet"])
        for p in c.get("patches", []):
            sh(["git", "-C", wt, "apply", "--whitespace=nowarn", PATCHES / p])
    else:                                                       # tarball
        f = BD / c["file"]
        if not f.exists():
            sh(["curl", "-fsSL", "-o", f, c["url"]])
        if hashlib.sha256(f.read_bytes()).hexdigest() != c["sha256"]:
            raise SystemExit(f"sha256 of tarball {f.name} does not match the lock")
        if wt.exists():
            shutil.rmtree(wt)
        WORKTREES.mkdir(exist_ok=True)
        with tarfile.open(f) as t:
            t.extractall(WORKTREES, filter="data")
        (WORKTREES / c["tar_dir"]).rename(wt)
    return wt


def steps(c: dict, wt: Path, jobs: int, destdir: str | None, install: bool) -> list[tuple[list, dict]]:
    """List of (command, options); options: {'sudo': bool, 'env': {...}}."""
    b = wt / "_build"
    sudo = install and not destdir
    out: list[tuple[list, dict]] = []
    if c["build"] == "cmake":
        out.append((["cmake", "-S", wt, "-B", b, "-G", "Ninja", *c["args"]], {}))
        out.append((["cmake", "--build", b, "--parallel", str(jobs)], {}))
        if destdir or install:
            out.append((["cmake", "--install", b], {"sudo": sudo, "env": {"DESTDIR": destdir} if destdir else {}}))
    elif c["build"] == "meson":
        out.append((["meson", "setup", b, wt, *c["args"]], {}))
        out.append((["meson", "compile", "-C", b, "-j", str(jobs)], {}))
        if destdir or install:
            out.append((["meson", "install", "-C", b] + (["--destdir", destdir] if destdir else []), {"sudo": sudo}))
    elif c["build"] == "lua-make":
        out.append((["make", "-C", wt, f"-j{jobs}", "linux", "MYCFLAGS=-fPIC"], {}))
        if destdir or install:
            top = (destdir or "") + "/usr/local"
            out.append((["make", "-C", wt, "install", f"INSTALL_TOP={top}", f"INSTALL_LIB={top}/lib64"], {"sudo": sudo}))
            out.append((["install", "-D", "-m644", "/dev/stdin", f"{top}/lib64/pkgconfig/lua5.5.pc"],
                        {"sudo": sudo, "stdin": c["pc_file"]}))
    else:
        raise SystemExit(f"unknown build type: {c['build']}")
    return out


def run_step(cmd: list, opt: dict, cwd: Path) -> None:
    env = dict(ENV, **opt.get("env", {}))
    full = list(map(str, cmd))
    if opt.get("sudo"):
        full = ["sudo", "-n", "--preserve-env=PKG_CONFIG_PATH,CMAKE_PREFIX_PATH,LD_LIBRARY_PATH,PATH,DESTDIR"] + full
    print("  $", " ".join(full), flush=True)
    subprocess.run(full, cwd=cwd, check=True, text=True, env=env, input=opt.get("stdin"))


def cmd_plan(names: list[str]) -> int:
    for c in select(load_lock(), names):
        if c.get("status") in ("managed", "cloned-only"):
            print(f"{c['name']}: outside the build ({c.get('status')})")
            continue
        wt = worktree_for(c)
        print(f"{c['name']} {c.get('ref', '')} {c.get('commit', c.get('sha256', ''))[:10]}, worktree {wt.relative_to(BD)}")
        if c.get("patches"):
            print("  patches:", ", ".join(c["patches"]))
        for cmd, opt in steps(c, wt, 12, None, True):
            print("  " + ("sudo " if opt.get("sudo") else "") + " ".join(map(str, cmd)))
    return 0


def cmd_build(names: list[str], install: bool, destdir: str | None, jobs: int) -> int:
    if not names:
        raise SystemExit("name the components to build (the lock order is respected)")
    if install and destdir:
        raise SystemExit("use --install OR --destdir")
    lock = load_lock()
    todo = [c for c in select(lock, names) if c.get("status") not in ("managed", "cloned-only")]
    if install:
        label = " ".join(f"{c['name']}@{c.get('ref', '?')}" for c in todo)
        r = subprocess.run(["sudo", "-n", SNAPSHOT, "create", "pre-build", label])
        if r.returncode:
            raise SystemExit("could not take the pre-build snapshot: nothing was installed")
    for c in todo:
        print(f"\n######## {c['name']} {c.get('ref', '')}", flush=True)
        wt = prepare_source(c)
        for cmd, opt in steps(c, wt, jobs, destdir, install):
            run_step(cmd, opt, wt)
        if install:
            subprocess.run(["sudo", "-n", "ldconfig"], check=False)
            ok, msg = check_installed(c)
            print(f"  check: {'ok' if ok else 'FAILED'}: {msg}")
    if install:
        print("\nDone. To undo: featheryone-snapshot list, then restore-path <snapshot> /usr/local --yes")
    return 0


def cmd_lock_refresh(names: list[str]) -> int:
    lock = load_lock()
    for c in select(lock, names):
        if c["source"] != "git":
            print(f"{c['name']}: tarball, edit url/sha256 by hand")
            continue
        repo = BD / c["dir"]
        new = git(repo, "rev-parse", "HEAD", check=True)
        ref = git(repo, "describe", "--tags", "--exact-match") or git(repo, "describe", "--tags") or new[:10]
        print(f"{c['name']}: {c['commit'][:10]} -> {new[:10]} ({ref})")
        c["commit"], c["ref"] = new, ref
    from datetime import date
    lock["updated"] = date.today().isoformat()
    save_lock(lock)
    print("remember to review args, patches and the 'check' entry of the changed components")
    return 0


def cmd_clean(names: list[str]) -> int:
    if not WORKTREES.exists():
        return 0
    lock = load_lock()
    by = {c["name"]: c for c in lock["components"]}
    for wt in sorted(WORKTREES.iterdir()):
        name = wt.name.rsplit("-", 1)[0]
        if names and name not in names:
            continue
        c = by.get(name)
        if c and c["source"] == "git" and (BD / c["dir"] / ".git").exists():
            subprocess.run(["git", "-C", str(BD / c["dir"]), "worktree", "remove", "--force", str(wt)], check=False)
        if wt.exists():
            shutil.rmtree(wt)
        print(f"removed {wt.name}")
    for c in lock["components"]:
        if c["source"] == "git" and (BD / c["dir"] / ".git").exists():
            subprocess.run(["git", "-C", str(BD / c["dir"]), "worktree", "prune"], check=False)
    return 0


def main() -> int:
    sys.stdout.reconfigure(line_buffering=True)
    ap = argparse.ArgumentParser(prog="build.py", description=__doc__.split("\n\n")[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    v = sub.add_parser("verify"); v.add_argument("names", nargs="*"); v.add_argument("--summary", action="store_true")
    p = sub.add_parser("plan"); p.add_argument("names", nargs="*")
    b = sub.add_parser("build"); b.add_argument("names", nargs="+")
    b.add_argument("--install", action="store_true"); b.add_argument("--destdir")
    b.add_argument("--jobs", type=int, default=min(os.cpu_count() or 4, 12))
    r = sub.add_parser("lock-refresh"); r.add_argument("names", nargs="+")
    k = sub.add_parser("clean"); k.add_argument("names", nargs="*")
    a = ap.parse_args()
    if a.cmd == "verify":
        return cmd_verify(a.names, a.summary)
    if a.cmd == "plan":
        return cmd_plan(a.names)
    if a.cmd == "build":
        return cmd_build(a.names, a.install, os.path.abspath(a.destdir) if a.destdir else None, a.jobs)
    if a.cmd == "clean":
        return cmd_clean(a.names)
    return cmd_lock_refresh(a.names)


if __name__ == "__main__":
    raise SystemExit(main())
