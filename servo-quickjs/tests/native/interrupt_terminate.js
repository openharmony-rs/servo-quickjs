// An interrupt handler (__interrupt of bench/runner.c) that ends the script while native code runs
// a loop: the same uncatchable error, with the same stack, as when the interpreter runs the loop.
// The loop's only jump is the one back, where both poll; the handler ends the script once the loop
// has run for a while. Profiled with the loop bounded and without the handler. sum() has a loop
// that the interpreter offers to native code, which spin's is not.
var hooked = __mode === 1 && typeof __interrupt === "function";
var o = { x: 0 };
function spin(o, n) {
    var i = 0;
    do {
        o.x = i;
        i++;
    } while (i !== n);
    return i;
}
function sum(n) {
    var s = 0;
    for (var i = 0; i < n; i++)
        s = (s + i) | 0;
    return s;
}
var r = 0;
for (var k = 0; k < 100; k++) r += spin(o, 20000) + sum(20000);
__out("spun " + r);
if (hooked) {
    o.x = 0;
    __out(__interrupt(function () { return o.x > 100000 ? 1 : 0; }, function () { return spin(o, -1); }));
}
