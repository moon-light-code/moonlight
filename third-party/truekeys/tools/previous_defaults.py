#!/usr/bin/env python3
"""Writes every earlier default truekeys.ini (from git history) to config/previous/.

The ini upgrade (patcher/ini_upgrade.py) finds which default a user's file started from among these,
to tell the user's own changes from defaults that changed since. Run it after committing a change to
config/truekeys.ini, so the next release knows the one before it.

  tools/previous_defaults.py
"""
import os, subprocess

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, 'config', 'previous')


def git(*args):
    return subprocess.run(['git', '-C', ROOT, *args], check=True, capture_output=True).stdout


def main():
    current = open(os.path.join(ROOT, 'config', 'truekeys.ini'), 'rb').read()
    # -m: a merge can hold a default that neither side had.
    log = git('log', '-m', '--format=%h', '--follow', '--', 'config/truekeys.ini').decode().split()
    commits = list(dict.fromkeys(reversed(log)))
    os.makedirs(OUT, exist_ok=True)
    names = sorted(f for f in os.listdir(OUT) if f.endswith('.ini'))
    seen = {open(os.path.join(OUT, f), 'rb').read() for f in names}
    n = int(names[-1].split('-')[0]) if names else 0
    written = 0
    for sha in commits:
        try:
            text = git('show', f'{sha}:config/truekeys.ini')
        except subprocess.CalledProcessError:
            continue
        if text == current or text in seen:
            continue
        seen.add(text)
        n += 1
        open(os.path.join(OUT, f'{n:03d}-{sha}.ini'), 'wb').write(text)
        written += 1
    print(f'{OUT}: {len(seen)} earlier defaults ({written} new)')


if __name__ == '__main__':
    main()
