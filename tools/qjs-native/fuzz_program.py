#!/usr/bin/env python3
"""Random programs for the native tier's fuzzer (patch Q96, tools/qjs-native/fuzz.py).

fuzz_program.py SEED prints the program of a seed. A program is the same for the same seed. It
reads the global __mode: with 0, for the profiling run, its functions get tame values (small ints,
arrays and typed arrays of one kind, 8-bit strings, objects of one shape); with 1 or more they get
those first and others after (doubles, -0, NaN, values near 2^31, strings, objects, holes, typed
arrays of other kinds and on resizable buffers, a second typed array that is a view on the buffer of
the first, which some programs also profile, longer loops), and callbacks run from inside their
loops detach and resize buffers, change arrays, shapes and prototypes, and replace builtins: what
native code made from the first run has to leave to the interpreter; __mode chooses which values
and changes, and when. It prints everything it computed (but of a long log of intermediate values
only its start and length), with -0, NaN and exceptions told apart, long strings by their start and
length, and what generators yield and return, from a promise job, so that async functions have run;
strings that calls keep for later ones are cut back between the calls of the driver, so that they
do not double on from one call to the next. With the
debugger (__breakpoint of bench/runner.c), its loops stop at breakpoints that read every variable
of every frame and write some of the loop's function with the values they have.

Every fourth program is instead servo-quickjs/tests/native/random_inlined_calls.js with
../inline_random.js and the seed: small functions whose calls call inlining (Q85) can inline.
"""

import json
import random
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
NATIVE_TESTS = ROOT / "servo-quickjs" / "tests" / "native"

INTS = ["0", "1", "2", "3", "7", "-1", "-3", "31", "32", "255", "256", "1000", "65535", "0x7fff", "0x7fffffff",
        "-0x80000000", "0x3fffffff", "1073741824", "46341", "-46341"]
DOUBLES = ["0.5", "-0.5", "1.5", "-0", "NaN", "Infinity", "-Infinity", "2147483648", "4294967295", "4294967296",
           "1e21", "-1e-7", "9007199254740993", "0.1", "2.5", "-2147483649"]
WILD = DOUBLES + ['"7"', '""', '"abc"', "null", "undefined", "true", "false", "({ valueOf() { return 3; } })", "[]",
                  "[5]", "10n", "Symbol.iterator", "(function () {})", '"\\u0101x"']
BINARY = ["+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>", ">>>"]
COMPARE = ["<", "<=", ">", ">=", "==", "!=", "===", "!=="]
UNARY = ["-", "+", "~", "!"]
TYPED_ARRAYS = ["Uint8Array", "Int8Array", "Uint8ClampedArray", "Int16Array", "Uint16Array", "Int32Array",
                "Uint32Array", "Float32Array", "Float64Array"]
MATH1 = ["floor", "ceil", "trunc", "round", "sqrt", "abs", "fround", "sin", "cos", "tan", "exp", "log", "atan"]
MATH2 = ["min", "max", "imul", "pow", "atan2"]
# names a unit reads and writes on its object: own (p, q, a), on the prototype chain (r, b, c, m)
FIELDS = ["p", "q", "r", "a", "b", "c", "m"]

PRELUDE = r"""var __m = typeof __mode === "number" ? __mode : 0;
var __dbg = typeof __breakpoint === "function";
var res = [], log = [], pend = [], fns = [], calls = 0;
var G0 = 1, G1 = 2, G2 = 3, G3 = 4;
globalThis.G4 = 5;
// what is printed of a string: a long one, which a loop that doubles a string makes, by its
// start and its length
function cut(s) { return s.length > 200 ? s.slice(0, 50) + "..." + s.length : s; }
function show(v) {
    if (typeof v === "number") return Object.is(v, -0) ? "-0" : String(v);
    if (typeof v === "bigint") return v + "n";
    if (typeof v === "symbol") return "sym";
    if (typeof v === "function") return "fn";
    if (Array.isArray(v)) return "[" + v.map(show).join() + "]";
    if (v && typeof v === "object") return "obj";
    return typeof v + ":" + cut(String(v));
}
// a long string kept from one call to the next, cut back so that calls do not double it on
function trim(o, k) {
    var v = o[k];
    if (typeof v === "string" && v.length > 1000) try { o[k] = v.slice(0, 1000); } catch (e) {}
}
// the target of breakpoints, and a value equal to another, which a breakpoint writes
function hit(v) { return v; }
function copy(v) { return typeof v === "string" ? (v + "!").slice(0, -1) : v; }
function mkarr(rep, wild, u) {
    var a = [];
    for (var i = 0; i < 12; i++) a.push((i * 7 + rep + u) & 31);
    if (wild) {
        var k = (rep + u) % 6;
        if (k == 0) a[3] = W[rep % W.length];
        else if (k == 1) a[20] = 1;
        else if (k == 2) a.length = 4;
        else if (k == 3) delete a[2];
        else if (k == 4) a[5] = 0.5;
        else Object.defineProperty(a, 1, { get: function () { return 4.5; }, configurable: true });
    }
    return a;
}
function mkta(C, rep, wild, u) {
    var t;
    if (wild && rep % 7 == 1) {
        var buf = new ArrayBuffer(16 * C.BYTES_PER_ELEMENT, { maxByteLength: 64 * C.BYTES_PER_ELEMENT });
        t = new C(buf);
    } else if (wild && rep % 7 == 4) {
        t = new C(new ArrayBuffer(32 * C.BYTES_PER_ELEMENT), 4 * C.BYTES_PER_ELEMENT, 16);
    } else {
        t = new C(16);
    }
    for (var i = 0; i < t.length; i++) t[i] = (i * 13 + rep + u) & 127;
    return t;
}
// a second typed array: its own, or with share a view of its kind on the first one's buffer, at an
// offset of 0 or 1 element from the first one's start
function mktb(C, ta, rep, share, u) {
    if (!share) return mkta(C, rep, false, u + 1);
    var buf = ta.buffer, k = C.BYTES_PER_ELEMENT, off = ta.byteOffset - ta.byteOffset % k + (rep & 1) * k;
    var len = (buf.byteLength - off) / k | 0;
    return new C(buf, off, len < 16 ? len : 16);
}
function mkstr(rep, wild) {
    var s = "abcdefghij" + (rep & 7);
    if (wild && rep % 3 == 0) s = s + "\u0101\u2603";
    if (wild && rep % 3 == 1) s = s + String(rep) + s;
    return s;
}
// a chain of prototypes that callbacks change, and reset() puts back
var TOP = { m: function () { return 1; }, c: 0.5 };
var MID = Object.create(TOP);
MID.b = 20;
var BOT = Object.create(MID);
BOT.r = 9;
BOT.c = 30;
function C(p, q) { this.p = p; this.q = q; this.a = 1; }
C.prototype = BOT;
function reset() {
    Object.setPrototypeOf(BOT, MID);
    Object.setPrototypeOf(MID, TOP);
    BOT.r = 9; BOT.c = 30; MID.b = 20;
    delete TOP.r; delete TOP.a; delete MID.r; delete MID.length;
    Darr.length = 3;
    TOP.m = function () { return 1; };
    delete Object.prototype.q; delete Object.prototype.c;
    for (var g = 0; g < 5; g++) trim(globalThis, "G" + g);
    for (var k of Object.getOwnPropertyNames(Darr)) trim(Darr, k);
    for (var k of Object.keys(Do)) trim(Do, k);
}
function mkobj(rep, wild, u) {
    var o = wild && rep % 5 == 3 ? Object.create(MID) : new C(rep & 15, u);
    if (wild && rep % 4 == 0) { o.z = 1; delete o.z; }
    if (wild && rep % 4 == 1) Object.defineProperty(o, "q", { get: function () { return 77; }, configurable: true });
    if (wild && rep % 6 == 5) { for (var j = 0; j < 20; j++) o["d" + j] = j; }
    return o;
}
function rec(k, acc) { if (!(k > 0)) return acc; var r = rec(k - 1, (acc * 3 + k) | 0); return k & 1 ? r + 0.5 : r - 1; }
function reca(k, acc) { if (!(k > 0)) return acc; try { return recb(k - 1, acc + k); } finally { acc = -acc; } }
function recb(k, acc) { if (k === 3 && __m) throw new TypeError("deep"); return reca(k, acc * 2); }
// changes from inside loops, in the checked run only
var fxn = 0;
function fx(k, arr, ta, o) {
    if (!__m) return 0;
    fxn++;
    var c = (fxn * 7 + k + __m * 5) % 31;
    try {
        if (c == 0 && ta) ta.buffer.transfer();
        else if (c == 1 && ta && ta.buffer.resizable) ta.buffer.resize(ta.buffer.byteLength >> 1);
        else if (c == 2 && arr) arr.length = 1;
        else if (c == 3 && arr) arr[40] = 2.5;
        else if (c == 4 && arr) arr.push("s");
        else if (c == 5 && o) delete o.p;
        else if (c == 6 && o) Object.defineProperty(o, "p", { get: function () { return 1.5; }, configurable: true });
        else if (c == 7 && o) Object.setPrototypeOf(o, { r: "x" });
        else if (c == 8) G1 = "g";
        else if (c == 9 && arr) Object.defineProperty(arr, 2, { get: function () { return -0; }, configurable: true });
        else if (c == 10 && ta && ta.buffer.resizable) ta.buffer.resize(ta.buffer.maxByteLength);
        else if (c == 11 && arr) arr[1] = { valueOf: function () { G2 = 0.5; return 3; } };
        else if (c == 12 && o) o.q = "qs";
        else if (c == 13 && arr) arr.length = 0;
        else if (c == 14) TOP.a = "top";
        else if (c == 15) delete MID.b;
        else if (c == 16) Object.defineProperty(MID, "r", { get: function () { return 9.5; }, configurable: true });
        else if (c == 17) Object.setPrototypeOf(MID, { b: "x", c: "midc" });
        else if (c == 18) Object.setPrototypeOf(BOT, TOP);
        else if (c == 19) Object.prototype.c = "objc";
        else if (c == 20) delete BOT.c;
        else if (c == 21 && o) Object.freeze(o);
        else if (c == 22 && o) Object.preventExtensions(o);
        else if (c == 23 && o) { for (var j = 0; j < 30; j++) o["e" + j] = j; for (j = 0; j < 30; j += 3) delete o["e" + j]; }
        else if (c == 24) TOP.m = 0;
        else if (c == 25) Object.defineProperty(MID, "length", { get: function () { return 77; }, configurable: true });
        else if (c == 26 && ta) Object.defineProperty(ta, "length", { value: 3 });
    } catch (e) {
        log.push("F" + e.name);
    }
    return c & 1 ? c : 0;
}
// builtins and prototypes replaced, in the checked run only
function mutate(u) {
    try {
        var k = (u + __m) % 9;
        if (k == 0) Math.floor = function (x) { return 7; };
        else if (k == 1) String.prototype.charCodeAt = function (i) { return 5; };
        else if (k == 2) Object.defineProperty(TOP, "r", { get: function () { return "g"; }, configurable: true });
        else if (k == 3) Object.defineProperty(globalThis, "G4", { get: function () { return 0.25; }, set: function (v) {}, configurable: true });
        else if (k == 4) Object.setPrototypeOf(TOP, { p: "proto" });
        else if (k == 5) Math.min = Math.max;
        else if (k == 6) Array.prototype[4] = "hole";
        else if (k == 7) Object.prototype.q = "oq";
        else G0 = "str";
    } catch (e) {
        log.push("M" + e.name);
    }
}
"""

# at most LOG_SHOWN entries of the log, and how many it has, so that nested loops that log cannot print
# more than a run may
LOG_SHOWN = 20000
TAIL = r"""Promise.all(pend).then(function () {
    for (var i = 0; i < fns.length && i < 50; i++) res.push(show(fns[i]()));
    console.log(res.join("\n") + "\n" + log.slice(0, %d).join(",") + "\n" + log.length + "\n" + show(G0) + show(G2));
});
""" % LOG_SHOWN


def inlined_calls_program(seed):
    """servo-quickjs/tests/native/random_inlined_calls.js with the generator and the seed, in one file."""
    generator = (ROOT / "servo-quickjs" / "tests" / "inline_random.js").read_text()
    return (f"var __seed = {seed};\nvar __generator = {json.dumps(generator)};\n"
            + (NATIVE_TESTS / "prelude.js").read_text() + (NATIVE_TESTS / "random_inlined_calls.js").read_text())


class Generator:
    """A program of 4 to 9 units, the functions under test, each called from a loop of its own over
    tame values and others; a unit calls earlier ones, and its small functions."""

    def __init__(self, seed):
        self.r = random.Random(seed)
        self.lines = []
        self.units = []
        # the objects each unit takes, after a, b and n
        self.unit_objs = {}
        self.strict = self.r.random() < 0.3

    def ch(self, xs):
        return self.r.choice(xs)

    def p(self, x):
        return self.r.random() < x

    # expressions

    def num_const(self):
        return self.ch(INTS[:12]) if self.p(0.8) else self.ch(INTS + DOUBLES)

    def index(self, ctx):
        k = self.r.randint(0, 3)
        i = self.ch(ctx["loops"]) if ctx["loops"] else "0"
        return self.ch([i, f"({i} + {k})", f"({i} - {k})", f"(({i} * {k + 1}) & 15)", f"({i} >> 1)", f"({i} % 7)",
                        self.ch(["0", "1", "5", "-1", "20"])])

    def num(self, ctx):
        return self.ch(ctx["nums"])

    def atom(self, ctx):
        c = self.r.random()
        objs = ctx["objs"]
        if c < 0.30:
            return self.num(ctx)
        if c < 0.36:
            return ctx["n"]
        if c < 0.45 and ctx["loops"]:
            return self.ch(ctx["loops"])
        if c < 0.55:
            return self.num_const()
        if c < 0.62 and "arr" in objs:
            return f"arr[{self.index(ctx)}]"
        if c < 0.70 and "ta" in objs:
            return f"{self.ch(['ta', 'tb'] if 'tb' in objs else ['ta'])}[{self.index(ctx)}]"
        if c < 0.75 and "str" in objs:
            return self.ch([f"str.charCodeAt({self.index(ctx)})", "str.length"])
        if c < 0.80 and "o" in objs:
            return self.ch([f"o.{self.ch(FIELDS[:-1])}", "(o.m ? 1 : 2)", "o.length"])
        if c < 0.83 and "arr" in objs:
            return "arr.length"
        if c < 0.86 and "ta" in objs:
            return "ta.length"
        if c < 0.89:
            return f"G{self.r.randint(0, 4)}"
        if c < 0.92 and ctx["callees"]:
            return self.call(ctx)
        if c < 0.935 and ctx["helpers"]:
            h, k = self.ch(ctx["helpers"])
            return f"{h}({', '.join(self.atom(ctx) for _ in range(self.r.randint(max(0, k - 1), k + 1)))})"
        if c < 0.95 and ctx["args_obj"]:
            return f"arguments[{self.r.randint(0, 2)}]"
        return ctx[self.ch(["a", "b"])]

    def call(self, ctx):
        """A call of an earlier plain unit, with this one's objects or its defaults; calls in loops
        multiply, so a call of the driver makes at most 40."""
        f = self.ch(ctx["callees"])
        args = [self.atom(ctx), self.atom(ctx), self.ch(["4", f"({ctx['n']} & 3)", "2"])]
        args += [o if o in ctx["objs"] else "D" + o for o in self.unit_objs[f]]
        call = f"{f}({', '.join(args)})"
        call = f"{call}[{self.r.randint(0, 2)}]" if self.p(0.7) else f"({call}).length"
        return f"(++calls < 40 ? {call} : -1)"

    def expr(self, ctx, depth=0):
        if depth > 2 or self.p(0.3):
            return self.atom(ctx)
        c = self.r.random()

        def e():
            return self.expr(ctx, depth + 1)
        if c < 0.55:
            return f"({e()} {self.ch(BINARY)} {e()})"
        if c < 0.65:
            return f"({self.ch(UNARY)} {e()})"
        if c < 0.75:
            return f"Math.{self.ch(MATH1)}({e()})"
        if c < 0.82:
            return f"Math.{self.ch(MATH2)}({e()}, {e()})"
        if c < 0.90:
            return f"({self.cond(ctx, depth + 1)} ? {e()} : {e()})"
        if c < 0.95:
            return f"({e()} {self.ch(['&&', '||', '??'])} {e()})"
        return f"(({e()}) | 0)"

    def helper_expr(self, params, depth):
        """The body of a small function that call inlining can inline."""
        if depth > 2 or self.p(0.3):
            return self.ch(params + params + ["0", "1", "7", "-3", "0x7fffffff", "65535", "true", "null", '"s"'])
        c = self.r.random()
        if c < 0.6:
            return (f"({self.helper_expr(params, depth + 1)} {self.ch(BINARY + COMPARE)} "
                    f"{self.helper_expr(params, depth + 1)})")
        if c < 0.8:
            return f"({self.ch(['-', '+', '~', '!', 'typeof '])} {self.helper_expr(params, depth + 1)})"
        return f"(({self.helper_expr(params, depth + 1)}) ** {self.ch(['2', '1', '0'])})"

    def cond(self, ctx, depth=0):
        if self.p(0.2):
            return self.num(ctx)
        return f"({self.expr(ctx, depth + 1)} {self.ch(COMPARE)} {self.expr(ctx, depth + 1)})"

    # statements

    def lhs(self, ctx):
        c = self.r.random()
        objs = ctx["objs"]
        if c < 0.6:
            return self.num(ctx)
        if c < 0.72 and "arr" in objs:
            return f"arr[{self.index(ctx)}]"
        if c < 0.86 and "ta" in objs:
            return f"{self.ch(['ta', 'tb'] if 'tb' in objs else ['ta'])}[{self.index(ctx)}]"
        if c < 0.93 and "o" in objs:
            return f"o.{self.ch(FIELDS[:-1])}"
        if c < 0.96:
            return f"G{self.r.randint(0, 4)}"
        # not n, which bounds loops
        return ctx[self.ch(["a", "b"])]

    def stmt(self, ctx, depth, out):
        ind = "    " * (depth + 1)
        c = self.r.random()
        objs = ctx["objs"]
        if ctx["budget"][0] <= 0:
            c = 0.0
        ctx["budget"][0] -= 1
        v, w = self.num(ctx), self.num(ctx)
        if 0 < c < 0.15 and "tb" in objs:
            # an element written through one view and the other and read again through the first,
            # with nothing between that could write it
            x, y = self.ch([("ta", "tb"), ("tb", "ta")])
            i = self.index(ctx)
            j = self.ch([i, "0", "1", f"({i} >> 1)", f"({i} << 1)"])
            out.append(f"{ind}{x}[{i}] = {self.num_const()}; {y}[{j}] = {self.ch([w, self.num_const()])}; "
                       f"{v} += {x}[{i}];")
        elif c < 0.33:
            op = self.ch(["=", "=", "+=", "-=", "*=", "|=", "^=", "&=", ">>=", "<<=", ">>>="])
            out.append(f"{ind}{self.lhs(ctx)} {op} {self.expr(ctx)};")
        elif c < 0.40:
            out.append(f"{ind}{self.ch([v + '++', v + '--', '++' + v, '--' + v])};")
        elif c < 0.48:
            out.append(f"{ind}if {self.paren(self.cond(ctx))} {{")
            self.block(ctx, depth + 1, out, 1, 3)
            if self.p(0.5):
                out.append(f"{ind}}} else {{")
                self.block(ctx, depth + 1, out, 1, 2)
            out.append(f"{ind}}}")
        elif c < 0.60 and depth < 3:
            self.loop(ctx, depth, out)
        elif c < 0.64 and ctx["loops"]:
            label = f" {self.ch(ctx['labels'])}" if self.p(0.4) else ""
            out.append(f"{ind}if {self.paren(self.cond(ctx))} {self.ch(['break', 'continue'])}{label};")
        elif c < 0.68 and depth < 3:
            out.append(f"{ind}switch ({self.expr(ctx)} & 3) {{")
            for k in range(self.r.randint(1, 4)):
                out.append(f"{ind}case {k}:")
                self.block(ctx, depth + 1, out, 0, 2)
                if self.p(0.6):
                    out.append(f"{ind}    break;")
            if self.p(0.5):
                out.append(f"{ind}default:")
                self.block(ctx, depth + 1, out, 0, 2)
            out.append(f"{ind}}}")
        elif c < 0.72 and depth < 3:
            out.append(f"{ind}try {{")
            self.block(ctx, depth + 1, out, 1, 3)
            if self.p(0.5):
                out.append(f"{ind}    if {self.paren(self.cond(ctx))} throw new RangeError('r' + {self.atom(ctx)});")
            if self.p(0.7):
                out.append(f"{ind}}} catch (e) {{")
                out.append(f"{ind}    {v} = ({w} | 0) + 1;")
                out.append(f"{ind}    log.push(String(e && e.message).slice(0, 12));")
                if self.p(0.3):
                    out.append(f"{ind}}} finally {{")
                    self.block(ctx, depth + 1, out, 0, 2)
            else:
                out.append(f"{ind}}} finally {{")
                self.block(ctx, depth + 1, out, 0, 2)
            out.append(f"{ind}}}")
        elif c < 0.75 and "arr" in objs:
            # arrays stay short: units return copies of them
            change = self.ch([f"if (arr.length < 48) arr.push({self.expr(ctx)})", "arr.pop()",
                              f"arr.length = {self.index(ctx)} & 31"])
            out.append(f"{ind}{change};")
        elif c < 0.77 and "o" in objs:
            change = self.ch(["delete o.q", "o.s = 1", "o.p = o.q", "o.b = o.r",
                              'Object.defineProperty(o, "r", { value: 5, writable: false })'])
            out.append(f"{ind}if {self.paren(self.cond(ctx))} {change};")
        elif c < 0.80:
            out.append(f"{ind}{{ let w = {self.expr(ctx)}; const k = w ^ 1; {v} = (function () {{ return w + k; }})(); }}")
        elif c < 0.83 and ctx["callees"]:
            out.append(f"{ind}{v} = {self.call(ctx)};")
        elif c < 0.85 and ctx["loops"] and ctx["kind"] == "gen":
            out.append(f"{ind}yield {self.expr(ctx)};")
        elif c < 0.87 and ctx["loops"] and ctx["kind"] == "async":
            out.append(f"{ind}{v} += await {self.expr(ctx)};")
        elif c < 0.885 and ctx["args_obj"]:
            # not arguments[2], which is n where the arguments object is mapped
            out.append(f"{ind}arguments[{self.r.randint(0, 1)}] = {self.expr(ctx)};")
        elif c < 0.90 and ctx["loops"]:
            self.breakpoint(ctx, ind, out)
        elif c < 0.92:
            self.small(ctx, ind, out, v, w)
        elif c < 0.935 and ctx["loops"]:
            args = ", ".join(o if o in objs else "undefined" for o in ("arr", "ta", "o"))
            out.append(f"{ind}{v} += fx({self.ch(ctx['loops'])}, {args});")
        elif c < 0.945 and not ctx["loops"] and not ctx["callable"]:
            # long enough for the interpreter to offer the loop to native code without the test modes
            j = f"j{depth}"
            out.append(f"{ind}for (var {j} = 0; {j} < {self.ch(['3000', '12000'])}; {j}++) "
                       f"{v} = ({v} + {self.ch([j, f'({j} & 7)', 'G3'])}) | 0;")
        elif c < 0.96:
            out.append(f"{ind}log.push(show({self.expr(ctx)}));")
        else:
            out.append(f"{ind}{v} = {self.expr(ctx)};")

    def small(self, ctx, ind, out, v, w):
        """Increments of elements and fields, string building and reading, typeof tests,
        destructuring, recursion."""
        k = self.r.randint(0, 11)
        objs = ctx["objs"]
        sb = ctx["sb"]
        if k == 0 and "arr" in objs:
            out.append(f"{ind}{v} += arr[{self.index(ctx)}]{self.ch(['++', '--'])};")
        elif k == 1 and "ta" in objs:
            out.append(f"{ind}{self.ch(['++', '--'])}ta[{self.index(ctx)}];")
        elif k == 2 and "o" in objs:
            out.append(f"{ind}{v} = o.{self.ch(['p', 'q', 'a'])}++;")
        elif k == 3:
            out.append(f"{ind}{sb} += String.fromCharCode(65 + ({self.expr(ctx)} & 15)); "
                       f"{v} += {sb}.charCodeAt({self.index(ctx)}) + {sb}.length;")
        elif k == 4:
            out.append(f"{ind}if (typeof {v} === 'number' && {v} === {v}) {v} = {self.expr(ctx)}; else {v} = 1;")
        elif k == 5:
            out.append(f"{ind}blk: {{ if {self.paren(self.cond(ctx))} break blk; {v} = ({v} | 0) + 1; }}")
        elif k == 6 and "o" in objs:
            out.append(f"{ind}o.p = o.q = {self.expr(ctx)};")
        elif k == 7 and "arr" in objs:
            out.append(f"{ind}arr[{self.index(ctx)}] = arr[{self.index(ctx)}] = {self.expr(ctx)}; "
                       f"arr[{self.index(ctx)}] += arr[{self.index(ctx)}] -= 1;")
        elif k == 8 and "ta" in objs:
            out.append(f"{ind}ta[{self.index(ctx)}] = ta[{self.index(ctx)}] = {self.expr(ctx)}; "
                       f"{v} = ta[{self.index(ctx)}] += {w};")
        elif k == 9:
            out.append(f"{ind}[{v}, {w}] = [{w}, {v}];")
        elif k == 10 and "o" in objs:
            out.append(f"{ind}({{ p: {v}, q: {w} }} = o); {v} = o?.r ?? {w}; o['p' + ({v} & 1 ? '' : '')] += 1;")
        elif self.p(0.5):
            out.append(f"{ind}{v} = ({v} in {{ 1: 1, 2: 2 }}) ? {w} : ({w} instanceof Object ? 1 : 2);")
        else:
            # results whose kind changes with the depth
            out.append(f"{ind}{v} = {self.ch(['rec', 'reca'])}(({self.expr(ctx)}) & 7, {w});")

    def breakpoint(self, ctx, ind, out):
        """A breakpoint in hit() that reads the variables of every frame, those of this one while
        native code may run it, and may write some of this function's with the values they have:
        the writes have to fail where native code runs the frame, and change nothing elsewhere.
        Their names are the unit's own, so that no other frame has them."""
        names = self.r.sample(ctx["writable"], self.r.randint(0, 3))
        values = "{ " + ", ".join(f"{n}: copy({n})" for n in names) + " }" if names else "undefined"
        v = self.num(ctx)
        out.append(f"{ind}if (__dbg && {self.ch(ctx['loops'])} === {self.r.randint(0, 5)}) "
                   f"{{ __breakpoint(hit, 0, {values}); {v} = hit({v}); }}")

    def paren(self, s):
        return s if s.startswith("(") and s.endswith(")") else f"({s})"

    def block(self, ctx, depth, out, lo, hi):
        for _ in range(self.r.randint(lo, hi)):
            self.stmt(ctx, depth, out)

    def loop(self, ctx, depth, out):
        ind = "    " * (depth + 1)
        i = f"i{depth}"
        label = f"L{depth}"
        n = ctx["n"]
        if depth == 0:
            count = self.ch([n, n, f"({n} >> 1)", "8", f"({n} + 3)", f"({n} * 8)"])
        else:
            count = self.ch(["5", f"(({n} & 7) + 2)", f"Math.min({n}, 9)", f"({n} >> 2)"])
        sub = {**ctx, "loops": ctx["loops"] + [i], "labels": ctx["labels"] + [label]}
        c = self.r.random()
        decl = "let" if self.p(0.4) else "var"
        if c < 0.6:
            out.append(f"{ind}{label}: for ({decl} {i} = 0; {i} < {count}; {i}++) {{")
            if decl == "let" and self.p(0.3):
                out.append(f"{ind}    fns.push(function () {{ return {i}; }});")
        elif c < 0.75:
            out.append(f"{ind}var {i} = 0;")
            out.append(f"{ind}{label}: while ({i} < {count}) {{")
            out.append(f"{ind}    {i}++;")
        elif c < 0.85:
            out.append(f"{ind}var {i} = {count};")
            out.append(f"{ind}{label}: do {{")
            out.append(f"{ind}    {i}--;")
        elif "arr" in ctx["objs"] and c < 0.93:
            out.append(f"{ind}var {i} = 0;")
            out.append(f"{ind}{label}: for (const v{depth} of arr) {{")
            out.append(f"{ind}    {i}++; if ({i} > 64) break;")
        elif "o" in ctx["objs"]:
            out.append(f"{ind}var {i} = 0;")
            out.append(f"{ind}{label}: for (const k{depth} in o) {{")
            out.append(f"{ind}    {i}++;")
        else:
            out.append(f"{ind}{label}: for ({decl} {i} = {count}; {i} > 0; {i} -= 2) {{")
        self.block(sub, depth + 1, out, 1, 4)
        # generators and async functions leave their loops and come back, to the interpreter
        if ctx["kind"] == "gen" and self.p(0.6):
            out.append(f"{ind}    if ({i} % 3 == 1) yield {self.expr(sub)};")
        elif ctx["kind"] == "async" and self.p(0.6):
            out.append(f"{ind}    if ({i} % 3 == 1) {self.num(sub)} += await {self.expr(sub)};")
        out.append(f"{ind}}} while ({i} > 0);" if 0.75 <= c < 0.85 else f"{ind}}}")

    # units: the functions under test

    def unit(self):
        u = len(self.unit_objs)
        r = self.r.random()
        kind = "gen" if r < 0.1 else "async" if r < 0.18 else "plain"
        objs = [o for o, p in (("arr", 0.5), ("ta", 0.5), ("str", 0.3), ("o", 0.4)) if self.p(p)]
        if "ta" in objs and self.p(0.5):
            objs.insert(objs.index("ta") + 1, "tb")
        nums = [f"x{u}", f"y{u}", f"z{u}"]
        ctx = {"a": f"a{u}", "b": f"b{u}", "n": f"n{u}", "nums": nums, "sb": f"sb{u}", "loops": [], "labels": [],
               "objs": objs, "budget": [self.r.randint(6, 18)], "kind": kind,
               "callees": [f"u{k}" for k in self.units if self.p(0.4)][-3:],
               "args_obj": not self.strict and self.p(0.15), "helpers": [],
               # whether later units may call it; those have no long loops
               "callable": kind == "plain" and self.p(0.7)}
        # the names of the unit's own, which only its frames have
        ctx["writable"] = [ctx["a"], ctx["b"], ctx["n"], ctx["sb"]] + nums
        params = [ctx["a"], ctx["b"], ctx["n"]] + objs
        prefix = {"gen": "function*", "async": "async function", "plain": "function"}[kind]
        out = [f"{prefix} u{u}({', '.join(params)}) {{"]
        for h in range(self.r.randint(0, 3)):
            k = self.r.randint(1, 3)
            ps = ["p", "q", "r"][:k]
            out.append(f"    function h{h}({', '.join(ps)}) {{ return {self.helper_expr(ps, 0)}; }}")
            ctx["helpers"].append((f"h{h}", k))
        out.append(f"    var {nums[0]} = {ctx['a']}, {nums[1]} = {ctx['b']}, {nums[2]} = {self.num_const()}, "
                   f"{ctx['sb']} = '';")
        self.block(ctx, 0, out, 2, 5)
        if self.p(0.7):
            self.loop(ctx, 0, out)
        tail = ".concat(Array.from(arr))" if "arr" in objs and self.p(0.5) else ""
        out.append(f"    return [{', '.join(nums)}, {ctx['sb']}.length]{tail};")
        out.append("}")
        self.lines += out
        if ctx["callable"]:
            self.units.append(u)
        self.unit_objs[f"u{u}"] = objs
        return u, ctx

    def driver(self, u, ctx):
        """Calls the unit with tame values, and with others in the second half of a checked run, which
        __mode chooses (sel)."""
        objs = ctx["objs"]
        reps = self.r.randint(20, 60)
        n_wild = self.ch(["40", "-1", "2.5", '"9"', "33", "NaN", "-0", "undefined"])
        half = reps // 2
        lines = [f"for (var rep = 0; rep < {reps}; rep++) {{",
                 f"    var wild = __m && rep >= {half}, sel = rep + __m;",
                 "    reset();",
                 "    calls = 0;",
                 f"    var a = wild && sel % 3 == 0 ? W[(sel * 7 + {u}) % W.length] : T[(rep + {u}) % T.length];",
                 f"    var b = wild && sel % 4 == 1 ? W[(sel * 5 + {u}) % W.length] : T[(rep * 3 + {u}) % T.length];",
                 f"    var n = wild && sel % 5 == 2 ? {n_wild} : {self.ch(['10', '12', '16', '7'])};"]
        args = ["a", "b", "n"]
        if "arr" in objs:
            lines.append(f"    var arr = mkarr(sel, wild, {u});")
        if "ta" in objs:
            lines.append(f"    var ta = mkta(wild && sel % 6 == 3 ? {self.ch(TYPED_ARRAYS)} : {self.ch(TYPED_ARRAYS)}, "
                         f"sel, wild, {u});")
        if "tb" in objs:
            # on ta's buffer in the runs with other values, and in some units in every run
            lines.append(f"    var tb = mktb({self.ch(TYPED_ARRAYS)}, ta, sel, {self.ch(['wild', 'wild', 'true'])}, "
                         f"{u});")
        if "str" in objs:
            lines.append("    var str = mkstr(sel, wild);")
        if "o" in objs:
            lines.append(f"    var o = mkobj(sel, wild, {u});")
        args += objs
        lines.append(f"    if (wild && rep == {half} + ({self.r.randint(0, reps - half - 1)} + __m) % {reps - half}) "
                     f"mutate({u});")
        call = f"u{u}({', '.join(args)})"
        if ctx["kind"] == "gen":
            # what it yields and returns, and as for ... of, return() after the 51st value
            lines.append(f"    try {{ var it = {call}, acc = [], step; while (!(step = it.next()).done) {{ "
                         "acc.push(show(step.value)); if (acc.length > 50) { it.return(); break; } } "
                         "if (step.done) acc.push('=' + show(step.value)); res.push(acc.join()); } "
                         "catch (e) { res.push('E' + e.name); }")
        elif ctx["kind"] == "async":
            lines.append(f"    pend.push({call}.then(function (v) {{ res.push(show(v)); }}, "
                         "function (e) { res.push('E' + e.name); }));")
        else:
            lines.append(f"    try {{ res.push(show({call})); }} "
                         "catch (e) { res.push('E' + e.name + ':' + String(e.message).slice(0, 20)); }")
        for t in ("ta", "tb"):
            if t in objs:
                lines.append(f"    res.push(Array.prototype.map.call({t}, show).join());")
        if "o" in objs:
            lines.append("    try { res.push(cut(JSON.stringify(o))); } catch (e) { res.push('J' + e.name); }")
        lines.append("}")
        return lines

    def program(self):
        head = ['"use strict";' if self.strict else "", PRELUDE,
                f"var T = [{', '.join(self.r.sample(INTS[:12], 6))}];",
                f"var W = [{', '.join(self.r.sample(WILD, 10))}, {', '.join(self.r.sample(INTS, 4))}];",
                "var Darr = [1, 2, 3], Dta = new Int32Array(8), Dtb = new Uint16Array(Dta.buffer, 4), Dstr = 'xyz', "
                "Do = new C(1, 2);"]
        for _ in range(self.r.randint(4, 9)):
            u, ctx = self.unit()
            self.lines += self.driver(u, ctx)
        return "\n".join(head + self.lines) + "\n" + TAIL


def program(seed):
    """The program of a seed."""
    return inlined_calls_program(seed) if seed % 4 == 0 else Generator(seed).program()


if __name__ == "__main__":
    sys.stdout.write(program(int(sys.argv[1])))
