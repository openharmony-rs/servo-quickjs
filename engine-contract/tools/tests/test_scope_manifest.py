# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

import collections
import os
import shutil
import subprocess
import sys
import tempfile
import unittest


sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import scope_manifest


def inventory_entry(name, arity=1, source="jsapi", status="implemented"):
    return {"name": name, "arity": arity, "source": source, "status": status}


def reviewed_entry(name, mode, evidence, source=None, arity=None):
    return {
        "name": name,
        "source": source,
        "arity": arity,
        "mode": mode,
        "evidence": f"reviewed: {evidence}",
    }


PROXY_OVERLOADS = [
    inventory_entry("NewProxyObject", 5, "jsapi", "todo"),
    inventory_entry("NewProxyObject", 6, "gluebindings"),
]


class ReviewedUsageTest(unittest.TestCase):
    def test_reviewed_usage_adds_direct_and_indirect_entries(self):
        direct = collections.defaultdict(list)
        reached = collections.defaultdict(set)
        reviewed = [
            reviewed_entry(
                "JS_InitializePropertiesFromCompatibleNativeObject", "direct", "wrap.rs:134"
            ),
            reviewed_entry("AppendToEnvironmentChain", "indirect", "rust.rs:1263"),
        ]
        by_name = {
            name: [inventory_entry(name)]
            for name in (
                "JS_InitializePropertiesFromCompatibleNativeObject",
                "AppendToEnvironmentChain",
            )
        }

        merged = scope_manifest.merge_reviewed_usage(direct, reached, reviewed, by_name)

        initialize = ("JS_InitializePropertiesFromCompatibleNativeObject", 1, "jsapi")
        append = ("AppendToEnvironmentChain", 1, "jsapi")
        self.assertEqual(direct[initialize], ["reviewed: wrap.rs:134"])
        self.assertEqual(reached[append], {"reviewed: rust.rs:1263"})
        self.assertNotIn(append, direct)
        self.assertEqual(merged[append]["mode"], "indirect")

    def test_unknown_reviewed_entry_is_rejected(self):
        with self.assertRaises(SystemExit):
            scope_manifest.merge_reviewed_usage(
                collections.defaultdict(list),
                collections.defaultdict(set),
                [reviewed_entry("NotInManifest", "indirect", "nowhere")],
                {"JS_NewPlainObject": [inventory_entry("JS_NewPlainObject")]},
            )

    def test_reviewed_overload_needs_a_source(self):
        by_name = {"NewProxyObject": PROXY_OVERLOADS}
        with self.assertRaisesRegex(SystemExit, "matches 2 inventory entries"):
            scope_manifest.merge_reviewed_usage(
                collections.defaultdict(list),
                collections.defaultdict(set),
                [reviewed_entry("NewProxyObject", "direct", "wrap.rs:1")],
                by_name,
            )

        direct = collections.defaultdict(list)
        scope_manifest.merge_reviewed_usage(
            direct,
            collections.defaultdict(set),
            [reviewed_entry("NewProxyObject", "direct", "wrap.rs:1", source="gluebindings")],
            by_name,
        )
        self.assertEqual(list(direct), [("NewProxyObject", 6, "gluebindings")])

    def test_rendered_mode_matches_the_checker_for_reviewed_entries(self):
        key = ("AddAssociatedMemory", 1, "jsapi")
        result = {
            "manifest": {
                "AddAssociatedMemory": [inventory_entry("AddAssociatedMemory")],
                "Other": [inventory_entry("Other")],
            },
            "direct": {key: ["servo/a.rs:1"]},
            "via": {key: {"reviewed: wrap.rs:1"}},
            "used": {key},
            "reviewed": {key: {"mode": "indirect", "evidence": "reviewed: wrap.rs:1"}},
        }

        rendered = scope_manifest.render_scope(result)

        self.assertIn('mode = "indirect"', rendered)
        self.assertIn("reviewed: wrap.rs:1", rendered)
        self.assertIn('arity = 1\nsource = "jsapi"', rendered)

    def test_records_the_scanned_servo_commit(self):
        rendered = scope_manifest.render_scope(
            {
                "manifest": {},
                "direct": {},
                "via": {},
                "used": set(),
                "reviewed": {},
                "servo_commit": "0123abc",
            }
        )
        self.assertIn('servo_commit = "0123abc"', rendered)

        with tempfile.TemporaryDirectory() as servo:
            self.assertEqual(scope_manifest.servo_revision(servo), "unknown")
            os.makedirs(os.path.join(servo, "components"))
            source = os.path.join(servo, "components", "lib.rs")
            with open(source, "w", encoding="utf-8") as handle:
                handle.write("fn f() {}\n")
            git = ["git", "-C", servo, "-c", "user.name=t", "-c", "user.email=t@example.com"]
            subprocess.run(git + ["init", "-q"], check=True)
            subprocess.run(git + ["add", "."], check=True)
            subprocess.run(git + ["commit", "-q", "-m", "servo"], check=True)
            head = subprocess.run(
                git + ["rev-parse", "HEAD"], check=True, capture_output=True, text=True
            ).stdout.strip()
            self.assertEqual(scope_manifest.servo_revision(servo), head)
            with open(source, "a", encoding="utf-8") as handle:
                handle.write("fn g() {}\n")
            self.assertEqual(scope_manifest.servo_revision(servo), head + "-dirty")

    def test_regeneration_hint_uses_the_public_scan_command(self):
        rendered = scope_manifest.render_scope(
            {"manifest": {}, "direct": {}, "via": {}, "used": set(), "reviewed": {}}
        )
        self.assertIn("engine-contract/tools/run.sh scan-mozjs-surface", rendered)

class ScanMozjsTest(unittest.TestCase):
    def scan(self, files):
        import tempfile

        with tempfile.TemporaryDirectory() as root:
            for name, body in files.items():
                path = os.path.join(root, name)
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, "w", encoding="utf-8") as handle:
                    handle.write(body)
            return scope_manifest.scan_mozjs([root], {"One", "Two"}, lambda text: text)

    def test_trait_dispatch_through_deref_is_followed(self):
        calls, _deps = self.scan(
            {
                "vectors.rs": """
impl IdVector {
    fn handle_mut(&self) -> *mut Handle {
        GetIdVectorAddress(self.0)
    }
}
impl Deref for IdVector {
    type Target = [jsid];
    fn deref(&self) -> &[jsid] {
        SliceRootedIdVector(self.0, &mut length)
    }
}
"""
            }
        )

        self.assertIn("SliceRootedIdVector", calls["deref"])

    def test_same_name_method_on_two_types_is_not_followed_blindly(self):
        calls, _deps = self.scan(
            {
                "vectors.rs": """
impl EnvironmentChain {
    fn append(&self) {
        AppendToEnvironmentChain(self.chain, obj);
    }
}
impl RootedObjectVectorWrapper {
    fn append(&self) {
        AppendToRootedObjectVector(self.ptr, obj);
    }
}
fn write(final_: bool) {
    let _ = OpenOptions::new().append(true).open(path);
}
"""
            }
        )

        self.assertIn("AppendToEnvironmentChain", calls["append"])
        self.assertIn("AppendToRootedObjectVector", calls["append"])
        self.assertNotIn("append", calls["write"])

    def test_self_method_on_a_colliding_name_is_followed(self):
        calls, _deps = self.scan(
            {
                "vectors.rs": """
impl EnvironmentChain {
    fn append(&self) {
        self.append_inner(obj);
    }
    fn append_inner(&self, obj: *mut JSObject) {
        AppendToEnvironmentChain(self.chain, obj);
    }
}
impl RootedObjectVectorWrapper {
    fn append(&self) {
        AppendToRootedObjectVector(self.ptr, obj);
    }
}
"""
            }
        )

        self.assertIn("append_inner", calls["append"])
        self.assertIn("AppendToEnvironmentChain", calls["append_inner"])

    def test_quickjs_ffi_is_not_the_mozjs_entry(self):
        calls, _deps = self.scan(
            {"object.rs": "fn is_constructor(v: JSValue) -> bool { q::JS_IsConstructor(v) }"}
        )

        self.assertNotIn("JS_IsConstructor", calls["is_constructor"])

    def test_bodyless_declaration_does_not_swallow_the_next_function(self):
        calls, _deps = self.scan(
            {
                "wrappers.rs": """
wrap!(jsapi: pub fn JS_NewPlainObject(cx: &mut JSContext) -> bool);
fn real(cx: &mut JSContext) -> bool {
    JS_NewPlainObject(cx)
}
"""
            }
        )

        self.assertEqual(calls["real"], {"JS_NewPlainObject"})
        self.assertNotIn("JS_NewPlainObject", calls)

    def test_call_path_selects_the_bindgen_source(self):
        with tempfile.TemporaryDirectory() as root:
            with open(os.path.join(root, "proxy.rs"), "w", encoding="utf-8") as handle:
                handle.write(
                    "fn a() { glue::NewProxyObject(cx) }\n"
                    "fn b() { jsapi::NewProxyObject(cx) }\n"
                    "fn c() { wrappers2::NewProxyObject(cx) }\n"
                    "fn d() { NewProxyObject(cx) }\n"
                )
            _calls, deps = scope_manifest.scan_mozjs(
                [root], {"NewProxyObject"}, lambda text: text, {"NewProxyObject": {"glue"}}
            )

        self.assertEqual(deps["a"], {("NewProxyObject", "gluebindings")})
        self.assertEqual(deps["b"], {("NewProxyObject", "jsapi")})
        self.assertEqual(deps["c"], {("NewProxyObject", "gluebindings")})
        self.assertEqual(deps["d"], {("NewProxyObject", None)})


class OverloadTest(unittest.TestCase):
    """`NewProxyObject` is a todo stub in `jsapi` and implemented in `glue`; a use must say which."""

    SNAPSHOT = """
[manifest]
mozjs_version = "test"

[[api]]
name = "NewProxyObject"
arity = 5
source = "jsapi"
status = "todo"
signature = "() -> ()"
reason = "qjs_todo!"

[[api]]
name = "NewProxyObject"
arity = 6
source = "gluebindings"
status = "implemented"
signature = "() -> ()"
"""

    def summarize(self, servo_source):
        with tempfile.TemporaryDirectory() as root:
            files = {
                "servo/components/script/Cargo.toml": "",
                "servo/components/script/lib.rs": servo_source,
                "mozjs/src/rust.rs": (
                    "pub mod wrappers2 {\n"
                    "    wrap!(glue: pub fn NewProxyObject(cx: &mut JSContext, a: u8, b: u8, "
                    "c: u8, d: u8, e: bool) -> *mut JSObject);\n"
                    "}\n"
                ),
                "snapshot.toml": self.SNAPSHOT,
                "reviewed.toml": "",
            }
            for name, body in files.items():
                path = os.path.join(root, name)
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, "w", encoding="utf-8") as handle:
                    handle.write(body)
            mozjs = os.path.join(root, "mozjs", "src")
            return scope_manifest.summarize(
                os.path.join(root, "servo"),
                os.path.join(root, "snapshot.toml"),
                mozjs,
                mozjs,
                os.path.join(root, "reviewed.toml"),
            )

    def test_wrappers2_use_resolves_to_the_glue_overload(self):
        result = self.summarize(
            "use js::rust::wrappers2::NewProxyObject;\n"
            "fn f() { NewProxyObject(cx, a, b, c, d, false); }\n"
        )

        self.assertEqual(result["used"], {("NewProxyObject", 6, "gluebindings")})
        rendered = scope_manifest.render_scope(result)
        self.assertIn('arity = 6\nsource = "gluebindings"\nstatus = "implemented"', rendered)

    def test_jsapi_use_resolves_to_the_jsapi_overload(self):
        result = self.summarize("fn f() { js::jsapi::NewProxyObject(cx, a, b, c, d); }\n")

        self.assertEqual(result["used"], {("NewProxyObject", 5, "jsapi")})

    def test_use_that_does_not_name_a_source_fails(self):
        with self.assertRaisesRegex(SystemExit, "NewProxyObject at components/script/lib.rs:1"):
            self.summarize("fn f() { js::rust::NewProxyObject(cx, a, b, c, d, false); }\n")


DISPATCH = ("DispatchableRun", 3, "gluebindings")
PROXY_JSAPI = ("NewProxyObject", 5, "jsapi")
PROXY_GLUE = ("NewProxyObject", 6, "gluebindings")


def todo_inventory(dispatch="todo", guard="empty"):
    return {
        "NewProxyObject": PROXY_OVERLOADS,
        "DispatchableRun": [inventory_entry(*DISPATCH, dispatch)],
        "SetUpEventLoopDispatch": [
            inventory_entry("SetUpEventLoopDispatch", 5, "gluebindings", guard)
        ],
    }


def allowed(key, **fields):
    name, arity, source = key
    return {key: {"name": name, "arity": arity, "source": source, "reason": "unreachable", **fields}}


class TodoAllowlistTest(unittest.TestCase):
    def test_used_todo_entry_fails(self):
        problems = scope_manifest.todo_problems({DISPATCH: ["a.rs:1"]}, todo_inventory(), {})
        self.assertEqual(
            problems,
            ["Servo uses DispatchableRun(3) [gluebindings], which panics on QuickJS: a.rs:1"],
        )

    def test_allowlisted_todo_entry_passes(self):
        problems = scope_manifest.todo_problems(
            {DISPATCH: ["a.rs:1"]}, todo_inventory(), allowed(DISPATCH)
        )
        self.assertEqual(problems, [])

    def test_entry_servo_no_longer_uses_is_stale(self):
        problems = scope_manifest.todo_problems({}, todo_inventory(), allowed(DISPATCH))
        self.assertEqual(
            problems,
            ["allowlisted DispatchableRun(3) [gluebindings] is stale: Servo no longer uses it"],
        )

    def test_entry_the_shim_implements_now_is_stale(self):
        problems = scope_manifest.todo_problems(
            {DISPATCH: ["a.rs:1"]}, todo_inventory(dispatch="implemented"), allowed(DISPATCH)
        )
        self.assertEqual(
            problems,
            ["allowlisted DispatchableRun(3) [gluebindings] is stale: it is implemented now"],
        )

    def test_entry_unknown_to_the_inventory_fails(self):
        key = ("Gone", 1, "jsapi")
        problems = scope_manifest.todo_problems({key: ["a.rs:1"]}, todo_inventory(), allowed(key))
        self.assertEqual(problems, ["allowlisted Gone(1) [jsapi] is not in the mozjs API inventory"])

    def test_implemented_guard_fails(self):
        entry = allowed(DISPATCH, unreachable_while=["SetUpEventLoopDispatch"])
        usage = {DISPATCH: ["a.rs:1"]}
        self.assertEqual(scope_manifest.todo_problems(usage, todo_inventory(), entry), [])

        problems = scope_manifest.todo_problems(usage, todo_inventory(guard="implemented"), entry)
        self.assertEqual(len(problems), 1)
        self.assertIn("unreachable only while SetUpEventLoopDispatch is not implemented", problems[0])

    def test_overloads_are_allowlisted_separately(self):
        inventory = todo_inventory()
        self.assertEqual(scope_manifest.todo_problems({PROXY_GLUE: ["a.rs:1"]}, inventory, {}), [])
        self.assertEqual(
            scope_manifest.todo_problems({PROXY_JSAPI: ["a.rs:1"]}, inventory, {}),
            ["Servo uses NewProxyObject(5) [jsapi], which panics on QuickJS: a.rs:1"],
        )
        self.assertEqual(
            scope_manifest.todo_problems({PROXY_GLUE: ["a.rs:1"]}, inventory, allowed(PROXY_JSAPI)),
            ["allowlisted NewProxyObject(5) [jsapi] is stale: Servo no longer uses it"],
        )


class TodoAllowlistFileTest(unittest.TestCase):
    SNAPSHOT = """
[[api]]
name = "DispatchableRun"
arity = 3
source = "gluebindings"
status = "todo"
signature = "() -> ()"
reason = "qjs_todo!"

[[api]]
name = "Plain"
arity = 1
source = "jsapi"
status = "implemented"
signature = "() -> ()"
"""

    USAGE = """
[scope]
servo_commit = "0123abc"
entries = 2

[[entry]]
name = "DispatchableRun"
arity = 3
source = "gluebindings"
status = "{status}"
mode = "direct"
provenance = ["components/script/runtime/script_runtime.rs:1408"]

[[entry]]
name = "Plain"
arity = 1
source = "jsapi"
status = "implemented"
mode = "direct"
provenance = ["components/script/a.rs:1"]
"""

    ALLOWED = """
[[entry]]
name = "DispatchableRun"
arity = 3
source = "gluebindings"
reason = "nothing dispatches to Servo"
"""

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = self.temporary.name
        self.tools = os.path.join(self.root, "engine-contract", "tools")
        os.makedirs(self.tools)
        source_tools = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        for name in ("run.sh", "scope_manifest.py", "scan_scope.py"):
            shutil.copy(os.path.join(source_tools, name), os.path.join(self.tools, name))
        self.write("mozjs-api-snapshot.toml", self.SNAPSHOT)
        self.write("servo-mozjs-api-usage.toml", self.USAGE.format(status="todo"))

    def write(self, name, body):
        path = os.path.join(self.root, "engine-contract", name)
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(body)
        return path

    def run_check(self):
        return subprocess.run(
            [os.path.join(self.tools, "run.sh"), "check-servo-mozjs-todo-usage"],
            cwd=self.root,
            env={key: value for key, value in os.environ.items() if key != "SERVO_DIR"},
            text=True,
            capture_output=True,
        )

    def test_run_sh_fails_until_the_todo_entry_is_allowlisted(self):
        completed = self.run_check()
        self.assertEqual(completed.returncode, 1, completed.stdout)
        self.assertIn(
            "Servo uses DispatchableRun(3) [gluebindings], which panics on QuickJS: "
            "components/script/runtime/script_runtime.rs:1408",
            completed.stderr,
        )

        self.write("servo-mozjs-todo-allowlist.toml", self.ALLOWED)
        completed = self.run_check()
        self.assertEqual(completed.returncode, 0, completed.stderr)
        self.assertIn("Servo uses 1 todo entries, all allowlisted", completed.stdout)

    def test_usage_status_must_match_the_snapshot(self):
        self.write("servo-mozjs-api-usage.toml", self.USAGE.format(status="implemented"))
        self.write("servo-mozjs-todo-allowlist.toml", self.ALLOWED)
        completed = self.run_check()
        self.assertEqual(completed.returncode, 1, completed.stdout)
        self.assertIn(
            "DispatchableRun(3) [gluebindings] is implemented, but the snapshot says todo",
            completed.stderr,
        )

    def test_allowlist_entry_needs_a_reason(self):
        path = self.write(
            "servo-mozjs-todo-allowlist.toml",
            '[[entry]]\nname = "DispatchableRun"\narity = 3\nsource = "gluebindings"\n',
        )
        with self.assertRaisesRegex(SystemExit, "has no reason"):
            scope_manifest.load_todo_allowlist(path)
        self.write("servo-mozjs-todo-allowlist.toml", self.ALLOWED.replace("nothing dispatches to Servo", " "))
        with self.assertRaisesRegex(SystemExit, "has an empty reason"):
            scope_manifest.load_todo_allowlist(path)
        self.write("servo-mozjs-todo-allowlist.toml", self.ALLOWED + self.ALLOWED)
        with self.assertRaisesRegex(SystemExit, "duplicate entry DispatchableRun"):
            scope_manifest.load_todo_allowlist(path)


if __name__ == "__main__":
    unittest.main()
