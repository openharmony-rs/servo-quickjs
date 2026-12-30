// loops taken over from the interpreter with unusual frames
function withArguments(a, b) { var s = 0; for (var i = 0; i < 9000; i++) { if (i === 4000) arguments[0] = 7; if (i === 6000) a = "str"; s += typeof a === "number" ? a : 1; } return s + ":" + arguments[0] + ":" + arguments.length; }
function captured(n) { var c = 0, fns = []; for (var i = 0; i < n; i++) { let j = i; if (i % 3000 === 0) fns.push(function () { return j + c; }); c += j & 3; } var t = 0; for (var k = 0; k < fns.length; k++) t += fns[k](); return t + ":" + c; }
function inSwitch(x, n) { var s = 0; switch (x) { case 1: for (var i = 0; i < n; i++) s += i & x; break; case "two": { let q = 2; for (var j = 0; j < n; j++) s += q; break; } default: s = -1; } return s; }
function labelled(n) { var c = 0; outer: for (var i = 0; i < n; i++) { for (var k in { a: 1, b: 2 }) { try { for (var j = 0; j < 40; j++) { if (j === 30) continue outer; if (i === n - 2 && j === 5) break outer; c += j; } } finally { c++; } } } return c; }
class Base { constructor(n) { this.total = 0; for (var i = 0; i < n; i++) this.total += i; } }
class Derived extends Base { constructor(n) { var pre = 0; for (var i = 0; i < n; i++) pre += i & 1; super(n); for (var j = 0; j < n; j++) this.total -= j & 1; this.pre = pre; this.nt = new.target === Derived; } }
function holes(n) { var a = [1, 2, 3, 4, 5, 6, 7, 8], s = 0; for (var i = 0; i < n; i++) { if (i === 5000) a.length = 4; if (i === 7000) a[20] = 9; if (i === 8000) delete a[2]; var v = a[i & 7]; s += v === undefined ? 0 : v; a[(i * 3) & 7] = i & 15; } return s + ":" + a.length; }
function shrinkInCallback(n) { var a = [], s = 0; for (var i = 0; i < 64; i++) a.push(i); var evil = { valueOf: function () { a.length = 2; return 0; } }; for (var i = 0; i < n; i++) { var idx = i & 63; s += (a[idx] | 0) + (i === 5000 ? evil : 0); a[idx] = (a[idx] | 0) + 1; } return s + ":" + a.length; }
function ropes(n) { var s = "", h = 0; for (var i = 0; i < 300; i++) s += String.fromCharCode(97 + (i % 26)); for (var k = 0; k < n; k++) { h = (h * 31 + s.charCodeAt(k % s.length)) | 0; if (k === 6000) s = s + "tail" + k; } return h + ":" + s.length; }
function deep(n) { return n === 0 ? 0 : 1 + deep(n - 1); }
function tryDeep() { try { return deep(1e7); } catch (e) { return e.constructor.name + ":" + e.message; } }
function tdzLoop(n) { var s = 0; for (var i = 0; i < n; i++) { if (i === n - 1) { try { s += later; } catch (e) { s = e.constructor.name + s; } } } let later = 5; return s + later; }
function numberKinds(n) { var x = 0, f = 0.5, b = false, u; for (var i = 0; i < n; i++) { x += i; f = f * 1.0000001 + 0.25; b = !b; if (i === 6500) { x = x + 0.5; b = "now a string"; u = i; } if (i === 7500) x = 2147483647; if (i === 7600) f = -0; } return x + ":" + f.toFixed(3) + ":" + b + ":" + u; }
var out = [];
for (var r = 0; r < 3; r++) {
    out.push(withArguments(1, 2), captured(9000), inSwitch(1, 9000), inSwitch("two", 9000), inSwitch(3, 1), labelled(300));
    var d = new Derived(9000); out.push(d.total, d.pre, d.nt);
    out.push(holes(9000), shrinkInCallback(9000), ropes(9000), tdzLoop(9000), numberKinds(9000));
}
out.push(tryDeep());
console.log(out.join(" | "));
