#!/usr/bin/env python3

# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Generate the Servo mozjs API usage used by the engine contract coverage gate.

The usage file contains the mozjs entries Servo production code calls directly or reaches through
the mozjs wrapper crates. It is the standard for contract coverage; the full API inventory stays
in place to detect bindgen and shim changes.

Usage:
  scope_manifest.py --servo-dir DIR --inventory mozjs-api-snapshot.toml \
      --usage servo-mozjs-api-usage.toml \
      --mozjs-root DIR --mozjs-sys-root DIR
  scope_manifest.py ... --check
  scope_manifest.py --inventory mozjs-api-snapshot.toml --usage servo-mozjs-api-usage.toml \
      --check-todo

`--check` and `--check-todo` also fail when Servo uses a `todo` entry (a panicking stub) that
`servo-mozjs-todo-allowlist.toml` does not list, or when that list has an entry Servo no longer
uses or the shim implements now. `--check` applies this to a fresh scan of Servo, `--check-todo`
to the checked-in usage file, without a Servo checkout.

The scanner is intentionally conservative. A direct call must resolve through a `js::` or
`mozjs::` import in Servo production code; indirect calls are followed through the Rust call
graph inside the `mozjs` and `mozjs_sys` crates.

Calls that reach mozjs through wrapper methods, generic `TypedArray` helpers, generated bindings
or callback registrations are not visible to that scan. They are reviewed by hand and recorded
in `servo-mozjs-api-usage-reviewed.toml`; the generated usage merges that list so a reviewed use cannot silently
drop out of coverage.

Entries are keyed like the snapshot, by name, arity and bindgen source, because one name may
exist in both `jsapi` and `glue` with different status. A use of such a name resolves through
its module path (`js::jsapi`, `js::glue`, or the module a `wrappers2` item's `wrap!` forwards
to); a use that does not say which one fails the scan.
"""

import argparse
import collections
import csv
import glob
import os
import re
import subprocess
import sys
import tempfile
import tomllib


CALL = re.compile(r"\b([A-Za-z_]\w*)\s*\(")
FUNCTION_ARGUMENT = re.compile(r"(?<=[(,])\s*([A-Za-z_]\w*)\s*(?=[,)])")
IMPLICIT_DISPATCH = {"deref", "deref_mut", "drop", "trace", "post_barrier"}
# Accessors of the shim's rooted/stack-vector wrappers. Servo calls these through `Handle<..>`,
# whose concrete owner is not recoverable from the call site; every definition of the name
# forwards to the entry of the same family, so following the name stays sound.
WRAPPER_ACCESSORS = {"len", "at"}

REVIEWED_USAGE = os.path.join(
    os.path.dirname(os.path.abspath(__file__)), "servo-mozjs-api-usage-reviewed.toml"
)
TODO_ALLOWLIST = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "servo-mozjs-todo-allowlist.toml"
)
BINDGEN_SOURCES = {"jsapi": "jsapi", "glue": "gluebindings"}
WRAPPER_MODULES = {"wrappers", "wrappers2"}
WRAP = re.compile(r"\bwrap!\(\s*(\w+)\s*:\s*pub\s+fn\s+(\w+)\s*\(")


def entry_key(entry):
    return (entry["name"], entry["arity"], entry["source"])


def describe(key):
    name, arity, source = key
    return f"{name}({arity}) [{source}]"


def wrapper_targets(roots):
    """Map each `wrap!`-generated wrapper name to the modules it forwards to."""
    targets = collections.defaultdict(set)
    for root in roots:
        for path in glob.glob(root + "/**/*.rs", recursive=True):
            with open(path, encoding="utf-8", errors="ignore") as source:
                for match in WRAP.finditer(source.read()):
                    targets[match.group(2)].add(match.group(1))
    return targets


def source_hint(prefix, name, wrapped=None):
    """Return the bindgen source a call path `prefix::name` selects, or None if it does not say."""
    for segment in prefix:
        if segment in BINDGEN_SOURCES:
            return BINDGEN_SOURCES[segment]
    if wrapped and WRAPPER_MODULES & set(prefix):
        modules = wrapped.get(name, set())
        if len(modules) == 1:
            return BINDGEN_SOURCES.get(next(iter(modules)))
    return None


def resolve(by_name, name, source=None):
    """Return the inventory key a use of `name` selects, or None when that is ambiguous."""
    candidates = by_name.get(name, [])
    if len(candidates) > 1 and source is not None:
        candidates = [entry for entry in candidates if entry["source"] == source]
    return entry_key(candidates[0]) if len(candidates) == 1 else None


def ambiguous_use(by_name, name, where):
    overloads = ", ".join(describe(entry_key(entry)) for entry in by_name.get(name, []))
    return f"{name} at {where} could be any of {overloads}"


def block_end(text, start):
    depth = 0
    for index in range(start, len(text)):
        if text[index] == "{":
            depth += 1
        elif text[index] == "}":
            depth -= 1
            if depth == 0:
                return index
    return len(text) - 1


def load_reviewed_usage(path=REVIEWED_USAGE):
    """Return the reviewed uses; `source` (and `arity`) select one of several same-named entries."""
    with open(path, "rb") as handle:
        document = tomllib.load(handle)
    reviewed = []
    for entry in document.get("entry", []):
        name = entry["name"]
        if entry.get("mode") not in ("direct", "indirect"):
            raise SystemExit(f"{path}: reviewed usage {name!r} has an invalid mode")
        evidence = entry.get("evidence")
        if not evidence:
            raise SystemExit(f"{path}: reviewed usage {name!r} has no evidence")
        reviewed.append(
            {
                "name": name,
                "source": entry.get("source"),
                "arity": entry.get("arity"),
                "mode": entry["mode"],
                "evidence": f"reviewed: {evidence}",
            }
        )
    return reviewed


def load_manifest(path):
    with open(path, "rb") as handle:
        document = tomllib.load(handle)
    by_name = collections.defaultdict(list)
    for entry in document["api"]:
        by_name[entry["name"]].append(entry)
    return by_name


def statuses_by_key(by_name):
    return {entry_key(entry): entry["status"] for entries in by_name.values() for entry in entries}


def call_path_before(text, position):
    """Return the `a::b::Name` path segments immediately before a call name."""
    start = position
    while start >= 2 and text[start - 2 : start] == "::":
        ident_end = start - 2
        ident_start = ident_end
        while ident_start > 0 and (
            text[ident_start - 1].isalnum() or text[ident_start - 1] == "_"
        ):
            ident_start -= 1
        if ident_start == ident_end:
            break
        start = ident_start
    return [part.strip() for part in text[start:position].split("::") if part.strip()]


QUICKJS_ALIASES = ("q",)


def is_quickjs_ffi(segments):
    """Whether a call goes to the raw QuickJS C API rather than through a mozjs entry.

    The shim's `engine` modules alias `servo_quickjs` as `q` and call `q::JS_DeleteProperty`,
    `q::JS_IsConstructor`, ... Those are the QuickJS natives that the mozjs entry of the same name
    wraps; they are not that entry, so following them would claim entries Servo never reaches.
    """
    return bool(segments) and segments[0] in QUICKJS_ALIASES


def function_body_start(text, position):
    """Return where a function's body starts, or None for a bodyless declaration.

    Scanning from after the name to the first `;` would misread a signature such as
    `fn new(length: [u8; 4])` as a declaration, so skip the parameter list first. The return type
    may itself contain parentheses (`-> Result<i32, ()>`), so the body brace is looked for only
    after the matching `)`.
    """
    paren = text.find("(", position)
    if paren < 0:
        return None
    depth = 0
    for index in range(paren, len(text)):
        if text[index] == "(":
            depth += 1
        elif text[index] == ")":
            depth -= 1
            if depth == 0:
                brace = text.find("{", index + 1)
                semicolon = text.find(";", index + 1)
                if brace < 0 or (semicolon >= 0 and semicolon < brace):
                    return None
                return brace
    return None


def impl_ranges(text):
    """Return `(start, end, type name)` for every `impl` block in `text`."""
    ranges = []
    for match in re.finditer(r"\bimpl\b([^{;]*)\{", text):
        head = match.group(1)
        if " for " in head:
            head = head.rsplit(" for ", 1)[1]
        head = re.sub(r"<.*", "", head).strip()
        brace = match.end() - 1
        ranges.append((brace, block_end(text, brace), head.split("::")[-1].strip()))
    return ranges


def scan_mozjs(roots, all_entries, strip, wrapped=None):
    """Return the call graph of the mozjs shim and the manifest entries each item reaches.

    The entries are `(name, source)` pairs, where `source` is the bindgen source the call path
    selects (see `source_hint`), or None when the path does not name one.

    Nodes stay keyed by function name, because many entries are reached through a wrapper that
    shares the name of a sibling helper (`Runtime::new` -> `create`). Receiver types are not
    modelled. Instead, a method call whose name is defined on more than one shim type is only
    followed for `self.method()` and for the trait methods Rust dispatches implicitly (`deref`,
    `drop`, `trace`, `post_barrier`). That keeps real edges such as
    `IdVector::deref -> SliceRootedIdVector` while refusing `OpenOptions::append(true)` ->
    `RootedObjectVectorWrapper::append` -> `AppendToRootedObjectVector`.

    Besides plain calls, two more forms forward. Functions passed as values are not calls but still
    forward, which is how `convert_int_from_jsval` obtains `ToInt32Slow`, and an entry reached
    through the raw QuickJS API (`q::Name`) is not the mozjs entry `Name`.
    """
    bodies = []
    for root in roots:
        for path in glob.glob(root + "/**/*.rs", recursive=True):
            with open(path, encoding="utf-8", errors="ignore") as source:
                text = strip(source.read())
            impls = impl_ranges(text)
            for match in re.finditer(r"\bfn\s+([A-Za-z_]\w*)", text):
                start = function_body_start(text, match.end())
                # `wrap!(jsapi: pub fn Name(...) -> T);` declares a forwarding stub, and a bare
                # `fn Name(...) -> T;` is an extern declaration: neither has a body, and treating
                # the following code as one would invent calls that never happen.
                if start is None:
                    continue
                owner = next((typ for begin, end, typ in impls if begin < start < end), None)
                bodies.append((match.group(1), owner, text[start : block_end(text, start) + 1]))
    method_owners = collections.defaultdict(set)
    for name, owner, _body in bodies:
        if owner:
            method_owners[name].add(owner)
    free_functions = {name for name, owner, _body in bodies if owner is None}

    calls = collections.defaultdict(set)
    entry_deps = collections.defaultdict(set)
    for name, owner, body in bodies:
        found = set()
        for call in CALL.finditer(body):
            position = call.start(1)
            target = call.group(1)
            prefix = call_path_before(body, position)
            if is_quickjs_ffi(prefix):
                continue
            if position > 0 and body[position - 1] == ".":
                receiver = body[max(0, position - 24) : position]
                if re.search(r"\bself\s*$", receiver):
                    found.add((target, None))
                elif (
                    target in IMPLICIT_DISPATCH
                    or target in WRAPPER_ACCESSORS
                    or len(method_owners.get(target, ())) == 1
                ):
                    found.add((target, None))
                continue
            found.add((target, source_hint(prefix, target, wrapped)))
        for argument in FUNCTION_ARGUMENT.finditer(body):
            # A function used as a value, e.g. `convert_from_int32::<i32>(cx, v, ToInt32Slow)`.
            # Requiring an argument position keeps struct fields (`append: [...]`) out, and
            # restricting it to free functions keeps struct literals (`append,`) out as well.
            target = argument.group(1)
            if target in free_functions or len(method_owners.get(target, ())) == 1:
                found.add((target, None))
        calls[name] |= {target for target, _source in found}
        entry_deps[name] |= {item for item in found if item[0] in all_entries}
    return calls, entry_deps


def rust_files(directory):
    for path in glob.glob(directory + "/**/*.rs", recursive=True):
        if "/target/" in path:
            continue
        relative = path.split("/components/", 1)[-1].split("/ports/", 1)[-1]
        if "/tests/" in relative or relative.startswith("tests/"):
            continue
        yield path


def collect_wrapper_roots(servo_dir, scan_scope, mozjs_functions, all_entries):
    records = []
    paths = list(rust_files(os.path.join(servo_dir, "components"))) + list(
        rust_files(os.path.join(servo_dir, "ports"))
    )
    for path in paths:
        with open(path, encoding="utf-8", errors="ignore") as source:
            text = scan_scope.strip_comments_and_strings(source.read())
        records.append(
            (path, text)
        )

    imported = collections.defaultdict(set)
    for path, text in records:
        for _position, target, symbol, alias, glob, _raw in scan_scope.parse_uses(text):
            if target.startswith(("js::", "mozjs::")) and not glob and symbol not in ("*", "self"):
                imported[alias].add(path)

    roots = collections.defaultdict(set)
    for path, text in records:
        relative = os.path.relpath(path, servo_dir)

        def add(name, position):
            # A manifest entry called directly from Servo is already handled by direct_scan().
            # Treating it as a wrapper root would add it to the indirect set under the same name
            # and make the direct/indirect counts overlap.
            if name in mozjs_functions and name not in all_entries:
                line = text.count("\n", 0, position) + 1
                roots[name].add(f"{relative}:{line}")

        for match in re.finditer(r"\b(?:js|mozjs)::((?:[A-Za-z_]\w*::)+)([A-Za-z_]\w*)\s*\(", text):
            add(match.group(2), match.start())
        for match in re.finditer(r"(?<![A-Za-z0-9_])([A-Za-z_]\w*)\s*\(", text):
            name = match.group(1)
            before = text[max(0, match.start(1) - 40) : match.start(1)]
            if re.search(r"\bfn\s+$", before):
                continue
            if match.start(1) > 0 and text[match.start(1) - 1] == ".":
                continue
            if name not in imported or path not in imported[name]:
                continue
            add(name, match.start(1))
        for match in re.finditer(r"\b([A-Za-z_]\w*)\s*::\s*([A-Za-z_]\w*)\s*\(", text):
            if match.group(1) in imported:
                add(match.group(2), match.start())
    return roots


def direct_scan(servo_dir, manifest_path):
    tool = os.path.join(os.path.dirname(os.path.abspath(__file__)), "scan_scope.py")
    with tempfile.NamedTemporaryFile(suffix=".tsv", delete=False) as handle:
        output = handle.name
    try:
        subprocess.run(
            [
                sys.executable,
                tool,
                "scan",
                "--servo-dir",
                servo_dir,
                "--manifest",
                manifest_path,
                "--format",
                "tsv",
                "--output",
                output,
            ],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        with open(output, encoding="utf-8") as handle:
            return list(csv.DictReader(handle, delimiter="\t"))
    finally:
        os.unlink(output)


def merge_reviewed_usage(direct, reached, reviewed, by_name):
    """Add the reviewed uses to `direct`/`reached` and return them by inventory key."""
    merged = {}
    for entry in reviewed:
        name = entry["name"]
        if name not in by_name:
            raise SystemExit(f"reviewed usage not in the mozjs API inventory: {name}")
        candidates = [
            candidate
            for candidate in by_name[name]
            if entry["source"] in (None, candidate["source"])
            and entry["arity"] in (None, candidate["arity"])
        ]
        if len(candidates) != 1:
            raise SystemExit(
                f"reviewed usage {name!r} matches {len(candidates)} inventory entries; "
                f"give it the `source` and `arity` of the one Servo uses"
            )
        key = entry_key(candidates[0])
        if key in merged:
            raise SystemExit(f"duplicate reviewed usage {describe(key)}")
        merged[key] = {"mode": entry["mode"], "evidence": entry["evidence"]}
        if entry["mode"] == "direct":
            direct.setdefault(key, []).append(entry["evidence"])
        else:
            reached[key].add(entry["evidence"])
    return merged


def summarize(servo_dir, manifest_path, mozjs_root, mozjs_sys_root, reviewed_path=REVIEWED_USAGE):
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import scan_scope

    by_name = load_manifest(manifest_path)
    all_entries = set(by_name)
    wrapped = wrapper_targets([mozjs_root, mozjs_sys_root])
    calls, entry_deps = scan_mozjs(
        [mozjs_root, mozjs_sys_root], all_entries, scan_scope.strip_comments_and_strings, wrapped
    )
    mozjs_functions = set(calls) | set(entry_deps)
    roots = collect_wrapper_roots(servo_dir, scan_scope, mozjs_functions, all_entries)
    ambiguous = []
    direct = collections.defaultdict(list)
    for row in direct_scan(servo_dir, manifest_path):
        where = f"{row['path']}:{row['line']}"
        segments = row["resolved"].split("::")
        key = resolve(by_name, row["api"], source_hint(segments[:-1], row["api"], wrapped))
        if key is None:
            ambiguous.append(ambiguous_use(by_name, row["api"], where))
        else:
            direct[key].append(where)

    # Both kinds of entry can forward to a sibling entry point, so both seed the walk. A wrapper
    # helper is called by Servo but is not itself a manifest entry; a direct entry is a manifest
    # entry Servo calls, and it can forward too (`Construct1` calls `Construct`, `NewWindowProxy`
    # calls `WrapperNew`, `ToInt32` calls `ToInt32Slow`). Seeding from the wrapper helpers alone
    # left those siblings outside the scope, which exempted them from contract cases even though
    # Servo runs them.
    seen = set()
    reached = collections.defaultdict(set)
    queue = list(roots) + [key[0] for key in direct]
    while queue:
        name = queue.pop()
        if name in seen:
            continue
        seen.add(name)
        for child, source in entry_deps.get(name, ()):
            key = resolve(by_name, child, source)
            if key is None:
                ambiguous.append(ambiguous_use(by_name, child, f"mozjs {name}"))
            else:
                reached[key].add(name)
        for child in calls.get(name, ()):
            if child in mozjs_functions and child not in seen:
                queue.append(child)
    if ambiguous:
        raise SystemExit(
            "cannot tell which mozjs entry these uses select:\n  "
            + "\n  ".join(sorted(set(ambiguous)))
            + "\ncall it through js::jsapi, js::glue or js::rust::wrappers2"
        )

    reviewed = merge_reviewed_usage(direct, reached, load_reviewed_usage(reviewed_path), by_name)
    return {
        "manifest": by_name,
        "direct": direct,
        "roots": roots,
        "via": reached,
        "used": set(direct) | set(reached),
        "reviewed": reviewed,
    }


def quote(value):
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'


def classify(result):
    """Return `(status, mode)` for every used inventory key."""
    statuses = statuses_by_key(result["manifest"])
    classified = {}
    for key in result["used"]:
        reviewed = result["reviewed"].get(key)
        mode = reviewed["mode"] if reviewed else ("direct" if key in result["direct"] else "indirect")
        classified[key] = (statuses[key], mode)
    return classified


def provenance(result, key):
    return sorted(set(result["direct"].get(key, [])) | set(result["via"].get(key, ())))


def load_todo_allowlist(path):
    """Return the reviewed `todo` uses by inventory key; a missing file allows none."""
    if not os.path.exists(path):
        return {}
    with open(path, "rb") as handle:
        document = tomllib.load(handle)
    allowlist = {}
    for entry in document.get("entry", []):
        missing = [field for field in ("name", "arity", "source", "reason") if field not in entry]
        if missing:
            raise SystemExit(f"{path}: entry {entry.get('name')!r} has no {', '.join(missing)}")
        if not isinstance(entry["reason"], str) or not entry["reason"].strip():
            raise SystemExit(f"{path}: entry {entry['name']!r} has an empty reason")
        guards = entry.get("unreachable_while", [])
        if not isinstance(guards, list) or not all(isinstance(guard, str) for guard in guards):
            raise SystemExit(f"{path}: entry {entry['name']!r}: unreachable_while is not a list")
        key = entry_key(entry)
        if key in allowlist:
            raise SystemExit(f"{path}: duplicate entry {describe(key)}")
        allowlist[key] = entry
    return allowlist


def todo_problems(usage, by_name, allowlist):
    """Return why `usage` (inventory key -> provenance) breaks the `todo` allowlist."""
    statuses = statuses_by_key(by_name)
    problems = []
    for key in sorted(usage):
        if statuses.get(key) == "todo" and key not in allowlist:
            where = usage[key][0] if usage[key] else "no provenance"
            problems.append(f"Servo uses {describe(key)}, which panics on QuickJS: {where}")
    for key, entry in sorted(allowlist.items()):
        if key not in statuses:
            problems.append(f"allowlisted {describe(key)} is not in the mozjs API inventory")
        elif key not in usage:
            problems.append(f"allowlisted {describe(key)} is stale: Servo no longer uses it")
        elif statuses[key] != "todo":
            problems.append(f"allowlisted {describe(key)} is stale: it is {statuses[key]} now")
        for guard in entry.get("unreachable_while", []):
            guard_statuses = {candidate["status"] for candidate in by_name.get(guard, [])}
            if not guard_statuses:
                problems.append(
                    f"allowlisted {describe(key)}: {guard} is not in the mozjs API inventory"
                )
            elif "implemented" in guard_statuses:
                problems.append(
                    f"allowlisted {describe(key)} is unreachable only while {guard} is not "
                    f"implemented, but it is now; review whether Servo can reach it"
                )
    return problems


def check_todo(usage, by_name, allowlist_path, problems=()):
    problems = list(problems) + todo_problems(usage, by_name, load_todo_allowlist(allowlist_path))
    if problems:
        for problem in problems:
            print(f"error: {problem}", file=sys.stderr)
        print(
            f"Implement the entry in the shim, or list it with the reason Servo cannot reach it "
            f"in {allowlist_path}; remove stale entries.",
            file=sys.stderr,
        )
        return 1
    statuses = statuses_by_key(by_name)
    used = sum(statuses.get(key) == "todo" for key in usage)
    print(f"servo mozjs todo usage ok: Servo uses {used} todo entries, all allowlisted")
    return 0


def check_stored_todo_usage(usage_path, by_name, allowlist_path):
    """Run the `todo` check on the checked-in usage file, which must agree with the snapshot."""
    _scope, entries = load_usage(usage_path)
    statuses = statuses_by_key(by_name)
    problems = []
    for key, entry in sorted(entries.items()):
        if statuses.get(key, "absent") != entry.get("status"):
            problems.append(
                f"{usage_path}: {describe(key)} is {entry.get('status')}, but the snapshot says "
                f"{statuses.get(key, 'absent')}; rerun 'run.sh scan-mozjs-surface'"
            )
    usage = {key: entry.get("provenance", []) for key, entry in entries.items()}
    return check_todo(usage, by_name, allowlist_path, problems)


def render_scope(result):
    lines = [
        "# The mozjs surface Servo actually uses.\n",
        "#\n",
        "# This file is the coverage standard for the engine contract suite. Entries outside it are\n",
        "# not required to have a contract case. Regenerate with:\n",
        "#   SERVO_DIR=/path/to/servo engine-contract/tools/run.sh scan-mozjs-surface\n",
        "\n",
        "[scope]\n",
        'owner = "servo"\n',
        "description = \"mozjs entries Servo calls directly or reaches through wrappers\"\n",
    ]
    if "servo_commit" in result:
        lines.append(f"servo_commit = {quote(result['servo_commit'])}\n")
    lines.append(f"entries = {len(result['used'])}\n")
    for key, (status, mode) in sorted(classify(result).items()):
        name, arity, source = key
        lines.append("\n[[entry]]\n")
        lines.append(f"name = {quote(name)}\n")
        lines.append(f"arity = {arity}\n")
        lines.append(f"source = {quote(source)}\n")
        lines.append(f"status = {quote(status)}\n")
        lines.append(f"mode = {quote(mode)}\n")
        lines.append("provenance = [\n")
        for item in provenance(result, key):
            lines.append(f"  {quote(item)},\n")
        lines.append("]\n")
    return "".join(lines)


def servo_revision(servo_dir):
    """Return the scanned Servo commit, with `-dirty` when the scanned trees differ from it."""
    def git(*arguments):
        try:
            completed = subprocess.run(
                ["git", "-C", servo_dir, *arguments], text=True, capture_output=True
            )
        except OSError:
            return None
        return completed.stdout.strip() if completed.returncode == 0 else None

    head = git("rev-parse", "HEAD")
    if not head:
        return "unknown"
    return head + ("-dirty" if git("status", "--porcelain", "--", "components", "ports") else "")


def load_usage(path):
    """Return the usage file's `[scope]` table and its entries by inventory key."""
    with open(path, "rb") as handle:
        document = tomllib.load(handle)
    entries = {}
    for entry in document.get("entry", []):
        if "arity" not in entry or "source" not in entry:
            raise SystemExit(
                f"{path}: entry {entry.get('name')!r} has no arity or source; "
                f"regenerate it with 'run.sh scan-mozjs-surface'"
            )
        key = entry_key(entry)
        if key in entries:
            raise SystemExit(f"{path}: duplicate entry {describe(key)}")
        entries[key] = entry
    scope = document.get("scope", {})
    declared = scope.get("entries")
    if declared is not None and declared != len(entries):
        raise SystemExit(
            f"{path}: scope.entries says {declared}, but there are {len(entries)} entries"
        )
    return scope, entries


def check_scope(path, result):
    if not os.path.exists(path):
        print(
            f"error: missing usage file {path}; run 'run.sh scan-mozjs-surface'",
            file=sys.stderr,
        )
        return 1
    scope, entries = load_usage(path)
    recorded = {key: (entry.get("status"), entry.get("mode")) for key, entry in entries.items()}
    generated = classify(result)
    removed = sorted(set(recorded) - set(generated))
    added = sorted(set(generated) - set(recorded))
    changed = sorted(
        key for key in set(recorded) & set(generated) if recorded[key] != generated[key]
    )
    print(
        f"usage file scanned from Servo {scope.get('servo_commit', 'unknown')}; "
        f"this scan is Servo {result.get('servo_commit', 'unknown')}"
    )
    if removed or added or changed:
        print(f"error: {path} is stale for Servo's current mozjs usage", file=sys.stderr)
        for key in added:
            print(
                f"  + {describe(key)}: {generated[key][0]} [{generated[key][1]}]",
                file=sys.stderr,
            )
        for key in removed:
            print(
                f"  - {describe(key)}: {recorded[key][0]} [{recorded[key][1]}]",
                file=sys.stderr,
            )
        for key in changed:
            print(
                f"  ~ {describe(key)}: {recorded[key][0]} [{recorded[key][1]}] -> "
                f"{generated[key][0]} [{generated[key][1]}]",
                file=sys.stderr,
            )
        print(
            "Regenerate with "
            "'tools/run.sh scan-mozjs-surface'.",
            file=sys.stderr,
        )
        return 1
    print(f"servo mozjs API usage ok: {len(recorded)} entries match Servo's current usage")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--servo-dir", default=".")
    parser.add_argument("--inventory", required=True)
    parser.add_argument("--usage", required=True)
    parser.add_argument("--mozjs-root")
    parser.add_argument("--mozjs-sys-root")
    parser.add_argument("--todo-allowlist", default=TODO_ALLOWLIST)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--check-todo", action="store_true")
    args = parser.parse_args(argv)

    scope_path = os.path.abspath(args.usage)
    if args.check_todo:
        by_name = load_manifest(os.path.abspath(args.inventory))
        return check_stored_todo_usage(scope_path, by_name, os.path.abspath(args.todo_allowlist))
    if not args.mozjs_root or not args.mozjs_sys_root:
        parser.error("scanning Servo needs --mozjs-root and --mozjs-sys-root")
    servo_dir = os.path.abspath(args.servo_dir)
    result = summarize(
        servo_dir,
        os.path.abspath(args.inventory),
        os.path.abspath(args.mozjs_root),
        os.path.abspath(args.mozjs_sys_root),
    )
    result["servo_commit"] = servo_revision(servo_dir)
    usage = {key: provenance(result, key) for key in result["used"]}
    if args.check:
        stale = check_scope(scope_path, result)
        todo = check_todo(usage, result["manifest"], os.path.abspath(args.todo_allowlist))
        return stale or todo
    with open(scope_path, "w", encoding="utf-8") as handle:
        handle.write(render_scope(result))
    for problem in todo_problems(
        usage, result["manifest"], load_todo_allowlist(os.path.abspath(args.todo_allowlist))
    ):
        print(f"warning: {problem}", file=sys.stderr)
    _scope, rendered = load_usage(scope_path)
    direct = sum(entry["mode"] == "direct" for entry in rendered.values())
    indirect = sum(entry["mode"] == "indirect" for entry in rendered.values())
    print(
        f"wrote {args.usage}: {len(result['used'])} entries "
        f"({direct} direct, {indirect} indirect)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
