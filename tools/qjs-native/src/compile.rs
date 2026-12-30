//! One bytecode function to one C function.
//!
//! The generated function runs on the interpreter's frame (`JSNativeState`). An abstract
//! interpretation of the bytecode keeps the operand stack and the variables no closure
//! captures in C variables, unboxed where their type is known or, guided by the profile,
//! assumed and guarded. A guard that fails writes the frame as the interpreter expects it
//! before the instruction and returns: the interpreter goes on from there. Instructions
//! with no special case run the interpreter's own code for them (`nat_g_<op>`, whose body
//! is the engine's `quickjs-native-op.h`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

use crate::model::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ty {
    pub k: u16,
    /// For objects, their class if it is known, else 0.
    pub cls: u16,
}

impl Ty {
    const ANY: Ty = Ty { k: K_ANY, cls: 0 };
    const INT: Ty = Ty { k: K_INT, cls: 0 };
    const DBL: Ty = Ty { k: K_NUM, cls: 0 };
    const BOOL: Ty = Ty { k: K_BOOL, cls: 0 };
    const NONE: Ty = Ty { k: 0, cls: 0 };

    fn of(k: u16) -> Ty {
        Ty { k, cls: 0 }
    }
    fn join(self, o: Ty) -> Ty {
        if self.k == 0 {
            return o;
        }
        if o.k == 0 {
            return self;
        }
        let cls = if self.k & K_OBJ != 0 && o.k & K_OBJ != 0 {
            if self.cls == o.cls {
                self.cls
            } else {
                0
            }
        } else if self.k & K_OBJ != 0 {
            self.cls
        } else {
            o.cls
        };
        Ty {
            k: self.k | o.k,
            cls,
        }
    }
    fn repr(self) -> Repr {
        if self.k == K_INT {
            Repr::Int
        } else if self.k != 0 && self.k & !K_NUM == 0 {
            Repr::Dbl
        } else if self.k == K_BOOL {
            Repr::Bool
        } else {
            Repr::Val
        }
    }
    fn plain(self) -> bool {
        self.k & !K_PLAIN == 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Repr {
    Int,
    Dbl,
    Bool,
    Val,
}

/// Where a borrowed value is owned.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Src {
    Local(usize),
    Arg(usize),
    /// Somewhere that code run by another instruction may change: valid until a flush.
    Volatile,
}

#[derive(Clone, Debug)]
enum Loc {
    /// In its slot of the interpreter's stack, boxed and owned.
    Mem,
    Int(String),
    Dbl(String),
    Bool(String),
    Val {
        e: String,
        src: Option<Src>,
    },
}

#[derive(Clone, Debug)]
struct Ent {
    ty: Ty,
    loc: Loc,
    /// The value is this builtin C function (checked when the entry was made).
    builtin: Option<&'static str>,
}

impl Ent {
    fn int(e: String) -> Ent {
        Ent {
            ty: Ty::INT,
            loc: Loc::Int(e),
            builtin: None,
        }
    }
    fn dbl(e: String) -> Ent {
        Ent {
            ty: Ty::DBL,
            loc: Loc::Dbl(e),
            builtin: None,
        }
    }
    fn boolean(e: String) -> Ent {
        Ent {
            ty: Ty::BOOL,
            loc: Loc::Bool(e),
            builtin: None,
        }
    }
    fn mem(ty: Ty) -> Ent {
        Ent {
            ty,
            loc: Loc::Mem,
            builtin: None,
        }
    }
    fn owned(e: String, ty: Ty) -> Ent {
        Ent {
            ty,
            loc: Loc::Val { e, src: None },
            builtin: None,
        }
    }
    fn borrowed(e: String, ty: Ty, src: Src) -> Ent {
        Ent {
            ty,
            loc: Loc::Val { e, src: Some(src) },
            builtin: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LState {
    /// Still the `undefined` it has when the function starts.
    Unassigned,
    /// In its temporal dead zone.
    Tdz,
    Assigned,
    Mixed,
}

impl LState {
    fn join(self, o: LState) -> LState {
        if self == o {
            self
        } else {
            LState::Mixed
        }
    }
}

#[derive(Clone, Debug)]
struct State {
    stack: Vec<Ent>,
    ls: Vec<LState>,
}

#[derive(Clone, Debug, PartialEq)]
struct BlockIn {
    stack: Vec<Ty>,
    ls: Vec<LState>,
}

enum Num {
    I(String),
    D(String),
}

#[derive(Default)]
pub struct Stats {
    /// Executed instructions that work on unboxed numbers or typed array elements: what
    /// native code is much faster at than the interpreter.
    pub numeric: u64,
    pub spec: u64,
    pub generic: u64,
    pub bail: u64,
    pub generic_by_op: BTreeMap<String, u64>,
    pub bail_by_op: BTreeMap<String, u64>,
}

pub struct Output {
    pub code: String,
    pub stats: Stats,
    /// The property caches the code uses.
    pub ic_count: usize,
    /// The opcodes of the bytecode, in the function's opcode table.
    pub ops_used: BTreeSet<usize>,
}

struct TaInfo {
    ctype: &'static str,
    /// What reading an element gives: 'i' int32, 'u' uint32, 'f' float, 'd' double.
    kind: char,
    clamped: bool,
}

struct Cx<'a> {
    /// The opcodes of the profile the function is from.
    ops: &'a [OpInfo],
    f: &'a Func,
    insns: Vec<Insn>,
    idx_of: HashMap<usize, usize>,
    leaders: BTreeSet<usize>,
    block_in: BTreeMap<usize, BlockIn>,
    work: BTreeSet<usize>,
    /// Per variable: kept in a C variable (no closure captures it).
    lreg: Vec<bool>,
    lty: Vec<Ty>,
    lforce: Vec<bool>,
    areg: Vec<bool>,
    aty: Vec<Ty>,
    restart: bool,
    emitting: bool,
    out: String,
    cold: String,
    decls: Vec<(String, String)>,
    ntmp: usize,
    nlabel: usize,
    st: State,
    pre: State,
    cur: usize,
    deopt_label: Option<String>,
    dead: bool,
    used_generic: &'a mut BTreeSet<String>,
    /// `compile`'s `generic`.
    generic: &'a [String],
    stats: Stats,
    name: String,
    err: Option<String>,
    planned_exit: bool,
    /// Where the interpreter may hand a running frame over: the loops it jumps back to, and
    /// those it gives back after a poll (`poll`).
    loop_heads: BTreeSet<usize>,
    /* the number of property caches given out so far; the runtime allocates the function's
    caches when it gets this code, and the code numbers them from 0 */
    nic: usize,
}

/// Builtin C functions that calls do in place: (name in the profile, cproto, C function,
/// magic, number of arguments).
const INTRINSICS: &[(&str, &str, &str, i32, usize)] = &[
    ("Math.floor", "JS_CFUNC_f_f", "floor", 0, 1),
    ("Math.ceil", "JS_CFUNC_f_f", "ceil", 0, 1),
    ("Math.trunc", "JS_CFUNC_f_f", "trunc", 0, 1),
    ("Math.round", "JS_CFUNC_f_f", "js_math_round", 0, 1),
    ("Math.sqrt", "JS_CFUNC_f_f", "sqrt", 0, 1),
    ("Math.abs", "JS_CFUNC_f_f", "fabs", 0, 1),
    ("Math.fround", "JS_CFUNC_f_f", "js_math_fround", 0, 1),
    ("Math.sin", "JS_CFUNC_f_f", "sin", 0, 1),
    ("Math.cos", "JS_CFUNC_f_f", "cos", 0, 1),
    ("Math.tan", "JS_CFUNC_f_f", "tan", 0, 1),
    ("Math.atan", "JS_CFUNC_f_f", "atan", 0, 1),
    ("Math.exp", "JS_CFUNC_f_f", "exp", 0, 1),
    ("Math.log", "JS_CFUNC_f_f", "log", 0, 1),
    ("Math.atan2", "JS_CFUNC_f_f_f", "atan2", 0, 2),
    ("Math.pow", "JS_CFUNC_f_f_f", "js_pow", 0, 2),
    (
        "Math.min",
        "JS_CFUNC_generic_magic",
        "js_math_min_max",
        0,
        2,
    ),
    (
        "Math.max",
        "JS_CFUNC_generic_magic",
        "js_math_min_max",
        1,
        2,
    ),
    ("Math.imul", "JS_CFUNC_generic", "js_math_imul", 0, 2),
];

/// The C functions of `INTRINSICS` whose results IEEE 754 defines exactly (or that compute with
/// exact operations), which code calls directly: a compiler that computes such a call with
/// constant arguments gets what the call gets. The others it calls as `nat_opaque_<function>`
/// (quickjs-native-rt.h), which a compiler cannot compute: it would round otherwise than the
/// library that the interpreter calls.
const EXACT_CFUNCS: &[&str] = &[
    "floor",
    "ceil",
    "trunc",
    "sqrt",
    "fabs",
    "js_math_round",
    "js_math_fround",
];

/// Generic opcodes that run no script or host code, after which what is cached of objects holds
/// (not `special_object`: its `import.meta` calls the host's hook).
const PURE_GENERIC: &[&str] = &[
    "push_this",
    "object",
    "push_atom_value",
    "push_empty_string",
    "fclosure",
    "fclosure8",
    "push_const",
    "push_const8",
    "nip1",
    "rot4l",
    "rot5l",
    "swap2",
    "perm5",
    "insert4",
    "dup3",
    "set_name",
    "typeof",
    "is_undefined",
    "is_null",
    "is_undefined_or_null",
    "typeof_is_undefined",
    "typeof_is_function",
    "rest",
    "close_loc",
    "get_var_ref",
    "get_var_ref0",
    "get_var_ref1",
    "get_var_ref2",
    "get_var_ref3",
    "get_var_ref_check",
    "put_var_ref_check_init",
    "put_var_ref",
    "put_var_ref0",
    "put_var_ref1",
    "put_var_ref2",
    "put_var_ref3",
    "set_var_ref",
    "set_var_ref0",
    "set_var_ref1",
    "set_var_ref2",
    "set_var_ref3",
    "put_var_ref_check",
    "nop",
    "throw_error",
    "strict_eq",
    "strict_neq",
    "lnot",
    "private_symbol",
    "catch",
    "nip_catch",
];

/// Opcodes that `step` has a special case for: when it does not apply, they are generic
/// (`GENERIC_OPS`), but for jumps and returns, which it always handles.
const SPECIAL_OPS: &[&str] = &[
    "push_i32",
    "push_i8",
    "push_i16",
    "push_minus1",
    "push_0",
    "push_1",
    "push_2",
    "push_3",
    "push_4",
    "push_5",
    "push_6",
    "push_7",
    "push_const",
    "push_const8",
    "undefined",
    "null",
    "push_true",
    "push_false",
    "drop",
    "dup",
    "dup1",
    "dup2",
    "swap",
    "nip",
    "insert2",
    "insert3",
    "perm3",
    "perm4",
    "rot3l",
    "rot3r",
    "get_loc",
    "get_loc8",
    "get_loc0",
    "get_loc1",
    "get_loc2",
    "get_loc3",
    "get_loc_check",
    "put_loc",
    "put_loc8",
    "put_loc0",
    "put_loc1",
    "put_loc2",
    "put_loc3",
    "set_loc",
    "set_loc8",
    "set_loc0",
    "set_loc1",
    "set_loc2",
    "set_loc3",
    "put_loc_check",
    "put_loc_check_init",
    "set_loc_uninitialized",
    "inc_loc",
    "dec_loc",
    "add_loc",
    "get_arg",
    "get_arg0",
    "get_arg1",
    "get_arg2",
    "get_arg3",
    "goto",
    "goto8",
    "goto16",
    "if_false",
    "if_false8",
    "if_true",
    "if_true8",
    "return",
    "return_undef",
    "add",
    "sub",
    "mul",
    "div",
    "mod",
    "and",
    "or",
    "xor",
    "shl",
    "sar",
    "shr",
    "lt",
    "lte",
    "gt",
    "gte",
    "eq",
    "neq",
    "strict_eq",
    "strict_neq",
    "neg",
    "plus",
    "not",
    "lnot",
    "inc",
    "dec",
    "post_inc",
    "post_dec",
    "get_array_el",
    "get_array_el2",
    "get_array_el3",
    "put_array_el",
    "get_length",
    "get_field",
    "get_field2",
    "put_field",
    "get_var",
    "get_var_ref",
    "get_var_ref0",
    "get_var_ref1",
    "get_var_ref2",
    "get_var_ref3",
    "get_var_ref_check",
    "call",
    "call0",
    "call1",
    "call2",
    "call3",
    "call_method",
    "call_method_char_code_at",
];

/// The size, the values popped and pushed and the format that `step`'s code for an opcode of
/// `SPECIAL_OPS` was written for (`quickjs-opcode.h`).
fn special_shape(name: &str) -> Option<(usize, i32, i32, &'static str)> {
    Some(match name {
        "push_i32" => (5, 0, 1, "i32"),
        "push_i8" => (2, 0, 1, "i8"),
        "push_i16" => (3, 0, 1, "i16"),
        "push_minus1" | "push_0" | "push_1" | "push_2" | "push_3" | "push_4" | "push_5"
        | "push_6" | "push_7" => (1, 0, 1, "none_int"),
        "push_const" => (5, 0, 1, "const"),
        "push_const8" => (2, 0, 1, "const8"),
        "undefined" | "null" | "push_true" | "push_false" => (1, 0, 1, "none"),
        "drop" => (1, 1, 0, "none"),
        "dup" | "post_inc" | "post_dec" => (1, 1, 2, "none"),
        "dup1" | "insert2" | "get_array_el3" => (1, 2, 3, "none"),
        "dup2" => (1, 2, 4, "none"),
        "swap" | "get_array_el2" => (1, 2, 2, "none"),
        "insert3" => (1, 3, 4, "none"),
        "perm3" | "rot3l" | "rot3r" => (1, 3, 3, "none"),
        "perm4" => (1, 4, 4, "none"),
        "get_loc" | "get_loc_check" => (3, 0, 1, "loc"),
        "get_loc8" => (2, 0, 1, "loc8"),
        "get_loc0" | "get_loc1" | "get_loc2" | "get_loc3" => (1, 0, 1, "none_loc"),
        "put_loc" | "put_loc_check" | "put_loc_check_init" => (3, 1, 0, "loc"),
        "put_loc8" => (2, 1, 0, "loc8"),
        "put_loc0" | "put_loc1" | "put_loc2" | "put_loc3" => (1, 1, 0, "none_loc"),
        "set_loc" => (3, 1, 1, "loc"),
        "set_loc8" => (2, 1, 1, "loc8"),
        "set_loc0" | "set_loc1" | "set_loc2" | "set_loc3" => (1, 1, 1, "none_loc"),
        "set_loc_uninitialized" => (3, 0, 0, "loc"),
        "inc_loc" | "dec_loc" => (2, 0, 0, "loc8"),
        "add_loc" => (2, 1, 0, "loc8"),
        "get_arg" => (3, 0, 1, "arg"),
        "get_arg0" | "get_arg1" | "get_arg2" | "get_arg3" => (1, 0, 1, "none_arg"),
        "goto" => (5, 0, 0, "label"),
        "goto8" => (2, 0, 0, "label8"),
        "goto16" => (3, 0, 0, "label16"),
        "if_false" | "if_true" => (5, 1, 0, "label"),
        "if_false8" | "if_true8" => (2, 1, 0, "label8"),
        "return" => (1, 1, 0, "none"),
        "return_undef" => (1, 0, 0, "none"),
        "nip" | "add" | "sub" | "mul" | "div" | "mod" | "and" | "or" | "xor" | "shl" | "sar"
        | "shr" | "lt" | "lte" | "gt" | "gte" | "eq" | "neq" | "strict_eq" | "strict_neq"
        | "get_array_el" => (1, 2, 1, "none"),
        "neg" | "plus" | "not" | "lnot" | "inc" | "dec" | "get_length" => (1, 1, 1, "none"),
        "put_array_el" => (1, 3, 0, "none"),
        "get_field" => (5, 1, 1, "atom"),
        "get_field2" => (5, 1, 2, "atom"),
        "put_field" => (5, 2, 0, "atom"),
        "get_var" | "get_var_ref" | "get_var_ref_check" => (3, 0, 1, "var_ref"),
        "get_var_ref0" | "get_var_ref1" | "get_var_ref2" | "get_var_ref3" => {
            (1, 0, 1, "none_var_ref")
        }
        "call" => (3, 1, 1, "npop"),
        "call0" | "call1" | "call2" | "call3" => (1, 1, 1, "npopx"),
        "call_method" | "call_method_char_code_at" => (3, 2, 1, "npop"),
        _ => return None,
    })
}

/// Opcodes that run the interpreter's own code for them (`generic`): instructions that go on
/// with the next one, whose labels are data (`catch`), and that pop and push what their entry
/// of the opcode table says (with the count of a call's operand), or that return or throw.
const GENERIC_OPS: &[&str] = &[
    "push_atom_value",
    "private_symbol",
    "push_this",
    "object",
    "special_object",
    "rest",
    "nip1",
    "dup3",
    "insert4",
    "perm5",
    "swap2",
    "rot4l",
    "rot5l",
    "call_constructor",
    "tail_call",
    "tail_call_method",
    "array_from",
    "apply",
    "check_ctor_return",
    "check_ctor",
    "init_ctor",
    "check_brand",
    "add_brand",
    "throw",
    "throw_error",
    "regexp",
    "get_super",
    "get_var_undef",
    "put_var",
    "put_var_init",
    "get_ref_value",
    "put_ref_value",
    "get_private_field",
    "put_private_field",
    "define_private_field",
    "get_super_value",
    "put_super_value",
    "define_field",
    "set_name",
    "set_name_computed",
    "set_proto",
    "set_home_object",
    "define_array_el",
    "append",
    "copy_data_properties",
    "define_method",
    "define_method_computed",
    "define_class",
    "define_class_computed",
    "put_arg",
    "set_arg",
    "put_arg0",
    "put_arg1",
    "put_arg2",
    "put_arg3",
    "set_arg0",
    "set_arg1",
    "set_arg2",
    "set_arg3",
    "put_var_ref",
    "set_var_ref",
    "put_var_ref0",
    "put_var_ref1",
    "put_var_ref2",
    "put_var_ref3",
    "set_var_ref0",
    "set_var_ref1",
    "set_var_ref2",
    "set_var_ref3",
    "set_loc_check",
    "get_loc_checkthis",
    "put_var_ref_check",
    "put_var_ref_check_init",
    "close_loc",
    "catch",
    "to_object",
    "to_propkey",
    "make_loc_ref",
    "make_arg_ref",
    "make_var_ref_ref",
    "make_var_ref",
    "for_in_start",
    "for_of_start",
    "for_in_next",
    "for_of_next",
    "iterator_get_value_done",
    "iterator_close",
    "iterator_next",
    "iterator_call",
    "typeof",
    "delete",
    "delete_var",
    "pow",
    "instanceof",
    "in",
    "is_undefined_or_null",
    "private_in",
    "push_bigint_i32",
    "nop",
    "push_empty_string",
    "fclosure",
    "fclosure8",
    "is_undefined",
    "is_null",
    "typeof_is_undefined",
    "typeof_is_function",
    "dup_strict_eq_i32",
    "dup_strict_eq_atom",
];

/// Instructions that are not run natively: the interpreter takes over.
const BAIL_OPS: &[&str] = &[
    "gosub",
    "ret",
    "with_get_var",
    "with_put_var",
    "with_delete_var",
    "with_make_ref",
    "with_get_ref",
    "eval",
    "apply_eval",
    "await",
    "yield",
    "yield_star",
    "async_yield_star",
    "initial_yield",
    "return_async",
    "breakpoint",
    "invalid",
    "import",
    "for_await_of_start",
    "for_await_of_next",
    "iterator_check_object",
    // pops down to the catch offset: how many values is not in the instruction
    "nip_catch",
];

/// The first instruction of a function that a native kernel (patch Q86) was matched to: such a
/// function gets no code, so that the kernel runs it while the kernels are on, and the
/// interpreter while they are off.
const KERNEL_OPS: &[&str] = &["native_kernel"];

/// Where a function that is not a plain one stops and is later run on by the interpreter:
/// what follows is entered at its loops.
const SUSPEND_OPS: &[&str] = &[
    "await",
    "yield",
    "yield_star",
    "async_yield_star",
    "initial_yield",
];

/// What ends a function: for one that is not a plain one, the interpreter's business.
const RETURN_OPS: &[&str] = &["return", "return_undef", "tail_call", "tail_call_method"];

/// What never goes on to the next instruction: the last instruction of a function is one of
/// these.
const NO_FALL_THROUGH: &[&str] = &[
    "goto",
    "goto8",
    "goto16",
    "return",
    "return_undef",
    "return_async",
    "tail_call",
    "tail_call_method",
    "throw",
    "throw_error",
    "ret",
];

/// The largest stack a function gets code for: the analysis keeps a stack per block, and the
/// code has variables per slot.
const MAX_STACK_SIZE: usize = 1024;

fn handled(name: &str) -> bool {
    SPECIAL_OPS.contains(&name)
        || GENERIC_OPS.contains(&name)
        || BAIL_OPS.contains(&name)
        || KERNEL_OPS.contains(&name)
}

/// Text of the profile (names of functions, files, variables and atoms) as it may go into a
/// comment or a string literal of the generated code: printable ASCII but what could end
/// either (`*`, `/`, `"`, a backslash or a line splice, `?` of trigraphs), the rest `_`.
pub fn c_text(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '*' | '/' | '"' | '\\' | '?' => '_',
            ' '..='~' => c,
            _ => '_',
        })
        .collect()
}

/// The opcodes of the table that the translator does not handle, or an error if the table
/// lacks one it does (but `breakpoint`, which only builds with the debugger have) or has one
/// that `step` handles itself with another shape than `special_shape`: the translator is then
/// not that of the engine. With this checked, the stack never has fewer values than the code
/// for an instruction takes.
pub fn check_ops(t: &OpTable) -> Result<Vec<&str>, String> {
    let missing: Vec<&str> = [SPECIAL_OPS, GENERIC_OPS, BAIL_OPS, KERNEL_OPS]
        .concat()
        .into_iter()
        .filter(|&n| n != "breakpoint" && !t.ops.iter().any(|o| o.name == n))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "the profile's engine has no opcodes {}, which the translator handles",
            missing.join(", ")
        ));
    }
    for o in &t.ops {
        if let Some((size, n_pop, n_push, fmt)) = special_shape(&o.name) {
            if (o.size, o.n_pop, o.n_push, o.fmt.as_str()) != (size, n_pop, n_push, fmt) {
                return Err(format!(
                    "opcode {} is of size {}, pops {}, pushes {}, format {}; the translator was written for {size}, {n_pop}, {n_push}, {fmt}",
                    o.name, o.size, o.n_pop, o.n_push, o.fmt
                ));
            }
        }
    }
    Ok(t.ops
        .iter()
        .map(|o| o.name.as_str())
        .filter(|n| !handled(n))
        .collect())
}

/// What is wrong with the opcodes of `--generic`, if anything: each is `all` or an opcode of the
/// table that is no jump, which native code always makes itself (it polls for interrupts there).
pub fn check_generic(t: &OpTable, generic: &[String]) -> Result<(), String> {
    for name in generic.iter().filter(|n| *n != "all") {
        if !t.ops.iter().any(|o| o.name == *name) {
            return Err(format!("--generic {name}: not an opcode of the profile"));
        }
        if name.starts_with("if_") || name.starts_with("goto") {
            return Err(format!(
                "--generic {name}: a jump is not left to the interpreter's code"
            ));
        }
    }
    Ok(())
}

/// The kinds `k` (`K_x`) by the engine's names.
fn kinds_c(k: u16) -> String {
    let names: Vec<&str> = KIND_NAMES
        .iter()
        .filter(|(bit, _)| k & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    if names.is_empty() {
        "0".into()
    } else {
        names.join(" | ")
    }
}

/// The condition that the boxed value `v` of the frame is of the kinds `k` and, if an
/// object, of the class `cls` (0: any), for an entry at a loop.
fn enter_is(v: &str, k: u16, cls: u16) -> String {
    match (cls, class_c_name(cls)) {
        (0, _) => format!("nat_enter_is({v}, {}, 0)", kinds_c(k)),
        (_, Some(c)) => format!("nat_enter_is({v}, {}, {c})", kinds_c(k)),
        (_, None) => "0".into(),
    }
}

impl<'a> Cx<'a> {
    fn opname(&self, i: &Insn) -> &'a str {
        &self.ops[i.op].name
    }

    fn prof(&self, pos: usize) -> Prof {
        self.f.prof.get(&pos).copied().unwrap_or_default()
    }

    fn count(&self, pos: usize) -> u64 {
        self.prof(pos).count
    }

    /// What the profile saw the instruction at `pos` push (read by the next instruction).
    fn result_prof(&self, insn: &Insn) -> (u16, u16) {
        let p = self.prof(insn.pos + insn.size);
        if p.count == 0 {
            (0, 0)
        } else {
            (p.mask[0], p.cls[0])
        }
    }

    fn ta_info(&self, cls: u16) -> Option<TaInfo> {
        let t = |ctype, kind, clamped| {
            Some(TaInfo {
                ctype,
                kind,
                clamped,
            })
        };
        match CLASSES.get((cls as usize).wrapping_sub(1))?.0 {
            // may_alias types of quickjs-native-rt.h
            "uint8" => t("nat_uint8", 'i', false),
            "uint8c" => t("nat_uint8", 'i', true),
            "int8" => t("nat_int8", 'i', false),
            "int16" => t("nat_int16", 'i', false),
            "uint16" => t("nat_uint16", 'i', false),
            "int32" => t("nat_int32", 'i', false),
            "uint32" => t("nat_uint32", 'u', false),
            "float32" => t("nat_float32", 'f', false),
            "float64" => t("nat_float64", 'd', false),
            _ => None,
        }
    }

    fn is_array_cls(&self, cls: u16) -> bool {
        cls == class("array")
    }

    // ---- emission helpers ----

    fn emit(&mut self, s: &str) {
        if self.emitting {
            self.out.push_str("    ");
            self.out.push_str(s);
            self.out.push('\n');
        }
    }

    fn tmp(&mut self, ctype: &str) -> String {
        if !self.emitting {
            return String::new();
        }
        self.ntmp += 1;
        let name = format!("t{}", self.ntmp);
        self.decls.push((ctype.to_string(), name.clone()));
        name
    }

    fn label(&mut self, prefix: &str) -> String {
        self.nlabel += 1;
        format!("{}{}", prefix, self.nlabel)
    }

    fn local_repr(&self, n: usize) -> Repr {
        if self.lforce[n] || self.lty[n].k == 0 {
            Repr::Val
        } else {
            self.lty[n].repr()
        }
    }

    fn local_ta(&self, n: usize) -> Option<TaInfo> {
        if self.lreg[n] && !self.lforce[n] && self.lty[n].k == K_OBJ {
            self.ta_info(self.lty[n].cls)
        } else {
            None
        }
    }

    fn local_str(&self, n: usize) -> bool {
        self.lreg[n] && !self.lforce[n] && self.lty[n].k != 0 && self.lty[n].k & !K_STR == 0
    }

    fn arg_ta(&self, n: usize) -> Option<TaInfo> {
        if self.areg[n] && self.aty[n].k == K_OBJ {
            self.ta_info(self.aty[n].cls)
        } else {
            None
        }
    }

    fn arg_str(&self, n: usize) -> bool {
        self.areg[n] && self.aty[n].k != 0 && self.aty[n].k & !K_STR == 0
    }

    /// The C expression of the owned boxed value of an entry, for the interpreter's stack.
    fn boxed(&self, e: &Ent, depth: usize) -> String {
        match &e.loc {
            Loc::Mem => format!("stack_buf[{depth}]"),
            Loc::Int(x) => format!("JS_MKVAL(JS_TAG_INT, {x})"),
            Loc::Dbl(x) => format!("nat_new_number(ctx, {x})"),
            Loc::Bool(x) => format!("JS_MKVAL(JS_TAG_BOOL, {x})"),
            Loc::Val { e: x, src: None } => x.clone(),
            Loc::Val { e: x, src: Some(_) } => {
                if e.ty.plain() {
                    x.clone()
                } else {
                    format!("JS_DupValue(ctx, {x})")
                }
            }
        }
    }

    /// Code that writes `state` to the frame as the interpreter has it.
    fn materialize(&self, state: &State) -> String {
        let mut s = String::new();
        for (d, e) in state.stack.iter().enumerate() {
            if !matches!(e.loc, Loc::Mem) {
                let _ = write!(s, " stack_buf[{d}] = {};", self.boxed(e, d));
            }
        }
        s
    }

    /// Code that writes the unboxed variables back to the frame, once per function: every
    /// exit but a return runs it. A variable says itself whether it has a value (lset).
    fn unboxed_locals_back(&self) -> String {
        let mut s = String::new();
        for n in 0..self.f.var_count {
            if !self.lreg[n] {
                continue;
            }
            match self.local_repr(n) {
                Repr::Int => {
                    let _ = write!(
                        s,
                        " if (lset{n}) var_buf[{n}] = JS_MKVAL(JS_TAG_INT, li{n});"
                    );
                }
                Repr::Dbl => {
                    let _ = write!(
                        s,
                        " if (lset{n}) var_buf[{n}] = nat_new_number(ctx, ld{n});"
                    );
                }
                Repr::Bool => {
                    let _ = write!(
                        s,
                        " if (lset{n}) var_buf[{n}] = JS_MKVAL(JS_TAG_BOOL, li{n});"
                    );
                }
                Repr::Val => {}
            }
        }
        s
    }

    /// The label of the exit that hands the frame to the interpreter as it was before the
    /// current instruction.
    fn deopt(&mut self) -> String {
        if !self.emitting {
            return String::new();
        }
        if let Some(l) = &self.deopt_label {
            return l.clone();
        }
        let l = self.label("D");
        let pos = self.insns[self.cur].pos;
        let m = self.materialize(&self.pre);
        let depth = self.pre.stack.len();
        let exit = if self.planned_exit {
            "handover_exit"
        } else {
            "resume_exit"
        };
        let _ = writeln!(
            self.cold,
            "  {l}:{m} st->sp = stack_buf + {depth}; st->pc = bc + {}; goto {exit};",
            pos + 1
        );
        self.deopt_label = Some(l.clone());
        l
    }

    fn guard(&mut self, cond: &str) {
        let l = self.deopt();
        self.emit(&format!("if (unlikely(!({cond}))) goto {l};"));
    }

    /// The instruction is left to the interpreter; nothing after it in the block is reached.
    fn bail(&mut self) {
        let l = self.deopt();
        self.emit(&format!("goto {l};"));
        self.dead = true;
    }

    fn depth(&self) -> usize {
        self.st.stack.len()
    }

    fn pop(&mut self) -> Ent {
        self.st.stack.pop().expect("stack underflow")
    }

    fn push(&mut self, e: Ent) {
        self.st.stack.push(e);
    }

    /// Makes the entry at `depth` a value in a C variable if it is in memory.
    fn load(&mut self, depth: usize) {
        if matches!(self.st.stack[depth].loc, Loc::Mem) {
            let t = self.tmp("JSValue");
            self.emit(&format!("{t} = stack_buf[{depth}];"));
            self.st.stack[depth].loc = Loc::Val { e: t, src: None };
        }
    }

    fn load_top(&mut self, n: usize) {
        let d = self.depth();
        for i in d - n..d {
            self.load(i);
        }
    }

    /// Writes every entry to the interpreter's stack.
    fn flush(&mut self) {
        for d in 0..self.depth() {
            if !matches!(self.st.stack[d].loc, Loc::Mem) {
                let b = self.boxed(&self.st.stack[d], d);
                self.emit(&format!("stack_buf[{d}] = {b};"));
                self.st.stack[d].loc = Loc::Mem;
                self.st.stack[d].builtin = None;
            }
        }
    }

    fn free_ent(&mut self, e: &Ent, depth: usize) {
        if e.ty.plain() {
            return;
        }
        match &e.loc {
            Loc::Mem => self.emit(&format!("JS_FreeValue(ctx, stack_buf[{depth}]);")),
            Loc::Val { e: x, src: None } => self.emit(&format!("JS_FreeValue(ctx, {x});")),
            _ => {}
        }
    }

    /// The code `free_ent` emits, for an exit.
    fn free_code(&self, e: &Ent, depth: usize) -> String {
        if e.ty.plain() {
            return String::new();
        }
        match &e.loc {
            Loc::Mem => format!(" JS_FreeValue(ctx, stack_buf[{depth}]);"),
            Loc::Val { e: x, src: None } => format!(" JS_FreeValue(ctx, {x});"),
            _ => String::new(),
        }
    }

    /// The type to assume of the value an instruction pushes when the profile saw only
    /// values without a reference count there: the fast path can then leave the count of
    /// what it reads alone.
    fn plain_result_ty(&self, insn: &Insn) -> Option<Ty> {
        let (k, _) = self.result_prof(insn);
        if k == 0 {
            None
        } else if k == K_INT {
            Some(Ty::INT)
        } else if k & !K_NUM == 0 {
            Some(Ty::DBL)
        } else if k == K_BOOL {
            Some(Ty::BOOL)
        } else {
            None
        }
    }

    /// The label of an exit that hands the frame to the interpreter as `post`, the state
    /// after the current instruction; `first` runs before the frame is written.
    fn after_label(&mut self, post: &State, insn: &Insn, first: &str) -> String {
        if !self.emitting {
            return String::new();
        }
        let l = self.label("A");
        let m = self.materialize(post);
        let depth = post.stack.len();
        let _ = writeln!(
            self.cold,
            "  {l}:{first}{m} st->sp = stack_buf + {depth}; st->pc = bc + {}; goto resume_exit;",
            insn.pos + insn.size + 1
        );
        l
    }

    /// A second entry for the same value.
    fn dup_ent(&mut self, depth: usize) -> Ent {
        self.load(depth);
        let e = self.st.stack[depth].clone();
        match &e.loc {
            Loc::Val { e: x, src: None } if !e.ty.plain() => {
                let t = self.tmp("JSValue");
                self.emit(&format!("{t} = JS_DupValue(ctx, {x});"));
                Ent {
                    ty: e.ty,
                    loc: Loc::Val { e: t, src: None },
                    builtin: e.builtin,
                }
            }
            _ => e,
        }
    }

    /// The entry as a number, guarding with the profile's word if its type is not known;
    /// `None` if it is not (known or assumed to be) a number.
    fn num_plan(&self, e: &Ent, prof_k: u16) -> Option<(char, bool)> {
        match e.loc {
            Loc::Int(_) => Some(('i', false)),
            Loc::Dbl(_) => Some(('d', false)),
            Loc::Bool(_) => None,
            Loc::Mem | Loc::Val { .. } => {
                if e.ty.k == K_INT {
                    Some(('i', false))
                } else if e.ty.k != 0 && e.ty.k & !K_NUM == 0 {
                    Some(('d', false))
                } else {
                    let p = e.ty.k & prof_k;
                    if p == K_INT {
                        Some(('i', true))
                    } else if p != 0 && p & !K_NUM == 0 {
                        Some(('d', true))
                    } else {
                        None
                    }
                }
            }
        }
    }

    /// Emits what `num_plan` decided for the entry at `depth` (not popped yet).
    fn num_get(&mut self, depth: usize, plan: (char, bool)) -> Num {
        self.load(depth);
        let e = self.st.stack[depth].clone();
        match (&e.loc, plan) {
            (Loc::Int(x), _) => Num::I(x.clone()),
            (Loc::Dbl(x), _) => Num::D(x.clone()),
            (Loc::Val { e: x, .. }, ('i', g)) => {
                if g {
                    self.guard(&format!("JS_VALUE_GET_TAG({x}) == JS_TAG_INT"));
                }
                let t = self.tmp("int32_t");
                self.emit(&format!("{t} = JS_VALUE_GET_INT({x});"));
                Num::I(t)
            }
            (Loc::Val { e: x, .. }, (_, g)) => {
                if g {
                    self.guard(&format!("nat_is_number({x})"));
                }
                let t = self.tmp("double");
                self.emit(&format!("{t} = nat_to_double({x});"));
                Num::D(t)
            }
            _ => unreachable!(),
        }
    }

    fn as_dbl(n: &Num) -> String {
        match n {
            Num::I(x) => format!("(double){x}"),
            Num::D(x) => x.clone(),
        }
    }

    /// ToInt32 of a number.
    fn as_i32(&mut self, n: &Num) -> String {
        match n {
            Num::I(x) => x.clone(),
            Num::D(x) => {
                let t = self.tmp("int32_t");
                self.emit(&format!("{t} = nat_double_to_int32({x});"));
                t
            }
        }
    }

    // ---- narrowing with the profile ----

    /// The type a guard would give a boxed value of type `t` that the profile saw as
    /// (`pk`, `pcls`), if that is a type worth guarding for.
    fn narrow(&self, t: Ty, pk: u16, pcls: u16) -> Option<Ty> {
        let k = t.k & pk;
        if k == 0 || t.repr() != Repr::Val {
            return None;
        }
        let cand = if k == K_INT || k & !K_NUM == 0 || k == K_BOOL || k & !K_STR == 0 {
            Ty::of(k)
        } else if k == K_OBJ {
            let cls = if t.cls != 0 {
                t.cls
            } else if pcls != 0 && pcls != 0xffff {
                pcls
            } else {
                0
            };
            if self.ta_info(cls).is_none() && !self.is_array_cls(cls) {
                return None;
            }
            Ty { k, cls }
        } else {
            return None;
        };
        if cand == t {
            None
        } else {
            Some(cand)
        }
    }

    /// The condition that the boxed value `x` of type `from` is of type `to`.
    fn kind_cond(&self, x: &str, from: Ty, to: Ty) -> String {
        if to.k == K_INT {
            format!("JS_VALUE_GET_TAG({x}) == JS_TAG_INT")
        } else if to.k & !K_NUM == 0 {
            format!("nat_is_number({x})")
        } else if to.k == K_BOOL {
            format!("JS_VALUE_GET_TAG({x}) == JS_TAG_BOOL")
        } else if to.k & !K_STR == 0 {
            if to.k == K_STR8 && from.k & K_STR16 != 0 {
                format!("nat_is_string8({x})")
            } else if to.k == K_STR16 && from.k & K_STR8 != 0 {
                format!("nat_is_string16({x})")
            } else {
                format!("JS_VALUE_GET_TAG({x}) == JS_TAG_STRING")
            }
        } else if to.k == K_OBJ && to.cls != 0 && from.cls != to.cls {
            format!("nat_is_class({x}, {})", class_c_name(to.cls).unwrap_or("0"))
        } else {
            format!("JS_VALUE_GET_TAG({x}) == JS_TAG_OBJECT")
        }
    }

    // ---- variables ----

    fn read_local(&mut self, n: usize, check_tdz: bool) {
        let state = self.st.ls[n];
        match self.local_repr(n) {
            Repr::Val => {
                let lt = self.lty[n];
                let (k, cls) = match state {
                    LState::Assigned => (if lt.k == 0 { K_ANY } else { lt.k }, lt.cls),
                    LState::Unassigned => (K_UNDEF, 0),
                    LState::Tdz => (K_OTHER, 0),
                    LState::Mixed => (lt.k | K_UNDEF | K_OTHER, lt.cls),
                };
                if check_tdz && state != LState::Assigned && state != LState::Unassigned {
                    if state == LState::Tdz {
                        self.bail();
                        return;
                    }
                    self.guard(&format!("!JS_IsUninitialized(lv{n})"));
                }
                self.push(Ent::borrowed(
                    format!("lv{n}"),
                    Ty { k, cls },
                    Src::Local(n),
                ));
            }
            r => {
                // unassigned, its value is the one in the frame: the interpreter's business
                match state {
                    LState::Assigned => {}
                    LState::Mixed => self.guard(&format!("lset{n}")),
                    _ => {
                        self.bail();
                        return;
                    }
                }
                let e = match r {
                    Repr::Int => {
                        let t = self.tmp("int32_t");
                        self.emit(&format!("{t} = li{n};"));
                        Ent::int(t)
                    }
                    Repr::Dbl => {
                        let t = self.tmp("double");
                        self.emit(&format!("{t} = ld{n};"));
                        Ent::dbl(t)
                    }
                    _ => {
                        let t = self.tmp("int32_t");
                        self.emit(&format!("{t} = li{n};"));
                        Ent::boolean(t)
                    }
                };
                self.push(e);
            }
        }
    }

    /// Stores the top of the stack in variable `n`; `keep` leaves it on the stack.
    fn write_local(&mut self, n: usize, keep: bool) {
        let d = self.depth() - 1;
        let p = self.prof(self.insns[self.cur].pos);
        let et = self.st.stack[d].ty;
        let narrowed = self.narrow(et, p.mask[0], p.cls[0]);
        let contrib = narrowed.unwrap_or(et);
        let j = self.lty[n].join(contrib);
        if j != self.lty[n] {
            self.lty[n] = j;
            self.restart = true;
        }
        let repr = self.local_repr(n);
        self.load(d);
        if let (Some(to), Loc::Val { e: x, .. }) = (narrowed, self.st.stack[d].loc.clone()) {
            let c = self.kind_cond(&x, et, to);
            self.guard(&c);
        }
        self.unalias_local(n, d);
        let e = self.st.stack[d].clone();
        match repr {
            Repr::Int | Repr::Bool => {
                let v = match &e.loc {
                    Loc::Int(x) | Loc::Bool(x) => x.clone(),
                    Loc::Val { e: x, .. } => format!("JS_VALUE_GET_INT({x})"),
                    _ => "0".into(),
                };
                self.emit(&format!("li{n} = {v}; lset{n} = 1;"));
            }
            Repr::Dbl => {
                let v = match &e.loc {
                    Loc::Int(x) => format!("(double){x}"),
                    Loc::Dbl(x) => x.clone(),
                    Loc::Val { e: x, .. } => format!("nat_to_double({x})"),
                    _ => "0".into(),
                };
                self.emit(&format!("ld{n} = {v}; lset{n} = 1;"));
            }
            Repr::Val => {
                let v = if keep {
                    match &e.loc {
                        Loc::Val { e: x, .. } if !e.ty.plain() => format!("JS_DupValue(ctx, {x})"),
                        _ => self.boxed(
                            &Ent {
                                loc: e.loc.clone(),
                                ty: Ty::of(K_INT),
                                builtin: None,
                            },
                            d,
                        ),
                    }
                } else {
                    self.boxed(&e, d)
                };
                let old_plain = self.st.ls[n] == LState::Unassigned
                    || self.st.ls[n] == LState::Tdz
                    || (self.lty[n].plain() && self.lty[n].k != 0);
                if old_plain {
                    self.emit(&format!("lv{n} = {v};"));
                } else {
                    let t = self.tmp("JSValue");
                    self.emit(&format!(
                        "{t} = lv{n}; lv{n} = {v}; JS_FreeValue(ctx, {t});"
                    ));
                }
                if self.local_ta(n).is_some() {
                    self.emit(&format!(
                        "lp{n} = nat_ta_ptr(lv{n}); ll{n} = nat_ta_len(lv{n});"
                    ));
                } else if self.local_str(n) {
                    self.emit(&format!(
                        "ls{n} = JS_VALUE_GET_STRING(lv{n}); lsl{n} = ls{n}->len;"
                    ));
                }
            }
        }
        self.st.ls[n] = LState::Assigned;
        if keep {
            // the entry stays; if it borrows this variable (`x = x`), it still denotes the value
            // stored, which the variable got a reference of its own to before its old one was freed
        } else {
            self.pop();
        }
    }

    /// Before variable `n` (kept boxed) changes: the entries below `depth` that borrow its
    /// value get a reference of their own, as they keep its old value.
    fn unalias_local(&mut self, n: usize, depth: usize) {
        for i in 0..depth {
            if let Loc::Val {
                e: x,
                src: Some(Src::Local(m)),
            } = self.st.stack[i].loc.clone()
            {
                if m == n {
                    let t = self.tmp("JSValue");
                    if self.st.stack[i].ty.plain() {
                        self.emit(&format!("{t} = {x};"));
                    } else {
                        self.emit(&format!("{t} = JS_DupValue(ctx, {x});"));
                    }
                    self.st.stack[i].loc = Loc::Val { e: t, src: None };
                }
            }
        }
    }

    /// After code that may have run anything: what is cached of objects may be stale.
    fn clobber(&mut self) {
        for n in 0..self.f.var_count {
            if self.local_ta(n).is_some() {
                if self.st.ls[n] == LState::Assigned {
                    self.emit(&format!(
                        "lp{n} = nat_ta_ptr(lv{n}); ll{n} = nat_ta_len(lv{n});"
                    ));
                } else if self.st.ls[n] != LState::Unassigned {
                    self.emit(&format!(
                        "if (JS_VALUE_GET_TAG(lv{n}) == JS_TAG_OBJECT) {{ lp{n} = nat_ta_ptr(lv{n}); ll{n} = nat_ta_len(lv{n}); }}"
                    ));
                }
            }
        }
        for n in 0..self.f.arg_count {
            if self.arg_ta(n).is_some() {
                self.emit(&format!(
                    "ap{n} = nat_ta_ptr(av{n}); al{n} = nat_ta_len(av{n});"
                ));
            }
        }
    }

    // ---- the interpreter's own code for an instruction ----

    fn generic(&mut self, insn: &Insn) {
        let name = self.opname(insn);
        let fmt = self.ops[insn.op].fmt.as_str();
        let w = self.count(insn.pos);
        self.stats.generic += w;
        *self
            .stats
            .generic_by_op
            .entry(name.to_string())
            .or_default() += w;
        self.flush();
        // an instruction on a variable kept in a C variable works on its slot in the frame
        let loc_op = matches!(fmt, "loc" | "loc8" | "none_loc");
        let sync: Vec<usize> = if loc_op {
            vec![insn.imm as usize]
        } else {
            vec![]
        };
        let mut synced = vec![];
        for n in sync {
            if n < self.f.var_count && self.lreg[n] {
                if self.local_repr(n) != Repr::Val {
                    if !self.lforce[n] {
                        self.lforce[n] = true;
                        self.restart = true;
                    }
                } else {
                    self.emit(&format!("var_buf[{n}] = lv{n};"));
                    synced.push(n);
                }
            }
        }
        self.used_generic.insert(name.to_string());
        let d = self.depth();
        let r = self.tmp("int");
        self.emit(&format!(
            "st->sp = stack_buf + {d}; st->pc = bc + {}; {r} = nat_g_{name}(ctx, st);",
            insn.pos + 1
        ));
        for &n in &synced {
            // the slot gives its value up: a debugger reads undefined there, not a value the
            // code went on to free
            self.emit(&format!(
                "lv{n} = var_buf[{n}]; var_buf[{n}] = JS_UNDEFINED;"
            ));
            if self.local_ta(n).is_some() || self.local_str(n) {
                // the type the variable was given no longer holds for sure
                if !self.lforce[n] {
                    self.lforce[n] = true;
                    self.restart = true;
                }
            }
            let j = self.lty[n].join(Ty::ANY);
            if j != self.lty[n] {
                self.lty[n] = j;
                self.restart = true;
            }
            if name != "close_loc" {
                self.st.ls[n] = if name == "set_loc_uninitialized" {
                    LState::Tdz
                } else {
                    LState::Mixed
                };
            }
        }
        if self.emitting {
            let xl = "exc_exit".to_string();
            let returns = matches!(
                name,
                "return" | "return_undef" | "tail_call" | "tail_call_method" | "return_async"
            );
            if returns {
                self.emit(&format!(
                    "if ({r} < 0) goto {xl}; if ({r} > 0) goto ret_exit;"
                ));
            } else {
                self.emit(&format!("if (unlikely({r} != 0)) goto {xl};"));
            }
        }
        let nd = (d as i32 - insn.n_pop + insn.n_push) as usize;
        self.emit(&format!("NAT_CHECK_SP({nd}, {});", insn.pos));
        self.st.stack.truncate(d - insn.n_pop as usize);
        let rty = match name {
            "lt"
            | "lte"
            | "gt"
            | "gte"
            | "eq"
            | "neq"
            | "strict_eq"
            | "strict_neq"
            | "lnot"
            | "instanceof"
            | "in"
            | "delete"
            | "is_undefined"
            | "is_null"
            | "is_undefined_or_null"
            | "typeof_is_undefined"
            | "typeof_is_function" => Ty::BOOL,
            _ => Ty::ANY,
        };
        while self.depth() < nd {
            self.push(Ent::mem(if insn.n_push == 1 { rty } else { Ty::ANY }));
        }
        if matches!(
            name,
            "return" | "return_undef" | "tail_call" | "tail_call_method" | "throw" | "throw_error"
        ) {
            self.dead = true;
        }
        if !PURE_GENERIC.contains(&name) {
            self.clobber();
        }
    }

    // ---- control flow ----

    /// Code that puts the stack in the form the block at `target` starts with, and joins
    /// the state into that block's.
    fn edge(&mut self, target: usize) -> String {
        let incoming = BlockIn {
            stack: self.st.stack.iter().map(|e| e.ty).collect(),
            ls: self.st.ls.clone(),
        };
        let merged = match self.block_in.get(&target) {
            None => incoming,
            Some(old) => {
                if old.stack.len() != incoming.stack.len() {
                    self.err = Some(format!("stack depths differ at {target}"));
                    self.restart = true;
                    return String::new();
                }
                BlockIn {
                    stack: old
                        .stack
                        .iter()
                        .zip(&incoming.stack)
                        .map(|(a, b)| a.join(*b))
                        .collect(),
                    ls: old
                        .ls
                        .iter()
                        .zip(&incoming.ls)
                        .map(|(a, b)| a.join(*b))
                        .collect(),
                }
            }
        };
        if self.block_in.get(&target) != Some(&merged) {
            assert!(!self.emitting, "state changed while emitting");
            self.block_in.insert(target, merged.clone());
            self.work.insert(target);
        }
        let mut s = String::new();
        if !self.emitting {
            return s;
        }
        for (d, e) in self.st.stack.iter().enumerate() {
            let want = merged.stack[d].repr();
            match (want, &e.loc) {
                (Repr::Val, Loc::Mem) => {}
                (Repr::Val, _) => {
                    let _ = write!(s, " stack_buf[{d}] = {};", self.boxed(e, d));
                }
                (Repr::Int, Loc::Int(x)) | (Repr::Bool, Loc::Bool(x)) => {
                    let _ = write!(s, " si{d} = {x};");
                }
                (Repr::Int, Loc::Val { e: x, .. }) | (Repr::Bool, Loc::Val { e: x, .. }) => {
                    let _ = write!(s, " si{d} = JS_VALUE_GET_INT({x});");
                }
                (Repr::Int, Loc::Mem) | (Repr::Bool, Loc::Mem) => {
                    let _ = write!(s, " si{d} = JS_VALUE_GET_INT(stack_buf[{d}]);");
                }
                (Repr::Dbl, Loc::Int(x)) => {
                    let _ = write!(s, " sd{d} = (double){x};");
                }
                (Repr::Dbl, Loc::Dbl(x)) => {
                    let _ = write!(s, " sd{d} = {x};");
                }
                (Repr::Dbl, Loc::Val { e: x, .. }) => {
                    let _ = write!(s, " sd{d} = nat_to_double({x});");
                }
                (Repr::Dbl, Loc::Mem) => {
                    let _ = write!(s, " sd{d} = nat_to_double(stack_buf[{d}]);");
                }
                (w, l) => panic!("edge: cannot give {l:?} as {w:?}"),
            }
        }
        s
    }

    fn jump(&mut self, insn: &Insn, target: usize) {
        let p = self.poll(insn, target);
        let e = self.edge(target);
        self.emit(&format!("{{{p}{e} goto B{target}; }}"));
        self.dead = true;
    }

    /// The interrupt check that the interpreter makes at jumps, here at a jump back (taken):
    /// when it is due, the frame goes to the interpreter at the target, which polls there and
    /// gives the loop back (`JS_NATIVE_POLL`), so that the handler never runs while this code
    /// keeps values of the frame. The target is then entered as a loop.
    fn poll(&mut self, insn: &Insn, target: usize) -> String {
        if target > insn.pos {
            return String::new();
        }
        self.loop_heads.insert(target);
        if !self.emitting {
            return String::new();
        }
        let l = self.label("P");
        let m = self.materialize(&self.st);
        let depth = self.depth();
        let _ = writeln!(
            self.cold,
            "  {l}:{m} st->sp = stack_buf + {depth}; st->pc = bc + {}; goto poll_exit;",
            target + 1
        );
        format!(" if (unlikely(nat_poll_due(ctx)) && nat_poll_hand_over(ctx)) goto {l};")
    }

    /// The C condition that the entry popped from `depth` is true, with its value released.
    fn truthy(&mut self, e: &Ent, depth: usize) -> String {
        match &e.loc {
            Loc::Int(x) | Loc::Bool(x) => format!("({x} != 0)"),
            Loc::Dbl(x) => format!("({x} != 0 && {x} == {x})"),
            Loc::Mem | Loc::Val { .. } => {
                let x = match &e.loc {
                    Loc::Val { e: x, .. } => x.clone(),
                    _ => format!("stack_buf[{depth}]"),
                };
                let t = self.tmp("int");
                if e.ty.k & !(K_INT | K_BOOL | K_NULL | K_UNDEF) == 0 {
                    self.emit(&format!("{t} = JS_VALUE_GET_INT({x}) != 0;"));
                } else {
                    self.emit(&format!("{t} = nat_to_bool(ctx, {x});"));
                    self.free_ent(e, depth);
                }
                t
            }
        }
    }

    fn branch(&mut self, insn: &Insn, if_true: bool) {
        let target = insn.target.unwrap();
        let next = insn.pos + insn.size;
        let e = self.pop();
        let d = self.depth();
        let c = self.truthy(&e, d);
        let p = self.poll(insn, target);
        let et = self.edge(target);
        let en = self.edge(next);
        let neg = if if_true { "" } else { "!" };
        self.emit(&format!("if ({neg}{c}) {{{p}{et} goto B{target}; }}"));
        self.emit(&format!("{{{en} goto B{next}; }}"));
        self.dead = true;
    }

    // ---- arithmetic ----

    fn result_is_float(&self, insn: &Insn) -> bool {
        self.result_prof(insn).0 & K_FLOAT != 0
    }

    fn binary(&mut self, insn: &Insn, name: &str) -> bool {
        let d = self.depth();
        let p = self.prof(insn.pos);
        let (pb, pa) = (
            self.num_plan(&self.st.stack[d - 1], p.mask[0]),
            self.num_plan(&self.st.stack[d - 2], p.mask[1]),
        );
        let (Some(pa), Some(pb)) = (pa, pb) else {
            return false;
        };
        let a = self.num_get(d - 2, pa);
        let b = self.num_get(d - 1, pb);
        let both_int = matches!((&a, &b), (Num::I(_), Num::I(_)));
        let float_result = self.result_is_float(insn);
        let res = match name {
            "add" | "sub" | "mul" => {
                if both_int && !float_result {
                    let (Num::I(x), Num::I(y)) = (&a, &b) else {
                        unreachable!()
                    };
                    let t = self.tmp("int32_t");
                    if name == "mul" {
                        let w = self.tmp("int64_t");
                        self.emit(&format!("{w} = (int64_t){x} * {y};"));
                        self.guard(&format!(
                            "{w} == (int32_t){w} && ({w} != 0 || ({x} | {y}) >= 0)"
                        ));
                        self.emit(&format!("{t} = (int32_t){w};"));
                    } else {
                        let f = if name == "add" {
                            "__builtin_add_overflow"
                        } else {
                            "__builtin_sub_overflow"
                        };
                        self.guard(&format!("!{f}({x}, {y}, &{t})"));
                    }
                    Ent::int(t)
                } else {
                    let op = match name {
                        "add" => "+",
                        "sub" => "-",
                        _ => "*",
                    };
                    let t = self.tmp("double");
                    self.emit(&format!(
                        "{t} = {} {op} {};",
                        Self::as_dbl(&a),
                        Self::as_dbl(&b)
                    ));
                    Ent::dbl(t)
                }
            }
            "div" => {
                let t = self.tmp("double");
                self.emit(&format!(
                    "{t} = {} / {};",
                    Self::as_dbl(&a),
                    Self::as_dbl(&b)
                ));
                Ent::dbl(t)
            }
            "mod" => {
                if let (Num::I(x), Num::I(y), false) = (&a, &b, float_result) {
                    self.guard(&format!("{x} >= 0 && {y} > 0"));
                    let t = self.tmp("int32_t");
                    self.emit(&format!("{t} = {x} % {y};"));
                    Ent::int(t)
                } else {
                    let t = self.tmp("double");
                    self.emit(&format!(
                        "{t} = fmod({}, {});",
                        Self::as_dbl(&a),
                        Self::as_dbl(&b)
                    ));
                    Ent::dbl(t)
                }
            }
            "and" | "or" | "xor" | "shl" | "sar" | "shr" => {
                let x = self.as_i32(&a);
                let y = self.as_i32(&b);
                if name == "shr" {
                    let u = self.tmp("uint32_t");
                    self.emit(&format!("{u} = (uint32_t){x} >> ({y} & 31);"));
                    if float_result {
                        let t = self.tmp("double");
                        self.emit(&format!("{t} = (double){u};"));
                        Ent::dbl(t)
                    } else {
                        self.guard(&format!("{u} <= 0x7fffffffu"));
                        let t = self.tmp("int32_t");
                        self.emit(&format!("{t} = (int32_t){u};"));
                        Ent::int(t)
                    }
                } else {
                    let t = self.tmp("int32_t");
                    let ex = match name {
                        "and" => format!("{x} & {y}"),
                        "or" => format!("{x} | {y}"),
                        "xor" => format!("{x} ^ {y}"),
                        "shl" => format!("(int32_t)((uint32_t){x} << ({y} & 31))"),
                        _ => format!("{x} >> ({y} & 31)"),
                    };
                    self.emit(&format!("{t} = {ex};"));
                    Ent::int(t)
                }
            }
            "lt" | "lte" | "gt" | "gte" | "eq" | "neq" | "strict_eq" | "strict_neq" => {
                let op = match name {
                    "lt" => "<",
                    "lte" => "<=",
                    "gt" => ">",
                    "gte" => ">=",
                    "eq" | "strict_eq" => "==",
                    _ => "!=",
                };
                let t = self.tmp("int32_t");
                if both_int {
                    let (Num::I(x), Num::I(y)) = (&a, &b) else {
                        unreachable!()
                    };
                    self.emit(&format!("{t} = {x} {op} {y};"));
                } else {
                    self.emit(&format!(
                        "{t} = {} {op} {};",
                        Self::as_dbl(&a),
                        Self::as_dbl(&b)
                    ));
                }
                Ent::boolean(t)
            }
            _ => unreachable!(),
        };
        self.pop();
        self.pop();
        self.push(res);
        true
    }

    fn unary(&mut self, insn: &Insn, name: &str) -> bool {
        let d = self.depth();
        let p = self.prof(insn.pos);
        if name == "lnot" {
            let e = self.pop();
            let c = self.truthy(&e, d - 1);
            let t = self.tmp("int32_t");
            self.emit(&format!("{t} = !{c};"));
            self.push(Ent::boolean(t));
            return true;
        }
        let Some(plan) = self.num_plan(&self.st.stack[d - 1], p.mask[0]) else {
            return false;
        };
        let a = self.num_get(d - 1, plan);
        let float_result = self.result_is_float(insn);
        let res = match (name, &a) {
            ("plus", Num::I(x)) => Ent::int(x.clone()),
            ("plus", Num::D(x)) => Ent::dbl(x.clone()),
            ("neg", Num::I(x)) if !float_result => {
                self.guard(&format!("{x} != 0 && {x} != INT32_MIN"));
                let t = self.tmp("int32_t");
                self.emit(&format!("{t} = -{x};"));
                Ent::int(t)
            }
            ("neg", n) => {
                let t = self.tmp("double");
                self.emit(&format!("{t} = -{};", Self::as_dbl(n)));
                Ent::dbl(t)
            }
            ("not", n) => {
                let x = self.as_i32(n);
                let t = self.tmp("int32_t");
                self.emit(&format!("{t} = ~{x};"));
                Ent::int(t)
            }
            ("inc" | "dec", Num::I(x)) if !float_result => {
                let t = self.tmp("int32_t");
                let f = if name == "inc" {
                    "__builtin_add_overflow"
                } else {
                    "__builtin_sub_overflow"
                };
                self.guard(&format!("!{f}({x}, 1, &{t})"));
                Ent::int(t)
            }
            ("inc" | "dec", n) => {
                let t = self.tmp("double");
                let op = if name == "inc" { "+" } else { "-" };
                self.emit(&format!("{t} = {} {op} 1;", Self::as_dbl(n)));
                Ent::dbl(t)
            }
            ("post_inc" | "post_dec", Num::I(x)) => {
                let t = self.tmp("int32_t");
                let f = if name == "post_inc" {
                    "__builtin_add_overflow"
                } else {
                    "__builtin_sub_overflow"
                };
                self.guard(&format!("!{f}({x}, 1, &{t})"));
                self.pop();
                self.push(Ent::int(x.clone()));
                self.push(Ent::int(t));
                return true;
            }
            ("post_inc" | "post_dec", Num::D(x)) => {
                let t = self.tmp("double");
                let op = if name == "post_inc" { "+" } else { "-" };
                self.emit(&format!("{t} = {x} {op} 1;"));
                self.pop();
                self.push(Ent::dbl(x.clone()));
                self.push(Ent::dbl(t));
                return true;
            }
            _ => unreachable!(),
        };
        self.pop();
        self.push(res);
        true
    }

    /// `inc_loc`, `dec_loc` and `add_loc` on a variable kept unboxed.
    fn loc_arith(&mut self, insn: &Insn, name: &str) -> bool {
        let n = insn.imm as usize;
        if !self.lreg[n] {
            return false;
        }
        let repr = self.local_repr(n);
        if repr == Repr::Val || repr == Repr::Bool {
            return false;
        }
        match self.st.ls[n] {
            LState::Assigned => {}
            LState::Mixed => self.guard(&format!("lset{n}")),
            _ => {
                self.bail();
                return true;
            }
        }
        if name == "add_loc" {
            let d = self.depth();
            let p = self.prof(insn.pos);
            let Some(plan) = self.num_plan(&self.st.stack[d - 1], p.mask[0]) else {
                return false;
            };
            match repr {
                Repr::Int => {
                    if plan.0 != 'i' {
                        // the sum is not an int: the variable is not one either
                        let j = self.lty[n].join(Ty::DBL);
                        if j != self.lty[n] {
                            self.lty[n] = j;
                            self.restart = true;
                        }
                        return true;
                    }
                    let Num::I(x) = self.num_get(d - 1, plan) else {
                        unreachable!()
                    };
                    let t = self.tmp("int32_t");
                    self.guard(&format!("!__builtin_add_overflow(li{n}, {x}, &{t})"));
                    self.emit(&format!("li{n} = {t};"));
                }
                Repr::Dbl => {
                    let b = self.num_get(d - 1, plan);
                    self.emit(&format!("ld{n} += {};", Self::as_dbl(&b)));
                }
                _ => return false,
            }
            self.pop();
            return true;
        }
        let (f, op) = if name == "inc_loc" {
            ("__builtin_add_overflow", "+")
        } else {
            ("__builtin_sub_overflow", "-")
        };
        match repr {
            Repr::Int => {
                let t = self.tmp("int32_t");
                self.guard(&format!("!{f}(li{n}, 1, &{t})"));
                self.emit(&format!("li{n} = {t};"));
            }
            Repr::Dbl => self.emit(&format!("ld{n} {op}= 1;")),
            _ => return false,
        }
        true
    }

    // ---- elements ----

    /// For the object entry at `depth`: how to reach its elements if it is (known or, by
    /// the profile, assumed to be) a typed array: (pointer, length, info, the guard needed).
    fn ta_plan(
        &self,
        depth: usize,
        pk: u16,
        pcls: u16,
    ) -> Option<(String, String, TaInfo, Option<Ty>)> {
        let e = &self.st.stack[depth];
        if let Loc::Val {
            src: Some(Src::Local(n)),
            ..
        } = e.loc
        {
            if let (Some(info), LState::Assigned) = (self.local_ta(n), self.st.ls[n]) {
                return Some((format!("lp{n}"), format!("ll{n}"), info, None));
            }
        }
        if let Loc::Val {
            src: Some(Src::Arg(n)),
            ..
        } = e.loc
        {
            if let Some(info) = self.arg_ta(n) {
                return Some((format!("ap{n}"), format!("al{n}"), info, None));
            }
        }
        if e.ty.repr() != Repr::Val {
            return None;
        }
        let (cls, guard) = if e.ty.k == K_OBJ && e.ty.cls != 0 {
            (e.ty.cls, None)
        } else {
            let to = self.narrow(e.ty, pk, pcls)?;
            if to.k != K_OBJ {
                return None;
            }
            (to.cls, Some(to))
        };
        let info = self.ta_info(cls)?;
        Some((String::new(), String::new(), info, guard))
    }

    /// The entry at `depth` as a boxed value in a C variable, with the guard for `to`.
    fn val_guarded(&mut self, depth: usize, to: Option<Ty>) -> String {
        self.load(depth);
        let e = self.st.stack[depth].clone();
        let Loc::Val { e: x, .. } = &e.loc else {
            unreachable!()
        };
        if let Some(to) = to {
            let c = self.kind_cond(x, e.ty, to);
            self.guard(&c);
            self.st.stack[depth].ty = to;
        }
        x.clone()
    }

    /// `get_array_el` (keep 0), `get_array_el2` (1: the object stays), `get_array_el3` (2:
    /// both stay); `put_array_el` with `put`.
    fn element(&mut self, insn: &Insn, keep: usize, put: bool) -> bool {
        let d = self.depth();
        let p = self.prof(insn.pos);
        let (oi, ii) = if put { (d - 3, d - 2) } else { (d - 2, d - 1) };
        let (pko, pclso, pki) = if put {
            (p.mask[2], p.cls[2], p.mask[1])
        } else {
            (p.mask[1], p.cls[1], p.mask[0])
        };
        let Some(iplan) = self.num_plan(&self.st.stack[ii], pki) else {
            return false;
        };
        if iplan.0 != 'i' {
            return false;
        }
        if let Some((ptr, len, info, og)) = self.ta_plan(oi, pko, pclso) {
            let vplan = if put {
                let Some(vp) = self.num_plan(&self.st.stack[d - 1], p.mask[0]) else {
                    return false;
                };
                if info.clamped && vp.0 != 'i' {
                    return false;
                }
                Some(vp)
            } else {
                None
            };
            let (ptr, len) = if ptr.is_empty() {
                let x = self.val_guarded(oi, og);
                (format!("nat_ta_ptr({x})"), format!("nat_ta_len({x})"))
            } else {
                (ptr, len)
            };
            let Num::I(i) = self.num_get(ii, iplan) else {
                unreachable!()
            };
            let v = vplan.map(|vp| self.num_get(d - 1, vp));
            self.guard(&format!("(uint32_t){i} < (uint32_t){len}"));
            let ct = info.ctype;
            if put {
                let v = v.unwrap();
                let rhs = match info.kind {
                    // a NaN with the bits of the interpreter's, whatever a read or arithmetic gave
                    'f' | 'd' => match &v {
                        Num::D(x) => format!("nat_store_double({x})"),
                        Num::I(_) => Self::as_dbl(&v),
                    },
                    _ if info.clamped => {
                        let Num::I(x) = &v else { unreachable!() };
                        format!("({x} < 0 ? 0 : {x} > 255 ? 255 : {x})")
                    }
                    _ => self.as_i32(&v),
                };
                self.emit(&format!("(({ct} *){ptr})[{i}] = ({ct}){rhs};"));
                self.pop();
                self.pop();
                let o = self.pop();
                self.free_ent(&o, oi);
                return true;
            }
            let res = match info.kind {
                'i' => {
                    let t = self.tmp("int32_t");
                    self.emit(&format!("{t} = (({ct} *){ptr})[{i}];"));
                    Ent::int(t)
                }
                'u' => {
                    let u = self.tmp("uint32_t");
                    self.emit(&format!("{u} = (({ct} *){ptr})[{i}];"));
                    if self.result_is_float(insn) {
                        let t = self.tmp("double");
                        self.emit(&format!("{t} = (double){u};"));
                        Ent::dbl(t)
                    } else {
                        self.guard(&format!("{u} <= 0x7fffffffu"));
                        let t = self.tmp("int32_t");
                        self.emit(&format!("{t} = (int32_t){u};"));
                        Ent::int(t)
                    }
                }
                _ => {
                    let t = self.tmp("double");
                    self.emit(&format!("{t} = (double)(({ct} *){ptr})[{i}];"));
                    Ent::dbl(t)
                }
            };
            self.finish_get(keep, oi, res);
            return true;
        }
        // a fast array
        let e = self.st.stack[oi].clone();
        if e.ty.repr() != Repr::Val {
            return false;
        }
        let og = if e.ty.k == K_OBJ && self.is_array_cls(e.ty.cls) {
            None
        } else {
            match self.narrow(e.ty, pko, pclso) {
                Some(to) if to.k == K_OBJ && self.is_array_cls(to.cls) => Some(to),
                _ => return false,
            }
        };
        if pko & K_SLOW_ARRAY != 0 {
            return false;
        }
        // an index past the end is the engine's business, without leaving this code: it
        // may run anything
        self.ownify_volatile();
        let x = self.val_guarded(oi, og);
        let Num::I(i) = self.num_get(ii, iplan) else {
            unreachable!()
        };
        let po = self.tmp("JSObject *");
        self.emit(&format!("{po} = JS_VALUE_GET_OBJ({x});"));
        let next = insn.pos + 1;
        if put {
            self.load(d - 1);
            let v = self.st.stack[d - 1].clone();
            let b = self.boxed(&v, d - 1);
            self.pop();
            let state = self.st.clone();
            let el = self.exc_label(&state, next, "");
            self.emit(&format!(
                "if (likely((uint32_t){i} < {po}->u.array.count)) {{ set_value(ctx, &{po}->u.array.u.values[{i}], {b}); }} else {{"
            ));
            self.emit(&format!(
                "  sf->cur_pc = bc + {next}; if (unlikely(JS_SetPropertyValue(ctx, {x}, JS_MKVAL(JS_TAG_INT, {i}), {b}, JS_PROP_THROW_STRICT) < 0)) goto {el};"
            ));
            self.clobber();
            self.emit("}");
            self.pop();
            let o = self.pop();
            self.free_ent(&o, oi);
            return true;
        }
        let t = self.tmp("JSValue");
        let state = self.st.clone();
        let el = self.exc_label(&state, next, "");
        if let Some(to) = self.plain_result_ty(insn) {
            let cond = self.kind_cond(&t, Ty::ANY, to);
            let mut post = self.st.clone();
            let mut first = String::new();
            if keep < 2 {
                post.stack.pop();
            }
            if keep == 0 {
                let o = post.stack.pop().unwrap();
                first = self.free_code(&o, oi);
            }
            post.stack.push(Ent::owned(t.clone(), Ty::ANY));
            let al = self.after_label(&post, insn, &first);
            self.emit(&format!(
                "if (likely((uint32_t){i} < {po}->u.array.count && ({t} = {po}->u.array.u.values[{i}], {cond}))) {{ }} else {{"
            ));
            self.emit(&format!(
                "  sf->cur_pc = bc + {next}; {t} = JS_GetPropertyValue(ctx, {x}, JS_MKVAL(JS_TAG_INT, {i})); if (unlikely(JS_IsException({t}))) goto {el};"
            ));
            self.clobber();
            self.emit(&format!("  if (unlikely(!({cond}))) goto {al};"));
            self.emit("}");
            self.finish_get(keep, oi, Ent::owned(t, to));
            return true;
        }
        self.emit(&format!(
            "if (likely((uint32_t){i} < {po}->u.array.count)) {{ {t} = JS_DupValue(ctx, {po}->u.array.u.values[{i}]); }} else {{"
        ));
        self.emit(&format!(
            "  sf->cur_pc = bc + {next}; {t} = JS_GetPropertyValue(ctx, {x}, JS_MKVAL(JS_TAG_INT, {i})); if (unlikely(JS_IsException({t}))) goto {el};"
        ));
        self.clobber();
        self.emit("}");
        self.finish_get(keep, oi, Ent::owned(t, Ty::ANY));
        true
    }

    fn finish_get(&mut self, keep: usize, oi: usize, res: Ent) {
        match keep {
            0 => {
                self.pop();
                let o = self.pop();
                self.free_ent(&o, oi);
            }
            1 => {
                self.pop();
            }
            _ => {}
        }
        self.push(res);
    }

    /// The length and the character data of the string entry at `depth`, if it is (known
    /// or assumed to be) a flat string: (JSString pointer, length, kinds, guard).
    fn str_plan(&self, depth: usize, pk: u16) -> Option<(String, String, u16, Option<Ty>)> {
        let e = &self.st.stack[depth];
        if let Loc::Val {
            src: Some(Src::Local(n)),
            ..
        } = e.loc
        {
            if self.local_str(n) && self.st.ls[n] == LState::Assigned {
                return Some((format!("ls{n}"), format!("lsl{n}"), self.lty[n].k, None));
            }
        }
        if let Loc::Val {
            src: Some(Src::Arg(n)),
            ..
        } = e.loc
        {
            if self.arg_str(n) {
                return Some((format!("as{n}"), format!("asl{n}"), self.aty[n].k, None));
            }
        }
        if e.ty.repr() != Repr::Val {
            return None;
        }
        if e.ty.k != 0 && e.ty.k & !K_STR == 0 {
            return Some((String::new(), String::new(), e.ty.k, None));
        }
        let to = self.narrow(e.ty, pk, 0)?;
        if to.k & !K_STR != 0 {
            return None;
        }
        Some((String::new(), String::new(), to.k, Some(to)))
    }

    fn get_length(&mut self, insn: &Insn) -> bool {
        let d = self.depth();
        let p = self.prof(insn.pos);
        if let Some((sp, len, _, g)) = self.str_plan(d - 1, p.mask[0]) {
            let len = if sp.is_empty() {
                let x = self.val_guarded(d - 1, g);
                format!("(int32_t)JS_VALUE_GET_STRING({x})->len")
            } else {
                format!("(int32_t){len}")
            };
            let t = self.tmp("int32_t");
            self.emit(&format!("{t} = {len};"));
            let o = self.pop();
            self.free_ent(&o, d - 1);
            self.push(Ent::int(t));
            return true;
        }
        let e = self.st.stack[d - 1].clone();
        if e.ty.repr() != Repr::Val {
            return false;
        }
        let og = if e.ty.k == K_OBJ && self.is_array_cls(e.ty.cls) {
            None
        } else {
            match self.narrow(e.ty, p.mask[0], p.cls[0]) {
                Some(to) if to.k == K_OBJ && self.is_array_cls(to.cls) => Some(to),
                _ => return false,
            }
        };
        let x = self.val_guarded(d - 1, og);
        let lv = self.tmp("JSValue");
        self.emit(&format!("{lv} = JS_VALUE_GET_OBJ({x})->prop[0].u.value;"));
        self.guard(&format!("JS_VALUE_GET_TAG({lv}) == JS_TAG_INT"));
        let t = self.tmp("int32_t");
        self.emit(&format!("{t} = JS_VALUE_GET_INT({lv});"));
        let o = self.pop();
        self.free_ent(&o, d - 1);
        self.push(Ent::int(t));
        true
    }

    /// `get_field2` of a builtin method of strings that the call after it does in place.
    fn string_method(&mut self, insn: &Insn) -> bool {
        let d = self.depth();
        let p = self.prof(insn.pos);
        let Some(atom) = self.f.atom_name(insn.pos) else {
            return false;
        };
        let (builtin, cfunc) = match atom.as_str() {
            "charCodeAt" => ("String.prototype.charCodeAt", "js_string_charCodeAt"),
            _ => return false,
        };
        // only if the call follows
        let Some(g) = self.str_plan(d - 1, p.mask[0]) else {
            return false;
        };
        if g.0.is_empty() {
            self.val_guarded(d - 1, g.3);
        }
        let t = self.tmp("JSValue");
        self.emit(&format!(
            "{t} = nat_string_method(ctx, get_u32(bc + {}), {cfunc});",
            insn.pos + 1
        ));
        self.guard(&format!("!JS_IsUndefined({t})"));
        let mut e = Ent::borrowed(t, Ty { k: K_OBJ, cls: 0 }, Src::Volatile);
        e.builtin = Some(builtin);
        self.push(e);
        true
    }

    fn char_code_at(&mut self, insn: &Insn) -> bool {
        let d = self.depth();
        if insn.imm != 1 || self.st.stack[d - 2].builtin != Some("String.prototype.charCodeAt") {
            return false;
        }
        let p = self.prof(insn.pos);
        let Some(iplan) = self.num_plan(&self.st.stack[d - 1], p.mask[0]) else {
            return false;
        };
        if iplan.0 != 'i' {
            return false;
        }
        let Some((sp, len, k, g)) = self.str_plan(d - 3, p.mask[2]) else {
            return false;
        };
        let (sp, len) = if sp.is_empty() {
            let x = self.val_guarded(d - 3, g);
            let s = self.tmp("JSString *");
            self.emit(&format!("{s} = JS_VALUE_GET_STRING({x});"));
            (s.clone(), format!("{s}->len"))
        } else {
            (sp, len)
        };
        let Num::I(i) = self.num_get(d - 1, iplan) else {
            unreachable!()
        };
        self.guard(&format!("(uint32_t){i} < (uint32_t){len}"));
        let t = self.tmp("int32_t");
        let ex = if k == K_STR8 {
            format!("{sp}->u.str8[{i}]")
        } else if k == K_STR16 {
            format!("{sp}->u.str16[{i}]")
        } else {
            format!("({sp}->is_wide_char ? {sp}->u.str16[{i}] : {sp}->u.str8[{i}])")
        };
        self.emit(&format!("{t} = {ex};"));
        self.pop();
        let m = self.pop();
        self.free_ent(&m, d - 2);
        let s = self.pop();
        self.free_ent(&s, d - 3);
        self.push(Ent::int(t));
        true
    }

    // ---- properties, variables of other functions, builtins ----

    /// The label of an exit to the interpreter's exception handling with the frame as in
    /// `state`; `first` runs before the frame is written.
    fn exc_label(&mut self, state: &State, pc: usize, first: &str) -> String {
        if !self.emitting {
            return String::new();
        }
        let l = self.label("E");
        let m = self.materialize(state);
        let depth = state.stack.len();
        let _ = writeln!(
            self.cold,
            "  {l}: {first}{m} st->sp = stack_buf + {depth}; st->pc = bc + {pc}; goto exc_exit;"
        );
        l
    }

    /// Before code that may run anything without the stack being flushed: values borrowed
    /// from places such code can change get a reference of their own.
    fn ownify_volatile(&mut self) {
        for i in 0..self.depth() {
            if let Loc::Val {
                e: x,
                src: Some(Src::Volatile),
            } = self.st.stack[i].loc.clone()
            {
                let new = if self.st.stack[i].ty.plain() {
                    Loc::Val {
                        e: x.clone(),
                        src: None,
                    }
                } else {
                    let t = self.tmp("JSValue");
                    self.emit(&format!("{t} = JS_DupValue(ctx, {x});"));
                    Loc::Val { e: t, src: None }
                };
                // a guard that fails later in the instruction hands this reference over,
                // it does not take another
                if let Some(pe) = self.pre.stack.get_mut(i) {
                    if matches!(&pe.loc, Loc::Val { e: px, src: Some(Src::Volatile) } if *px == x) {
                        pe.loc = new.clone();
                        self.deopt_label = None;
                    }
                }
                self.st.stack[i].loc = new;
            }
        }
    }

    fn new_ic(&mut self) -> usize {
        if !self.emitting {
            return 0;
        }
        self.nic += 1;
        self.nic - 1
    }

    /// Whether the atom of the instruction is an ordinary property name.
    fn atom_is_name(&self, pos: usize) -> bool {
        match self.f.atom_name(pos) {
            Some(a) => a
                .chars()
                .next()
                .is_some_and(|c| !(c.is_ascii_digit() || c == '-' || c == 'I' || c == 'N')),
            None => false,
        }
    }

    /// A variable of an enclosing function or a global: `check` for those that may be in
    /// their temporal dead zone or not there (the interpreter's business then).
    fn var_ref(&mut self, insn: &Insn, check: bool) -> bool {
        let t = self.tmp("JSValue");
        self.emit(&format!("{t} = *var_refs[{}]->pvalue;", insn.imm));
        if check {
            self.guard(&format!("!JS_IsUninitialized({t})"));
        }
        self.push(Ent::borrowed(t, Ty::ANY, Src::Volatile));
        true
    }

    /// `get_field` and, with `keep`, `get_field2` through a cache.
    fn field_get(&mut self, insn: &Insn, keep: bool) -> bool {
        if !self.atom_is_name(insn.pos) {
            return false;
        }
        self.field_get_atom(
            insn,
            keep,
            format!("get_u32(bc + {})", insn.pos + 1),
            insn.pos + 5,
            true,
        )
    }

    fn field_get_atom(
        &mut self,
        insn: &Insn,
        keep: bool,
        atom: String,
        exc_pc: usize,
        whole: bool,
    ) -> bool {
        let d = self.depth();
        let p = self.prof(insn.pos);
        let e = &self.st.stack[d - 1];
        if e.ty.repr() != Repr::Val || e.ty.k & K_OBJ == 0 || p.mask[0] & K_OBJ == 0 {
            return false;
        }
        self.ownify_volatile();
        self.load(d - 1);
        let Loc::Val { e: x, .. } = self.st.stack[d - 1].loc.clone() else {
            unreachable!()
        };
        let k = self.new_ic();
        let v = self.tmp("JSValue");
        let state = self.st.clone();
        let el = self.exc_label(&state, exc_pc, "");
        let plain = if whole {
            self.plain_result_ty(insn)
        } else {
            None
        };
        if let Some(to) = plain {
            let cond = self.kind_cond(&v, Ty::ANY, to);
            let mut post = self.st.clone();
            let first = if keep {
                String::new()
            } else {
                let o = post.stack.pop().unwrap();
                self.free_code(&o, d - 1)
            };
            post.stack.push(Ent::owned(v.clone(), Ty::ANY));
            let al = self.after_label(&post, insn, &first);
            self.emit(&format!(
                "if (likely(JS_VALUE_GET_TAG({x}) == JS_TAG_OBJECT && nat_ic_get(rt, ic + {k}, JS_VALUE_GET_OBJ({x}), {atom}, &{v}) && {cond})) {{ }} else {{"
            ));
            self.emit(&format!(
                "  sf->cur_pc = bc + {exc_pc}; {v} = nat_get_field_slow(ctx, ic + {k}, {x}, {atom}); if (unlikely(JS_IsException({v}))) goto {el};"
            ));
            self.clobber();
            self.emit(&format!("  if (unlikely(!({cond}))) goto {al};"));
            self.emit("}");
            if !keep {
                let o = self.pop();
                self.free_ent(&o, d - 1);
            }
            self.push(Ent::owned(v, to));
            return true;
        }
        self.emit(&format!(
            "if (likely(JS_VALUE_GET_TAG({x}) == JS_TAG_OBJECT && nat_ic_get(rt, ic + {k}, JS_VALUE_GET_OBJ({x}), {atom}, &{v}))) {{ {v} = JS_DupValue(ctx, {v}); }} else {{"
        ));
        self.emit(&format!(
            "  sf->cur_pc = bc + {exc_pc}; {v} = nat_get_field_slow(ctx, ic + {k}, {x}, {atom}); if (unlikely(JS_IsException({v}))) goto {el};"
        ));
        self.clobber();
        self.emit("}");
        if !keep {
            let o = self.pop();
            self.free_ent(&o, d - 1);
        }
        self.push(Ent::owned(v, Ty::ANY));
        true
    }

    /// `put_field` through a cache.
    fn field_put(&mut self, insn: &Insn) -> bool {
        let d = self.depth();
        let p = self.prof(insn.pos);
        let e = &self.st.stack[d - 2];
        if e.ty.repr() != Repr::Val
            || e.ty.k & K_OBJ == 0
            || p.mask[1] & K_OBJ == 0
            || !self.atom_is_name(insn.pos)
        {
            return false;
        }
        self.ownify_volatile();
        self.load_top(2);
        let val = self.pop();
        let obj = self.pop();
        let b = self.boxed(&val, d - 1);
        let Loc::Val { e: x, src } = obj.loc.clone() else {
            unreachable!()
        };
        let k = self.new_ic();
        let slot = self.tmp("JSValue *");
        let atom = format!("get_u32(bc + {})", insn.pos + 1);
        let first = if src.is_none() && !obj.ty.plain() {
            format!("JS_FreeValue(ctx, {x});")
        } else {
            String::new()
        };
        let state = self.st.clone();
        let el = self.exc_label(&state, insn.pos + 5, &first);
        self.emit(&format!(
            "if (likely(JS_VALUE_GET_TAG({x}) == JS_TAG_OBJECT && nat_ic_put(ic + {k}, JS_VALUE_GET_OBJ({x}), {atom}, &{slot}))) {{ set_value(ctx, {slot}, {b}); }} else {{"
        ));
        self.emit(&format!(
            "  sf->cur_pc = bc + {}; if (unlikely(nat_put_field_slow(ctx, ic + {k}, {x}, {atom}, {b}) < 0)) goto {el};",
            insn.pos + 5
        ));
        self.clobber();
        self.emit("}");
        self.free_ent(&obj, d - 2);
        true
    }

    /// A call of a builtin that the profile names and that has its work done in place.
    fn call_builtin(&mut self, insn: &Insn, method: bool) -> bool {
        let d = self.depth();
        let argc = insn.imm as usize;
        let Some(cname) = self.f.cfunc_names.get(&insn.pos) else {
            return false;
        };
        let Some(&(iname, cproto, sym, magic, arity)) = INTRINSICS.iter().find(|i| i.0 == cname)
        else {
            return false;
        };
        if argc != arity || d < argc + 1 + method as usize {
            return false;
        }
        let p = self.prof(insn.pos);
        let fi = d - argc - 1;
        if self.st.stack[fi].ty.repr() != Repr::Val {
            return false;
        }
        let mut plans = Vec::new();
        for i in 0..argc {
            let Some(pl) = self.num_plan(&self.st.stack[d - argc + i], p.mask[argc - 1 - i]) else {
                return false;
            };
            plans.push(pl);
        }
        self.load(fi);
        let Loc::Val { e: fx, .. } = self.st.stack[fi].loc.clone() else {
            unreachable!()
        };
        self.guard(&format!(
            "nat_is_cfunc({fx}, {cproto}, (void *){sym}, {magic})"
        ));
        let mut args = Vec::new();
        for (i, pl) in plans.into_iter().enumerate() {
            args.push(self.num_get(d - argc + i, pl));
        }
        let int_result = self.result_prof(insn).0 == K_INT;
        let res = match (iname, args.as_slice()) {
            ("Math.floor" | "Math.ceil" | "Math.trunc" | "Math.round", [Num::I(x)]) => {
                Ent::int(x.clone())
            }
            ("Math.imul", [a, b]) => {
                let x = self.as_i32(a);
                let y = self.as_i32(b);
                let t = self.tmp("int32_t");
                self.emit(&format!("{t} = (int32_t)((uint32_t){x} * (uint32_t){y});"));
                Ent::int(t)
            }
            ("Math.min" | "Math.max", [Num::I(x), Num::I(y)]) => {
                let t = self.tmp("int32_t");
                let op = if iname == "Math.min" { "<" } else { ">" };
                self.emit(&format!("{t} = {x} {op} {y} ? {x} : {y};"));
                Ent::int(t)
            }
            (_, a) => {
                let t = self.tmp("double");
                let call = match iname {
                    "Math.min" => "nat_math_min".to_string(),
                    "Math.max" => "nat_math_max".to_string(),
                    _ if EXACT_CFUNCS.contains(&sym) => sym.to_string(),
                    _ => format!("nat_opaque_{sym}"),
                };
                let list: Vec<String> = a.iter().map(Self::as_dbl).collect();
                self.emit(&format!("{t} = {call}({});", list.join(", ")));
                if int_result {
                    let ti = self.tmp("int32_t");
                    self.guard(&format!("nat_double_is_int32({t}, &{ti})"));
                    Ent::int(ti)
                } else {
                    Ent::dbl(t)
                }
            }
        };
        for _ in 0..argc {
            self.pop();
        }
        let f = self.pop();
        self.free_ent(&f, fi);
        if method {
            let t = self.pop();
            self.free_ent(&t, fi - 1);
        }
        self.push(res);
        true
    }

    /// A call, by the engine's entry for calls from native code. Only the operands of the
    /// call are written to the stack; what is below stays where it is.
    fn call_js(&mut self, insn: &Insn, method: bool) -> bool {
        let d = self.depth();
        let argc = insn.imm as usize;
        let n = argc + 1 + method as usize;
        if d < n {
            return false;
        }
        let base = d - n;
        self.ownify_volatile();
        for i in base..d {
            if !matches!(self.st.stack[i].loc, Loc::Mem) {
                let b = self.boxed(&self.st.stack[i], i);
                self.emit(&format!("stack_buf[{i}] = {b};"));
                self.st.stack[i].loc = Loc::Mem;
                self.st.stack[i].builtin = None;
            }
        }
        let state = self.st.clone();
        let el = self.exc_label(&state, insn.pos + insn.size, "");
        let ret = self.tmp("JSValue");
        let this = if method {
            format!("stack_buf[{base}]")
        } else {
            "JS_UNDEFINED".to_string()
        };
        self.emit(&format!(
            "sf->cur_pc = bc + {}; {ret} = js_native_call(ctx, stack_buf[{}], {this}, JS_UNDEFINED, {argc}, stack_buf + {});",
            insn.pos + insn.size,
            d - argc - 1,
            d - argc
        ));
        self.emit(&format!("if (unlikely(JS_IsException({ret}))) goto {el};"));
        for i in base..d {
            let e = self.st.stack[i].clone();
            // the function called may have put anything in its arguments
            if i >= d - argc || !e.ty.plain() {
                self.emit(&format!("JS_FreeValue(ctx, stack_buf[{i}]);"));
            }
        }
        self.st.stack.truncate(base);
        self.push(Ent::owned(ret, Ty::ANY));
        self.clobber();
        true
    }

    // ---- one instruction ----

    fn step(&mut self, idx: usize) {
        let insn = self.insns[idx].clone();
        let name = self.opname(&insn);
        let d = self.depth();
        let (n_pop, n_push) = (insn.n_pop as usize, insn.n_push as usize);
        if d < n_pop || d - n_pop + n_push > self.f.stack_size {
            self.err = Some(format!(
                "{name} at {} takes {n_pop} of {d} stack values and leaves {}, not within 0 and the stack size {}",
                insn.pos,
                d as i64 - n_pop as i64 + n_push as i64,
                self.f.stack_size
            ));
            self.dead = true;
            return;
        }
        self.cur = idx;
        self.pre = self.st.clone();
        self.deopt_label = None;
        let w = self.count(insn.pos);
        if self.emitting {
            let atom = self
                .f
                .atoms
                .get(&insn.pos)
                .map(|a| format!(" {:?}", a.display()))
                .unwrap_or_default();
            let atom = c_text(&atom);
            let _ = writeln!(self.out, "    /* {}: {name}{atom} */", insn.pos);
        }
        if w == 0
            || BAIL_OPS.contains(&name)
            || (self.f.func_kind != 0 && RETURN_OPS.contains(&name))
        {
            self.stats.bail += w;
            if w != 0 {
                *self.stats.bail_by_op.entry(name.to_string()).or_default() += w;
                // where native code is made to leave: not held against it
                self.planned_exit = true;
            }
            self.bail();
            self.planned_exit = false;
            if w != 0 && SUSPEND_OPS.contains(&name) {
                // what the frame is like when the interpreter has run the instruction
                let d = self.depth();
                self.st.stack.truncate(d - insn.n_pop as usize);
                for _ in 0..insn.n_push {
                    self.push(Ent::mem(Ty::ANY));
                }
                for e in self.st.stack.iter_mut() {
                    *e = Ent::mem(e.ty);
                }
                let next = insn.pos + insn.size;
                self.edge(next);
            }
            return;
        }
        let d = self.depth();
        let done = if self.generic.iter().any(|o| {
            o == name || (o == "all" && !name.starts_with("if_") && !name.starts_with("goto"))
        }) {
            false
        } else {
            match name {
                "push_i32" | "push_i8" | "push_i16" | "push_minus1" | "push_0" | "push_1"
                | "push_2" | "push_3" | "push_4" | "push_5" | "push_6" | "push_7" => {
                    self.push(Ent::int(format!("({})", insn.imm)));
                    true
                }
                "push_const" | "push_const8" => match self.f.cpool.get(insn.imm as usize) {
                    Some(Const::Int(v)) => {
                        self.push(Ent::int(format!("({v})")));
                        true
                    }
                    Some(Const::Float(v)) if v.is_finite() => {
                        self.push(Ent::dbl(format!("({v:e})")));
                        true
                    }
                    _ => false,
                },
                "undefined" => {
                    self.push(Ent::owned("JS_UNDEFINED".into(), Ty::of(K_UNDEF)));
                    true
                }
                "null" => {
                    self.push(Ent::owned("JS_NULL".into(), Ty::of(K_NULL)));
                    true
                }
                "push_true" => {
                    self.push(Ent::boolean("1".into()));
                    true
                }
                "push_false" => {
                    self.push(Ent::boolean("0".into()));
                    true
                }
                "drop" => {
                    let e = self.pop();
                    self.free_ent(&e, d - 1);
                    true
                }
                "dup" => {
                    let e = self.dup_ent(d - 1);
                    self.push(e);
                    true
                }
                "dup1" => {
                    // a b -> a a b
                    self.load_top(2);
                    let a2 = self.dup_ent(d - 2);
                    let b = self.pop();
                    self.push(a2);
                    self.push(b);
                    true
                }
                "dup2" => {
                    // a b -> a b a b
                    self.load_top(2);
                    let a2 = self.dup_ent(d - 2);
                    let b2 = self.dup_ent(d - 1);
                    self.push(a2);
                    self.push(b2);
                    true
                }
                "swap" => {
                    self.load_top(2);
                    self.st.stack.swap(d - 1, d - 2);
                    true
                }
                "nip" => {
                    // a b -> b
                    self.load_top(2);
                    let b = self.pop();
                    let a = self.pop();
                    self.free_ent(&a, d - 2);
                    self.push(b);
                    true
                }
                "insert2" => {
                    // obj a -> a obj a
                    self.load_top(2);
                    let a2 = self.dup_ent(d - 1);
                    self.st.stack.insert(d - 2, a2);
                    true
                }
                "insert3" => {
                    // obj prop a -> a obj prop a
                    self.load_top(3);
                    let a2 = self.dup_ent(d - 1);
                    self.st.stack.insert(d - 3, a2);
                    true
                }
                "perm3" => {
                    // obj a b -> a obj b
                    self.load_top(3);
                    self.st.stack.swap(d - 3, d - 2);
                    true
                }
                "perm4" => {
                    // obj prop a b -> a obj prop b
                    self.load_top(4);
                    let a = self.st.stack.remove(d - 2);
                    self.st.stack.insert(d - 4, a);
                    true
                }
                "rot3l" => {
                    // x a b -> a b x
                    self.load_top(3);
                    let x = self.st.stack.remove(d - 3);
                    self.push(x);
                    true
                }
                "rot3r" => {
                    // a b x -> x a b
                    self.load_top(3);
                    let x = self.pop();
                    self.st.stack.insert(d - 3, x);
                    true
                }
                "get_loc" | "get_loc8" | "get_loc0" | "get_loc1" | "get_loc2" | "get_loc3"
                | "get_loc_check" => {
                    let n = insn.imm as usize;
                    if self.lreg[n] {
                        self.read_local(n, name == "get_loc_check");
                        true
                    } else {
                        false
                    }
                }
                "put_loc" | "put_loc8" | "put_loc0" | "put_loc1" | "put_loc2" | "put_loc3"
                | "set_loc" | "set_loc8" | "set_loc0" | "set_loc1" | "set_loc2" | "set_loc3"
                | "put_loc_check" | "put_loc_check_init" => {
                    let n = insn.imm as usize;
                    if !self.lreg[n] {
                        false
                    } else {
                        let state = self.st.ls[n];
                        let ok = match name {
                            "put_loc_check" => state == LState::Assigned,
                            "put_loc_check_init" => state == LState::Tdz,
                            _ => true,
                        };
                        if ok {
                            self.write_local(n, name.starts_with("set_"));
                            true
                        } else {
                            // the interpreter's code checks; it works on the frame's slot
                            false
                        }
                    }
                }
                "set_loc_uninitialized" => {
                    let n = insn.imm as usize;
                    if !self.lreg[n] {
                        false
                    } else {
                        if self.local_repr(n) == Repr::Val {
                            // as calls inlined at compile time do: a temporary variable is
                            // cleared while the value read from it is on the stack
                            self.unalias_local(n, d);
                            let old_plain =
                                self.st.ls[n] != LState::Assigned && self.st.ls[n] != LState::Mixed;
                            if old_plain {
                                self.emit(&format!("lv{n} = JS_UNINITIALIZED;"));
                            } else {
                                let t = self.tmp("JSValue");
                                self.emit(&format!("{t} = lv{n}; lv{n} = JS_UNINITIALIZED; JS_FreeValue(ctx, {t});"));
                            }
                        } else {
                            self.emit(&format!("var_buf[{n}] = JS_UNINITIALIZED; lset{n} = 0;"));
                        }
                        self.st.ls[n] = LState::Tdz;
                        true
                    }
                }
                "inc_loc" | "dec_loc" | "add_loc" => self.loc_arith(&insn, name),
                "get_arg" | "get_arg0" | "get_arg1" | "get_arg2" | "get_arg3" => {
                    let n = insn.imm as usize;
                    if n < self.areg.len() && self.areg[n] {
                        let e = match self.aty[n].repr() {
                            Repr::Int => Ent::int(format!("ai{n}")),
                            Repr::Dbl => Ent::dbl(format!("ad{n}")),
                            Repr::Bool => Ent::boolean(format!("ai{n}")),
                            Repr::Val => Ent::borrowed(format!("av{n}"), self.aty[n], Src::Arg(n)),
                        };
                        self.push(e);
                        true
                    } else {
                        false
                    }
                }
                "goto" | "goto8" | "goto16" => {
                    self.jump(&insn, insn.target.unwrap());
                    true
                }
                "if_false" | "if_false8" => {
                    self.branch(&insn, false);
                    true
                }
                "if_true" | "if_true8" => {
                    self.branch(&insn, true);
                    true
                }
                "return" | "return_undef" => {
                    if name == "return" {
                        let e = self.pop();
                        let b = self.boxed(&e, d - 1);
                        self.emit(&format!("st->ret_val = {b};"));
                    } else {
                        self.emit("st->ret_val = JS_UNDEFINED;");
                    }
                    self.flush();
                    let nd = self.depth();
                    self.emit(&format!(
                        "st->sp = stack_buf + {nd}; NAT_RETURN_PC(bc + {}); goto ret_exit;",
                        insn.pos + 1
                    ));
                    self.dead = true;
                    true
                }
                "add" | "sub" | "mul" | "div" | "mod" | "and" | "or" | "xor" | "shl" | "sar"
                | "shr" | "lt" | "lte" | "gt" | "gte" | "eq" | "neq" | "strict_eq"
                | "strict_neq" => self.binary(&insn, name),
                "neg" | "plus" | "not" | "lnot" | "inc" | "dec" | "post_inc" | "post_dec" => {
                    self.unary(&insn, name)
                }
                "get_array_el" => self.element(&insn, 0, false),
                "get_array_el2" => self.element(&insn, 1, false),
                "get_array_el3" => self.element(&insn, 2, false),
                "put_array_el" => self.element(&insn, 0, true),
                "get_length" => {
                    self.get_length(&insn)
                        || self.field_get_atom(
                            &insn,
                            false,
                            "JS_ATOM_length".to_string(),
                            insn.pos + 1,
                            true,
                        )
                }
                "get_field2" => self.string_method(&insn) || self.field_get(&insn, true),
                "get_field" => self.field_get(&insn, false),
                "put_field" => self.field_put(&insn),
                "get_var" | "get_var_ref_check" => self.var_ref(&insn, true),
                "get_var_ref" | "get_var_ref0" | "get_var_ref1" | "get_var_ref2"
                | "get_var_ref3" => self.var_ref(&insn, false),
                "call_method" => self.call_builtin(&insn, true) || self.call_js(&insn, true),
                "call" | "call0" | "call1" | "call2" | "call3" => {
                    self.call_builtin(&insn, false) || self.call_js(&insn, false)
                }
                "call_method_char_code_at" => self.char_code_at(&insn),
                _ => false,
            }
        };
        if self.dead && !done {
            return;
        }
        if done {
            self.stats.spec += w;
            // an instruction counts as numeric work if what it left on the stack, or
            // took from it, is unboxed
            let top_unboxed = |st: &State| {
                st.stack
                    .last()
                    .is_some_and(|e| !matches!(e.loc, Loc::Mem | Loc::Val { .. }))
            };
            if top_unboxed(&self.st)
                || top_unboxed(&self.pre)
                || matches!(name, "inc_loc" | "dec_loc" | "add_loc")
            {
                self.stats.numeric += w;
            }
        } else {
            // whatever the special case started is not kept
            self.st = self.pre.clone();
            self.generic(&insn);
        }
    }

    fn run_block(&mut self, start: usize) {
        let bi = self.block_in[&start].clone();
        self.st = State {
            stack: Vec::new(),
            ls: bi.ls.clone(),
        };
        self.dead = false;
        if self.emitting {
            let _ = writeln!(self.out, "  B{start}:;");
        }
        for (d, t) in bi.stack.iter().enumerate() {
            let e = match t.repr() {
                Repr::Val => Ent::mem(*t),
                Repr::Int => {
                    let x = self.tmp("int32_t");
                    self.emit(&format!("{x} = si{d};"));
                    Ent::int(x)
                }
                Repr::Bool => {
                    let x = self.tmp("int32_t");
                    self.emit(&format!("{x} = si{d};"));
                    Ent::boolean(x)
                }
                Repr::Dbl => {
                    let x = self.tmp("double");
                    self.emit(&format!("{x} = sd{d};"));
                    Ent::dbl(x)
                }
            };
            self.st.stack.push(e);
        }
        let mut idx = self.idx_of[&start];
        loop {
            self.step(idx);
            if self.dead || self.restart && !self.emitting {
                return;
            }
            idx += 1;
            if idx >= self.insns.len() {
                // falling off the end is not valid bytecode
                self.cur = idx - 1;
                self.pre = self.st.clone();
                self.deopt_label = None;
                self.bail();
                return;
            }
            let npos = self.insns[idx].pos;
            if self.leaders.contains(&npos) {
                let e = self.edge(npos);
                self.emit(&format!("{{{e} goto B{npos}; }}"));
                return;
            }
        }
    }

    fn analyze(&mut self) -> Result<(), String> {
        for _round in 0..64 {
            self.restart = false;
            self.block_in.clear();
            self.work.clear();
            self.block_in.insert(
                0,
                BlockIn {
                    stack: Vec::new(),
                    ls: vec![LState::Unassigned; self.f.var_count],
                },
            );
            self.work.insert(0);
            let mut steps = 0;
            while let Some(&b) = self.work.iter().next() {
                self.work.remove(&b);
                steps += 1;
                if steps > 100_000 {
                    return Err("analysis does not converge".into());
                }
                if self.count(b) == 0 {
                    continue;
                }
                self.run_block(b);
                if let Some(e) = self.err.take() {
                    return Err(e);
                }
                if self.restart {
                    break;
                }
            }
            if !self.restart {
                return Ok(());
            }
        }
        Err("variable types do not converge".into())
    }

    /// For each loop the interpreter may be running when it offers the frame: the code that
    /// takes the frame over if its variables and stack are what the loop's code expects,
    /// and changes nothing if not.
    fn loop_entries(&self) -> Vec<(usize, String)> {
        let mut res = Vec::new();
        for &pos in &self.loop_heads {
            let Some(bi) = self.block_in.get(&pos) else {
                continue;
            };
            if self.count(pos) == 0 {
                continue;
            }
            let no = "return JS_NATIVE_REFUSED;";
            let mut c = String::new();
            let _ = writeln!(c, "  O{pos}:");
            let _ = writeln!(c, "    if (st->sp != stack_buf + {}) {no}", bi.stack.len());
            for (d, t) in bi.stack.iter().enumerate() {
                let v = format!("stack_buf[{d}]");
                match t.repr() {
                    Repr::Val => {
                        if *t != Ty::ANY {
                            let _ = writeln!(c, "    if (!{}) {no}", enter_is(&v, t.k, t.cls));
                        }
                    }
                    Repr::Int => {
                        let _ = writeln!(c, "    if (JS_VALUE_GET_TAG({v}) != JS_TAG_INT) {no}\n    si{d} = JS_VALUE_GET_INT({v});");
                    }
                    Repr::Bool => {
                        let _ = writeln!(c, "    if (JS_VALUE_GET_TAG({v}) != JS_TAG_BOOL) {no}\n    si{d} = JS_VALUE_GET_INT({v});");
                    }
                    Repr::Dbl => {
                        let _ = writeln!(
                            c,
                            "    if (!nat_is_number({v})) {no}\n    sd{d} = nat_to_double({v});"
                        );
                    }
                }
            }
            // the slots whose values the variables take, given up once the entry is taken
            let mut taken = String::new();
            for n in 0..self.f.var_count {
                if !self.lreg[n] {
                    continue;
                }
                let v = format!("var_buf[{n}]");
                let state = bi.ls[n];
                let repr = self.local_repr(n);
                if state == LState::Unassigned || state == LState::Tdz {
                    let test = if state == LState::Tdz {
                        "JS_IsUninitialized"
                    } else {
                        "JS_IsUndefined"
                    };
                    let _ = writeln!(c, "    if (!{test}({v})) {no}");
                    if repr == Repr::Val {
                        let _ = writeln!(c, "    lv{n} = {v};");
                    } else {
                        let _ = writeln!(c, "    lset{n} = 0;");
                    }
                    continue;
                }
                let (is, get, var) = match repr {
                    Repr::Int => (
                        format!("JS_VALUE_GET_TAG({v}) == JS_TAG_INT"),
                        format!("JS_VALUE_GET_INT({v})"),
                        "li",
                    ),
                    Repr::Bool => (
                        format!("JS_VALUE_GET_TAG({v}) == JS_TAG_BOOL"),
                        format!("JS_VALUE_GET_INT({v})"),
                        "li",
                    ),
                    Repr::Dbl => (
                        format!("nat_is_number({v})"),
                        format!("nat_to_double({v})"),
                        "ld",
                    ),
                    Repr::Val => {
                        let lt = self.lty[n];
                        let k = if lt.k == 0 { K_ANY } else { lt.k };
                        let k = if state == LState::Assigned {
                            k & !K_OTHER
                        } else {
                            k | K_UNDEF | K_OTHER
                        };
                        let _ = writeln!(
                            c,
                            "    if (!{}) {no}\n    lv{n} = {v};",
                            enter_is(&v, k, lt.cls)
                        );
                        let _ = write!(taken, " {v} = JS_UNDEFINED;");
                        if self.local_ta(n).is_some() {
                            let _ = writeln!(
                                c,
                                "    if (JS_VALUE_GET_TAG(lv{n}) == JS_TAG_OBJECT) {{ lp{n} = nat_ta_ptr(lv{n}); ll{n} = nat_ta_len(lv{n}); }}"
                            );
                        } else if self.local_str(n) {
                            let _ = writeln!(
                                c,
                                "    if (JS_VALUE_GET_TAG(lv{n}) == JS_TAG_STRING) {{ ls{n} = JS_VALUE_GET_STRING(lv{n}); lsl{n} = ls{n}->len; }}"
                            );
                        }
                        continue;
                    }
                };
                if state == LState::Assigned {
                    let _ = writeln!(
                        c,
                        "    if (!({is})) {no}\n    {var}{n} = {get}; lset{n} = 1;"
                    );
                } else {
                    let _ = writeln!(
                        c,
                        "    if ({is}) {{ {var}{n} = {get}; lset{n} = 1; }} else if (JS_IsUndefined({v}) || JS_IsUninitialized({v})) lset{n} = 0; else {no}"
                    );
                }
            }
            let _ = writeln!(c, "   {taken} goto B{pos};");
            res.push((pos, c));
        }
        res
    }

    fn emit_all(&mut self) -> String {
        self.emitting = true;
        self.stats = Stats::default();
        let blocks: Vec<usize> = self.block_in.keys().copied().collect();
        for b in blocks {
            if self.count(b) == 0 {
                // never ran while profiling: the interpreter takes it
                let bi = self.block_in[&b].clone();
                let _ = writeln!(self.out, "  B{b}:;");
                self.st = State {
                    stack: Vec::new(),
                    ls: bi.ls.clone(),
                };
                for (d, t) in bi.stack.iter().enumerate() {
                    let e = match t.repr() {
                        Repr::Val => Ent::mem(*t),
                        Repr::Int => Ent::int(format!("si{d}")),
                        Repr::Bool => Ent::boolean(format!("si{d}")),
                        Repr::Dbl => Ent::dbl(format!("sd{d}")),
                    };
                    self.st.stack.push(e);
                }
                self.cur = self.idx_of[&b];
                self.pre = self.st.clone();
                self.deopt_label = None;
                self.dead = false;
                self.bail();
            } else {
                self.run_block(b);
            }
        }
        let f = self.f;
        let mut s = String::new();
        let _ = writeln!(
            s,
            "/* {} ({}:{}:{}), id {} */",
            c_text(&f.name),
            c_text(&f.file),
            f.line,
            f.col,
            f.id
        );
        let _ = writeln!(
            s,
            "static int {}(JSContext *ctx, JSNativeState *st)\n{{",
            self.name
        );
        s.push_str("    JSValue *const arg_buf = st->arg_buf, *const var_buf = st->var_buf, *const stack_buf = st->stack_buf;\n");
        s.push_str("    const uint8_t *const bc = st->b->byte_code_buf;\n");
        s.push_str("    JSRuntime *const rt = ctx->rt;\n");
        if self.nic != 0 {
            s.push_str("    JSNativeIC *const ic = nat_ics(rt, st->b);\n");
        }
        s.push_str(
            "    JSStackFrame *const sf = st->sf; JSVarRef **const var_refs = st->var_refs; int nat_rc;\n",
        );
        let max_depth = f.stack_size;
        for d in 0..max_depth {
            let _ = writeln!(s, "    int32_t si{d}; double sd{d};");
        }
        for n in 0..f.var_count {
            if !self.lreg[n] {
                continue;
            }
            let vn = c_text(&f.vardefs[f.arg_count + n].name);
            match self.local_repr(n) {
                Repr::Int | Repr::Bool => {
                    let _ = writeln!(s, "    int32_t li{n} = 0; int lset{n} = 0; /* {vn} */");
                }
                Repr::Dbl => {
                    let _ = writeln!(s, "    double ld{n} = 0; int lset{n} = 0; /* {vn} */");
                }
                Repr::Val => {
                    let _ = writeln!(s, "    JSValue lv{n} = JS_UNDEFINED; /* {vn} */");
                    if self.local_ta(n).is_some() {
                        let _ = writeln!(s, "    void *lp{n} = NULL; uint32_t ll{n} = 0;");
                    } else if self.local_str(n) {
                        let _ = writeln!(s, "    JSString *ls{n} = NULL; uint32_t lsl{n} = 0;");
                    }
                }
            }
        }
        for (t, n) in &self.decls {
            let _ = writeln!(s, "    {t} {n};");
        }
        // arguments
        let mut entry_guards = String::new();
        for n in 0..f.arg_count {
            if !self.areg[n] {
                continue;
            }
            let vn = c_text(&f.vardefs[n].name);
            let t = self.aty[n];
            let _ = writeln!(s, "    JSValue av{n} = arg_buf[{n}]; /* {vn} */");
            if t != Ty::ANY {
                let c = self.kind_cond(&format!("av{n}"), Ty::ANY, t);
                let _ = writeln!(entry_guards, "    if (unlikely(!({c}))) goto D_entry;");
            }
            match t.repr() {
                Repr::Int | Repr::Bool => {
                    let _ = writeln!(s, "    int32_t ai{n};");
                    let _ = writeln!(entry_guards, "    ai{n} = JS_VALUE_GET_INT(av{n});");
                }
                Repr::Dbl => {
                    let _ = writeln!(s, "    double ad{n};");
                    let _ = writeln!(entry_guards, "    ad{n} = nat_to_double(av{n});");
                }
                Repr::Val => {
                    if self.arg_ta(n).is_some() {
                        let _ = writeln!(s, "    void *ap{n}; uint32_t al{n};");
                        let _ = writeln!(
                            entry_guards,
                            "    ap{n} = nat_ta_ptr(av{n}); al{n} = nat_ta_len(av{n});"
                        );
                    } else if self.arg_str(n) {
                        let _ = writeln!(s, "    JSString *as{n}; uint32_t asl{n};");
                        let _ = writeln!(
                            entry_guards,
                            "    as{n} = JS_VALUE_GET_STRING(av{n}); asl{n} = as{n}->len;"
                        );
                    }
                }
            }
        }
        s.push_str(&entry_guards);
        let enters = self.loop_entries();
        s.push_str("    if (unlikely(st->enter_pos != 0)) {\n        switch (st->enter_pos) {\n");
        for (pos, _) in &enters {
            let _ = writeln!(s, "        case {}: goto O{pos};", pos + 1);
        }
        s.push_str("        default: return JS_NATIVE_REFUSED;\n        }\n    }\n");
        s.push_str("    goto B0;\n");
        s.push_str(&self.out);
        s.push_str("    /* from the interpreter, at a loop */\n");
        for (_, code) in &enters {
            s.push_str(code);
        }
        s.push_str("    /* exits */\n");
        s.push_str("  D_entry: if (st->enter_pos != 0) return JS_NATIVE_REFUSED; st->sp = stack_buf; st->pc = bc + 1; return JS_NATIVE_RESUME;\n");
        // the exits are never worth their size: calls where other code has the work inline
        s.push_str(
            &self
                .cold
                .replace("JS_FreeValue(ctx, ", "nat_free(ctx, ")
                .replace("JS_DupValue(ctx, ", "nat_dup(ctx, ")
                .replace("nat_new_number(ctx, ", "nat_new_number_o(ctx, "),
        );
        let mut back = String::new();
        for n in 0..f.var_count {
            if self.lreg[n] && self.local_repr(n) == Repr::Val {
                let _ = write!(back, " var_buf[{n}] = lv{n};");
            }
        }
        let unboxed = self
            .unboxed_locals_back()
            .replace("nat_new_number(ctx, ", "nat_new_number_o(ctx, ");
        let _ = writeln!(
            s,
            "  resume_exit: nat_rc = JS_NATIVE_RESUME; goto leave_exit;"
        );
        let _ = writeln!(
            s,
            "  handover_exit: nat_rc = JS_NATIVE_HANDOVER; goto leave_exit;"
        );
        let _ = writeln!(s, "  poll_exit: nat_rc = JS_NATIVE_POLL; goto leave_exit;");
        let _ = writeln!(s, "  exc_exit: nat_rc = JS_NATIVE_EXCEPTION;");
        let _ = writeln!(s, "  leave_exit:{unboxed}{back} return nat_rc;");
        let _ = writeln!(s, "  ret_exit:{back} return JS_NATIVE_RETURN;");
        s.push_str("}\n\n");
        s
    }
}

/// The C function `name` for `f`, with the instructions of the opcodes `generic` (`all`: of all
/// but the jumps) left to the interpreter's code; the generic instructions it calls are added to
/// `used_generic`.
pub fn compile<'a>(
    prog: &'a Program,
    f: &'a Func,
    name: String,
    used_generic: &'a mut BTreeSet<String>,
    generic: &'a [String],
) -> Result<Output, String> {
    if f.has_breakpoints {
        return Err("has breakpoints".into());
    }
    if f.stack_size > MAX_STACK_SIZE {
        return Err(format!(
            "a stack of {} values, more than {MAX_STACK_SIZE}",
            f.stack_size
        ));
    }
    let table = &prog.tables[f.table];
    let insns = decode(table, f)?;
    let mut idx_of = HashMap::new();
    for (i, insn) in insns.iter().enumerate() {
        idx_of.insert(insn.pos, i);
    }
    let ops_used = insns.iter().map(|i| i.op).collect();
    let opname = |i: &Insn| table.ops[i.op].name.as_str();
    if insns.iter().any(|i| KERNEL_OPS.contains(&opname(i))) {
        return Err("a native kernel (Q86) runs it".into());
    }
    if let Some(i) = insns.iter().find(|i| !handled(opname(i))) {
        return Err(format!(
            "opcode {}, which the translator does not handle",
            opname(i)
        ));
    }
    let last = insns.last().map_or("nothing", opname);
    if !NO_FALL_THROUGH.contains(&last) {
        return Err(format!(
            "the bytecode ends with {last}, which can go on past its end"
        ));
    }
    // what cannot be kept out of the frame
    let whole_frame = insns.iter().any(|i| {
        matches!(
            opname(i),
            "eval"
                | "apply_eval"
                | "with_get_var"
                | "with_put_var"
                | "with_delete_var"
                | "with_make_ref"
                | "with_get_ref"
                | "make_loc_ref"
                | "make_arg_ref"
                | "import"
        )
    });
    let uses_arguments = insns
        .iter()
        .any(|i| matches!(opname(i), "special_object" | "rest"));
    let mut lreg: Vec<bool> = (0..f.var_count)
        .map(|n| !whole_frame && !f.vardefs[f.arg_count + n].captured)
        .collect();
    let mut areg: Vec<bool> = (0..f.arg_count)
        .map(|n| !whole_frame && !uses_arguments && !f.vardefs[n].captured)
        .collect();
    let mut leaders = BTreeSet::new();
    let mut loop_heads = BTreeSet::new();
    leaders.insert(0);
    for i in &insns {
        let name = opname(i);
        let fmt = table.ops[i.op].fmt.as_str();
        if let Some(t) = i.target {
            if !idx_of.contains_key(&t) {
                return Err(format!("jump into an instruction at {}", i.pos));
            }
            if name != "catch" && name != "gosub" && !name.starts_with("with_") {
                leaders.insert(t);
            }
            leaders.insert(i.pos + i.size);
        }
        if matches!(
            name,
            "return" | "return_undef" | "throw" | "tail_call" | "tail_call_method" | "ret"
        ) || SUSPEND_OPS.contains(&name)
        {
            leaders.insert(i.pos + i.size);
        }
        if let (Some(t), "goto" | "goto8" | "goto16") = (i.target, name) {
            if t <= i.pos {
                loop_heads.insert(t);
            }
        }
        if matches!(fmt, "arg" | "none_arg") && !name.starts_with("get_arg") {
            let n = i.imm as usize;
            if n < areg.len() {
                areg[n] = false;
            }
        }
        if matches!(fmt, "loc" | "loc8" | "none_loc") && (i.imm as usize) >= f.var_count {
            return Err("variable index out of range".into());
        }
        if matches!(name, "close_loc") {
            let n = i.imm as usize;
            lreg[n] = false;
        }
    }
    // what the profile saw of each argument where it is read
    let mut aty = vec![Ty::ANY; f.arg_count];
    for n in 0..f.arg_count {
        if !areg[n] {
            continue;
        }
        let (mut k, mut cls, mut seen) = (0u16, 0u16, false);
        for i in &insns {
            if opname(i).starts_with("get_arg") && i.imm as usize == n {
                let p = f.prof.get(&(i.pos + i.size)).copied().unwrap_or_default();
                if f.prof.get(&i.pos).map_or(0, |p| p.count) == 0 || p.count == 0 {
                    continue;
                }
                k |= p.mask[0];
                if p.mask[0] & K_OBJ != 0 {
                    cls = if !seen || cls == p.cls[0] {
                        p.cls[0]
                    } else {
                        CLS_SEVERAL
                    };
                    seen = true;
                }
            }
        }
        aty[n] = Ty { k, cls };
    }
    let mut cx = Cx {
        ops: &table.ops,
        f,
        insns,
        idx_of,
        leaders,
        block_in: BTreeMap::new(),
        work: BTreeSet::new(),
        lty: vec![Ty::NONE; f.var_count],
        lforce: vec![false; f.var_count],
        lreg,
        areg,
        aty: vec![Ty::ANY; f.arg_count],
        restart: false,
        emitting: false,
        out: String::new(),
        cold: String::new(),
        decls: Vec::new(),
        ntmp: 0,
        nlabel: 0,
        st: State {
            stack: Vec::new(),
            ls: Vec::new(),
        },
        pre: State {
            stack: Vec::new(),
            ls: Vec::new(),
        },
        cur: 0,
        deopt_label: None,
        dead: false,
        used_generic,
        generic,
        stats: Stats::default(),
        name,
        err: None,
        planned_exit: false,
        loop_heads,
        nic: 0,
    };
    for (n, &t) in aty.iter().enumerate().take(f.arg_count) {
        cx.aty[n] = if t.k == 0 {
            Ty::ANY
        } else {
            cx.narrow(Ty::ANY, t.k, t.cls).unwrap_or(Ty::ANY)
        };
    }
    if cx.count(0) == 0 {
        return Err("never ran".into());
    }
    cx.analyze()?;
    let code = cx.emit_all();
    Ok(Output {
        code,
        stats: cx.stats,
        ic_count: cx.nic,
        ops_used,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(names: &[&str]) -> OpTable {
        OpTable {
            ops: names
                .iter()
                .map(|n| {
                    let (size, n_pop, n_push, fmt) = special_shape(n).unwrap_or((1, 0, 0, "none"));
                    OpInfo {
                        name: n.to_string(),
                        size,
                        n_pop,
                        n_push,
                        fmt: fmt.into(),
                    }
                })
                .collect(),
            breakpoint: None,
        }
    }

    #[test]
    fn an_opcode_that_step_handles_with_another_shape_is_an_error() {
        assert!(SPECIAL_OPS.iter().all(|n| special_shape(n).is_some()));
        let all = [SPECIAL_OPS, GENERIC_OPS, BAIL_OPS, KERNEL_OPS].concat();
        let names: Vec<&str> = all.iter().copied().filter(|&n| n != "breakpoint").collect();
        for name in ["if_true8", "perm4", "get_array_el2", "get_loc"] {
            let change = |o: &mut OpInfo| match name {
                "if_true8" => o.fmt = "u8".into(),
                "perm4" => o.n_pop = 0,
                "get_array_el2" => o.n_push = 1,
                _ => o.size = 2,
            };
            let mut t = table(&names);
            change(t.ops.iter_mut().find(|o| o.name == name).unwrap());
            let e = check_ops(&t).unwrap_err();
            assert!(e.starts_with(&format!("opcode {name} ")), "{e}");
            // also where another entry of the table has the name and the right shape
            let mut t = table(&names);
            let mut o = t.ops.iter().find(|o| o.name == name).unwrap().clone();
            change(&mut o);
            t.ops.push(o);
            assert!(check_ops(&t).is_err());
        }
    }

    #[test]
    fn opcodes_the_translator_does_not_know_are_reported() {
        let all = [SPECIAL_OPS, GENERIC_OPS, BAIL_OPS, KERNEL_OPS].concat();
        let mut names: Vec<&str> = all.iter().copied().filter(|&n| n != "breakpoint").collect();
        assert_eq!(check_ops(&table(&names)).unwrap(), Vec::<&str>::new());
        names.push("new_op");
        assert_eq!(check_ops(&table(&names)).unwrap(), vec!["new_op"]);
        names.retain(|&n| n != "add");
        assert!(check_ops(&table(&names)).unwrap_err().contains("add"));
    }

    #[test]
    fn profile_text_cannot_end_a_comment_or_a_string() {
        assert_eq!(c_text("f x.js:1:2 $_0'"), "f x.js:1:2 $_0'");
        for s in [
            "a*/b",
            "a\\\nb",
            "a\\",
            "a??/\nb",
            "a\"b",
            "a\r\n#define x",
            "\u{2028}é",
        ] {
            let t = c_text(s);
            assert_eq!(t.chars().count(), s.chars().count());
            assert!(
                t.chars()
                    .all(|c| (' '..='~').contains(&c) && !"*/\\?\"".contains(c)),
                "{t:?}"
            );
        }
    }

    /// A program of one function with the bytecode `ops` (of `push_0`, `drop`, `add`,
    /// `return_undef`, `native_kernel`, `await` and `if_false8` with its operand), all of which
    /// ran, and a stack of `stack_size` values.
    fn program(ops: &[(&str, &[u8])], stack_size: usize) -> Program {
        let table = [
            ("push_0", 0, 1, "none"),
            ("drop", 1, 0, "none"),
            ("add", 2, 1, "none"),
            ("return_undef", 0, 0, "none"),
            ("native_kernel", 0, 0, "none"),
            ("await", 1, 1, "none"),
            ("if_false8", 1, 0, "label8"),
        ];
        let opcodes: Vec<String> = table
            .iter()
            .map(|(n, pop, push, fmt)| {
                let size = if *fmt == "label8" { 2 } else { 1 };
                format!("[\"{n}\",{size},{pop},{push},\"{fmt}\"]")
            })
            .collect();
        let (mut bytecode, mut prof) = (String::new(), Vec::new());
        for (o, operand) in ops {
            prof.push(format!("[{},1,0,0,0,0,0,0,0,null]", bytecode.len() / 2));
            let op = table.iter().position(|t| t.0 == *o).unwrap() as u8;
            for b in [op].iter().chain(operand.iter()) {
                bytecode.push_str(&format!("{b:02x}"));
            }
        }
        let text = format!(
            "{{\"version\":1,\"engine\":\"0123456789abcdef\",\"nan_boxing\":1,\"debugger\":0,\"little_endian\":1,\"opcodes\":[{}],\"functions\":[{{\"id\":0,\"fp\":\"0000000000000001\",\"sha\":\"{}\",\"name\":\"f\",\"file\":\"f.js\",\"line\":1,\"col\":1,\"js_mode\":0,\"func_kind\":0,\"arg_count\":0,\"var_count\":0,\"stack_size\":{stack_size},\"var_ref_count\":0,\"bytecode\":\"{bytecode}\",\"atoms\":{{}},\"cpool\":[],\"vardefs\":[],\"closure_vars\":[],\"closure_var_count\":0,\"prof\":[{}],\"has_breakpoints\":0,\"derived_class_constructor\":0,\"need_home_object\":0,\"simple_parameter_list\":1,\"arguments_allowed\":1}}]}}",
            opcodes.join(","),
            "00".repeat(16),
            prof.join(",")
        );
        crate::model::load(&text).unwrap()
    }

    fn try_compile(ops: &[&str], stack_size: usize) -> Result<Output, String> {
        let ops: Vec<(&str, &[u8])> = ops.iter().map(|&o| (o, &[][..])).collect();
        let p = program(&ops, stack_size);
        compile(&p, &p.funcs[0], "nat_f0".into(), &mut BTreeSet::new(), &[])
    }

    #[test]
    fn stack_depths_out_of_range_are_refused() {
        assert!(try_compile(&["push_0", "push_0", "add", "drop", "return_undef"], 2).is_ok());
        for (ops, stack_size, what) in [
            (&["drop", "return_undef"][..], 1, "drop at 0 takes 1 of 0"),
            (
                &["push_0", "add", "return_undef"][..],
                1,
                "add at 1 takes 2 of 1",
            ),
            (&["push_0", "push_0", "return_undef"][..], 1, "push_0 at 1"),
            (
                &["push_0", "drop", "return_undef"][..],
                1025,
                "more than 1024",
            ),
        ] {
            let e = try_compile(ops, stack_size).err().unwrap();
            assert!(e.contains(what), "{ops:?}: {e}");
        }
    }

    #[test]
    fn bytecode_that_can_go_on_past_its_end_is_refused() {
        let p = program(&[("push_0", &[]), ("if_false8", &[0xfe])], 1);
        let e = compile(&p, &p.funcs[0], "nat_f0".into(), &mut BTreeSet::new(), &[])
            .err()
            .unwrap();
        assert!(e.contains("ends with if_false8"), "{e}");
        for (ops, last) in [
            (&["push_0", "await"][..], "await"),
            (&["push_0"][..], "push_0"),
        ] {
            let e = try_compile(ops, 1).err().unwrap();
            assert!(e.contains(&format!("ends with {last}")), "{e}");
        }
        assert!(try_compile(&["push_0", "await", "drop", "return_undef"], 1).is_ok());
    }

    #[test]
    fn instructions_can_be_left_to_the_interpreter_s_code() {
        let ops: [(&str, &[u8]); 5] = [
            ("push_0", &[]),
            ("push_0", &[]),
            ("add", &[]),
            ("drop", &[]),
            ("return_undef", &[]),
        ];
        let p = program(&ops, 2);
        let all = ["add", "drop", "push_0", "return_undef"];
        for (generic, used) in [(&[][..], &[][..]), (&["add"], &["add"]), (&["all"], &all)] {
            let generic: Vec<String> = generic.iter().map(|s| s.to_string()).collect();
            let mut g = BTreeSet::new();
            compile(&p, &p.funcs[0], "nat_f0".into(), &mut g, &generic).unwrap();
            assert_eq!(g.iter().collect::<Vec<_>>(), used.to_vec());
        }
    }

    #[test]
    fn only_opcodes_that_are_no_jumps_can_be_left_to_the_interpreter_s_code() {
        let t = table(&["add", "goto8", "if_false8"]);
        let generic =
            |names: &[&str]| -> Vec<String> { names.iter().map(|s| s.to_string()).collect() };
        assert!(check_generic(&t, &generic(&["add", "all"])).is_ok());
        for name in ["goto8", "if_false8"] {
            let e = check_generic(&t, &generic(&["add", name])).unwrap_err();
            assert!(e.contains("a jump"), "{e}");
        }
        let e = check_generic(&t, &generic(&["ad"])).unwrap_err();
        assert!(e.contains("not an opcode"), "{e}");
    }

    #[test]
    fn a_function_with_a_native_kernel_gets_no_code() {
        let e = try_compile(&["native_kernel", "return_undef"], 1)
            .err()
            .unwrap();
        assert!(e.contains("native kernel"), "{e}");
    }

    #[test]
    fn math_functions_that_round_as_their_library_does_are_called_through_opaque_pointers() {
        let rt = include_str!("../../../servo-quickjs/quickjs/quickjs-native-rt.h");
        for &(name, cproto, sym, _, _) in INTRINSICS {
            let opaque = match cproto {
                "JS_CFUNC_f_f" => format!("NAT_OPAQUE_F_F({sym})"),
                "JS_CFUNC_f_f_f" => format!("NAT_OPAQUE_F_F_F({sym})"),
                _ => continue,
            };
            assert_eq!(rt.contains(&opaque), !EXACT_CFUNCS.contains(&sym), "{name}");
        }
    }
}
