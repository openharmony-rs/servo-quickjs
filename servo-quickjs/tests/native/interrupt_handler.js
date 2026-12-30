// An interrupt handler that runs script (__interrupt of bench/runner.c): at its next call it
// detaches or shrinks the buffer of a typed array, or empties an array, that a loop of native
// code is reading, and then leaves the interrupt for the next poll a few hundred times (a negative
// result). Every element is 7, and a read past the end counts as 7: whenever the handler runs,
// the results are the same. Profiled without the handler.
var hooked = __mode === 1 && typeof __interrupt === "function";
var pending = null, stall = 0;
function handler() {
    if (pending) {
        var f = pending;
        pending = null;
        f();
        stall = 300;
    }
    if (stall > 0) {
        stall--;
        return -1;
    }
    return 0;
}
function sumArg(ta, n) {
    var s = 0;
    for (var i = 0; i < n; i++) {
        var x = ta[i & 63];
        s += x === undefined ? 7 : x;
    }
    return s;
}
function sumLocal(rab, n) {
    var ta = new Uint8Array(rab), s = 0;
    for (var i = 0; i < n; i++) {
        var x = ta[i & 63];
        s += x === undefined ? 7 : x;
    }
    return s;
}
function sumDo(ta, n) {
    var s = 0, i = 0;
    do {
        var x = ta[i & 63];
        s += x === undefined ? 7 : x;
        i++;
    } while (i < n);
    return s;
}
function sumFloats(ta, n) {
    var s = 0;
    for (var i = 0; i < n; i++) {
        var x = ta[(i + 3) & 63];
        s += x === undefined ? 7 : x;
    }
    return s;
}
function sumArray(arr, n) {
    var s = 0;
    for (var i = 0; i < n; i++) {
        var x = arr[i & 15];
        s += x === undefined ? 7 : x;
    }
    return s;
}
function sevens(ta) {
    ta.fill(7);
    return ta;
}
// the handler's next call does f
function when(f) {
    if (hooked)
        pending = f;
}
function main() {
    var out = [], n = __mode === 1 ? 200000 : 20000;
    for (var r = 0; r < 6; r++) {
        var t = sevens(new Uint8Array(64));
        when(function () { t.buffer.transfer(0); });
        out.push(sumArg(t, n));
        var rab = new ArrayBuffer(64, { maxByteLength: 128 });
        sevens(new Uint8Array(rab));
        when(function () { rab.resize(8); });
        out.push(sumLocal(rab, n));
        var d = sevens(new Int32Array(64));
        when(function () { d.buffer.transfer(0); });
        out.push(sumDo(d, n));
        var g = sevens(new Float64Array(new ArrayBuffer(512, { maxByteLength: 1024 })));
        when(function () { g.buffer.resize(16); });
        out.push(sumFloats(g, n));
        var a = [7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7];
        when(function () { a.length = 3; });
        out.push(sumArray(a, n));
        pending = null;
    }
    return out.join(" ");
}
__out(hooked ? __interrupt(handler, main) : main());
