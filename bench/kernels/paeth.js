// A PNG Paeth unfilter row loop: the predictor as a function and written in place.
var KERNELS = [];
function paeth(a, b, c) {
    var p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
    if (pa <= pb && pa <= pc) return a;
    if (pb <= pc) return b;
    return c;
}
var W = 4096, BPP = 4, ROWS = 16;
function mkrows() {
    var cur = new Uint8Array(W * BPP), prev = new Uint8Array(W * BPP), x = 12345;
    for (var i = 0; i < cur.length; i++) { x = (x * 1103515245 + 12345) & 0x7fffffff; cur[i] = x >> 16; x = (x * 1103515245 + 12345) & 0x7fffffff; prev[i] = x >> 16; }
    return { cur: cur, prev: prev, src: new Uint8Array(cur) };
}
KERNELS.push({ name: "paeth_call", setup: mkrows, run: function (s) {
    var cur = s.cur, prev = s.prev, n = cur.length, t = 0;
    for (var r = 0; r < ROWS; r++) {
        cur.set(s.src);
        for (var i = BPP; i < n; i++) cur[i] = (cur[i] + paeth(cur[i - BPP], prev[i], prev[i - BPP])) & 255;
        t = (t + cur[n - 1] + cur[n >> 1]) | 0;
    }
    return t; } });
KERNELS.push({ name: "paeth_inline", setup: mkrows, run: function (s) {
    var cur = s.cur, prev = s.prev, n = cur.length, t = 0;
    for (var r = 0; r < ROWS; r++) {
        cur.set(s.src);
        for (var i = BPP; i < n; i++) {
            var a = cur[i - BPP], b = prev[i], c = prev[i - BPP];
            var p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
            var v = (pa <= pb && pa <= pc) ? a : (pb <= pc) ? b : c;
            cur[i] = (cur[i] + v) & 255;
        }
        t = (t + cur[n - 1] + cur[n >> 1]) | 0;
    }
    return t; } });
