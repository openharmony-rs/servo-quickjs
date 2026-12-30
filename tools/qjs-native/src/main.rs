//! qjs-native: makes native code for QuickJS bytecode functions from a profile.
//!
//! `qjs-native PROFILE... -o OUT.c [OPTIONS]`, where a profile is a JSON file or a directory of
//! them, which are merged. Options:
//!
//! - `--report`: what each function got, and why others got nothing;
//! - `--coverage P`, `--hot P`: only the heaviest functions that cover P% of the executed
//!   instructions, and of those, the ones that cover P% of them made for speed, the others for
//!   size; both of the functions that `--min-weight`, `--only` and `--only-list` leave, including
//!   those that then get no code (that cannot be compiled, have too little numeric work or do
//!   not fit the budget);
//! - `--budget-kb N`: the functions that gain most per byte, under an estimated size (of their
//!   bodies only, not of the generic instructions they call, the table and the filter);
//! - `--min-numeric P`, `--min-weight N`: no code for functions with less numeric work or fewer
//!   executed instructions;
//! - `--base PROFILE`: weigh functions by what the profiles add to this one (of the same
//!   engine's opcodes; a function by what is added to the function of the same fingerprint and
//!   SHA-256);
//! - `--only ID,ID`, `--only-list FILE`, `--emit-list FILE`: restrict the choice to functions of
//!   the profile or fingerprints of a list, and write the fingerprints chosen;
//! - `--perturb SEED`: scramble the profile, for tests (the code has to be right whatever the
//!   profile says);
//! - `--generic OP,OP`: leave the instructions of these opcodes (`all`: of all but the jumps) to
//!   the interpreter's code, to find a fault in the code made for one;
//! - `--engine ID`: refuse profiles of other engine sources than these (`CONFIG_NATIVE_ENGINE_ID`,
//!   16 hexadecimal digits).
//!
//! The profile comes from a build of the engine with `CONFIG_NATIVE_PROFILE` (patch Q96,
//! `JS_DumpNativeProfile`). The output is C to compile with the same engine
//! (`-DCONFIG_NATIVE -DCONFIG_NATIVE_INCLUDE='"OUT.c"'`): it does not compile with engine
//! sources of another `CONFIG_NATIVE_ENGINE_ID` than the profiles'.

mod compile;
mod hash;
mod json;
mod model;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(1);
}

/// Whether the fingerprint and the SHA-256 of `f`, computed with the opcodes of its profile from
/// what the profile says of it as the engine computes them from the bytecode, are those that the
/// profile has from the engine: everything its code is made from is then what the engine matches
/// it by. Says why not with `report`.
fn verified(t: &model::OpTable, f: &model::Func, report: bool) -> bool {
    let why = match hash::function_words(t, f) {
        Ok(w) if hash::fingerprint(&w) == f.fp && hash::sha16(&w) == f.sha => return true,
        Ok(_) => "its fingerprint or SHA-256 is not that of what the profile says of it".into(),
        Err(e) => e,
    };
    if report {
        eprintln!(
            "{:>12} skipped ({why})  {}:{}:{} {}",
            f.prof.values().map(|p| p.count).sum::<u64>(),
            f.file,
            f.line,
            f.col,
            f.name
        );
    }
    false
}

/// The profiles named, merged, and how many of their functions were left out as not `verified`
/// (each checked before what its profile saw of it is merged); a directory stands for the
/// profiles in it.
fn load_all(inputs: &[String], report: bool) -> (Option<model::Program>, usize) {
    let mut files = Vec::new();
    for input in inputs {
        if std::path::Path::new(input).is_dir() {
            let mut names: Vec<String> = std::fs::read_dir(input)
                .unwrap_or_else(|e| fail(&format!("{input}: {e}")))
                .filter_map(|e| e.ok())
                .map(|e| e.path().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".json"))
                .collect();
            names.sort();
            files.extend(names);
        } else {
            files.push(input.clone());
        }
    }
    let mut prog: Option<model::Program> = None;
    let mut unverified = 0;
    for input in &files {
        let text = std::fs::read_to_string(input)
            .unwrap_or_else(|e| fail(&format!("{input}: cannot read the profile: {e}")));
        let p = model::load(&text).unwrap_or_else(|e| fail(&format!("{input}: {e}")));
        unverified += add_verified(prog.get_or_insert_with(Default::default), p, report)
            .unwrap_or_else(|e| fail(&format!("{input}: {e}")));
    }
    (prog, unverified)
}

/// Merges the functions of the profile `p` that are `verified` into `all`; how many are not.
fn add_verified(
    all: &mut model::Program,
    mut p: model::Program,
    report: bool,
) -> Result<usize, String> {
    let n = p.funcs.len();
    let funcs = std::mem::take(&mut p.funcs);
    p.funcs = funcs
        .into_iter()
        .filter(|f| verified(&p.tables[0], f, report))
        .collect();
    let unverified = n - p.funcs.len();
    model::merge(all, p)?;
    Ok(unverified)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut inputs, mut output, mut min_weight, mut report) = (Vec::new(), None, 1u64, false);
    let (mut perturb, mut engine, mut generic) = (None, None, Vec::new());
    // the share of the executed instructions that the functions given native code cover,
    // and the share covered by those compiled for speed (the rest for size)
    let (mut coverage, mut hot) = (100.0f64, 100.0f64);
    // functions with a lower share of numeric work among their executed instructions get
    // no native code: it would be large for what it gains
    let mut min_numeric = 0.0f64;
    // the size of native code to stay under, estimated (0: no limit)
    let mut budget_kb = 0.0f64;
    let mut only: Option<BTreeSet<usize>> = None;
    // profiles whose counts are taken off the weights that the choice goes by, to choose for
    // what a longer run adds to a shorter one; lists of fingerprints to restrict the choice
    // to, and a file to write the chosen ones to
    let (mut base, mut only_lists, mut emit_list) = (Vec::new(), Vec::new(), None);
    let usage = || -> ! {
        eprintln!(
            "usage: qjs-native PROFILE... -o OUT.c [OPTIONS] (see the source for the options)"
        );
        std::process::exit(2);
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| usage());
        fn num<T: std::str::FromStr>(s: String) -> T {
            s.parse()
                .unwrap_or_else(|_| fail(&format!("not a number: {s}")))
        }
        match arg.as_str() {
            "-o" => output = Some(value()),
            "--min-weight" => min_weight = num(value()),
            "--only" => only = Some(value().split(',').map(|s| num(s.into())).collect()),
            "--report" => report = true,
            "--coverage" => coverage = num(value()),
            "--budget-kb" => budget_kb = num(value()),
            "--min-numeric" => min_numeric = num(value()),
            "--hot" => hot = num(value()),
            "--base" => base.push(value()),
            "--only-list" => only_lists.push(value()),
            "--emit-list" => emit_list = Some(value()),
            "--perturb" => perturb = Some(num::<u64>(value())),
            "--generic" => generic.extend(value().split(',').map(String::from)),
            "--engine" => {
                let v = value();
                engine = Some(
                    model::engine_id(&v)
                        .unwrap_or_else(|| fail(&format!("not an engine identity: {v}"))),
                );
            }
            _ => inputs.push(arg),
        }
    }
    let (false, Some(output)) = (inputs.is_empty(), output) else {
        usage()
    };
    let (prog, mut n_unmatched) = load_all(&inputs, report);
    let Some(mut prog) = prog else {
        eprintln!("no profile");
        std::process::exit(1);
    };
    if let Some(e) = engine.filter(|&e| e != prog.engine) {
        fail(&format!(
            "the profiles are of other engine sources ({:016x}) than --engine {e:016x}",
            prog.engine
        ));
    }
    // the profiles' tables agree but for the debugger's opcode
    match compile::check_ops(&prog.tables[0]) {
        Err(e) => fail(&e),
        Ok(unknown) if report && !unknown.is_empty() => {
            eprintln!(
                "opcodes the translator does not handle (functions with them are skipped): {}",
                unknown.join(", ")
            );
        }
        Ok(_) => {}
    }
    if let Err(e) = compile::check_generic(&prog.tables[0], &generic) {
        fail(&e);
    }
    // per function, as merged: what the base profiles saw of it
    let mut base_weight: BTreeMap<(u64, [u8; 16]), u64> = BTreeMap::new();
    let (base_prog, base_unmatched) = load_all(&base, report);
    n_unmatched += base_unmatched;
    match base_prog {
        Some(b) if !model::same_opcodes(&b.tables[0], &prog.tables[0]) => {
            fail("--base: the profile is of an engine with other opcodes")
        }
        Some(b) if b.engine != prog.engine => {
            fail("--base: the profile is of other engine sources")
        }
        Some(b) => {
            for f in &b.funcs {
                *base_weight.entry((f.fp, f.sha)).or_default() +=
                    f.prof.values().map(|p| p.count).sum::<u64>();
            }
        }
        None if !base.is_empty() => fail("--base: no profile"),
        None => {}
    }
    let only_fps: Option<BTreeSet<u64>> = (!only_lists.is_empty()).then(|| {
        only_lists
            .iter()
            .flat_map(|n| {
                std::fs::read_to_string(n)
                    .unwrap_or_else(|e| fail(&format!("{n}: {e}")))
                    .lines()
                    .filter_map(|l| u64::from_str_radix(l.trim(), 16).ok())
                    .collect::<Vec<_>>()
            })
            .collect()
    });
    if let Some(seed) = perturb {
        model::perturb(&mut prog, seed);
    }
    // the heaviest functions first, until they cover the share asked for
    let weight_of = |f: &model::Func| -> u64 {
        let w: u64 = f.prof.values().map(|p| p.count).sum();
        w.saturating_sub(base_weight.get(&(f.fp, f.sha)).copied().unwrap_or(0))
    };
    // what the options other than the shares leave to choose from
    let eligible = |f: &model::Func| {
        weight_of(f) >= min_weight
            && only.as_ref().is_none_or(|o| o.contains(&f.id))
            && only_fps.as_ref().is_none_or(|o| o.contains(&f.fp))
    };
    let (mut by_weight, mut all_weight): (Vec<(u64, u64)>, u64) = (Vec::new(), 0);
    {
        let mut seen = BTreeSet::new();
        for f in &prog.funcs {
            if seen.insert(f.fp) {
                all_weight += weight_of(f);
                if eligible(f) {
                    by_weight.push((weight_of(f), f.fp));
                }
            }
        }
    }
    by_weight.sort_by(|a, b| b.cmp(a));
    let total_weight: u64 = by_weight.iter().map(|w| w.0).sum();
    let (mut chosen, mut hot_set) = (BTreeSet::new(), BTreeSet::new());
    let mut acc = 0u64;
    for (w, fp) in &by_weight {
        if (acc as f64) < coverage / 100.0 * total_weight as f64 {
            chosen.insert(*fp);
            if (acc as f64) < hot / 100.0 * total_weight as f64 {
                hot_set.insert(*fp);
            }
        }
        acc += w;
    }
    let mut used_generic = BTreeSet::new();
    // the opcodes of the bytecode of the functions given code, by their value as hashed
    let mut ops_used: BTreeMap<usize, &model::OpInfo> = BTreeMap::new();
    // per fingerprint: name, label, SHA-256, bytecode length, property caches
    let mut table: BTreeMap<u64, (String, String, String, usize, usize)> = BTreeMap::new();
    let mut total = compile::Stats::default();
    let (mut n_ok, mut n_skip) = (0, 0);
    // first pass: what each function would give, to choose within the size budget; the
    // generic instructions of this pass are not kept
    let mut cand: Vec<(f64, usize, u64)> = Vec::new();
    for (idx, f) in prog.funcs.iter().enumerate() {
        let weight = weight_of(f);
        if !eligible(f) || !chosen.contains(&f.fp) {
            continue;
        }
        if cand.iter().any(|c| c.2 == f.fp) {
            continue;
        }
        let mut g = BTreeSet::new();
        match compile::compile(&prog, f, format!("nat_f{}", f.id), &mut g, &generic) {
            Ok(out) => {
                let all = (out.stats.spec + out.stats.generic + out.stats.bail).max(1) as f64;
                let numeric = out.stats.numeric as f64 / all;
                if 100.0 * numeric < min_numeric {
                    n_skip += 1;
                    continue;
                }
                // the time native code is expected to save, per byte of native code
                let saved = weight as f64 * (0.15 + 0.85 * numeric);
                let size = out.code.len() as f64 * 0.45;
                cand.push((saved / size, idx, f.fp));
                let _ = size;
            }
            Err(e) => {
                n_skip += 1;
                if report {
                    eprintln!(
                        "{:>12} skipped ({e})  {}:{}:{} {}",
                        weight, f.file, f.line, f.col, f.name
                    );
                }
            }
        }
    }
    cand.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    let mut bodies = String::new();
    let mut est = 0.0f64;
    for (_, idx, _) in &cand {
        let f = &prog.funcs[*idx];
        let weight = weight_of(f);
        let name = format!("nat_f{}", f.id);
        let mut g = BTreeSet::new();
        let Ok(out) = compile::compile(&prog, f, name.clone(), &mut g, &generic) else {
            continue;
        };
        let size = out.code.len() as f64 * 0.45;
        if budget_kb > 0.0 && est + size > budget_kb * 1024.0 {
            n_skip += 1;
            continue;
        }
        used_generic.extend(g);
        est += size;
        n_ok += 1;
        if !hot_set.contains(&f.fp) {
            // small rather than fast: what is inline elsewhere is a call here
            bodies.push_str("__attribute__((minsize))\n");
            bodies.push_str(
                &out.code
                    .replace("JS_FreeValue(ctx, ", "nat_free(ctx, ")
                    .replace("JS_DupValue(ctx, ", "nat_dup(ctx, ")
                    .replace("set_value(ctx, ", "nat_set_value(ctx, ")
                    .replace("nat_new_number(ctx, ", "nat_new_number_o(ctx, ")
                    .replace("nat_ic_get(", "nat_ic_get_o(")
                    .replace("nat_ic_put(", "nat_ic_put_o("),
            );
        } else {
            bodies.push_str(&out.code);
        }
        let label = format!("{}:{}:{} {}", f.file, f.line, f.col, f.name);
        if report {
            let all = out.stats.spec + out.stats.generic + out.stats.bail;
            eprintln!(
                "{:>12} {:5.1}% numeric {:5.1}% special {:5.1}% generic {:5.1}% left  {}",
                weight,
                100.0 * out.stats.numeric as f64 / all.max(1) as f64,
                100.0 * out.stats.spec as f64 / all.max(1) as f64,
                100.0 * out.stats.generic as f64 / all.max(1) as f64,
                100.0 * out.stats.bail as f64 / all.max(1) as f64,
                label
            );
        }
        total.spec += out.stats.spec;
        total.generic += out.stats.generic;
        total.bail += out.stats.bail;
        for (k, v) in out.stats.generic_by_op {
            *total.generic_by_op.entry(k).or_default() += v;
        }
        for (k, v) in out.stats.bail_by_op {
            *total.bail_by_op.entry(k).or_default() += v;
        }
        let t = &prog.tables[f.table];
        for &op in &out.ops_used {
            ops_used.insert(t.norm(op), &t.ops[op]);
        }
        let sha: Vec<String> = f.sha.iter().map(|b| format!("0x{b:02x}")).collect();
        table.insert(
            f.fp,
            (name, label, sha.join(", "), f.bytecode.len(), out.ic_count),
        );
    }
    if let Some(name) = emit_list {
        let list: String = table.keys().map(|fp| format!("{fp:016x}\n")).collect();
        std::fs::write(&name, list).unwrap_or_else(|e| fail(&format!("{name}: {e}")));
    }
    let covered: u64 = table
        .keys()
        .map(|fp| by_weight.iter().find(|w| w.1 == *fp).map_or(0, |w| w.0))
        .sum();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/* Generated by qjs-native from a profile{}. Do not edit. */\n",
        if generic.is_empty() {
            String::new()
        } else {
            format!(", with --generic {}", compile::c_text(&generic.join(",")))
        }
    );
    // The code relies on more of the engine than the bytecode it is matched by (the magic
    // numbers of builtins, the layout of structures, what instructions do): it is only right
    // with the engine sources that wrote the profiles.
    let _ = writeln!(
        out,
        "#if !defined(CONFIG_NATIVE_ENGINE_ID) || CONFIG_NATIVE_ENGINE_ID != 0x{0:016x}ull\n#error \"native code made from profiles of other engine sources (CONFIG_NATIVE_ENGINE_ID 0x{0:016x}): profile this engine and translate again\"\n#endif\n",
        prog.engine
    );
    // What the code relies on of the engine, which only names do not say: it was made from
    // bytecode with these values of opcodes (as the engine hashes them) and these opcodes,
    // and hashed with these tags and atom type. Another engine does not compile it.
    let _ = writeln!(
        out,
        "_Static_assert(JS_TAG_INT == {} && JS_TAG_FLOAT64 == {} && JS_TAG_STRING == {} && JS_TAG_FUNCTION_BYTECODE == {} && JS_ATOM_TYPE_STRING == {}, \"the tags and atom type the profile was hashed with\");",
        hash::TAG_INT,
        hash::TAG_FLOAT64,
        hash::TAG_STRING,
        hash::TAG_FUNCTION_BYTECODE,
        hash::ATOM_TYPE_STRING
    );
    for (norm, oi) in &ops_used {
        let _ = writeln!(
            out,
            "_Static_assert(JS_NATIVE_NORM_OP(OP_{0}) == {norm} && JS_NATIVE_OP_INFO_{0} == JS_NATIVE_OP_INFO({1}, {2}, {3}, OP_FMT_{4}), \"opcode {0}\");",
            oi.name, oi.size, oi.n_pop, oi.n_push, oi.fmt
        );
    }
    // A double is rounded after every operation, as in the interpreter: a multiply and an add
    // are not fused into one, which GCC does by default across statements where the target
    // has the instruction, and clang within an expression. Neither can be told so for code
    // that is compiled with clang's -ffp-contract=fast.
    out.push_str(concat!(
        "\n#ifdef __FAST_MATH__\n",
        "#error \"native code rounds doubles as the interpreter does: compile it without -ffast-math\"\n",
        "#endif\n",
        "#ifdef __clang__\n",
        "#pragma STDC FP_CONTRACT OFF\n",
        "#elif defined(__GNUC__)\n",
        "#pragma GCC push_options\n",
        "#pragma GCC optimize (\"fp-contract=off\")\n",
        "#endif\n\n"
    ));
    // the instructions left to the interpreter's text: one function each, whose body the
    // engine gives for the opcode
    for name in &used_generic {
        let _ = writeln!(
            out,
            "static int nat_g_{name}(JSContext *ctx, JSNativeState *st)\n#define JS_NATIVE_OP OP_{name}\n#include \"quickjs-native-op.h\"\n"
        );
    }
    out.push_str(&bodies);
    let _ = writeln!(out, "#define JS_NATIVE_GEN_COUNT {}", table.len());
    out.push_str("static const JSNativeEntry js_native_gen_table[] = {\n");
    for (fp, (name, label, sha, len, ics)) in &table {
        let label = compile::c_text(label);
        let _ = writeln!(
            out,
            "    {{ .fingerprint = 0x{fp:016x}ull, .sha = {{ {sha} }}, .byte_code_len = {len}, .ic_count = {ics}, .func = {name}, .name = \"{label}\" }},"
        );
    }
    if table.is_empty() {
        out.push_str("    { .func = NULL },\n");
    }
    out.push_str("};\n");
    // a bit per bytecode length modulo 4096 that an entry has
    let mut filter = [0u64; 64];
    for (_, _, _, len, _) in table.values() {
        let l = len % (filter.len() * 64);
        filter[l / 64] |= 1 << (l % 64);
    }
    out.push_str("static const uint64_t js_native_gen_len_filter[64] = {\n");
    for row in filter.chunks(4) {
        let row: Vec<String> = row.iter().map(|w| format!("0x{w:016x}ull")).collect();
        let _ = writeln!(out, "    {},", row.join(", "));
    }
    out.push_str("};\n");
    out.push_str(concat!(
        "\n#ifdef __clang__\n",
        "#pragma STDC FP_CONTRACT DEFAULT\n",
        "#elif defined(__GNUC__)\n",
        "#pragma GCC pop_options\n",
        "#endif\n"
    ));
    std::fs::write(&output, out).unwrap_or_else(|e| fail(&format!("{output}: {e}")));
    let all = (total.spec + total.generic + total.bail).max(1) as f64;
    eprintln!(
        "{n_ok} functions with {:.1}% of all executed instructions, {n_skip} skipped, {n_unmatched} not matching their fingerprint or SHA-256; of theirs: {:.1}% special, {:.1}% generic, {:.1}% left to the interpreter",
        100.0 * covered as f64 / all_weight.max(1) as f64,
        100.0 * total.spec as f64 / all,
        100.0 * total.generic as f64 / all,
        100.0 * total.bail as f64 / all
    );
    if report {
        let mut g: Vec<_> = total.generic_by_op.iter().collect();
        g.sort_by(|a, b| b.1.cmp(a.1));
        eprintln!(
            "generic: {}",
            g.iter()
                .take(25)
                .map(|(k, v)| format!("{k} {:.1}%", 100.0 * **v as f64 / all))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut g: Vec<_> = total.bail_by_op.iter().collect();
        g.sort_by(|a, b| b.1.cmp(a.1));
        eprintln!(
            "left: {}",
            g.iter()
                .take(10)
                .map(|(k, v)| format!("{k} {:.1}%", 100.0 * **v as f64 / all))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::tests::{func, profile};

    /// `f` with the digests of what the profile says of it.
    fn digested(mut f: model::Func) -> model::Func {
        let w = hash::function_words(&profile(vec![]).tables[0], &f).unwrap();
        (f.fp, f.sha) = (hash::fingerprint(&w), hash::sha16(&w));
        f
    }

    #[test]
    fn each_function_is_verified_with_its_own_profile_before_it_is_merged() {
        let good = digested(func(0, 0, vec![0], 10));
        let mut bad = func(1, good.fp, vec![0, 0], 1000);
        bad.sha = good.sha;
        let mut all = model::Program::default();
        let p = profile(vec![bad, digested(func(2, 0, vec![0], 5))]);
        assert_eq!(add_verified(&mut all, p, false), Ok(1));
        let p = profile(vec![func(0, good.fp, vec![0, 0], 1000), good]);
        assert_eq!(add_verified(&mut all, p, false), Ok(1));
        assert_eq!(all.funcs.len(), 1);
        assert_eq!(all.funcs[0].bytecode, vec![0]);
        assert_eq!(all.funcs[0].prof[&0].count, 15);
    }
}
