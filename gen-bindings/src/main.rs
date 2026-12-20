//! Regenerates `servo-quickjs/src/bindings.rs` and `servo-quickjs/src/static_wrappers.c`.
//! Run from the workspace root: `LIBCLANG_PATH=/usr/lib/llvm-18/lib cargo run -p gen-bindings`.

use bindgen::callbacks::{DeriveTrait, ImplementsTrait, ParseCallbacks};

/// The types of `servo-quickjs/src/lib.rs` that the header also declares: `Copy`, and `Default`
/// written by hand, as bindgen would derive them for the C types.
#[derive(Debug)]
struct RustValueTypes;

impl ParseCallbacks for RustValueTypes {
    fn blocklisted_type_implements_trait(
        &self,
        name: &str,
        derive_trait: DeriveTrait,
    ) -> Option<ImplementsTrait> {
        if name != "JSValue" {
            return None;
        }
        Some(match derive_trait {
            DeriveTrait::Copy => ImplementsTrait::Yes,
            DeriveTrait::Default => ImplementsTrait::Manually,
            _ => ImplementsTrait::No,
        })
    }
}

fn main() {
    let out = std::path::Path::new("servo-quickjs/src");
    bindgen::Builder::default()
        .header("servo-quickjs/quickjs/quickjs.h")
        // The debugger API stays declared; mozjs only calls it when QuickJS has it.
        .clang_arg("-DCONFIG_DEBUGGER")
        .allowlist_function("(__)?JS_.*|js_.*")
        .allowlist_type("JS.*")
        .allowlist_var("JS_.*")
        // Reference counting is inlined in Rust (servo-quickjs/src/lib.rs): an FFI call per count
        // change showed up in profiles of DOM access.
        .blocklist_function("JS_(Dup|Free)Value(RT)?|JS_(Dup|Free)Context")
        // `JSValue` is defined in servo-quickjs/src/lib.rs, in the representation the header
        // selects for the target, and so are the parts of the API that differ between them.
        .blocklist_type("JSValue|JSValueUnion")
        .blocklist_function("__JS_NewShortBigInt")
        .blocklist_var("JS_SHORT_BIG_INT_BITS|JS_NAN_BOX_TAG_SHIFT")
        .parse_callbacks(Box::new(RustValueTypes))
        // C debugging helpers, unused from Rust. `JS_DumpMemoryUsage` takes a `FILE *`, which
        // would copy the libc's private, version-specific `struct _IO_FILE` in here, and
        // `JSPrintValueOptions` is the only C bitfield. bindgen still emits the types of a
        // blocklisted struct's fields, so the libc's reserved `__*_t` typedefs go too (glibc 2.44
        // adds a `__uint64_t` field).
        .blocklist_function("JS_DumpMemoryUsage|JS_PrintValue.*")
        .blocklist_type("JSPrintValue.*|FILE|_IO_.*|__[a-z0-9_]+_t")
        .wrap_static_fns(true)
        .wrap_static_fns_path(out.join("static_wrappers"))
        .wrap_static_fns_suffix("__sys")
        .layout_tests(false)
        .size_t_is_usize(true)
        .prepend_enum_name(false)
        .derive_default(true)
        .generate()
        .expect("bindgen failed")
        .write_to_file(out.join("bindings.rs"))
        .expect("write failed");
    let wrappers = out.join("static_wrappers.c");
    let c = std::fs::read_to_string(&wrappers).unwrap();
    std::fs::write(
        &wrappers,
        c.replace("\"servo-quickjs/quickjs/quickjs.h\"", "\"quickjs.h\""),
    )
    .unwrap();
}
