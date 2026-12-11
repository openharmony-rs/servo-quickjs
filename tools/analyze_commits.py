#!/usr/bin/env python3
"""Analyze topic commits against HACKING.md."""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

PATCH_ROOT = "servo-quickjs/quickjs/"
HEADER = PATCH_ROOT + "quickjs.h"
BINDINGS = "servo-quickjs/src/bindings.rs"
DESIGN = "docs/design.md"
BUILD_CHECKS = (
    ("build", ("cargo", "check", "-p", "mozjs", "--tests"), "."),
    ("format-workspace", ("cargo", "fmt", "--all", "--check"), "."),
    ("format-fuzz", ("cargo", "fmt", "--check"), "fuzz"),
    ("format-contract", ("engine-contract/tools/run.sh", "check-rustfmt"), "."),
)


def git(*args, cwd=None, input=None):
    return subprocess.run(
        ("git", *args), cwd=cwd, input=input, capture_output=True, check=True,
    ).stdout


def decode(data):
    return data.decode("utf-8", errors="replace")


def resolve(ref):
    return decode(git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}")).strip()


def finding(rule, status, message, *, evidence=None):
    return {
        "rule": rule,
        "status": status,
        "message": message,
        "evidence": message if evidence is None else evidence,
    }


def trailers_and_body(message, subject):
    parsed = decode(git("interpret-trailers", "--parse", input=message.encode("utf-8")))
    trailers = [
        (key.casefold(), value.strip())
        for line in parsed.splitlines()
        for key, _, value in [line.partition(":")]
    ]
    paragraphs = re.split(r"\n[ \t]*\n", message.strip())
    if trailers:
        paragraphs.pop()
    body = "\n\n".join(paragraphs).partition("\n")[2].strip()
    brevity = (
        f"Review whether the message is concise. The subject has {len(subject)} "
        f"characters and the body has {len(body.splitlines())} lines, excluding trailers."
    )
    return trailers, finding("brevity", "review", brevity)


def message_findings(trailers, expected_ai):
    signoffs = [(index, value) for index, (key, value) in enumerate(trailers)
                if key == "signed-off-by"]
    ai = [(index, value) for index, (key, value) in enumerate(trailers)
          if key == "ai-assisted"]
    forbidden = [key for key, _ in trailers if key == "co-authored-by"]

    valid = bool(signoffs) and all(
        re.fullmatch(r"[^<>]+\s+<[^<>\s@]+@[^<>\s@]+>", value)
        for _, value in signoffs
    )
    if not signoffs:
        signoff_message = "Add a Signed-off-by trailer with your name and email (git commit -s)."
    elif not valid:
        signoff_message = "Use the format Signed-off-by: Name <email> for each sign-off."
    else:
        signoff_message = "Each Signed-off-by trailer contains a name and email."
    yield finding("sign-off", "pass" if valid else "fail", signoff_message)
    yield finding("co-author", "fail" if forbidden else "pass",
                  f"Remove the Co-authored-by trailers ({len(forbidden)} found)." if forbidden
                  else "The commit has no Co-authored-by trailers.",
                  evidence=forbidden or None)
    if not ai:
        yield finding("ai-assisted", "fail" if expected_ai else "review",
                      "Add an AI-assisted trailer because this commit was selected with --ai-assisted."
                      if expected_ai else
                      "The commit has no AI-assisted trailer. Confirm whether AI assistance applies.")
    elif len(ai) > 1:
        yield finding("ai-assisted", "fail",
                      f"Expected at most one AI-assisted trailer; found {len(ai)}.")
    else:
        index, value = ai[0]
        valid = bool(value) and (not signoffs or index < signoffs[0][0])
        yield finding("ai-assisted", "pass" if valid else "fail",
                      "AI-assisted trailer is present and ordered correctly." if valid
                      else "AI-assisted must be nonempty and precede the first sign-off.")


def patch_rows(commit, patch_id):
    if not commit:
        return []
    # An older commit may predate the design document.
    if not git("ls-tree", commit, "--", DESIGN):
        return []
    pattern = re.compile(r"^\|\s*" + re.escape(patch_id) + r"\s*\|", re.MULTILINE)
    return [line for line in decode(git("show", f"{commit}:{DESIGN}")).splitlines()
            if pattern.match(line)]


def check_patch_id(scope, subject):
    if scope not in {"quickjs", "quickjs, mozjs"}:
        return None, []

    match = re.search(r"\((Q[0-9]+)\)$", subject)
    if not match:
        return None, [finding("patch-id", "fail",
                              "End the QuickJS subject with a patch ID such as (Q54).")]

    patch_id = match[1]
    return patch_id, [finding("patch-id", "pass", f"The subject declares patch {patch_id}.",
                              evidence=patch_id)]


def check_patch_files(commit, parent_commit, patch_id, paths, quickjs_paths):
    current_rows = patch_rows(commit, patch_id)
    parent_rows = patch_rows(parent_commit, patch_id)
    evidence = {
        "c_paths": [path for path in quickjs_paths if path.endswith(".c")],
        "header_changed": HEADER in paths,
        "bindings_changed": BINDINGS in paths,
        "patch_rows": len(current_rows),
        "parent_patch_rows": len(parent_rows),
    }
    problems = []
    if parent_rows:
        problems.append(f"{patch_id} already exists in {DESIGN} before this commit.")
    if len(current_rows) != 1:
        problems.append(f"Expected one {patch_id} row in {DESIGN} after this commit, "
                        f"but found {len(current_rows)}.")
    if problems:
        return finding("patch-files", "fail", " ".join(problems), evidence=evidence)

    if not evidence["c_paths"]:
        problems.append("Review the patch contents. No QuickJS C file changed.")
    if evidence["header_changed"] and not evidence["bindings_changed"]:
        problems.append("quickjs.h changed. Check whether the generated bindings need an update.")
    if problems:
        return finding("patch-files", "review", " ".join(problems), evidence=evidence)
    return finding("patch-files", "pass",
                   f"The commit changes QuickJS C code and adds a new {patch_id} row in {DESIGN}.",
                   evidence=evidence)


def check_scope(scope, quickjs_paths, shim_paths):
    # Expected changed areas for each subject prefix: (QuickJS, mozjs shim).
    expected = {
        "quickjs": (True, False),
        "mozjs": (False, True),
        "quickjs, mozjs": (True, True),
    }
    changed = (bool(quickjs_paths), bool(shim_paths))
    matches = expected.get(scope) == changed
    observed_prefix = next((prefix for prefix, areas in expected.items() if areas == changed), None)
    if matches:
        message = f"The changed paths match the {scope!r} subject prefix."
    elif observed_prefix:
        label = f"The subject uses {scope!r}" if scope else "The subject has no scope prefix"
        message = f"{label}. The QuickJS and shim paths match the {observed_prefix!r} prefix."
    else:
        message = "Review the subject prefix. No QuickJS or mozjs shim paths changed."
    return finding("scope", "pass" if matches else "review", message, evidence={
        "prefix": scope,
        "quickjs_paths": quickjs_paths,
        "shim_paths": shim_paths,
    })


def diff_findings(commit, parent_commit_ids, scope, patch_id):
    if len(parent_commit_ids) > 1:
        for rule in ("scope", "patch-files"):
            yield finding(rule, "review", "Merge commit requires a choice of parent.")
        return

    paths = {
        os.fsdecode(path) for path in git(
            "diff-tree", "--root", "--no-commit-id", "--no-renames",
            "--name-only", "-r", "-z", commit,
        ).split(b"\0") if path
    }
    quickjs = sorted(path for path in paths if path.startswith(PATCH_ROOT) or path == BINDINGS)
    shim = sorted(path for path in paths if path.startswith("mozjs/"))
    parent_commit = parent_commit_ids[0] if parent_commit_ids else None

    yield check_scope(scope, quickjs, shim)
    if patch_id:
        yield check_patch_files(commit, parent_commit, patch_id, paths, quickjs)


def analyze(commit, expected_ai):
    # %P is the parent commit IDs, %s is the subject, and %B is the full
    # commit message (subject and body). %x00 separates the fields with NUL.
    metadata = decode(git("show", "-s", "--format=%P%x00%s%x00%B", commit))
    parent_commit_ids, subject, message = metadata.split("\0", 2)
    scope = subject.partition(":")[0] if ":" in subject else ""
    trailers, brevity = trailers_and_body(message, subject)
    findings = [*message_findings(trailers, expected_ai), brevity]
    patch_id, patch_findings = check_patch_id(scope, subject)
    findings.extend(patch_findings)
    findings.extend(diff_findings(commit, parent_commit_ids.split(), scope, patch_id))
    return {"sha": commit, "subject": subject, "findings": findings}


def run_check(rule, command, cwd, env):
    try:
        result = subprocess.run(command, cwd=cwd, env=env, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT)
    except OSError as error:
        return finding(rule, "error", f"Could not start {' '.join(command)}. {error}",
                       evidence={"command": command, "message": str(error)})
    output = decode(result.stdout)
    status = "pass" if result.returncode == 0 else "fail"
    if result.returncode and re.search(
        r"could not (download|resolve host)|failed to (download|fetch)|"
        r"no such command|not installed|was not found in the pkg-config",
        output, re.IGNORECASE,
    ):
        status = "error"
    if status == "pass":
        message = f"{' '.join(command)} completed successfully."
    else:
        message = f"{' '.join(command)} exited with code {result.returncode}."
        if status == "error":
            message += " Check the tools and dependencies listed below."
    return finding(rule, status, message, evidence={
        "command": command, "exit_code": result.returncode,
        "output": output if result.returncode else "",
    })


def check_snapshots(reports):
    if not reports:
        return
    # Keep a failed-to-remove worktree available for recovery.
    directory = Path(tempfile.mkdtemp(prefix="commit-policy-"))
    checkout = directory / "checkout"
    added = False
    try:
        git("worktree", "add", "--detach", str(checkout), reports[0]["sha"])
        added = True
        env = {**os.environ, "CARGO_TARGET_DIR": str(directory / "target")}
        for report in reports:
            git("checkout", "--detach", "--force", report["sha"], cwd=checkout)
            for rule, command, subdir in BUILD_CHECKS:
                report["findings"].append(run_check(rule, command, checkout / subdir, env))
    finally:
        if added:
            git("worktree", "remove", "--force", str(checkout))
        shutil.rmtree(directory)


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="range base (default: main)")
    parser.add_argument("--head", help="range head (default: HEAD)")
    parser.add_argument("--commit", help="analyze one commit")
    parser.add_argument("--ai-assisted", action="append", default=[], metavar="REF",
                        help="require an AI-assisted trailer for this commit (repeatable)")
    parser.add_argument("--format", choices=("text", "json"), default="text")
    parser.add_argument("--check-build", action="store_true",
                        help="run build scripts and format checks from trusted revisions")
    args = parser.parse_args()
    if args.commit is not None and (args.base is not None or args.head is not None):
        parser.error("--commit cannot be combined with --base or --head")
    return parser, args


def main():
    parser, args = arguments()
    reports = []
    errors = []
    try:
        if decode(git("rev-parse", "--is-shallow-repository")).strip() == "true":
            parser.error("analysis requires complete history; unshallow the repository first")
        if args.commit is not None:
            commits = [resolve(args.commit)]
        else:
            base, head = resolve(args.base or "main"), resolve(args.head or "HEAD")
            commits = decode(git("rev-list", "--topo-order", "--reverse",
                                 f"{base}..{head}")).splitlines()
        expected_ai = {resolve(ref) for ref in args.ai_assisted}
        if expected_ai.difference(commits):
            parser.error("--ai-assisted must identify a selected commit")
        for commit in commits:
            reports.append(analyze(commit, commit in expected_ai))
        if args.check_build:
            check_snapshots(reports)
        else:
            for report in reports:
                report["findings"].extend(
                    finding(rule, "skipped", "Run with --check-build to check this revision.")
                    for rule, _, _ in BUILD_CHECKS
                )
    except subprocess.CalledProcessError as error:
        errors.append(decode(error.stderr or b"").strip() or str(error))
    except OSError as error:
        errors.append(str(error))

    if args.format == "json":
        print(json.dumps({"schema_version": 1, "commits": reports, "errors": errors}, indent=2))
    else:
        for report in reports:
            print(f"{report['sha']} {report['subject']}")
            for result in report["findings"]:
                print(f"  {result['status']:7} {result['rule']}: {result['message']}")
                evidence = result["evidence"]
                if isinstance(evidence, dict) and evidence.get("output"):
                    for line in evidence["output"].splitlines():
                        print(f"    {line}")
        for error in errors:
            print(error, file=sys.stderr)
    statuses = {result["status"] for report in reports for result in report["findings"]}
    if errors or "error" in statuses:
        return 2
    return int("fail" in statuses)


if __name__ == "__main__":
    sys.exit(main())
