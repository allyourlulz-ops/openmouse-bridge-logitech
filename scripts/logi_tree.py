#!/usr/bin/env python3
"""The few places where the Logitech build's tree differs from upstream
OpenMouse Bridge on lines upstream also edits, so a merge of upstream can
take them out first and put them back after:

* the version in Cargo.toml and Cargo.lock (`<upstream>-logi.<N>`);
* the `## <upstream>-logi.<N>` sections at the top of CHANGELOG.md.

Commands (run from the repository root):

  info                      print `version base n` for the current tree
  normalize SAVED           version -> upstream base; logi changelog sections
                            moved out of CHANGELOG.md into the file SAVED
  restore SAVED VERSION     put SAVED's sections back on top and set VERSION
  set-version VERSION       set the version in Cargo.toml and Cargo.lock
  add-notes VERSION FILE    add FILE's Markdown to VERSION's changelog
                            section, creating the section on top if missing
  entry VERSION             print VERSION's changelog section body
"""

import re
import sys

LOGI = re.compile(r"^(?P<base>.+?)-logi\.(?P<n>\d+)$")
HEADING = re.compile(r"^## \[?(?P<version>[^\s\]]+)\]?")


def read(path):
    with open(path, encoding="utf-8") as handle:
        return handle.read()


def write(path, text):
    with open(path, "w", encoding="utf-8", newline="") as handle:
        handle.write(text)


def cargo_version():
    match = re.search(r'(?m)^version = "([^"]+)"', read("Cargo.toml"))
    if not match:
        raise SystemExit("Cargo.toml has no version")
    return match.group(1)


def split_version(version):
    match = LOGI.match(version)
    if not match:
        return version, 0
    return match.group("base"), int(match.group("n"))


def set_version(version):
    toml = read("Cargo.toml")
    toml, count = re.subn(r'(?m)^version = "[^"]+"', f'version = "{version}"', toml, count=1)
    if count != 1:
        raise SystemExit("could not set the version in Cargo.toml")
    write("Cargo.toml", toml)
    lock = read("Cargo.lock")
    lock, count = re.subn(
        r'(\[\[package\]\]\nname = "openmouse-bridge"\nversion = )"[^"]+"',
        rf'\1"{version}"',
        lock,
        count=1,
    )
    if count != 1:
        raise SystemExit("could not set the version in Cargo.lock")
    write("Cargo.lock", lock)


def sections(text):
    """(prefix, [(version, text)]) where each text runs from its `## ` line to
    the next one."""
    lines = text.splitlines(keepends=True)
    prefix, found, current = [], [], None
    for line in lines:
        match = HEADING.match(line)
        if match:
            current = [match.group("version"), [line]]
            found.append(current)
        elif current is None:
            prefix.append(line)
        else:
            current[1].append(line)
    return "".join(prefix), [(version, "".join(body)) for version, body in found]


def normalize(saved):
    version = cargo_version()
    base, _ = split_version(version)
    set_version(base)
    prefix, entries = sections(read("CHANGELOG.md"))
    logi = [body for version, body in entries if LOGI.match(version)]
    rest = [body for version, body in entries if not LOGI.match(version)]
    write("CHANGELOG.md", prefix + "".join(rest))
    write(saved, "".join(logi))


def restore(saved, version):
    prefix, entries = sections(read("CHANGELOG.md"))
    logi = read(saved)
    if logi and not logi.endswith("\n\n"):
        logi = logi.rstrip("\n") + "\n\n"
    write("CHANGELOG.md", prefix + logi + "".join(body for _, body in entries))
    set_version(version)


def add_notes(version, notes_file):
    notes = read(notes_file).strip("\n")
    prefix, entries = sections(read("CHANGELOG.md"))
    out = []
    added = False
    for entry_version, body in entries:
        if entry_version == version and not added:
            body = body.rstrip("\n") + "\n\n" + notes + "\n\n"
            added = True
        out.append(body)
    if not added:
        out.insert(0, f"## {version}\n\n{notes}\n\n")
    write("CHANGELOG.md", prefix + "".join(out))


def entry(version):
    _, entries = sections(read("CHANGELOG.md"))
    for entry_version, body in entries:
        if entry_version == version:
            text = body.split("\n", 1)[1].strip() if "\n" in body else ""
            if text:
                return text
    raise SystemExit(f"CHANGELOG.md has no entry for {version}")


def main():
    args = sys.argv[1:]
    if args[:1] == ["info"]:
        version = cargo_version()
        base, n = split_version(version)
        print(version, base, n)
    elif args[:1] == ["normalize"] and len(args) == 2:
        normalize(args[1])
    elif args[:1] == ["restore"] and len(args) == 3:
        restore(args[1], args[2])
    elif args[:1] == ["set-version"] and len(args) == 2:
        set_version(args[1])
    elif args[:1] == ["add-notes"] and len(args) == 3:
        add_notes(args[1], args[2])
    elif args[:1] == ["entry"] and len(args) == 2:
        print(entry(args[1]))
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
