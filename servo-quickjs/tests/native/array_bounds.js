// array accesses past the end, appends, and what a prototype can do to them
var shared = [1, 2, 3];
function readPast(a, n) { var s = 0; for (var i = 0; i < n; i++) { var v = a[i]; if (v !== undefined) s += v; else s -= 1; } return s; }
function append(n) { var a = []; for (var i = 0; i < n; i++) a[i] = i * 2; return a; }
function appendGap(n) { var a = []; for (var i = 0; i < n; i++) a[i * 2] = i; return a.length; }
function firstOr(a, d) { var v = a[0]; return v === undefined ? d : v; }
function neg(a) { var s = 0; for (var i = -2; i < 3; i++) { var v = a[i]; s += v === undefined ? 100 : v; } return s; }
function readShared(n) { var s = 0; for (var i = 0; i < n; i++) { var v = shared[i]; s += typeof v === "number" ? v : 7; } return s; }
function writeShared(n) { for (var i = 0; i < n; i++) shared[i] = i; return shared.length; }
function guarded(a, i) { try { return a[i]; } catch (e) { return "caught " + e.message; } }
function guardedPut(a, i, v) { try { a[i] = v; return a.length; } catch (e) { return "caught " + e.message; } }
function strictPut(a, i, v) { "use strict"; try { a[i] = v; return a.length; } catch (e) { return "caught " + e.constructor.name; } }
var out = [];
for (var r = 0; r < 300; r++) {
    out.length = 0;
    out.push(readPast([1, 2, 3], 6), readPast([], 3), append(5).join(","), appendGap(4), firstOr([], "d"), firstOr([4], "d"), neg([5, 6]));
    out.push(readShared(5), writeShared(6), readShared(8));
    shared = [1, 2, 3];
    out.push(guarded([1], 3), guardedPut([1], 1, 2), strictPut([1], 1, 2));
    var fz = Object.freeze([1, 2]);
    out.push(guardedPut(fz, 2, 9), strictPut(fz, 2, 9), strictPut(fz, 0, 9), fz.join(","));
    if (r >= 200) {
        // late: the prototype answers for missing indices and can replace what is being read
        Object.defineProperty(Array.prototype, 5, { get: function () { shared = [9, 9, 9, 9, 9, 9, 9]; return 50; }, set: function (v) { out.push("set5:" + v); }, configurable: true });
        Object.defineProperty(Array.prototype, 7, { get: function () { throw new Error("seven"); }, set: function (v) { throw new Error("put seven"); }, configurable: true });
        out.push(readPast([1, 2, 3], 7), readShared(7), guarded([1], 7), guardedPut([1, 2, 3, 4, 5], 5, 1), guardedPut([1, 2, 3, 4, 5, 6, 7], 7, 1), strictPut([1, 2, 3, 4, 5, 6, 7], 7, 1));
        var a = append(7);
        out.push(a.join(","), a.length);
        shared = [1, 2, 3];
        out.push(writeShared(7), shared.join(","));
        shared = [1, 2, 3];
        delete Array.prototype[5];
        delete Array.prototype[7];
    }
}
console.log(out.join(" | "));
