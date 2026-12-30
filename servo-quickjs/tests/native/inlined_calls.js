// hot loops whose calls of small functions call inlining (Q85) replaces when it is on: their bytecode, and with it
// whether native code made from a profile matches, depends on the switch; also values whose kind changes
(function () {
    "use strict";
    function rotr(x, n) { return (x >>> n) | (x << (32 - n)); }
    function ch(a, b, c) { return (a & b) ^ (~a & c); }
    function maj(a, b, c) { return (a & b) ^ (a & c) ^ (b & c); }
    function mix(a, b) { return (a * 31 + b) | 0; }
    const sq = (x) => x * x;
    function block(words, rounds) {
        var a = 0x6a09e667 | 0, b = 0xbb67ae85 | 0, c = 0x3c6ef372 | 0, e = 0x510e527f | 0, h = 0;
        for (var r = 0; r < rounds; r++) {
            for (var i = 0; i < words.length; i++) {
                var t = (h + (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) + ch(e, a, b) + words[i]) | 0;
                h = mix(h, maj(a, b, c));
                c = b;
                b = a;
                a = (t + rotr(a, 2)) | 0;
                e = (e + t) | 0;
            }
        }
        return (a ^ b ^ c ^ e ^ h) >>> 0;
    }
    function sums(values, n) {
        var s = 0, q = 0;
        for (var i = 0; i < n; i++) {
            var v = values[i % values.length];
            s = mix(s, v);
            q += sq(v);
        }
        return s + ":" + q;
    }
    async function later(words, rounds) {
        var x = 0;
        for (var r = 0; r < rounds; r++) {
            for (var i = 0; i < words.length; i++) x = mix(x, rotr(words[i], r & 31));
            if ((r & 63) === 63) await null;
        }
        return x;
    }
    function* steps(n) {
        var x = 1;
        for (var i = 0; i < n; i++) {
            x = mix(x, sq(i & 7));
            if ((i & 1023) === 1023) yield x;
        }
        return x;
    }
    var words = new Int32Array(64);
    for (var i = 0; i < words.length; i++) words[i] = Math.imul(i + 1, 0x9e3779b1);
    var out = [block(words, 3000), sums([1, 2, 3, 4], 100000)];
    var g = steps(50000), r, k = 0;
    while (!(r = g.next()).done) k = mix(k, r.value);
    out.push(k, r.value);
    out.push(sums([1, 2.5, -3, 4], 50000), sums(["a", 2, null, 4], 2000), sums([{ valueOf() { return 3; } }, "7"], 4));
    later(words, 1000).then(function (x) {
        out.push(x);
        __out("inlined " + out.join(" "));
    });
})();
