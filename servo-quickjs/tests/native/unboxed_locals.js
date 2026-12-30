// unboxed variables and the shared write-back at the exits: profile with -N __mode=0, run with -N __mode=1
var M = (typeof __mode === "undefined") ? 0 : __mode;
var out = [];
function thrower(i, k) { if (i === k) throw new Error("t" + i); return i; }
function obj(i, k) { return i === k ? { valueOf: function () { return 0.5; } } : i; }

// an int assigned on one path only; the exit comes before, between and after
function a1(n, k) { var x; var s = 0; for (var i = 0; i < n; i++) { if (i & 1) x = i; if (i === k) s += typeof x === "undefined" ? 1000 : x + 0.5; s += obj(i, k) | 0; } return s + ":" + x; }
// let in a loop body: dead zone again at each round
function a2(n, k) { var s = 0; for (var i = 0; i < n; i++) { let y = i * 2; let z; if (i === k) { try { s += w; } catch (e) { s += 7; } } let w = y + 1; z = w; s += thrower(z, 2 * k + 1) ; } return s; }
// caught in the same function: the handler reads the variables, the loop goes on
function a3(n, k) { var s = 0, d = 0.5, b = false, c = 0; for (var i = 0; i < n; i++) { c = i * 3; d += 0.25; b = !b; try { s += thrower(i, k); } catch (e) { s += c + d + (b ? 100 : 200); c = "str"; } if (typeof c === "string") c = 1; } return s + ":" + c + ":" + d + ":" + b; }
// the variable becomes another kind while native code runs
function a4(n, k) { var x = 0, y = 1.5, f = true; for (var i = 0; i < n; i++) { x += 2; y *= 1.01; f = i % 3 === 0; if (i === k) { x = "s" + x; y = { v: y }; f = null; } if (i === k + 2) { x = 5; y = 2; f = false; } } return [x, typeof y === "object" ? y.v : y, f].join(":"); }
// overflow of an unboxed int, exit by a guard with other variables unassigned
function a5(n, k) { var x = 2147483000, u, t; for (var i = 0; i < n; i++) { if (i === k) x += 1000; else x -= 1; if (i > k) { t = x; u = t / 2; } } return x + ":" + u + ":" + t; }
// return from the middle, with a finally
function a6(n, k) { var x = 0; for (var i = 0; i < n; i++) { x += i; try { if (i === k) return x + 0.5; } finally { x += 1; } } return x; }
// nested loops, labelled continue, the inner loop's variable unassigned on entry at the outer
function a7(n, k) { var s = 0; outer: for (var i = 0; i < n; i++) { var q; for (var j = 0; j < 4; j++) { if (j === 2 && i === k) continue outer; q = i + j; s += q; } s += obj(q, k + 3) | 0; } return s + ":" + q; }
// temporal dead zone read that throws, caught, variable used after
function a8(n, k) { var s = 0; for (var i = 0; i < n; i++) { try { if (i === k) s += v; let v = i; s += v; } catch (e) { s += e instanceof ReferenceError ? 50 : -50; } } return s; }
// generator and async function: entered at loops only
function* g1(n, k) { var x = 0, d = 0.5; for (var i = 0; i < n; i++) { x += i; d += 1; if (i === k) { x = yield x + d; d = 0.25; } } return x + d; }
var fs = [a1, a2, a3, a4, a5, a6, a7, a8];
for (var r = 0; r < 300; r++) for (var j = 0; j < fs.length; j++) fs[j](40, -1);
for (var r = 0; r < 100; r++) { var it = g1(40, -1), v; while (!(v = it.next()).done); }
for (var j = 0; j < fs.length; j++) out.push(fs[j](2000, -1));
if (M >= 1) {
    for (var k = 0; k < 40; k += 3) {
        var row = [];
        for (var j = 0; j < fs.length; j++) { try { row.push(fs[j](60, k)); } catch (e) { row.push("E:" + e.message); } }
        var it = g1(3000, k), v = it.next(), steps = 0;
        while (!v.done) { v = it.next(steps++ & 1 ? 3 : 1.5); }
        row.push(v.value);
        out.push(row.join(" "));
    }
    for (var j = 0; j < fs.length; j++) { try { out.push(fs[j](5000, 2500)); } catch (e) { out.push("E:" + e.message); } }
    for (var j = 0; j < fs.length; j++) { try { out.push(fs[j](5000, -1)); } catch (e) { out.push("E:" + e.message); } }
}
__out(out.join("\n"));
