// What a call of a small function costs against the same work written in place.
var KERNELS = [];
function V(x, y, z) { this.x = x; this.y = y; this.z = z; }
V.prototype.dot = function (o) { return this.x * o.x + this.y * o.y + this.z * o.z; };
V.prototype.set = function (x, y, z) { this.x = x; this.y = y; this.z = z; return this; };
V.prototype.addScaled = function (o, k) { this.x += o.x * k; this.y += o.y * k; this.z += o.z * k; return this; };
function clamp(v, lo, hi) { return v < lo ? lo : v > hi ? hi : v; }
function mk(k) { return function (v) { return v + k; }; }
var N = 300000;
KERNELS.push({ name: "dot_call", setup: function () { return { a: new V(1.5, 2.5, 3.5), b: new V(0.5, 0.25, 0.125) }; },
    run: function (s) { var a = s.a, b = s.b, t = 0; for (var i = 0; i < N; i++) t += a.dot(b); return Math.round(t); } });
KERNELS.push({ name: "dot_inline", setup: function () { return { a: new V(1.5, 2.5, 3.5), b: new V(0.5, 0.25, 0.125) }; },
    run: function (s) { var a = s.a, b = s.b, t = 0; for (var i = 0; i < N; i++) t += a.x * b.x + a.y * b.y + a.z * b.z; return Math.round(t); } });
KERNELS.push({ name: "set_call", setup: function () { return { a: new V(1, 2, 3) }; },
    run: function (s) { var a = s.a, t = 0; for (var i = 0; i < N; i++) { a.set(i, i + 1, i + 2); t += a.y; } return t; } });
KERNELS.push({ name: "set_inline", setup: function () { return { a: new V(1, 2, 3) }; },
    run: function (s) { var a = s.a, t = 0; for (var i = 0; i < N; i++) { a.x = i; a.y = i + 1; a.z = i + 2; t += a.y; } return t; } });
KERNELS.push({ name: "addscaled_call", setup: function () { return { a: new V(1, 2, 3), b: new V(0.5, 0.25, 0.125) }; },
    run: function (s) { var a = s.a, b = s.b; a.set(1, 2, 3); for (var i = 0; i < N; i++) a.addScaled(b, 0.001); return Math.round(a.x + a.y + a.z); } });
KERNELS.push({ name: "addscaled_inline", setup: function () { return { a: new V(1, 2, 3), b: new V(0.5, 0.25, 0.125) }; },
    run: function (s) { var a = s.a, b = s.b; a.set(1, 2, 3); for (var i = 0; i < N; i++) { a.x += b.x * 0.001; a.y += b.y * 0.001; a.z += b.z * 0.001; } return Math.round(a.x + a.y + a.z); } });
KERNELS.push({ name: "clamp_call", setup: function () { return {}; },
    run: function () { var t = 0; for (var i = 0; i < N; i++) t += clamp(i & 255, 16, 200); return t; } });
KERNELS.push({ name: "clamp_inline", setup: function () { return {}; },
    run: function () { var t = 0; for (var i = 0; i < N; i++) { var v = i & 255; t += v < 16 ? 16 : v > 200 ? 200 : v; } return t; } });
KERNELS.push({ name: "closure_call", setup: function () { return { f: mk(3) }; },
    run: function (s) { var f = s.f, t = 0; for (var i = 0; i < N; i++) t = f(t) & 0xffff; return t; } });
KERNELS.push({ name: "closure_inline", setup: function () { return { k: 3 }; },
    run: function (s) { var k = s.k, t = 0; for (var i = 0; i < N; i++) t = (t + k) & 0xffff; return t; } });
