#!/usr/bin/env python3
"""Tests for tools/check-private.py, on a throwaway repository.

Each way of running the check must still find a planted personal path, and
must say so without printing the path or the pattern that found it
(issue #40). The paths are built in pieces here, as in the checker, so this
file does not trip the check itself.

    python3 tools/test-check-private.py
"""

import os
import shutil
import subprocess
import sys
import tempfile

CHECK = os.path.join(os.path.dirname(os.path.abspath(__file__)), "check-private.py")

# What must never reach the output: each protected prefix, and the tell of
# a printed regex.
PRIVATE = ["/home/" + "hammackj", "/mnt/" + "Games", "hammackj\\b", "Games\\b"]

FAILED = []
REPOS = []


def git(repo, *args, env=None):
    subprocess.run(["git", "-C", repo, *args], check=True,
                   capture_output=True, env=env)


def isolated(email):
    env = dict(os.environ)
    env.update({
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_AUTHOR_NAME": "Tharn",
        "GIT_AUTHOR_EMAIL": email,
        "GIT_COMMITTER_NAME": "Tharn",
        "GIT_COMMITTER_EMAIL": email,
    })
    return env


def repo(files, message, email):
    """A new repository with one commit of `files`."""
    path = tempfile.mkdtemp(prefix="check-private-test-")
    REPOS.append(path)
    env = isolated(email)
    git(path, "init", "-q", env=env)
    for name, text in files.items():
        with open(os.path.join(path, name), "w") as f:
            f.write(text)
    git(path, "add", ".", env=env)
    git(path, "commit", "-q", "-m", message, env=env)
    return path, env


def run(path, env, *args):
    proc = subprocess.run([sys.executable, CHECK, *args], cwd=path, env=env,
                          capture_output=True, text=True)
    return proc.returncode, proc.stdout + proc.stderr


def expect(name, path, env, args, code, findings):
    got, out = run(path, env, *args)
    lines = [l for l in out.splitlines() if l and "private reference(s)" not in l]
    problems = []
    if got != code:
        problems.append(f"exit {got}, expected {code}")
    if sorted(lines) != sorted(findings):
        problems.append(f"findings {lines}, expected {findings}")
    leaked = [p for p in PRIVATE if p in out]
    if leaked:
        problems.append(f"printed a protected pattern ({len(leaked)} of them)")
    if problems:
        FAILED.append(name)
        # Redacted, so a failure here does not print what it guards.
        report = "; ".join(problems)
        for p in PRIVATE:
            report = report.replace(p, "<redacted>")
        print(f"FAIL {name}: {report}")
    else:
        print(f"ok   {name}")


def head(path):
    return subprocess.run(["git", "-C", path, "rev-parse", "HEAD"], check=True,
                          capture_output=True, text=True).stdout.strip()


def main():
    home = "/home/" + "hammackj" + "/logs/eqlog_Tharn.txt"
    games = "/mnt/" + "Games" + "/EverQuest"
    noreply = "1+tharn@users.noreply.github.com"

    # A planted file, a planted commit message, an address that is not
    # noreply.
    dirty, env = repo({"notes.txt": f"read {home}\nand {games}\n"},
                      f"Log from {home}", "tharn@example.com")
    sha = head(dirty)[:12]
    expect("tracked tree", dirty, env, [], 1, [
        "notes.txt:1: a personal path (pattern 1)",
        "notes.txt:2: a personal path (pattern 2)",
    ])
    expect("named files", dirty, env, ["notes.txt"], 1, [
        "notes.txt:1: a personal path (pattern 1)",
        "notes.txt:2: a personal path (pattern 2)",
    ])
    blob = subprocess.run(["git", "-C", dirty, "rev-parse", "HEAD:notes.txt"],
                          check=True, capture_output=True,
                          text=True).stdout.strip()[:12]
    refs = [
        f"{sha} message: a personal path (pattern 1)",
        f"blob {blob} (notes.txt): a personal path (pattern 1)",
        f"blob {blob} (notes.txt): a personal path (pattern 2)",
    ]
    expect("--refs", dirty, env, ["--refs", "HEAD"], 1, refs)
    expect("--refs --identity", dirty, env, ["--refs", "--identity", "HEAD"], 1,
           refs + [
               f"{sha} author: not a GitHub noreply address",
               f"{sha} committer: not a GitHub noreply address",
           ])

    # The same checks pass on a clean repository.
    clean, env = repo({"notes.txt": "read ~/logs/eqlog_Tharn.txt\n"},
                      "Log from Orrin", noreply)
    expect("clean tracked tree", clean, env, [], 0, [])
    expect("clean --refs --identity", clean, env,
           ["--refs", "--identity", "HEAD"], 0, [])

    if FAILED:
        print(f"{len(FAILED)} failed")
        return 1
    return 0


if __name__ == "__main__":
    try:
        code = main()
    finally:
        for r in REPOS:
            shutil.rmtree(r, ignore_errors=True)
    sys.exit(code)
