// for-of over arrays in the shapes framework and loader code uses: short loops started often, loops left early,
// destructuring, entries(), nested loops. Checksums printed.
var KERNELS = [];
KERNELS.push({ name: "forof_short", setup: function () { var a = []; for (var i = 0; i < 2000; i++) a.push([i, i + 1, i + 2]); return a; },
    run: function (a) { var s = 0; for (var r = 0; r < 60; r++) for (var t of a) for (var v of t) s += v; return s; } });
KERNELS.push({ name: "forof_break", setup: function () { var a = []; for (var i = 0; i < 2000; i++) a.push([i & 7, 3, 9, 4]); return a; },
    run: function (a) { var s = 0; for (var r = 0; r < 60; r++) for (var t of a) { for (var v of t) { if (v === 3) break; s += v; } } return s; } });
KERNELS.push({ name: "forof_long", setup: function () { var a = []; for (var i = 0; i < 200000; i++) a.push(i & 1023); return a; },
    run: function (a) { var s = 0; for (var v of a) s += v; return s; } });
KERNELS.push({ name: "destructure", setup: function () { var a = []; for (var i = 0; i < 2000; i++) a.push([i, i * 2]); return a; },
    run: function (a) { var s = 0; for (var r = 0; r < 60; r++) for (var i = 0; i < a.length; i++) { var [x, y] = a[i]; s += x + y; } return s; } });
KERNELS.push({ name: "entries", setup: function () { var a = []; for (var i = 0; i < 3000; i++) a.push(i & 15); return a; },
    run: function (a) { var s = 0; for (var r = 0; r < 20; r++) for (var [i, v] of a.entries()) s += i * v; return s; } });
KERNELS.push({ name: "spread_call", setup: function () { var a = []; for (var i = 0; i < 2000; i++) a.push([i, 2, 3]); return a; },
    run: function (a) { var s = 0; function f(x, y, z) { return x + y + z; } for (var r = 0; r < 60; r++) for (var i = 0; i < a.length; i++) s += f(...a[i]); return s; } });
