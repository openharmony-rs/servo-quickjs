// a loop whose head is the function's first instruction, entered again from the interpreter
function f(n) {
    for (;;) {
        var s;
        s = (s === undefined ? "" : s) + "x";
        try { n--; } finally { n += 0; }
        if (n <= 0) break;
    }
    return s.length;
}
function g(n) {
    for (;;) {
        var o;
        if (o === undefined) o = { c: 0 };
        o.c++;
        try { n--; } finally { n += 0; }
        if (n <= 0) break;
    }
    return o.c;
}
var out = [];
for (var r = 0; r < 4; r++) out.push(f(30000), g(30000), f(5), g(5));
console.log(out.join(" | "));
