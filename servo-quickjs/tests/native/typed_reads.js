// typed property and element reads whose value changes kind after the profile, array for-of edge cases,
// long string literals in the parser. Prints a checksum line per part.
var out = [];
function P() { this.x = 1.5; this.y = 2; this.z = true; }
function sumxy(o) { return o.x + o.y; }
function flag(o) { return o.z ? 1 : 0; }
function el(a, i) { return a[i] * 2; }
function run(n, objs, arrs) {
    var s = 0;
    for (var i = 0; i < n; i++) {
        var o = objs[i % objs.length], a = arrs[i % arrs.length];
        var v;
        try { v = sumxy(o); } catch (e) { v = "E:" + e.constructor.name; }
        s = (typeof v === "number" && v === v) ? s + v : s + String(v).length;
        s += flag(o);
        var w = el(a, i % 5);
        s = (w === w) ? s + w : s + 0.25;
    }
    return s;
}
var plain = [new P(), new P(), new P()];
var arrs = [[1, 2, 3, 4, 5], [1.5, 2.5, 3.5, 4.5, 5.5]];
out.push("warm " + run(20000, plain, arrs));
// kinds change: strings, objects, undefined, getters, accessors that replace the holder's value
var g = new P(); Object.defineProperty(g, "x", { get: function () { plain[0].y = "s"; return 7; }, configurable: true });
var str = new P(); str.x = "ab"; str.y = "cd"; str.z = "";
var und = new P(); delete und.y;
var obj = new P(); obj.x = { valueOf: function () { arrs[0][2] = "q"; return 3; } }; obj.z = null;
var big = new P(); big.y = 10n;
var mixed = [new P(), g, str, und, obj, big, Object.create(new P())];
var arrs2 = [[1, "2", 3, , 5], [1.5, {}, null, undefined, true], new Array(3), [1, 2]];
Array.prototype[3] = 100;
out.push("mixed " + run(3000, mixed, arrs2));
delete Array.prototype[3];
// for-of over arrays: growth, shrinking, holes, length beyond the elements, entries, a patched iterator
function forof(a) { var s = 0, k = 0; for (var v of a) { s += (typeof v === "number") ? v : 1000; if (++k > 50) break; } return s; }
function forofGrow(a) { var s = 0, k = 0; for (var v of a) { s += v; if (k++ < 3) a.push(k); } return s; }
function forofShrink(a) { var s = 0; for (var v of a) { s += v; a.pop(); } return s; }
function forofEntries(a) { var s = 0; for (var [i, v] of a.entries()) s += i * (v | 0); return s; }
var r = 0;
for (var t = 0; t < 2000; t++) {
    r += forof([1, 2, 3]) + forofGrow([1, 2]) + forofShrink([1, 2, 3, 4, 5]) + forofEntries([4, 5, 6]);
    var h = [1, , 3]; h.length = 6; r += forof(h);
    var sl = [1, 2, 3]; sl[100] = 4; r += forof(sl);
}
out.push("forof " + r);
var it = Array.prototype[Symbol.iterator];
Array.prototype[Symbol.iterator] = function () { var i = 0; return { next: function () { return { done: i++ > 1, value: 7 }; } }; };
out.push("patched " + forof([1, 2, 3]));
Array.prototype[Symbol.iterator] = it;
var proto = Object.getPrototypeOf([][Symbol.iterator]());
var nx = proto.next; proto.next = function () { var x = nx.call(this); if (!x.done) x.value = 9; return x; };
out.push("patched next " + forof([1, 2, 3]));
proto.next = nx;
var ta = new Float64Array([1.5, 2.5]); out.push("typed " + forof(ta) + " " + forof("ab") + " " + forof(new Set([5, 6])));
// string literals: runs that end at every kind of special character, long runs, templates
var parts = [];
for (var n = 1; n < 41; n++) {
    var run1 = "abcdefghijklmnopqrstuvwxyz0123456789".repeat(n).slice(0, n * 3 + (n & 7));
    var src = '"' + run1 + '\\n' + run1 + '\\u0041' + run1 + "é" + run1 + '$' + run1 + "'" + run1 + '"';
    var tpl = "`" + run1 + "${1+1}" + run1 + "\\`" + run1 + "\r\n" + run1 + "$" + run1 + "{" + run1 + "`";
    var a1 = (0, eval)(src), a2 = (0, eval)(tpl);
    var hsh = 0;
    for (var q = 0; q < a1.length; q++) hsh = (hsh * 31 + a1.charCodeAt(q)) | 0;
    for (q = 0; q < a2.length; q++) hsh = (hsh * 31 + a2.charCodeAt(q)) | 0;
    parts.push(a1.length + ":" + a2.length + ":" + hsh);
}
var longs = (0, eval)('"' + "x".repeat(3000000) + '\\t' + "y".repeat(70000) + '"');
out.push("strings " + parts.join(",").length + " " + parts[39] + " " + longs.length + " " + longs.charCodeAt(3000000));
try { (0, eval)('"abcdefghijklmnop\nq"'); out.push("no error"); } catch (e) { out.push("newline " + e.constructor.name); }
try { (0, eval)('"abcdefghijklmnop'); out.push("no error"); } catch (e) { out.push("eof " + e.constructor.name); }
for (var z = 0; z < out.length; z++) __out(out[z]);
