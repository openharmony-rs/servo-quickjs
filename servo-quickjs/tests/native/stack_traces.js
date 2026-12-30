// what a stack trace says about frames that native code runs
function thrower(k) { if (k === 3) throw new Error("t" + k); return k; }
function mid(a, k) {
    var s = 0;
    for (var i = 0; i < 4; i++) {
        s += a[i];
        s += thrower(k + i);
    }
    return s;
}
function nullProp(o) {
    var x = 1;
    x += o.a;
    return x + o.b.c;
}
function oob(a, i) {
    var v = a[i];
    return v.q;
}
function top(k) {
    try { return mid([1, 2, 3, 4], k); } catch (e) { return String(e.stack).replace(/\s+/g, " "); }
}
function captured() {
    var e = new Error("cap");
    return String(e.stack).replace(/\s+/g, " ");
}
function viaCaptured(n) { var s = ""; for (var i = 0; i < n; i++) { if (i === n - 1) s = captured(); } return s; }
var out = [];
for (var r = 0; r < 200; r++) {
    out.length = 0;
    out.push(top(0), top(9));
    try { nullProp({ a: 1, b: null }); } catch (e) { out.push(String(e.stack).replace(/\s+/g, " ")); }
    try { oob([1], 3); } catch (e) { out.push(String(e.stack).replace(/\s+/g, " ")); }
    out.push(viaCaptured(50));
}
console.log(out.join("\n"));
