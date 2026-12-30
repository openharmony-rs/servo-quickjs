//! The profile as the engine writes it (`JS_DumpNativeProfile`), and decoded instructions.

use std::collections::{HashMap, HashSet};

use crate::hash;
use crate::json::{self, Json};

pub const K_INT: u16 = 1 << 0;
pub const K_FLOAT: u16 = 1 << 1;
pub const K_BOOL: u16 = 1 << 2;
pub const K_NULL: u16 = 1 << 3;
pub const K_UNDEF: u16 = 1 << 4;
pub const K_STR8: u16 = 1 << 5;
pub const K_STR16: u16 = 1 << 6;
// 1 << 7 to 1 << 9: ropes, symbols and BigInts, which nothing is specialised for.
pub const K_OBJ: u16 = 1 << 10;
pub const K_SLOW_ARRAY: u16 = 1 << 11;
pub const K_OTHER: u16 = 1 << 15;
pub const K_NUM: u16 = K_INT | K_FLOAT;
pub const K_STR: u16 = K_STR8 | K_STR16;
pub const K_ANY: u16 = 0x87ff;
/// Kinds without a reference count.
pub const K_PLAIN: u16 = K_INT | K_FLOAT | K_BOOL | K_NULL | K_UNDEF | K_OTHER;
/// The engine's names of the kinds (`JS_NATIVE_T_x`), by which the generated code uses them.
pub const KIND_NAMES: &[(u16, &str)] = &[
    (K_INT, "JS_NATIVE_T_INT"),
    (K_FLOAT, "JS_NATIVE_T_FLOAT"),
    (K_BOOL, "JS_NATIVE_T_BOOL"),
    (K_NULL, "JS_NATIVE_T_NULL"),
    (K_UNDEF, "JS_NATIVE_T_UNDEFINED"),
    (K_STR8, "JS_NATIVE_T_STRING8"),
    (K_STR16, "JS_NATIVE_T_STRING16"),
    (1 << 7, "JS_NATIVE_T_ROPE"),
    (1 << 8, "JS_NATIVE_T_SYMBOL"),
    (1 << 9, "JS_NATIVE_T_BIGINT"),
    (K_OBJ, "JS_NATIVE_T_OBJECT"),
    (K_SLOW_ARRAY, "JS_NATIVE_T_SLOW_ARRAY"),
    (K_OTHER, "JS_NATIVE_T_OTHER"),
];

/// The classes the translator knows: the name in a profile's table, and the engine's name.
/// A class is numbered by its place here, from 1; the numbers of a profile are translated to
/// these when it is read, so that profiles of engines that number classes otherwise agree,
/// and the generated code uses the engine's names.
pub const CLASSES: &[(&str, &str)] = &[
    ("array", "JS_CLASS_ARRAY"),
    ("uint8c", "JS_CLASS_UINT8C_ARRAY"),
    ("int8", "JS_CLASS_INT8_ARRAY"),
    ("uint8", "JS_CLASS_UINT8_ARRAY"),
    ("int16", "JS_CLASS_INT16_ARRAY"),
    ("uint16", "JS_CLASS_UINT16_ARRAY"),
    ("int32", "JS_CLASS_INT32_ARRAY"),
    ("uint32", "JS_CLASS_UINT32_ARRAY"),
    ("float16", "JS_CLASS_FLOAT16_ARRAY"),
    ("float32", "JS_CLASS_FLOAT32_ARRAY"),
    ("float64", "JS_CLASS_FLOAT64_ARRAY"),
    ("bytecode_function", "JS_CLASS_BYTECODE_FUNCTION"),
    ("c_function", "JS_CLASS_C_FUNCTION"),
    ("object", "JS_CLASS_OBJECT"),
];
/// Objects of several classes.
pub const CLS_SEVERAL: u16 = 0xffff;
/// Objects of one class that is not in `CLASSES`.
pub const CLS_UNKNOWN: u16 = 0xfffe;

/// The number of the class named `name` in `CLASSES`.
pub fn class(name: &str) -> u16 {
    CLASSES
        .iter()
        .position(|c| c.0 == name)
        .map_or(CLS_UNKNOWN, |i| i as u16 + 1)
}

/// The engine's name of a class of `CLASSES`.
pub fn class_c_name(cls: u16) -> Option<&'static str> {
    CLASSES.get((cls as usize).wrapping_sub(1)).map(|c| c.1)
}

#[derive(Clone, PartialEq, Debug)]
pub struct OpInfo {
    pub name: String,
    pub size: usize,
    pub n_pop: i32,
    pub n_push: i32,
    pub fmt: String,
}

/// The opcodes of the engine that wrote a profile.
pub struct OpTable {
    pub ops: Vec<OpInfo>,
    /// The place of `breakpoint`, which builds with the debugger have.
    pub breakpoint: Option<usize>,
}

impl OpTable {
    /// The opcode as the engine hashes it: without `breakpoint` (`JS_NATIVE_NORM_OP`), so that
    /// builds with and without the debugger agree.
    pub fn norm(&self, op: usize) -> usize {
        match self.breakpoint {
            Some(b) if op > b => op - 1,
            _ => op,
        }
    }

    fn normalized(&self) -> impl Iterator<Item = &OpInfo> {
        self.ops.iter().filter(|o| o.name != "breakpoint")
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Prof {
    pub count: u64,
    pub mask: [u16; 3],
    /// Classes as numbered in `CLASSES`, or 0, `CLS_SEVERAL`, `CLS_UNKNOWN`.
    pub cls: [u16; 3],
}

pub struct VarDef {
    pub name: String,
    pub captured: bool,
    pub lexical: bool,
    pub is_const: bool,
    pub kind: u8,
    pub ref_idx: u16,
}

pub struct ClosureVar {
    pub ty: u8,
    pub idx: u16,
    pub lexical: bool,
    pub is_const: bool,
    pub kind: u8,
}

/// An atom as the engine hashes it.
pub enum Atom {
    Int(u32),
    Str {
        ty: u8,
        wide: bool,
        chars: Vec<u16>,
    },
    /// Not an atom of the runtime.
    Free,
}

impl Atom {
    /// The text of an atom that is a string, not a symbol or an index.
    pub fn name(&self) -> Option<String> {
        match self {
            Atom::Str { ty, chars, .. } if *ty as i64 == hash::ATOM_TYPE_STRING => {
                Some(String::from_utf16_lossy(chars))
            }
            _ => None,
        }
    }

    /// For comments.
    pub fn display(&self) -> String {
        match self {
            Atom::Int(v) => v.to_string(),
            Atom::Str { chars, .. } => String::from_utf16_lossy(chars),
            Atom::Free => String::new(),
        }
    }
}

pub enum Const {
    Int(i32),
    Float(f64),
    Str {
        wide: bool,
        chars: Vec<u16>,
    },
    Func {
        len: u32,
        args: u16,
    },
    /// A value of another tag, which the code does not use.
    Other(i32),
}

pub struct Func {
    pub id: usize,
    /// The opcode table of the profile it is from (`Program::tables`).
    pub table: usize,
    pub fp: u64,
    /// The first 16 bytes of the SHA-256 the engine computed.
    pub sha: [u8; 16],
    pub name: String,
    pub file: String,
    pub line: i64,
    pub col: i64,
    pub js_mode: u8,
    pub func_kind: u8,
    pub arg_count: usize,
    pub var_count: usize,
    pub stack_size: usize,
    pub var_ref_count: usize,
    /// `is_derived_class_constructor`, `need_home_object`, `has_simple_parameter_list`,
    /// `arguments_allowed`
    pub flags: [bool; 4],
    pub bytecode: Vec<u8>,
    pub atoms: HashMap<usize, Atom>,
    pub cpool: Vec<Const>,
    /// Arguments first, then variables.
    pub vardefs: Vec<VarDef>,
    pub closure_vars: Vec<ClosureVar>,
    pub prof: HashMap<usize, Prof>,
    pub cfunc_names: HashMap<usize, String>,
    pub has_breakpoints: bool,
}

impl Func {
    /// The name of the atom of the instruction at `pos`, if it is a string.
    pub fn atom_name(&self, pos: usize) -> Option<String> {
        self.atoms.get(&pos).and_then(Atom::name)
    }
}

#[derive(Default)]
pub struct Program {
    /// The identity of the engine sources that wrote the profiles (`CONFIG_NATIVE_ENGINE_ID`).
    pub engine: u64,
    pub tables: Vec<OpTable>,
    pub funcs: Vec<Func>,
    /// Above the ids of every function the profile had, also of those that are left out or
    /// merged into others; `merge` numbers the functions of later profiles from here.
    pub next_id: usize,
}

/// An engine identity as profiles and `--engine` write it: 16 hexadecimal digits.
pub fn engine_id(s: &str) -> Option<u64> {
    (s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u64::from_str_radix(s, 16).ok())
        .flatten()
}

#[derive(Clone, Debug)]
pub struct Insn {
    pub pos: usize,
    pub op: usize,
    pub size: usize,
    pub n_pop: i32,
    pub n_push: i32,
    /// The operand: an index, a count or a value, by format.
    pub imm: i64,
    /// The position a label operand names.
    pub target: Option<usize>,
}

fn int(v: &Json, what: &str, lo: i64, hi: i64) -> Result<i64, String> {
    match v {
        Json::Num(n) if n.fract() == 0.0 && *n >= lo as f64 && *n <= hi as f64 => Ok(*n as i64),
        _ => Err(format!("{what}: not an integer from {lo} to {hi}")),
    }
}

fn flag(v: &Json, what: &str) -> Result<bool, String> {
    Ok(int(v, what, 0, 1)? != 0)
}

fn string<'a>(v: &'a Json, what: &str) -> Result<&'a str, String> {
    match v {
        Json::Str(s) => Ok(s),
        _ => Err(format!("{what}: not a string")),
    }
}

fn array<'a>(v: &'a Json, what: &str) -> Result<&'a [Json], String> {
    match v {
        Json::Arr(a) => Ok(a),
        _ => Err(format!("{what}: not an array")),
    }
}

fn object<'a>(v: &'a Json, what: &str) -> Result<&'a HashMap<String, Json>, String> {
    v.obj().ok_or_else(|| format!("{what}: not an object"))
}

fn hex_digits(s: &str, width: usize, what: &str) -> Result<Vec<u32>, String> {
    if !s.len().is_multiple_of(width) || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("{what}: not hex digits in groups of {width}"));
    }
    Ok(s.as_bytes()
        .chunks(width)
        .map(|c| u32::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
        .collect())
}

/// A string as the engine hashes it: `wide` and `chars`, 2 or 4 hex digits a character.
fn hashed_string(v: &Json, what: &str) -> Result<(bool, Vec<u16>), String> {
    let wide = flag(v.get("wide"), what)?;
    let chars = hex_digits(
        string(v.get("chars"), what)?,
        if wide { 4 } else { 2 },
        what,
    )?;
    if chars.len() > (1 << 31) - 1 {
        return Err(format!("{what}: too long"));
    }
    Ok((wide, chars.into_iter().map(|c| c as u16).collect()))
}

fn atom(v: &Json, what: &str) -> Result<Atom, String> {
    if !matches!(v.get("int"), Json::Null) {
        return Ok(Atom::Int(int(v.get("int"), what, 0, (1 << 31) - 1)? as u32));
    }
    if !matches!(v.get("free"), Json::Null) {
        return Ok(Atom::Free);
    }
    let ty = int(v.get("type"), what, 1, 3)? as u8;
    let (wide, chars) = hashed_string(v, what)?;
    Ok(Atom::Str { ty, wide, chars })
}

fn opcode(o: &Json) -> Result<OpInfo, String> {
    let a = array(o, "opcode")?;
    let [name, size, n_pop, n_push, fmt] = a else {
        return Err("opcode: not 5 values".into());
    };
    let ident =
        |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
    let (name, fmt) = (string(name, "opcode")?, string(fmt, "opcode")?);
    if !ident(name) || !ident(fmt) {
        return Err(format!("opcode {name:?}: not a C name"));
    }
    let size = int(size, name, 1, 255)? as usize;
    if operand_size(fmt).is_some_and(|n| size != 1 + n) {
        return Err(format!("opcode {name}: size {size} with format {fmt}"));
    }
    Ok(OpInfo {
        name: name.to_string(),
        size,
        n_pop: int(n_pop, name, 0, 255)? as i32,
        n_push: int(n_push, name, 0, 255)? as i32,
        fmt: fmt.to_string(),
    })
}

fn func(f: &Json, classes: &HashMap<u16, u16>) -> Result<Func, String> {
    let id = int(f.get("id"), "id", 0, u32::MAX as i64)? as usize;
    let what = format!("function {id}");
    let w = |field: &str| format!("{what}: {field}");
    let u16_field = |key: &str| int(f.get(key), &w(key), 0, u16::MAX as i64).map(|v| v as usize);
    let fp = string(f.get("fp"), &w("fp"))?;
    if fp.len() != 16 {
        return Err(w("fp: not 16 hex digits"));
    }
    let fp = hex_digits(fp, 8, &w("fp"))?;
    let fp = (fp[0] as u64) << 32 | fp[1] as u64;
    let sha = hex_digits(string(f.get("sha"), &w("sha"))?, 2, &w("sha"))?;
    let sha: [u8; 16] = sha
        .iter()
        .map(|&b| b as u8)
        .collect::<Vec<u8>>()
        .try_into()
        .map_err(|_| w("sha: not 16 bytes"))?;
    let bytecode: Vec<u8> = hex_digits(
        string(f.get("bytecode"), &w("bytecode"))?,
        2,
        &w("bytecode"),
    )?
    .into_iter()
    .map(|b| b as u8)
    .collect();
    let mut atoms = HashMap::new();
    for (k, v) in object(f.get("atoms"), &w("atoms"))? {
        let pos = k.parse::<usize>().map_err(|_| w("atoms"))?;
        atoms.insert(pos, atom(v, &w("atoms"))?);
    }
    let mut cpool = Vec::new();
    for c in array(f.get("cpool"), &w("cpool"))? {
        let what = w("cpool");
        cpool.push(match string(c.get("t"), &what)? {
            "int" => Const::Int(int(c.get("v"), &what, i32::MIN as i64, i32::MAX as i64)? as i32),
            "float" => {
                let bits = hex_digits(string(c.get("bits"), &what)?, 8, &what)?;
                if bits.len() != 2 {
                    return Err(format!("{what}: bits: not 16 hex digits"));
                }
                Const::Float(f64::from_bits((bits[0] as u64) << 32 | bits[1] as u64))
            }
            "string" => {
                let (wide, chars) = hashed_string(c, &what)?;
                Const::Str { wide, chars }
            }
            "func" => Const::Func {
                len: int(c.get("len"), &what, 0, i32::MAX as i64)? as u32,
                args: int(c.get("args"), &what, 0, u16::MAX as i64)? as u16,
            },
            "other" => {
                let tag = int(c.get("tag"), &what, i32::MIN as i64, i32::MAX as i64)? as i32;
                if [
                    hash::TAG_INT,
                    hash::TAG_FLOAT64,
                    hash::TAG_STRING,
                    hash::TAG_FUNCTION_BYTECODE,
                ]
                .contains(&tag)
                {
                    return Err(format!("{what}: \"other\" with the tag of a known kind"));
                }
                Const::Other(tag)
            }
            _ => return Err(format!("{what}: unknown kind of constant")),
        });
    }
    let arg_count = u16_field("arg_count")?;
    let var_count = u16_field("var_count")?;
    let mut vardefs = Vec::new();
    for v in array(f.get("vardefs"), &w("vardefs"))? {
        let what = w("vardefs");
        vardefs.push(VarDef {
            name: string(v.get("name"), &what)?.to_string(),
            captured: flag(v.get("captured"), &what)?,
            lexical: flag(v.get("lexical"), &what)?,
            is_const: flag(v.get("const"), &what)?,
            kind: int(v.get("kind"), &what, 0, 15)? as u8,
            ref_idx: int(v.get("ref_idx"), &what, 0, u16::MAX as i64)? as u16,
        });
    }
    if vardefs.len() != arg_count + var_count {
        return Err(w("vardefs: not one per argument and variable"));
    }
    let mut closure_vars = Vec::new();
    for c in array(f.get("closure_vars"), &w("closure_vars"))? {
        let what = w("closure_vars");
        closure_vars.push(ClosureVar {
            ty: int(c.get("type"), &what, 0, 7)? as u8,
            idx: int(c.get("idx"), &what, 0, u16::MAX as i64)? as u16,
            lexical: flag(c.get("lexical"), &what)?,
            is_const: flag(c.get("const"), &what)?,
            kind: int(c.get("kind"), &what, 0, 15)? as u8,
        });
    }
    if closure_vars.len() as i64
        != int(
            f.get("closure_var_count"),
            &w("closure_var_count"),
            0,
            i32::MAX as i64,
        )?
    {
        return Err(w("closure_vars: not closure_var_count of them"));
    }
    let mut prof = HashMap::new();
    let mut cfunc_names = HashMap::new();
    for p in array(f.get("prof"), &w("prof"))? {
        let what = w("prof");
        let a = array(p, &what)?;
        if a.len() != 10 {
            return Err(format!("{what}: a record of other than 10 values"));
        }
        let pos = int(&a[0], &what, 0, bytecode.len() as i64 - 1)? as usize;
        let num = |i: usize| int(&a[i], &what, 0, u16::MAX as i64).map(|v| v as u16);
        let cls = |i: usize| -> Result<u16, String> {
            Ok(match num(i)? {
                c @ (0 | CLS_SEVERAL) => c,
                c => classes.get(&c).copied().unwrap_or(CLS_UNKNOWN),
            })
        };
        // a[8] and a[9]: what was called or read (JS_NATIVE_AUX_x); only the names of the
        // C functions are used
        if let Json::Str(s) = &a[9] {
            cfunc_names.insert(pos, s.clone());
        }
        prof.insert(
            pos,
            Prof {
                count: int(&a[1], &what, 0, u32::MAX as i64)? as u64,
                mask: [num(2)?, num(3)?, num(4)?],
                cls: [cls(5)?, cls(6)?, cls(7)?],
            },
        );
    }
    let flags = [
        "derived_class_constructor",
        "need_home_object",
        "simple_parameter_list",
        "arguments_allowed",
    ];
    let mut fl = [false; 4];
    for (i, key) in flags.iter().enumerate() {
        fl[i] = flag(f.get(key), &w(key))?;
    }
    Ok(Func {
        id,
        table: 0,
        fp,
        sha,
        name: string(f.get("name"), &w("name"))?.to_string(),
        file: f.get("file").str().to_string(),
        line: f.get("line").int(),
        col: f.get("col").int(),
        js_mode: int(f.get("js_mode"), &w("js_mode"), 0, 255)? as u8,
        func_kind: int(f.get("func_kind"), &w("func_kind"), 0, 3)? as u8,
        arg_count,
        var_count,
        stack_size: u16_field("stack_size")?,
        var_ref_count: u16_field("var_ref_count")?,
        flags: fl,
        bytecode,
        atoms,
        cpool,
        vardefs,
        closure_vars,
        prof,
        cfunc_names,
        has_breakpoints: flag(f.get("has_breakpoints"), &w("has_breakpoints"))?,
    })
}

pub fn load(text: &str) -> Result<Program, String> {
    let root = json::parse(text)?;
    if root.get("version").int() != 1 {
        return Err("unknown profile version".into());
    }
    let engine = engine_id(root.get("engine").str()).ok_or(
        "the profile does not say which engine sources wrote it (CONFIG_NATIVE_ENGINE_ID): profile again with this engine",
    )?;
    if root.get("nan_boxing").int() != 1 {
        return Err("the profile is from a build without NaN boxing".into());
    }
    // the operands of the bytecode are in the byte order of the engine that wrote it
    if root.get("little_endian").int() != 1 {
        return Err("the profile is not from a little-endian build".into());
    }
    let ops = array(root.get("opcodes"), "opcodes")?
        .iter()
        .map(opcode)
        .collect::<Result<Vec<_>, _>>()?;
    let breakpoint = ops.iter().position(|o| o.name == "breakpoint");
    if breakpoint.is_some() != flag(root.get("debugger"), "debugger")? {
        return Err("the opcodes are not those of the build the profile says".into());
    }
    // the numbers of the profile's classes to those of CLASSES
    let mut classes = HashMap::new();
    if let Some(m) = root.get("classes").obj() {
        for (k, v) in m {
            classes.insert(int(v, "classes", 1, 0xfffd)? as u16, class(k));
        }
    }
    let funcs = array(root.get("functions"), "functions")?
        .iter()
        .map(|f| func(f, &classes))
        .collect::<Result<Vec<_>, _>>()?;
    // the generated code is named by them
    let mut ids = HashSet::new();
    if let Some(f) = funcs.iter().find(|f| !ids.insert(f.id)) {
        return Err(format!("function {}: an id of another function", f.id));
    }
    Ok(Program {
        engine,
        tables: vec![OpTable { ops, breakpoint }],
        next_id: funcs.iter().map(|f| f.id + 1).max().unwrap_or(0),
        funcs,
    })
}

fn rd_u16(b: &[u8], p: usize) -> i64 {
    u16::from_le_bytes([b[p], b[p + 1]]) as i64
}

fn rd_i16(b: &[u8], p: usize) -> i64 {
    i16::from_le_bytes([b[p], b[p + 1]]) as i64
}

fn rd_u32(b: &[u8], p: usize) -> i64 {
    u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) as i64
}

fn rd_i32(b: &[u8], p: usize) -> i64 {
    i32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) as i64
}

/// The number at the end of a short opcode's name (`get_loc3`, `push_minus1`, `call2`).
fn name_number(name: &str) -> i64 {
    if name.ends_with("minus1") {
        return -1;
    }
    let digits: String = name
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits
        .chars()
        .rev()
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

/// The size of the operands a format has, after the opcode.
fn operand_size(fmt: &str) -> Option<usize> {
    Some(match fmt {
        "none" | "none_int" | "none_loc" | "none_arg" | "none_var_ref" | "npopx" => 0,
        "u8" | "i8" | "loc8" | "const8" | "label8" => 1,
        "u16" | "i16" | "label16" | "npop" | "loc" | "arg" | "var_ref" => 2,
        "npop_u16" | "u32" | "i32" | "const" | "label" | "atom" => 4,
        "atom_u8" => 5,
        "atom_u16" | "label_u16" => 6,
        "atom_label_u8" => 9,
        "atom_label_u16" => 10,
        _ => return None,
    })
}

pub fn decode(t: &OpTable, f: &Func) -> Result<Vec<Insn>, String> {
    let b = &f.bytecode;
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < b.len() {
        let op = b[pos] as usize;
        let oi = t
            .ops
            .get(op)
            .ok_or_else(|| format!("bad opcode {op} at {pos}"))?;
        if operand_size(&oi.fmt).is_none_or(|n| oi.size < 1 + n) {
            return Err(format!(
                "opcode {} of size {} and format {}",
                oi.name, oi.size, oi.fmt
            ));
        }
        if pos + oi.size > b.len() {
            return Err(format!("truncated instruction at {pos}"));
        }
        // a second operand (formats npop_u16, atom_u8, atom_u16, label_u16) is not used
        let (mut imm, mut target) = (0i64, None);
        let (mut n_pop, n_push) = (oi.n_pop, oi.n_push);
        let rel = |off: i64| Some((pos as i64 + 1 + off) as usize);
        match oi.fmt.as_str() {
            "none" => {}
            "none_int" | "none_loc" | "none_arg" | "none_var_ref" => imm = name_number(&oi.name),
            "u8" | "loc8" | "const8" => imm = b[pos + 1] as i64,
            "i8" => imm = b[pos + 1] as i8 as i64,
            "label8" => target = rel(b[pos + 1] as i8 as i64),
            "u16" | "loc" | "arg" | "var_ref" => imm = rd_u16(b, pos + 1),
            "i16" => imm = rd_i16(b, pos + 1),
            "label16" => target = rel(rd_i16(b, pos + 1)),
            "npop" => {
                imm = rd_u16(b, pos + 1);
                n_pop += imm as i32;
            }
            "npopx" => {
                imm = name_number(&oi.name);
                n_pop += imm as i32;
            }
            "npop_u16" => {
                imm = rd_u16(b, pos + 1);
                n_pop += imm as i32;
            }
            "u32" | "const" | "atom" => imm = rd_u32(b, pos + 1),
            "i32" => imm = rd_i32(b, pos + 1),
            "label" => target = rel(rd_i32(b, pos + 1)),
            "atom_u8" | "atom_u16" => imm = rd_u32(b, pos + 1),
            "atom_label_u8" | "atom_label_u16" => {
                imm = rd_u32(b, pos + 1);
                target = Some((pos as i64 + 5 + rd_i32(b, pos + 5)) as usize);
            }
            "label_u16" => target = rel(rd_i32(b, pos + 1)),
            other => return Err(format!("unknown operand format {other}")),
        }
        out.push(Insn {
            pos,
            op,
            size: oi.size,
            n_pop,
            n_push,
            imm,
            target,
        });
        pos += oi.size;
    }
    Ok(out)
}

/// Whether two profiles' engines have the same opcodes but for the debugger's `breakpoint`.
pub fn same_opcodes(a: &OpTable, b: &OpTable) -> bool {
    a.normalized().eq(b.normalized())
}

/// Adds the functions of the profile `other` to `prog`, which starts as `Program::default()`,
/// each with the opcode table of its own profile; what the profiles saw of the same function
/// (the same fingerprint and SHA-256), also twice in one profile, is put together, in the first
/// function. The functions of the first profile keep their ids, those of the others get new
/// ones above every id of the first (`Program::next_id`), so that `--only` selects of the first
/// what it selects of it alone. Profiles of engines whose opcodes differ other than by the
/// debugger's `breakpoint` are not merged.
pub fn merge(prog: &mut Program, mut other: Program) -> Result<(), String> {
    if prog.tables.is_empty() {
        prog.engine = other.engine;
    } else if other.engine != prog.engine {
        return Err(format!(
            "the profile is of other engine sources ({:016x}) than the profiles before it ({:016x})",
            other.engine, prog.engine
        ));
    }
    let t = other.tables.remove(0);
    if let Some(first) = prog.tables.first() {
        if !same_opcodes(&t, first) {
            return Err("the profile is of an engine with other opcodes".into());
        }
    }
    let renumber = !prog.tables.is_empty();
    if !renumber {
        prog.next_id = other
            .funcs
            .iter()
            .map(|f| f.id + 1)
            .fold(other.next_id, usize::max);
    }
    let table = prog.tables.len();
    prog.tables.push(t);
    let mut by_fp: HashMap<(u64, [u8; 16]), usize> = prog
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| ((f.fp, f.sha), i))
        .collect();
    for mut f in other.funcs {
        match by_fp.get(&(f.fp, f.sha)) {
            Some(&i) => {
                let dst = &mut prog.funcs[i];
                // a call keeps the C function it called only if every profile in which it ran
                // saw that one alone
                let ran = |f: &Func, pos| f.prof.get(&pos).is_some_and(|p| p.count > 0);
                let calls: Vec<usize> = dst
                    .cfunc_names
                    .keys()
                    .chain(f.cfunc_names.keys())
                    .copied()
                    .collect();
                for pos in calls {
                    let name = match (ran(dst, pos), ran(&f, pos)) {
                        (true, true) if dst.cfunc_names.get(&pos) == f.cfunc_names.get(&pos) => {
                            continue
                        }
                        (true, true) => None,
                        (false, true) => f.cfunc_names.get(&pos).cloned(),
                        _ => continue,
                    };
                    match name {
                        Some(n) => dst.cfunc_names.insert(pos, n),
                        None => dst.cfunc_names.remove(&pos),
                    };
                }
                for (pos, p) in f.prof {
                    let d = dst.prof.entry(pos).or_default();
                    d.count += p.count;
                    for k in 0..3 {
                        if p.mask[k] & K_OBJ != 0 {
                            d.cls[k] = if d.mask[k] & K_OBJ == 0 || d.cls[k] == p.cls[k] {
                                p.cls[k]
                            } else {
                                CLS_SEVERAL
                            };
                        }
                        d.mask[k] |= p.mask[k];
                    }
                }
            }
            None => {
                if renumber {
                    f.id = prog.next_id;
                    prog.next_id += 1;
                }
                f.table = table;
                by_fp.insert((f.fp, f.sha), prog.funcs.len());
                prog.funcs.push(f);
            }
        }
    }
    Ok(())
}

/// Changes what the profile says at random, for tests: native code has to be right
/// whatever the profile says.
pub fn perturb(prog: &mut Program, seed: u64) {
    for f in &mut prog.funcs {
        let mut x = seed ^ f.fp ^ 0x9e3779b97f4a7c15;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut keys: Vec<usize> = f.prof.keys().copied().collect();
        keys.sort();
        for pos in keys {
            let p = f.prof.get_mut(&pos).unwrap();
            if pos != 0 && next() % 24 == 0 {
                p.count = 0;
            }
            for k in 0..3 {
                if next() % 6 == 0 {
                    let (m, c) = match next() % 8 {
                        0 => (K_INT, 0),
                        1 => (K_NUM, 0),
                        2 => (K_STR8, 0),
                        3 => (K_STR, 0),
                        4 => (K_BOOL, 0),
                        5 => (K_OBJ, (next() % CLASSES.len() as u64) as u16 + 1),
                        6 => (p.mask[k] | K_FLOAT, p.cls[k]),
                        _ => (K_ANY, CLS_SEVERAL),
                    };
                    p.mask[k] = m;
                    p.cls[k] = c;
                }
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A profile of one opcode, `nop`, with the functions.
    pub fn profile(funcs: Vec<Func>) -> Program {
        let ops = vec![OpInfo {
            name: "nop".into(),
            size: 1,
            n_pop: 0,
            n_push: 0,
            fmt: "none".into(),
        }];
        Program {
            engine: 0,
            tables: vec![OpTable {
                ops,
                breakpoint: None,
            }],
            funcs,
            next_id: 0,
        }
    }

    /// A function that ran `count` times, as the profile has it: its digests are not checked.
    pub fn func(id: usize, fp: u64, bytecode: Vec<u8>, count: u64) -> Func {
        Func {
            id,
            table: 0,
            fp,
            sha: [fp as u8; 16],
            name: String::new(),
            file: String::new(),
            line: 1,
            col: 1,
            js_mode: 0,
            func_kind: 0,
            arg_count: 0,
            var_count: 0,
            stack_size: 0,
            var_ref_count: 0,
            flags: [false; 4],
            bytecode,
            atoms: HashMap::new(),
            cpool: Vec::new(),
            vardefs: Vec::new(),
            closure_vars: Vec::new(),
            prof: HashMap::from([(
                0,
                Prof {
                    count,
                    ..Default::default()
                },
            )]),
            cfunc_names: HashMap::new(),
            has_breakpoints: false,
        }
    }

    fn merged(profiles: Vec<Program>) -> Vec<(usize, u64, u64)> {
        let mut all = Program::default();
        for p in profiles {
            merge(&mut all, p).unwrap();
        }
        all.funcs
            .iter()
            .map(|f| (f.id, f.fp, f.prof[&0].count))
            .collect()
    }

    #[test]
    fn the_same_function_is_put_together_within_and_across_profiles_in_any_order() {
        let a = || {
            profile(vec![
                func(0, 7, vec![], 10),
                func(1, 8, vec![], 1),
                func(2, 7, vec![], 90),
            ])
        };
        let b = || profile(vec![func(0, 7, vec![], 100)]);
        assert_eq!(merged(vec![a(), b()]), vec![(0, 7, 200), (1, 8, 1)]);
        assert_eq!(merged(vec![b(), a()]), vec![(0, 7, 200), (1, 8, 1)]);
        assert_eq!(merged(vec![b(), b()]), vec![(0, 7, 200)]);
    }

    #[test]
    fn later_profiles_get_ids_above_every_id_of_the_first() {
        let copies = || profile(vec![func(0, 7, vec![], 1), func(1, 7, vec![], 1)]);
        let other = || profile(vec![func(0, 9, vec![], 1)]);
        assert_eq!(merged(vec![copies(), other()]), vec![(0, 7, 2), (2, 9, 1)]);
        // ids of functions left out before merging, which `load` counts
        let mut first = copies();
        first.next_id = 5;
        assert_eq!(merged(vec![first, other()]), vec![(0, 7, 2), (5, 9, 1)]);
    }

    #[test]
    fn a_call_keeps_its_c_function_only_if_every_profile_that_ran_it_saw_that_one() {
        let calls = |names: &[(usize, &str)], ran: &[usize]| {
            let mut f = func(0, 7, vec![], 1);
            for &pos in ran {
                f.prof.insert(
                    pos,
                    Prof {
                        count: 1,
                        ..Default::default()
                    },
                );
            }
            f.cfunc_names = names.iter().map(|&(p, n)| (p, n.to_string())).collect();
            profile(vec![f])
        };
        // the same function; another one; none (several, or not a C function); not run in one
        let a = || calls(&[(1, "abs"), (2, "abs"), (3, "abs")], &[1, 2, 3]);
        let b = || calls(&[(1, "abs"), (2, "floor"), (4, "sqrt")], &[1, 2, 3, 4]);
        for order in [[a(), b()], [b(), a()]] {
            let mut all = Program::default();
            for p in order {
                merge(&mut all, p).unwrap();
            }
            let mut names: Vec<_> = all.funcs[0]
                .cfunc_names
                .iter()
                .map(|(p, n)| (*p, n.clone()))
                .collect();
            names.sort();
            assert_eq!(names, vec![(1, "abs".into()), (4, "sqrt".into())]);
        }
    }

    #[test]
    fn profiles_of_big_endian_builds_are_refused() {
        for header in [r#""little_endian":0"#, r#""debugger":0"#] {
            let text = format!(
                r#"{{"version":1,"engine":"0000000000000001","nan_boxing":1,{header},"opcodes":[]}}"#
            );
            assert!(load(&text).err().unwrap().contains("little-endian"));
        }
    }

    #[test]
    fn opcodes_whose_size_does_not_fit_their_format_are_refused() {
        let op = |text: &str| opcode(&json::parse(text).unwrap());
        assert!(op(r#"["get_field", 5, 1, 1, "atom"]"#).is_ok());
        assert!(op(r#"["get_field", 3, 1, 1, "atom"]"#)
            .unwrap_err()
            .contains("size 3"));
        assert!(op(r#"["goto8", 1, 0, 0, "label8"]"#).is_err());
        assert!(op(r#"["new_op", 2, 0, 0, "atom_new"]"#).is_ok());
        // a label and a u16, as quickjs.c reads them
        assert!(op(r#"["new_op", 7, 0, 0, "label_u16"]"#).is_ok());
        assert!(op(r#"["new_op", 6, 0, 0, "label_u16"]"#).is_err());
    }

    #[test]
    fn profiles_of_engines_with_other_opcodes_are_not_merged() {
        let mut all = Program::default();
        merge(&mut all, profile(vec![])).unwrap();
        let mut other = profile(vec![]);
        other.tables[0].ops[0].size = 2;
        assert!(merge(&mut all, other).is_err());
    }

    fn engine_profile(engine: Option<&str>) -> Result<Program, String> {
        let engine = engine.map_or(String::new(), |e| format!("\"engine\":\"{e}\","));
        load(&format!(
            "{{\"version\":1,{engine}\"nan_boxing\":1,\"debugger\":0,\"little_endian\":1,\"opcodes\":[[\"push_0\",1,0,1,\"none\"]],\"functions\":[]}}"
        ))
    }

    #[test]
    fn profiles_say_which_engine_sources_wrote_them() {
        assert_eq!(
            engine_profile(Some("00000000000000ff")).unwrap().engine,
            0xff
        );
        for engine in [
            None,
            Some(""),
            Some("ff"),
            Some("000000000000000g"),
            Some("+00000000000000f"),
        ] {
            assert!(engine_profile(engine)
                .err()
                .unwrap()
                .contains("which engine sources"));
        }
    }

    #[test]
    fn profiles_with_two_functions_of_one_id_are_refused() {
        let f = |id: usize, bytecode: &str| {
            format!(
                r#"{{"id":{id},"fp":"0000000000000001","sha":"{}","name":"f","js_mode":0,"func_kind":0,"arg_count":0,"var_count":0,"stack_size":1,"var_ref_count":0,"bytecode":"{bytecode}","atoms":{{}},"cpool":[],"vardefs":[],"closure_vars":[],"closure_var_count":0,"prof":[],"has_breakpoints":0,"derived_class_constructor":0,"need_home_object":0,"simple_parameter_list":1,"arguments_allowed":1}}"#,
                "00".repeat(16)
            )
        };
        let text = |fs: [String; 2]| {
            format!(
                r#"{{"version":1,"engine":"0000000000000001","nan_boxing":1,"debugger":0,"little_endian":1,"opcodes":[["push_0",1,0,1,"none"]],"functions":[{}]}}"#,
                fs.join(",")
            )
        };
        assert_eq!(
            load(&text([f(5, "00"), f(6, "0000")])).unwrap().funcs.len(),
            2
        );
        let e = load(&text([f(5, "00"), f(5, "0000")])).err().unwrap();
        assert!(e.contains("function 5: an id of another"), "{e}");
    }

    #[test]
    fn profiles_of_other_engine_sources_are_not_merged() {
        let mut all = Program::default();
        for _ in 0..2 {
            merge(&mut all, engine_profile(Some("0000000000000001")).unwrap()).unwrap();
        }
        assert_eq!(all.engine, 1);
        let e = merge(&mut all, engine_profile(Some("0000000000000002")).unwrap()).unwrap_err();
        assert!(e.contains("other engine sources"), "{e}");
    }
}
