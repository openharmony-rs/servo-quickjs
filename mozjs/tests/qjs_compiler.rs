/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! The fast paths of the QuickJS compiler (Q60 to Q63, Q83) must not change what a source
//! compiles to, except for the fixes Q60 lists. Each test names the patch it is about.

use std::ffi::{c_int, CStr};

use mozjs::qjs;

/// A QuickJS runtime and context of their own, freed on drop.
struct Engine {
    rt: *mut qjs::JSRuntime,
    ctx: *mut qjs::JSContext,
}

/// What compiling or running a source gave.
#[derive(Debug, PartialEq)]
struct Outcome {
    /// The result as a string, or the exception as a string (`"SyntaxError: ..."`).
    value: Result<String, String>,
    /// The line and column of the exception, if it has them.
    position: Option<(i32, i32)>,
    /// Whether an exception was pending after a successful compile or run.
    pending: bool,
}

impl Engine {
    fn new() -> Engine {
        unsafe {
            let rt = qjs::JS_NewRuntime();
            let ctx = qjs::JS_NewContext(rt);
            assert!(!ctx.is_null());
            Engine { rt, ctx }
        }
    }

    fn string(&self, v: qjs::JSValue) -> String {
        unsafe {
            let s = qjs::JS_ToCString(self.ctx, v);
            let out = CStr::from_ptr(s).to_string_lossy().into_owned();
            qjs::JS_FreeCString(self.ctx, s);
            out
        }
    }

    fn int_property(&self, v: qjs::JSValue, name: &CStr) -> Option<i32> {
        unsafe {
            let p = qjs::JS_GetPropertyStr(self.ctx, v, name.as_ptr());
            let mut n = 0;
            let ok = p.tag() == qjs::JS_TAG_INT as i32 && qjs::JS_ToInt32(self.ctx, &mut n, p) == 0;
            qjs::JS_FreeValue(self.ctx, p);
            ok.then_some(n)
        }
    }

    /// Compiles (`compile_only`) or runs `source` with the `JS_EVAL_*` `flags`.
    fn eval_bytes(&self, source: &[u8], flags: u32, compile_only: bool) -> Outcome {
        let mut buf = source.to_vec();
        buf.push(0);
        let flags = flags
            | if compile_only {
                qjs::JS_EVAL_FLAG_COMPILE_ONLY
            } else {
                0
            };
        unsafe {
            let v = qjs::JS_Eval(
                self.ctx,
                buf.as_ptr() as *const _,
                source.len(),
                c"compiler.js".as_ptr(),
                flags as c_int,
            );
            if v.tag() == qjs::JS_TAG_EXCEPTION as i32 {
                let e = qjs::JS_GetException(self.ctx);
                let line = self.int_property(e, c"lineNumber");
                let column = self.int_property(e, c"columnNumber");
                let outcome = Outcome {
                    value: Err(self.string(e)),
                    position: line.zip(column),
                    pending: qjs::JS_HasException(self.ctx) != 0,
                };
                qjs::JS_FreeValue(self.ctx, e);
                return outcome;
            }
            let pending = qjs::JS_HasException(self.ctx) != 0;
            if pending {
                qjs::JS_FreeValue(self.ctx, qjs::JS_GetException(self.ctx));
            }
            let value = if compile_only {
                "compiled".to_owned()
            } else {
                self.string(v)
            };
            qjs::JS_FreeValue(self.ctx, v);
            Outcome {
                value: Ok(value),
                position: None,
                pending,
            }
        }
    }

    fn compile(&self, source: &str) -> Outcome {
        self.eval_bytes(source.as_bytes(), qjs::JS_EVAL_TYPE_GLOBAL, true)
    }

    fn run(&self, source: &str) -> Outcome {
        self.eval_bytes(source.as_bytes(), qjs::JS_EVAL_TYPE_GLOBAL, false)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe {
            qjs::JS_FreeContext(self.ctx);
            qjs::JS_FreeRuntime(self.rt);
        }
    }
}

fn ok(value: &str) -> Outcome {
    Outcome {
        value: Ok(value.to_owned()),
        position: None,
        pending: false,
    }
}

/// Valid code: a regexp after `if (a)`, which the lookahead before Q60 read as divisions that
/// end the function expression with `) =>`, so that the code was rejected.
const FAKE_ARROW: &str = r"(function(){if(a) /\}\)=>/;})";

/// The lookahead reads regexps after a closing bracket as divisions; code that it misread as
/// arrow function parameters compiles, as in other engines, where the parse skips the lookahead:
/// at a `(` whose next token cannot start arrow parameters. Where the lookahead still runs, such
/// code is still rejected (Q60).
#[test]
fn regexp_after_a_condition_is_not_an_arrow() {
    let engine = Engine::new();
    for source in [
        FAKE_ARROW.to_owned(),
        format!("[{FAKE_ARROW}]"),
        format!("[{FAKE_ARROW}{}]", " ".repeat(72)),
        format!("x = ({FAKE_ARROW}, 1)"),
    ] {
        assert_eq!(engine.compile(&source), ok("compiled"), "{source}");
    }
    let source = r"var a = 1; var f = (function(){ if (a) /\}\)=>/; return 7; }); [f(), f.length]";
    assert_eq!(engine.run(source), ok("7,0"));
    for source in [
        r"(a,function(){if(a) /\}\)=>/;})",
        r"(b=>{if(a) /\}\)=>/;})",
    ] {
        assert!(engine.compile(source).value.is_err(), "{source}");
    }
}

/// Brackets in a function whose keyword mode differs from that of the scan around it, as in a
/// strict module of a sloppy bundle: their results replace those of the outer scan (Q60).
#[test]
fn nested_brackets_in_another_keyword_mode() {
    let engine = Engine::new();
    let p = format!("\"{}\"", "p".repeat(70));
    let source = format!(
        "(() => {{ var modules = {{ \
         1: (e, t, n) => {{ \"use strict\"; \
         return [(0, {p}, ((a, b) => [a, ([a, b] = [b, a], a), {p}.length])(1, 2))]; }}, \
         2: function* (e) {{ yield [(0, {p}, ((a, b) => (a + b))(1, (2, {p}, (3, 4)))), 5]; }} }}; \
         return String([modules[1](), [...modules[2]()]]); }})()"
    );
    assert_eq!(engine.run(&source), ok("1,2,70,5,5"));
}

/// The lookahead reads ahead of the parser: its errors (a misread regexp) and the sourceURL
/// directives it finds in what it misreads as comments do not stay behind (Q60).
#[test]
fn lookahead_leaves_no_exception() {
    let engine = Engine::new();
    let pad = " ".repeat(72);
    let sources = [
        "(function(){ if (a) /=/; })".to_owned(),
        "[(function(){ if (a) /=/; })]".to_owned(),
        format!("[(function(){{ if (a) /=/; }}){pad}]"),
        "(`4` / 2)".to_owned(),
        "[(`4` / 2)]".to_owned(),
        format!("[function* f(){{return [{pad}of / 2]}}]"),
        format!("[async function f(){{return [{pad}yield /=x]}}]"),
        format!("[class C{{static{{[{pad}`a${{b}}` / 2]}}}}]"),
        format!("[{FAKE_ARROW}]"),
        format!("let y = ((()=>{{{pad}try{{}}catch(e){{}} /[//# sourceURL=fake ]/;}})());"),
    ];
    for source in &sources {
        assert_eq!(engine.compile(source), ok("compiled"), "{source}");
    }
    let source = format!(
        "var a = 0, b = 4, x = 8; [{}] + ''",
        sources[3..6].join(", ")
    );
    assert!(engine.run(&source).value.is_ok(), "{source}");
}

/// Real sourceURL directives count, those that the lookahead found in regexps do not (Q60).
#[cfg(feature = "debugger")]
#[test]
fn source_url_of_comments_only() {
    let engine = Engine::new();
    let url = |source: &str| unsafe {
        let mut buf = source.as_bytes().to_vec();
        buf.push(0);
        let v = qjs::JS_Eval(
            engine.ctx,
            buf.as_ptr() as *const _,
            source.len(),
            c"compiler.js".as_ptr(),
            (qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_COMPILE_ONLY) as c_int,
        );
        assert_ne!(v.tag(), qjs::JS_TAG_EXCEPTION as i32, "{source}");
        let atom = qjs::JS_GetScriptSourceURL(engine.ctx, v);
        let out = (atom != 0).then(|| {
            let s = qjs::JS_AtomToCString(engine.ctx, atom);
            let out = CStr::from_ptr(s).to_string_lossy().into_owned();
            qjs::JS_FreeCString(engine.ctx, s);
            qjs::JS_FreeAtom(engine.ctx, atom);
            out
        });
        qjs::JS_FreeValue(engine.ctx, v);
        out
    };
    let fake_line = "(function(){ if (a) /[//# sourceURL=fake ]/; })";
    let fake_block = "[function(){ if (a) /[/*# sourceURL=fake */]/; }]";
    for fake in [fake_line, fake_block] {
        assert_eq!(url(fake), None);
        assert_eq!(url(&format!("[{fake}]")), None);
        assert_eq!(
            url(&format!("//# sourceURL=before.js\n{fake}")).as_deref(),
            Some("before.js")
        );
        assert_eq!(
            url(&format!("{fake}\n//# sourceURL=after.js")).as_deref(),
            Some("after.js")
        );
        assert_eq!(
            url(&format!("[{fake}\n/*# sourceURL=inside.js */]")).as_deref(),
            Some("inside.js")
        );
    }
}

/// Arrow parameters that start with what a simple reading takes for a keyword, a comment end or
/// an unknown character are looked ahead for: these compile without repeating the parse, which
/// would fail at the misread regexp before them (Q60).
#[test]
fn arrow_parameters_that_look_like_other_tokens() {
    let engine = Engine::new();
    let arrows: [&[u8]; 9] = [
        br"(in\u0074)=>in\u0074",
        br"(function\u0058)=>functionX",
        "(//c\u{2028}x)=>x".as_bytes(),
        "(//c\u{2029}x)=>x".as_bytes(),
        b"(/*\0*/x)=>x",
        b"(<!-- c\nx)=>x",
        b"(\n-->c\nx)=>x",
        "(\u{e9})=>\u{e9}".as_bytes(),
        "(\u{a0}x)=>x".as_bytes(),
    ];
    for arrow in arrows {
        let mut source = format!("var a = 0; {FAKE_ARROW}; (").into_bytes();
        source.extend_from_slice(arrow);
        source.extend_from_slice(b")(5)");
        let outcome = engine.eval_bytes(&source, qjs::JS_EVAL_TYPE_GLOBAL, false);
        assert_eq!(outcome, ok("5"), "{}", String::from_utf8_lossy(&source));
    }
}

/// A parse that skipped a lookahead and failed reports the error of a parse with all
/// lookaheads (Q60).
#[test]
fn errors_after_a_skipped_lookahead() {
    let engine = Engine::new();
    let error = |message: &str, line, column| Outcome {
        value: Err(message.to_owned()),
        position: Some((line, column)),
        pending: false,
    };
    let cases = [
        (
            "(1) => 1",
            error("SyntaxError: missing formal parameter", 1, 2),
        ),
        (
            "(0); let a = ;",
            error("SyntaxError: unexpected token in expression: ';'", 1, 14),
        ),
        (
            "x = (a + 1) => 2",
            error("SyntaxError: expecting ','", 1, 8),
        ),
        (
            "f((0), (1, 2) => 3)",
            error("SyntaxError: missing formal parameter", 1, 9),
        ),
        (
            "(\"s\") => 0;",
            error("SyntaxError: missing formal parameter", 1, 2),
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(engine.compile(source), expected, "{source}");
    }
    // An error that only the compilation after the parse finds is reported as without the
    // lookahead's misreading.
    for (tail, flags, message) in [
        (
            "this.#x;",
            qjs::JS_EVAL_TYPE_GLOBAL,
            "SyntaxError: undefined private field '#x'",
        ),
        (
            "export { missing };",
            qjs::JS_EVAL_TYPE_MODULE,
            "SyntaxError: exported variable 'missing' does not exist",
        ),
    ] {
        let alone = engine.eval_bytes(tail.as_bytes(), flags, true);
        assert_eq!(alone.value, Err(message.to_owned()), "{tail}");
        let outcome = engine.eval_bytes(format!("{FAKE_ARROW}; {tail}").as_bytes(), flags, true);
        assert_eq!(outcome, alone, "{tail}");
    }
}

/// The line and column of a byte offset as QuickJS counts them: lines end at line feeds only, and
/// a column is a byte that is not a UTF-8 continuation byte.
fn line_col(source: &[u8], offset: usize) -> (i32, i32) {
    let before = &source[..offset];
    let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
    let start = before
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    let column = before[start..]
        .iter()
        .filter(|&&b| b & 0xc0 != 0x80)
        .count()
        + 1;
    (line as i32, column as i32)
}

/// Comments of about `width` bytes of `text`, which moves positions across the steps of the
/// index (Q61).
fn padding(text: &str, width: usize) -> String {
    let mut pad = "/*".to_owned();
    while pad.len() < width {
        pad.push_str(text);
    }
    pad + "*/"
}

const TEXTS: [&str; 9] = [
    " ",
    "\u{e9}",
    "\u{4e2d}",
    "\u{1f600}",
    "\r\n",
    "\u{2028}",
    "\u{2029}",
    "\r",
    "\t",
];
const WIDTHS: [usize; 16] = [
    0, 1, 7, 8, 9, 63, 64, 65, 127, 128, 129, 255, 256, 257, 511, 513,
];

/// Positions of run-time errors in nested functions, whose positions are computed after those of
/// the functions they contain, in a long source with multi-byte characters and line terminators
/// other than a line feed (Q61).
#[test]
fn positions_of_run_time_errors() {
    let engine = Engine::new();
    let mut source = String::new();
    let mut expected = vec![];
    let mut k = 0;
    for text in TEXTS {
        for width in WIDTHS {
            let pad = padding(text, width);
            let head =
                format!("function g{k}(i) {{{pad} if (i) return (function () {{{pad} return ");
            let inner = source.len() + head.len();
            let middle = format!("u{k}a; }})();{pad}\nreturn ");
            let outer = inner + middle.len();
            source += &format!("{head}{middle}u{k}b; }}\n");
            expected.push((outer, inner));
            k += 1;
        }
    }
    let run = format!(
        "{source}var r = []; for (var k = 0; k < {k}; k++) for (var i = 0; i < 2; i++) \
         try {{ this['g' + k](i) }} catch (e) {{ r.push(e.stack.match(/compiler.js:(\\d+:\\d+)/)[1]) }} \
         r.join()"
    );
    let bytes = run.as_bytes();
    let expected: Vec<String> = expected
        .iter()
        .flat_map(|&(outer, inner)| [outer, inner])
        .map(|offset| {
            let (line, column) = line_col(bytes, offset);
            format!("{line}:{column}")
        })
        .collect();
    assert_eq!(engine.run(&run), ok(&expected.join(",")));
}

/// Positions of syntax errors after multi-byte characters and line terminators (Q61).
#[test]
fn positions_of_syntax_errors() {
    let engine = Engine::new();
    for text in TEXTS {
        for width in WIDTHS {
            for prefix in ["", "function f() { return 1 }\n"] {
                let pad = padding(text, width);
                let source = format!("{prefix}{pad}{pad}\nlet x = {pad};");
                let offset = source.len() - 1;
                let outcome = engine.compile(&source);
                assert_eq!(
                    outcome.position,
                    Some(line_col(source.as_bytes(), offset)),
                    "{source:?}"
                );
            }
        }
    }
}
