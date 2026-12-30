// typed arrays whose buffer goes away or shrinks in the middle of a loop, by every way code can run
function detach(ta) { ta.buffer.transfer(); return 1; }
function viaCall(n, when) { var ta = new Uint8Array(64), s = 0; for (var i = 0; i < n; i++) { ta[i & 63] = i; if (i === when) s += detach(ta); s += ta[(i * 7) & 63] | 0; } return s + ":" + ta.length; }
function viaValueOf(n, when) { var ta = new Int32Array(64), s = 0, evil = { valueOf: function () { ta.buffer.transfer(); return 2; } }; for (var i = 0; i < n; i++) { ta[i & 63] = i; var add = i === when ? evil : 1; s = s + add; s += ta[(i * 7) & 63] | 0; } return s + ":" + ta.length; }
function argCall(ta, n, when, f) { var s = 0; for (var i = 0; i < n; i++) { ta[i & 63] = i; if (i === when) s += f(ta); s += ta[(i * 5) & 63] | 0; } return s + ":" + ta.length; }
function argGetter(ta, n, o) { var s = 0; for (var i = 0; i < n; i++) { ta[i & 63] = i; s += o.g; s += ta[(i * 5) & 63] | 0; } return s + ":" + ta.length; }
function argCompare(ta, n, o) { var s = 0; for (var i = 0; i < n; i++) { ta[i & 63] = i; if (o < i) s++; s += ta[(i * 3) & 63] | 0; } return s + ":" + ta.length; }
function argOob(ta, n, arr) { var s = 0; for (var i = 0; i < n; i++) { ta[i & 63] = i; var v = arr[i & 15]; s += v === undefined ? 0 : v; s += ta[(i * 3) & 63] | 0; } return s + ":" + ta.length; }
function shrink(n, when) { var buf = new ArrayBuffer(64, { maxByteLength: 128 }), ta = new Uint8Array(buf), fixed = new Uint8Array(buf, 0, 32), s = 0; for (var i = 0; i < n; i++) { ta[i & 63] = i; fixed[i & 31] = i; if (i === when) buf.resize(8); if (i === when + 50) buf.resize(100); s += (ta[(i * 7) & 63] | 0) + (fixed[(i * 3) & 31] | 0); } return s + ":" + ta.length + ":" + fixed.length; }
function floats(n, when) { var f = new Float64Array(16), g = new Float32Array(16), u = new Uint32Array(4), c = new Uint8ClampedArray(4), s = 0; for (var i = 0; i < n; i++) { f[i & 15] = i * 0.5; g[i & 15] = i / 3; u[i & 3] = i * 16777259; c[i & 3] = i - 5; if (i === when) { f.buffer.transfer(); g.buffer.transfer(); } s += (f[(i + 1) & 15] || 0) + (g[(i + 2) & 15] || 0) + (u[(i + 1) & 3] || 0) + c[(i + 1) & 3]; } return s; }
var out = [];
for (var r = 0; r < 3; r++) {
    out.push(viaCall(4000, 2500), viaValueOf(4000, 2600), argCall(new Uint16Array(64), 4000, 2700, detach));
    var t1 = new Uint8Array(64), cnt = 0;
    out.push(argGetter(t1, 4000, { get g() { if (++cnt === 2800) t1.buffer.transfer(); return 1; } }));
    var t2 = new Int16Array(64), cnt2 = 0;
    out.push(argCompare(t2, 4000, { valueOf: function () { if (++cnt2 === 2900) t2.buffer.transfer(); return 2000; } }));
    var t3 = new Uint8Array(64), cnt3 = 0;
    Object.defineProperty(Array.prototype, 12, { get: function () { if (++cnt3 === 100) t3.buffer.transfer(); return 3; }, configurable: true });
    out.push(argOob(t3, 4000, [1, 2, 3]));
    delete Array.prototype[12];
    out.push(shrink(4000, 1500), floats(4000, 3000));
}
console.log(out.join(" | "));
