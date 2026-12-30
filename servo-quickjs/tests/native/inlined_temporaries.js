// With call inlining on (Q85), an argument of an inlined call goes to a temporary variable,
// which the inlined code reads and then clears (set_loc_uninitialized) while the value it
// read is still on the stack: the value has to survive the clearing.
var log = [];
function say(v) {
    log.push(v);
    return v;
}
function kinds(n) {
    function pick(a, b, c) {
        return c;
    }
    var s = "";
    for (var i = 0; i < n; i++)
        s = typeof pick(say(0), "", { v: i }, say(1));
    return s;
}
// a property read of the result, and a let variable initialized with it
function sums(n) {
    function pick(a, b, c) {
        return c;
    }
    var s = 0, e = "";
    for (var i = 0; i < n; i++) {
        try {
            s += pick(say(0), "", { v: i }, say(1)).v;
        } catch (x) {
            e = x.name;
        }
        try {
            let t = pick(say(0), "", { v: i }, say(1));
            s += t.v;
        } catch (x) {
            e = x.name;
        }
    }
    return s + " " + e;
}
var out = [];
for (var k = 0; k < 50; k++)
    out[k & 1] = kinds(10) + " " + sums(10);
__out(out.join() + " " + log.length);
