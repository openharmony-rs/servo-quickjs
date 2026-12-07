# QuickJS shim fix record

This file is the A4 hand-off between "fix the shim and regress" and the next full QuickJS run.
`quickjs-difference-allowlist.toml` records only differences that are still present. When a shim
fix makes an entry disappear, add a record here before deleting the entry from the allowlist.

Required for every fix:

- one or more contract case ids that covered the defect;
- the QuickJS commit or change that fixed it;
- what changed in the shim, in one or two sentences;
- the command and result that proved the difference disappeared.

The regression command must run both engines with the same case selection and finish with
`run.sh compare-engine-results`. A fix is not closed until the comparison reports zero missing cases, zero unaccepted
differences, and no entry for the case being removed (or a `pending`/`bug` entry while follow-up
work remains).

## Template

Copy this block for each fix. Keep newest records first.

```markdown
## <case id>

- Date: YYYY-MM-DD
- Owner: <name or team>
- Issue: <link or "none">
- Previous status: <pending | bug | accepted | wontfix>
- Previous severity: <P0 | P1 | P2 | P3>
- Fixed in: <servo-quickjs commit sha or PR>
- Shim change: <what changed and why the contract now matches SpiderMonkey>
- Regression: `run.sh run-spidermonkey-contract --case <case id> && run.sh run-quickjs-contract --case <case id> && run.sh compare-engine-results`
- Result: `0 mismatches, 0 unaccepted, 0 missing`
- Follow-up: <none, or the remaining accepted difference and its case id>
```

## Records

## debugger.new_global_object_hook

- Date: 2026-12-01
- Owner: servo-ohos engine contract
- Issue: https://github.com/openharmony-rs/servo-quickjs/issues/28
- Previous status: known-bug
- Previous severity: P3
- Fixed in: openharmony-rs/servo-quickjs#38
- Shim change: `JS_FireOnNewGlobalObject` now notifies each installed debugger emulation through a new `newGlobalObject` host method, which fires the `onNewGlobalObject` hook of every `Debugger` that set the hook (each joins the weak `allDebuggers` registry when the hook is set and leaves it when the hook is cleared, so a Debugger with no debuggee is included and Debuggers that never set the hook do not accumulate) with a `Debugger.Object` of the global. `JS_NewGlobalObject` also fires the hook as its final act when `FireOnNewGlobalHook` is requested, and a hook terminated by the debugger clears the uncatchable termination, so the entry points return without an exception pending, as SpiderMonkey asserts. Previously the function had an empty body and the hook never fired.
- Regression: `run.sh run-spidermonkey-contract --case debugger.new_global_object_hook && run.sh run-quickjs-contract --case debugger.new_global_object_hook && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`; both engines record `on_new_global_object = 1`.
- Follow-up: none

## runtime.context_lifecycle

- Date: 2026-12-01
- Owner: servo-ohos engine contract
- Issue: https://github.com/openharmony-rs/servo-quickjs/issues/25
- Previous status: known-bug
- Previous severity: P3
- Fixed in: openharmony-rs/servo-quickjs#38
- Shim change: `JS_NewContext(maxbytes)` now seeds a per-context `JSGC_MAX_BYTES` GC parameter with `maxbytes`, and `JS_SetGCParameter`/`JS_GetGCParameter` store and read it back through a `RefCell<HashMap<JSGCParamKey, u32>>` on the `Cx`. `JS_ResetGCParameter` clears the entry so a read returns 0. Previously the setter was a no-op and the getter always returned 0.
- Regression: `run.sh run-spidermonkey-contract --case runtime.context_lifecycle && run.sh run-quickjs-contract --case runtime.context_lifecycle && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`; both engines record `gc_parameter_previous = 1048576, target = 1048575, applied = 1048575, restored = 1048576`.
- Follow-up: #25 stays open: the stored parameters are not yet applied to QuickJS's GC behaviour, servo-ohos reads a live JSGC_BYTES that nothing sets, and unset parameters read 0 where SpiderMonkey returns its defaults.

## edge.weakmap

- Date: 2026-12-01
- Owner: servo-ohos engine contract
- Issue: https://github.com/openharmony-rs/servo-ohos/issues/57
- Previous status: known-bug
- Previous severity: P3
- Fixed in: openharmony-rs/servo-quickjs#38
- Shim change: `NewWeakMapObject` now attaches a real QuickJS WeakMap backing store to the holder map. `SetWeakMapEntry`/`GetWeakMapEntry` route keys that are not the realm key object through that WeakMap, so the map behaves like `JS::NewWeakMapObject` for ordinary object keys (weakly keyed, distinct keys never alias, primitive keys rejected).
- Regression: `run.sh run-spidermonkey-contract --case edge.weakmap && run.sh run-quickjs-contract --case edge.weakmap && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`; both engines record `missing_ok=true, overwritten=2, other_missing=true, primitive_set=false, primitive_pending=true, primitive_get_ok=true, primitive_get_pending=false`.
- Follow-up: the environment-chain half of servo-ohos#57 remains; see the eval.environment_chain record.

## edge.weakmap_overwrite

- Date: 2026-12-01
- Owner: servo-ohos engine contract
- Issue: https://github.com/openharmony-rs/servo-ohos/issues/57
- Previous status: known-bug
- Previous severity: P3
- Fixed in: openharmony-rs/servo-quickjs#38
- Shim change: Same holder-map backing-store fix as `edge.weakmap`: ordinary object keys now store and overwrite independently, so `first=1, second=2, first_after_other=2, other=1`.
- Regression: `run.sh run-spidermonkey-contract --case edge.weakmap_overwrite && run.sh run-quickjs-contract --case edge.weakmap_overwrite && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`.
- Follow-up: none

## objects.weakmap_wpt_get_entry

- Date: 2026-12-01
- Owner: servo-ohos engine contract
- Issue: https://github.com/openharmony-rs/servo-ohos/issues/57
- Previous status: known-bug
- Previous severity: P3
- Fixed in: openharmony-rs/servo-quickjs#38
- Shim change: Same holder-map backing-store fix; the test262 WeakMap.get case can now store and read an ordinary object key, recording `weakmap_missing=undefined` then `weakmap_value=42`.
- Regression: `run.sh run-spidermonkey-contract --case objects.weakmap_wpt_get_entry && run.sh run-quickjs-contract --case objects.weakmap_wpt_get_entry && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`.
- Follow-up: none

## objects.weakmap_wpt_set_entry

- Date: 2026-12-01
- Owner: servo-ohos engine contract
- Issue: https://github.com/openharmony-rs/servo-ohos/issues/57
- Previous status: known-bug
- Previous severity: P3
- Fixed in: openharmony-rs/servo-quickjs#38
- Shim change: Same holder-map backing-store fix; the test262 WeakMap.set case now stores its three ordinary object keys and reads back `"1,2,3"`.
- Regression: `run.sh run-spidermonkey-contract --case objects.weakmap_wpt_set_entry && run.sh run-quickjs-contract --case objects.weakmap_wpt_set_entry && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`.
- Follow-up: none

## eval.environment_chain

- Date: 2026-12-01
- Owner: servo-ohos engine contract
- Issue: https://github.com/openharmony-rs/servo-ohos/issues/57
- Previous status: known-bug
- Previous severity: P2
- Fixed in: openharmony-rs/servo-quickjs#38
- Shim change: `compile_function` emits the environment-chain `with` scopes in reverse, so the first object passed to `AppendToEnvironmentChain` becomes the innermost `with` and resolves first. This matches SpiderMonkey, which gives earlier appends precedence.
- Regression: `run.sh run-spidermonkey-contract --case eval.environment_chain && run.sh run-quickjs-contract --case eval.environment_chain && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`; both engines record `environment_chain_result = 13` and `environment_chain_precedence = true`.
- Follow-up: the servo-ohos side of openharmony-rs/servo-ohos#57: get_compiled_event_handler must append element, form owner then document, and re-pin this repository, so inline event handlers resolve the element first on both engines.

## edge.eval.compile_and_environment

- Date: 2026-12-01
- Owner: servo-ohos engine contract
- Issue: https://github.com/openharmony-rs/servo-ohos/issues/57
- Previous status: known-bug
- Previous severity: P2
- Fixed in: openharmony-rs/servo-quickjs#38
- Shim change: Same environment-chain append-order fix as `eval.environment_chain`: `compile_function` now emits the appended scopes in reverse so the inner (earlier appended) scope shadows the outer scope, and the compiled function returns 13 instead of 12.
- Regression: `run.sh run-spidermonkey-contract --case edge.eval.compile_and_environment && run.sh run-quickjs-contract --case edge.eval.compile_and_environment && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`; both engines record `environment_call_result = 13`.
- Follow-up: the servo-ohos side of openharmony-rs/servo-ohos#57: get_compiled_event_handler must append element, form owner then document, and re-pin this repository, so inline event handlers resolve the element first on both engines.

## errors.get_scripted_caller_private_api

- Date: 2026-11-30
- Owner: servo-ohos engine contract
- Issue: https://github.com/openharmony-rs/servo-quickjs/issues/33
- Previous status: known-bug
- Previous severity: P2
- Fixed in: openharmony-rs/servo-quickjs#38
- Shim change: `JS_GetScriptedCallerPrivate` no longer reuses `scripted_caller()`, which honours `HideScriptedCaller`. It now reads the innermost scripted frame through `scripted_frames(cx, 1)`, so the script's private value set with `SetScriptPrivate` survives a hidden caller, matching SpiderMonkey's contract that hiding hides the caller but not the private.
- Regression: `run.sh run-spidermonkey-contract --case errors.get_scripted_caller_private_api && run.sh run-quickjs-contract --case errors.get_scripted_caller_private_api && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`; both engines record `fields.private = "77"` for the hidden-caller probe.
- Follow-up: none

## promise.values_and_reactions

- Date: 2026-11-23
- Owner: servo-ohos engine contract
- Issue: none
- Previous status: accepted
- Previous severity: P3
- Fixed in: servo-quickjs 10f292b
- Shim change: The shim now leaves a requested interrupt pending only while a promise operation runs built-in and native code, and returns a negative handler result so QuickJS polls again at its next check. `JS_RequestInterruptCallback` therefore reaches `JS_AddInterruptCallback` within a short script loop instead of waiting out QuickJS's 10,000-poll countdown.
- Regression: `run.sh run-spidermonkey-contract --case promise.values_and_reactions && run.sh run-quickjs-contract --case promise.values_and_reactions && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`; both engines record the same promise and interrupt observations, including `interrupts=2`. The old standalone `promise.js_add_interrupt_callback_api` case was folded into this case when the replay suite was consolidated.
- Follow-up: none

## Cases removed during consolidation

These cases were deleted while the suite was consolidated; no shim fix was involved and no
difference was ever recorded against the current baseline. They are listed here rather than as fix
records, because a fix record must name a case the runtime still reports.

- `errors.describe_scripted_caller_api`, `errors.get_saved_frame_column_api` and
  `errors.pending_exception_stack_info_api` were folded into `errors.core` in `93cebcc`.
- `clone.copy_data_api` was folded into `edge.structured_clone` in `93cebcc`.

## debugger.global_object

- Date: 2026-11-16
- Owner: servo-ohos engine contract
- Issue: none
- Previous status: accepted
- Previous severity: P3
- Fixed in: servo-quickjs 6ac4a17
- Shim change: `JS_DefineDebuggerObject` emulates SpiderMonkey's `Debugger` API instead of panicking from a `qjs_todo!` stub. The shim builds that emulation behind its `debugger` feature; the contract runner now builds the QuickJS target with `SERVO_QUICKJS_DEBUGGER=1` so the case exercises the real entry point.
- Regression: `run.sh run-spidermonkey-contract --case debugger.global_object && run.sh run-quickjs-contract --case debugger.global_object && run.sh compare-engine-results`
- Result: `1 compared, 0 mismatches, 0 unaccepted, 0 missing`; both engines record `{"ran":true}`
- Follow-up: none
