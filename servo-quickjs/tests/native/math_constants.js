// Math functions whose results IEEE 754 leaves to the library, called with constants and with the same
// values as variables: native code has to give what the interpreter's calls of the library give, also
// where a compiler could compute a call with constants itself (GCC rounds cos(200) and tan(107)
// correctly, glibc otherwise; clang computes it with the library of the machine that builds).
function constants() {
    return [Math.sin(200), Math.cos(200), Math.tan(107), Math.tan(208), Math.tan(379), Math.atan(200),
            Math.exp(7.5), Math.log(200), Math.atan2(200, 7), Math.pow(200, 0.37), 200 ** 0.37];
}
function variables(a, b, c, d, e, f, g) {
    return [Math.sin(a), Math.cos(a), Math.tan(b), Math.tan(c), Math.tan(d), Math.atan(a),
            Math.exp(e), Math.log(a), Math.atan2(a, f), Math.pow(a, g), a ** g];
}
// the callee an argument: the code checks that it is the builtin before it calls it with the constant
function passed(cos) { return cos(200) + 0; }
function passedLater(cos, n) { return cos(n) + 0; }
var same = true, x;
for (var i = 0; i < 300; i++) {
    var y = variables(200, 107, 208, 379, 7.5, 7, 0.37), p = passed(Math.cos), q = passedLater(Math.cos, 200);
    x = constants();
    for (var j = 0; j < x.length; j++) {
        if (!Object.is(x[j], y[j]))
            same = false;
    }
    if (p !== q)
        same = false;
}
__out(same + " " + x.join());
