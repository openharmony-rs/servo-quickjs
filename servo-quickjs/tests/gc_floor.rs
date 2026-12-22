//! A start-up phase that the embedder asks for (Q76): until the first collection, the first
//! `JS_MaybeRunGC` or a time limit, the heap's size triggers no cycle collection below a floor.
//! Afterwards the floor is at most 4 MiB, and the trigger is lowered when a collection or a hint
//! finds a smaller heap. `JS_MaybeRunGC` collects when the heap has grown by a quarter, and by at
//! least 1 MiB, since the last collection.

use std::ffi::{c_int, CString};
use std::mem::MaybeUninit;
use std::time::Duration;

use servo_quickjs::*;

const MIB: usize = 1 << 20;

unsafe fn eval(ctx: *mut JSContext, src: &str) {
    let src = CString::new(src).unwrap();
    unsafe {
        let v = JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"gc_floor.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
        assert_ne!(v.tag(), JS_TAG_EXCEPTION);
        JS_FreeValue(ctx, v);
    }
}

/// Makes about `mib` MiB of objects in reference cycles, unreachable once the loop ends.
unsafe fn cycles(ctx: *mut JSContext, mib: usize) {
    let n = mib * 5090;
    unsafe {
        eval(
            ctx,
            &format!(
                "for (let i = 0; i < {n}; i++) {{ const a = {{}}; const b = {{ a }}; a.b = b; }}"
            ),
        )
    }
}

/// Adds about `mib` MiB of live objects to the global `live`.
unsafe fn live(ctx: *mut JSContext, mib: f64) {
    let n = (mib * 4400.0) as usize;
    unsafe {
        eval(
            ctx,
            &format!(
                "globalThis.live ??= []; \
                 for (let i = 0; i < {n}; i++) live.push({{ i, next: null, data: [i, i + 1, i + 2] }});"
            ),
        )
    }
}

unsafe fn gc_number(rt: *mut JSRuntime) -> u32 {
    let mut n = 0;
    unsafe { JS_GetGCPass(rt, &mut n) };
    n
}

unsafe fn usage(rt: *mut JSRuntime) -> JSMemoryUsage {
    let mut usage = MaybeUninit::<JSMemoryUsage>::uninit();
    unsafe {
        JS_ComputeMemoryUsage(rt, usage.as_mut_ptr());
        usage.assume_init()
    }
}

unsafe fn heap(rt: *mut JSRuntime) -> usize {
    unsafe { usage(rt).malloc_size as usize }
}

unsafe fn obj_count(rt: *mut JSRuntime) -> i64 {
    unsafe { usage(rt).obj_count }
}

/// Runs `f` on a new runtime and context, with a start-up floor of `floor` bytes if not 0.
fn with_runtime(floor: usize, f: impl FnOnce(*mut JSRuntime, *mut JSContext)) {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        if floor != 0 {
            JS_SetGCThresholdFloor(rt, floor);
        }
        f(rt, ctx);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// Collections for `mib` MiB of cyclic garbage.
unsafe fn collections_for_cycles(rt: *mut JSRuntime, ctx: *mut JSContext, mib: usize) -> u32 {
    unsafe {
        let before = gc_number(rt);
        cycles(ctx, mib);
        gc_number(rt) - before
    }
}

#[test]
fn no_start_up_unless_asked_for() {
    with_runtime(0, |rt, ctx| unsafe {
        let objects = obj_count(rt);
        cycles(ctx, 8);
        assert!(gc_number(rt) >= 4, "{} collections", gc_number(rt));
        assert!(obj_count(rt) < objects + 80000);
    });
}

#[test]
fn no_collection_below_the_floor() {
    with_runtime(48 * MIB, |rt, ctx| unsafe {
        let objects = obj_count(rt);
        cycles(ctx, 8);
        assert_eq!(gc_number(rt), 0);
        assert!(obj_count(rt) >= objects + 80000);
        assert_ne!(JS_MaybeRunGC(rt), 0);
        assert_eq!(gc_number(rt), 1);
        assert!(obj_count(rt) < objects + 1000);
        // nothing grew since
        assert_eq!(JS_MaybeRunGC(rt), 0);
        assert_eq!(gc_number(rt), 1);
    });
}

#[test]
fn a_collection_once_the_heap_passes_the_floor() {
    with_runtime(16 * MIB, |rt, ctx| unsafe {
        for _ in 0..32 {
            if gc_number(rt) == 0 {
                assert!(heap(rt) <= 16 * MIB, "{} bytes and no collection", heap(rt));
            }
            cycles(ctx, 1);
        }
        assert!(gc_number(rt) > 0);
    });
}

#[test]
fn the_first_collection_ends_start_up() {
    with_runtime(48 * MIB, |rt, ctx| unsafe {
        assert_eq!(collections_for_cycles(rt, ctx, 32), 0);
        JS_RunGC(rt);
        assert!(collections_for_cycles(rt, ctx, 32) >= 4);
    });
}

#[test]
fn the_first_hint_ends_start_up() {
    with_runtime(48 * MIB, |rt, ctx| unsafe {
        // less than 1 MiB of heap: no collection, but start-up is over
        assert_eq!(JS_MaybeRunGC(rt), 0);
        assert_eq!(gc_number(rt), 0);
        assert!(collections_for_cycles(rt, ctx, 32) >= 4);
    });
}

#[test]
fn start_up_ends_after_the_time_limit() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        JS_SetGCStartupTimeLimit(rt, 0);
        JS_SetGCThresholdFloor(rt, 48 * MIB);
        assert!(collections_for_cycles(rt, ctx, 16) >= 2);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
    with_runtime(48 * MIB, |rt, ctx| unsafe {
        JS_SetGCStartupTimeLimit(rt, 500);
        assert_eq!(collections_for_cycles(rt, ctx, 4), 0);
        std::thread::sleep(Duration::from_millis(600));
        assert!(collections_for_cycles(rt, ctx, 16) >= 2);
    });
}

#[test]
fn the_floor_after_start_up_is_4_mib() {
    with_runtime(48 * MIB, |rt, ctx| unsafe {
        live(ctx, 0.5);
        assert_eq!(JS_MaybeRunGC(rt), 0);
        // With 0.5 MiB live, a collection at each 4 MiB of heap; without the floor, at each 1 MiB.
        let collections = collections_for_cycles(rt, ctx, 16);
        assert!((2..=8).contains(&collections), "{collections} collections");
    });
}

#[test]
fn a_floor_below_4_mib_stays() {
    with_runtime(2 * MIB, |rt, ctx| unsafe {
        assert_eq!(JS_MaybeRunGC(rt), 0);
        // A collection at each 2 MiB of heap, where a 4 MiB floor would collect half as often.
        let collections = collections_for_cycles(rt, ctx, 16);
        assert!(collections >= 7, "{collections} collections");
    });
}

#[test]
fn collections_without_a_floor() {
    with_runtime(48 * MIB, |rt, ctx| unsafe {
        JS_SetGCThresholdFloor(rt, 0);
        let objects = obj_count(rt);
        cycles(ctx, 8);
        assert!(gc_number(rt) > 0);
        assert!(obj_count(rt) < objects + 80000);
    });
}

#[test]
fn a_hint_collects_after_growth_by_a_quarter() {
    with_runtime(0, |rt, ctx| unsafe {
        // No collection that the heap triggers, so that only the hints collect.
        JS_SetGCThreshold(rt, usize::MAX);
        live(ctx, 8.0);
        JS_RunGC(rt);
        live(ctx, 1.0);
        assert_eq!(JS_MaybeRunGC(rt), 0);
        live(ctx, 1.5);
        assert_ne!(JS_MaybeRunGC(rt), 0);
    });
}

#[test]
fn after_a_hint_that_collects_the_next_collection_when_the_heap_has_doubled() {
    with_runtime(48 * MIB, |rt, ctx| unsafe {
        live(ctx, 8.0);
        JS_RunGC(rt);
        live(ctx, 4.0);
        assert_ne!(JS_MaybeRunGC(rt), 0);
        let after_hint = heap(rt);
        let before = gc_number(rt);
        let mut chunk_start = 0;
        for _ in 0..40 {
            if gc_number(rt) != before {
                break;
            }
            chunk_start = heap(rt);
            cycles(ctx, 1);
        }
        assert!(gc_number(rt) > before);
        assert!(
            chunk_start + 3 * MIB / 2 >= 2 * after_hint,
            "a collection in the 1 MiB from {chunk_start} bytes, {after_hint} after the hint"
        );
    });
}

#[test]
fn a_hint_lowers_the_trigger_after_live_data_was_dropped() {
    with_runtime(0, |rt, ctx| unsafe {
        live(ctx, 16.0);
        JS_RunGC(rt);
        eval(ctx, "live = null;");
        assert_eq!(JS_MaybeRunGC(rt), 0);
        assert!(collections_for_cycles(rt, ctx, 16) >= 4);
    });
}

#[test]
fn a_collection_lowers_the_trigger() {
    with_runtime(0, |rt, ctx| unsafe {
        live(ctx, 16.0);
        cycles(ctx, 4);
        eval(ctx, "live = null;");
        JS_RunGC(rt);
        assert!(collections_for_cycles(rt, ctx, 16) >= 4);
    });
}

#[test]
fn a_lower_floor_applies_at_once() {
    with_runtime(48 * MIB, |rt, ctx| unsafe {
        assert_eq!(collections_for_cycles(rt, ctx, 16), 0);
        JS_SetGCThresholdFloor(rt, 4 * MIB);
        // The trigger follows from the heap after the last collection, not from the garbage.
        assert!(collections_for_cycles(rt, ctx, 1) >= 1);
    });
}

#[test]
fn the_floor_is_at_most_half_of_the_memory_limit() {
    // The limit set before the floor, right after it, and after 20 MiB of garbage in start-up,
    // when the next point where start-up checks the heap is above the limit.
    for (limit_first, garbage_mib) in [(true, 0), (false, 0), (false, 20)] {
        unsafe {
            let rt = JS_NewRuntime();
            let ctx = JS_NewContext(rt);
            if limit_first {
                JS_SetMemoryLimit(rt, 24 * MIB);
            }
            JS_SetGCThresholdFloor(rt, 48 * MIB);
            cycles(ctx, garbage_mib);
            if !limit_first {
                JS_SetMemoryLimit(rt, 24 * MIB);
            }
            live(ctx, 1.0);
            // `eval` asserts that no allocation failed.
            assert!(collections_for_cycles(rt, ctx, 64) > 0);
            JS_FreeContext(ctx);
            JS_FreeRuntime(rt);
        }
    }
}

#[test]
fn the_end_of_start_up_keeps_the_embedders_threshold() {
    with_runtime(48 * MIB, |rt, ctx| unsafe {
        JS_SetGCThreshold(rt, usize::MAX);
        JS_RunGC(rt);
        assert_eq!(collections_for_cycles(rt, ctx, 20), 0);
        assert_eq!(JS_MaybeRunGC(rt), 1);
        assert_eq!(collections_for_cycles(rt, ctx, 20), 0);
    });
}

#[test]
fn the_embedders_threshold_gives_way_once_the_heap_reaches_it() {
    with_runtime(0, |rt, ctx| unsafe {
        JS_SetGCThreshold(rt, 8 * MIB);
        live(ctx, 16.0);
        eval(ctx, "live = null;");
        JS_RunGC(rt);
        assert!(collections_for_cycles(rt, ctx, 16) >= 4);
    });
}
