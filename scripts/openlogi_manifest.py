#!/usr/bin/env python3
"""Rewrites a vendored OpenLogi crate manifest so it builds outside OpenLogi's
workspace. This is the only edit the Logitech build makes to OpenLogi's code:

* a three-line header naming the OpenLogi commit it was taken from;
* every `<key>.workspace = true` in `[package]` replaced by the value
  OpenLogi's `[workspace.package]` sets;
* every dependency written `{ workspace = true, ... }` replaced by its entry
  in `[workspace.dependencies]` (a workspace path such as
  `crates/openlogi-device-registry` becomes `../openlogi-device-registry`),
  keeping any `features` / `optional` / `default-features` the crate adds;
* the `[lints] workspace = true` table removed (OpenLogi's lint set is not
  ours to enforce on vendored code).

Usage: openlogi_manifest.py <openlogi checkout> <crate manifest in> <out> <openlogi sha>

It works line by line, so comments and layout survive and a refresh shows
up in git as a small diff. Anything it does not understand (a multi-line
dependency table, `[dependencies.foo] workspace = true`) is an error, so a
refresh never silently ships a manifest cargo cannot read.
"""

import re
import sys
import tomllib

HEADER = (
    "# Vendored from OpenLogi (https://github.com/AprilNEA/OpenLogi) @ {sha}.\n"
    "# Only this manifest was changed: workspace-inherited keys were resolved to\n"
    "# the values OpenLogi's workspace sets, and `[lints] workspace = true` removed.\n"
)

DEP_TABLES = re.compile(
    r"^\[(?:target\.[^\]]+\.)?(?:dependencies|dev-dependencies|build-dependencies)\]\s*$"
)


def render(value):
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, str):
        return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'
    if isinstance(value, (int, float)):
        return str(value)
    if isinstance(value, list):
        return "[" + ", ".join(render(item) for item in value) + "]"
    if isinstance(value, dict):
        return "{ " + ", ".join(f"{key} = {render(item)}" for key, item in value.items()) + " }"
    raise ValueError(f"cannot render {value!r}")


def resolve_dependency(name, inline, workspace_deps):
    """`inline` is the crate's own table (with workspace = true)."""
    if name not in workspace_deps:
        raise SystemExit(f"{name} = {{ workspace = true }} but OpenLogi's workspace has no {name}")
    base = workspace_deps[name]
    if isinstance(base, str):
        base = {"version": base}
    base = dict(base)
    if "path" in base:
        path = base["path"]
        if not path.startswith("crates/"):
            raise SystemExit(f"{name}: unexpected workspace path {path}")
        base["path"] = "../" + path[len("crates/"):]
    extras = {key: item for key, item in inline.items() if key != "workspace"}
    if "features" in extras:
        base["features"] = list(dict.fromkeys(base.get("features", []) + extras.pop("features")))
    base.update(extras)
    order = ["package", "path", "version"]
    ordered = {key: base[key] for key in order if key in base}
    ordered.update({key: item for key, item in base.items() if key not in order})
    if list(ordered) == ["version"]:
        return render(ordered["version"])
    return render(ordered)


def rewrite(text, workspace, sha):
    package_values = workspace["workspace"].get("package", {})
    workspace_deps = workspace["workspace"].get("dependencies", {})
    out = []
    section = None
    skip_lints = False
    for line in text.splitlines(keepends=True):
        stripped = line.strip()
        header = re.match(r"^\[([^\]]+)\]\s*(#.*)?$", stripped)
        if header:
            section = header.group(1).strip()
            skip_lints = section == "lints"
            if skip_lints:
                # Drop the blank line(s) that separated it from the table before.
                while out and not out[-1].strip():
                    out.pop()
                out.append("\n")
                continue
            if re.match(r"^(?:target\..+\.)?(?:dev-|build-)?dependencies\..+$", section):
                raise SystemExit(f"unsupported dependency table [{section}]")
        if skip_lints:
            if stripped and not stripped.startswith("#") and stripped != "workspace = true":
                raise SystemExit(f"[lints] has more than `workspace = true`: {stripped}")
            continue
        if section == "package":
            match = re.match(r"^(\s*)([A-Za-z0-9_-]+)\.workspace\s*=\s*true\s*(#.*)?$", line.rstrip("\n"))
            if match:
                key = match.group(2)
                if key not in package_values:
                    raise SystemExit(f"[package] {key}.workspace = true, but OpenLogi's workspace has no {key}")
                out.append(f"{match.group(1)}{key} = {render(package_values[key])}\n")
                continue
            if re.match(r"^\s*workspace\s*=", line):
                raise SystemExit("unsupported [package] workspace key")
        if section is not None and DEP_TABLES.match(f"[{section}]") and "workspace" in line:
            match = re.match(r"^(\s*)([A-Za-z0-9_-]+)\s*=\s*(\{.*\})\s*(#.*)?$", line.rstrip("\n"))
            if not match:
                if re.match(r"^\s*#", line):
                    out.append(line)
                    continue
                raise SystemExit(f"unsupported dependency line: {line.strip()}")
            name = match.group(2)
            inline = tomllib.loads(f"x = {match.group(3)}")["x"]
            if inline.get("workspace") is True:
                comment = f" {match.group(4)}" if match.group(4) else ""
                out.append(f"{match.group(1)}{name} = {resolve_dependency(name, inline, workspace_deps)}{comment}\n")
                continue
        out.append(line)
    result = "".join(out)
    # The lints table was last in every manifest so far; keep exactly one
    # trailing blank line the way the vendored copies have always had it.
    result = result.rstrip("\n") + "\n\n" if text.rstrip().endswith("workspace = true") else result
    tomllib.loads(result)  # must still be valid TOML
    if re.search(r"\bworkspace\s*=\s*true", result):
        raise SystemExit("a workspace-inherited key is left over")
    return HEADER.format(sha=sha) + result


def main():
    if len(sys.argv) != 5:
        raise SystemExit(__doc__)
    checkout, manifest, out, sha = sys.argv[1:]
    with open(f"{checkout}/Cargo.toml", "rb") as handle:
        workspace = tomllib.load(handle)
    with open(manifest, encoding="utf-8") as handle:
        text = handle.read()
    with open(out, "w", encoding="utf-8") as handle:
        handle.write(rewrite(text, workspace, sha))


if __name__ == "__main__":
    main()
