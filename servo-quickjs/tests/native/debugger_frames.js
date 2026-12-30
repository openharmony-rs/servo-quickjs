// A debugger that becomes active while native code runs a frame reads the frame's variables
// (__breakpoint, with --debugger): in a generator whose loop native code took over from the
// interpreter, in a function whose loop it enters again and again, and after an instruction on a
// variable left to the interpreter's code. Native code replaces the variable, and frees its value,
// before the breakpoint: the frame must not still have that value. It also sets an argument and a
// local of such a frame, which native code keeps in C variables: there the writes must fail and
// leave both alone, and where the interpreter runs the frame they write strings equal to the ones
// they replace. Profiled without breakpoints.
var debug = __mode === 1 && typeof __breakpoint === "function";
function h() { return 1; }
function g() {
    if (debug) __breakpoint(h, 0);
    return h();
}
function* loop(n) {
    var x = { v: 1 }, s = 0;
    for (var i = 0; i < n; i++) {
        x = { v: i };
        s += x.v;
        if (i === n - 5) s += g();
    }
    yield s;
}
function reentered(n) {
    var x = { v: 1 }, s = 0;
    for (var i = 0; i < n; i++) {
        x = { v: i };
        if (i === n - 5) s += g();
        try { s += x.v; } finally { s ^= 1; }
    }
    return s;
}
function concat(n) {
    var s = "", c, t = 0;
    for (var i = 0; i < n; i++) {
        c = String.fromCharCode(97 + i % 26);
        s += c;
        s = s.slice(i % 3);
        if (i === n - 5) t += g();
    }
    return s + t;
}
function copy(s) { return (s + "!").slice(0, -1); }
function set(l, t) {
    if (debug) __breakpoint(h, 0, { label: copy(l), text: copy(t) });
    return h();
}
function written(label, n) {
    var text = "", s = 0;
    for (var i = 0; i < n; i++) {
        text = String.fromCharCode(97 + i % 26) + i;
        s += label.charCodeAt(i % label.length) + text.length;
        if (i === n - 5) s += set(label, text);
    }
    return s + label + text;
}
var r = 0, c = "", w = "";
for (var k = 0; k < 3; k++) r += loop(200000).next().value;
for (k = 0; k < 50; k++) r += reentered(100);
for (k = 0; k < 50; k++) c += concat(202);
for (k = 0; k < 50; k++) w += written("w" + k % 7, 100);
__out(r + " " + c.length + " " + c.slice(0, 40) + " " + w.length + " " + w.slice(-40));
