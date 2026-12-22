// Method calls of charCodeAt with one argument (Q79): the same results as any other method call,
// whatever the receiver, the argument or the property's value. Returns "ok" or the failures.
"use strict";
const failures = [];
function check(name, got, want) {
    if (!Object.is(got, want))
        failures.push(`${name}: got ${String(got)}, want ${String(want)}`);
}
function throws(name, f, type) {
    try {
        f();
        failures.push(`${name}: no exception`);
    } catch (e) {
        if (!(e instanceof type))
            failures.push(`${name}: ${e}`);
    }
}

const s = "hello", w = "€uro";
check("first", s.charCodeAt(0), 104);
check("middle", s.charCodeAt(1), 101);
check("last", s.charCodeAt(4), 111);
check("past the end", s.charCodeAt(5), NaN);
check("negative", s.charCodeAt(-1), NaN);
check("int max", s.charCodeAt(2147483647), NaN);
check("int min", s.charCodeAt(-2147483648), NaN);
check("float", s.charCodeAt(1.9), 101);
check("negative zero", s.charCodeAt(-0), 104);
check("string index", s.charCodeAt("2"), 108);
check("undefined index", s.charCodeAt(undefined), 104);
check("no argument", s.charCodeAt(), 104);
check("two arguments", s.charCodeAt(1, 2), 101);
check("wide", w.charCodeAt(0), 8364);
check("wide second", w.charCodeAt(1), 117);
check("empty", "".charCodeAt(0), NaN);
check("String object", new String("abc").charCodeAt(2), 99);
check("other receiver", ({ charCodeAt: String.prototype.charCodeAt }).charCodeAt(0), 91);
check("other function", ({ charCodeAt(i) { return i * 2; } }).charCodeAt(21), 42);
check("number receiver", Number.prototype.charCodeAt, undefined);
throws("null this", () => String.prototype.charCodeAt.call(null, 0), TypeError);
throws("number", () => (5).charCodeAt(0), TypeError);
throws("undefined receiver", () => undefined.charCodeAt(0), TypeError);
const order = [];
const index = { valueOf() { order.push("index"); return 3; } };
check("valueOf index", s.charCodeAt(index), 108);
check("valueOf called", order.join(), "index");
let gets = 0;
const getter = {
    get charCodeAt() { gets++; return String.prototype.charCodeAt; },
    toString() { return "xyz"; },
};
check("getter", getter.charCodeAt(1), 121);
check("getter once", gets, 1);
const proxied = new Proxy({ toString() { return "pqr"; } }, {
    get(t, k) { gets++; return k === "charCodeAt" ? String.prototype.charCodeAt : Reflect.get(t, k); },
});
check("proxy", proxied.charCodeAt(2), 114);
check("tail position", (function (x) { return x.charCodeAt(2); })("abc"), 99);
check("in an expression", s.charCodeAt(0) + s.charCodeAt(1), 205);

// ropes: concatenations; the first call linearizes them, later ones find the flat string
let rope = "";
for (let i = 0; i < 200; i++)
    rope += String.fromCharCode(97 + i % 26);
let codes = 0, points = 0;
for (let i = 0; i < 400; i++) {
    codes += rope.charCodeAt(i % 210);
    points += rope.codePointAt(i % 210) || NaN;
}
check("rope", codes, points);
check("rope value", rope.charCodeAt(27), 98);
const wideRope = "€".repeat(3) + "x".repeat(30) + "€";
check("wide rope", wideRope.charCodeAt(33), 8364);
check("rope then flat", (rope + "!").charCodeAt(200), 33);

// the property's value replaced, deleted, restored
const saved = String.prototype.charCodeAt;
String.prototype.charCodeAt = function (i) { return "replaced " + this + i; };
check("replaced", s.charCodeAt(1), "replaced hello1");
String.prototype.charCodeAt = saved;
check("restored", s.charCodeAt(1), 101);
delete String.prototype.charCodeAt;
throws("deleted", () => s.charCodeAt(1), TypeError);
String.prototype.charCodeAt = saved;
const bound = saved.bind("bound");
String.prototype.charCodeAt = bound;
check("bound", s.charCodeAt(1), 111);
String.prototype.charCodeAt = String.prototype.codePointAt;
check("codePointAt as charCodeAt", "\u{1F600}".charCodeAt(0), 0x1F600);
String.prototype.charCodeAt = Math.max;
check("Math.max as charCodeAt", s.charCodeAt(7), 7);
String.prototype.charCodeAt = saved;

// a call in a return statement stays a tail call, with the position of the return
const tail = (0, eval)("(function tail(x) {\n    return x.charCodeAt(1);\n})");
const notTail = (0, eval)("(function notTail(x) {\n    const r = x.charCodeAt(1);\n    return r;\n})");
function callerLine(f, arg) {
    try {
        f(arg);
    } catch (e) {
        return e.stack.split("\n").filter(l => / at (tail|notTail) /.test(l)).join();
    }
    return "no exception";
}
const thrower = { charCodeAt() { throw new Error("inner"); } };
check("tail, throwing callee", callerLine(tail, thrower), "    at tail (<input>:2:5)");
check("tail, not a function", callerLine(tail, { charCodeAt: 1 }), "    at tail (<input>:2:5)");
check("tail, number", callerLine(tail, 5), "    at tail (<input>:2:5)");
check("not tail, throwing callee", callerLine(notTail, thrower), "    at notTail (<input>:2:27)");
check("tail result", tail("xyz"), 121);

// at the stack limit, a charCodeAt call fails or succeeds as another native call does
for (const locals of [0, 4, 64, 300]) {
    let decl = "";
    for (let i = 0; i < locals; i++)
        decl += "let v" + i + " = n;";
    const deepest = new Function("s",
        "let first = null;" +
        "function f(n) {" + decl +
        "  try { return f(n + 1); } catch (e) {" +
        "    if (first === null) {" +
        "      let a, b;" +
        "      try { a = s.charCodeAt(0); } catch (e2) { a = e2.name; }" +
        "      try { b = s.codePointAt(0); } catch (e2) { b = e2.name; }" +
        "      first = [a, b];" +
        "    }" +
        "    return first;" +
        "  }" +
        "}" +
        "return f(0);");
    const [a, b] = deepest(s);
    check("stack limit, " + locals + " locals", typeof a === "number", typeof b === "number");
}

// Annex B: a call as an assignment target is an early error in strict code
throws("assignment target", () => eval("'use strict'; s.charCodeAt(0) = 1"), SyntaxError);
throws("sloppy assignment target", () => (0, eval)("var s2 = 'a'; s2.charCodeAt(0) = 1"), ReferenceError);
throws("exception backtrace", () => { (5).charCodeAt(0); }, TypeError);

failures.length ? failures.join("\n") : "ok";
