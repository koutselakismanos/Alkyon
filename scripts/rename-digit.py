#!/usr/bin/env python3
"""Renames Digit to Alkyon in every tracked file and file name. Run it from a clean tree; running it twice changes nothing.

What stays "digit": the licence, links to the original project, the places that mean that project, and numerals.
"""
import os
import re
import subprocess

# Files that are about the original, or about the rename itself.
SKIP = {"LICENSE", "scripts/rename-digit.py", "scripts/bring-digit.sh", "packaging/remove-digit.sh",
        "data/session/alkyon-session-migrate"}

KEEP = re.compile("|".join([
    r"(?:github\.com/)?altugcetin/digit(?:\.git)?",
    r"(?:[a-z]+\.)?digit\.rocks",
    r"elrondforwin[/\w-]*",
    r"\[Digit\]\(",
    r"(?:version of|plain|newer|newest|original) Digit(?:'s)?",
    r"rpm -q digit digit-git",
    r"dnf remove digit digit-git",
    # Numerals, not the desktop.
    r"(?:is_ascii_|is_ascii_hex|to_|is_)digit\w*",
    r"six-digit",
    # A typed number in the layout picker.
    r"let digit = key|\bdigit(?=\.(?:is_some|unwrap_or))",
]))
# "digit" as a word or the start of a name: not "digits", "digital" or "hexdigit".
NAME = re.compile(r"(?:(?<![A-Za-z])|(?<=\\n)|(?<=\\t))(digit|Digit|DIGIT)(?=ctl|(?![a-z]))")
NEW = {"digit": "alkyon", "Digit": "Alkyon", "DIGIT": "ALKYON"}


def rename(text):
    out, at = [], 0
    for kept in KEEP.finditer(text):
        out += [NAME.sub(lambda m: NEW[m[1]], text[at:kept.start()]), kept[0]]
        at = kept.end()
    out.append(NAME.sub(lambda m: NEW[m[1]], text[at:]))
    return "".join(out)


def main():
    os.chdir(subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip())
    files = subprocess.check_output(["git", "ls-files", "-z"], text=True).split("\0")
    for path in filter(None, files):
        if path in SKIP or os.path.islink(path):
            continue
        with open(path, "rb") as f:
            data = f.read()
        if b"\0" not in data:
            try:
                old = data.decode()
            except UnicodeDecodeError:
                old = None
            if old is not None and (new := rename(old)) != old:
                with open(path, "wb") as f:
                    f.write(new.encode())
        if (moved := rename(path)) != path:
            os.makedirs(os.path.dirname(moved) or ".", exist_ok=True)
            subprocess.check_call(["git", "mv", path, moved])


if __name__ == "__main__":
    main()
