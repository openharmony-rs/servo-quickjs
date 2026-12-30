// typed plain reads: profile with -N __mode=0 (only ints are read), run with -N __mode=1 (other kinds after a warm-up)
var M = (typeof __mode === "undefined") ? 0 : __mode;
var out = [];
var refs = [];
function track(o) { refs.push(new WeakRef(o)); return o; }
function live() { var n = 0; for (var i = 0; i < refs.length; i++) if (refs[i].deref() !== undefined) n++; return n; }
function show(v) {
    if (typeof v === "object" && v !== null) return Array.isArray(v) ? "[" + v.map(show).join(",") + "]" : "{" + Object.keys(v).join(",") + "}";
    if (typeof v === "function") return "fn";
    if (typeof v === "number" && v === 0 && 1 / v < 0) return "-0";
    return typeof v + ":" + String(v);
}
var getters = 0;

function gf(o) { return o.p; }
function gf2(o) { return o.p + 1; }
function two(a, b) { return show(a) + "|" + show(b); }
function gf4(o) { return two(o.a, o.p); }
function mk(v) { return { p: v, a: v }; }
function gf5(v) { return mk(v).p; }
function gf6(o) { var x = o.a; var y = o.p; return two(x, y); }
function gf7(o) { var s = 0; for (var i = 0; i < 3; i++) { var t = o.p; if (typeof t === "number") s += t; else s += 1000; } return s; }
function gl(o) { return o.length; }
function mkl(v) { return { length: v, q: 1 }; }
function gl2(v) { return mkl(v).length; }
function ge(a, i) { return a[i]; }
function ge5(v, w, i) { return [v, w][i]; }
function ge2(a, i) { return a[i](3); }
function ge3(a, i) { a[i] += 1; return a[i]; }
function ge3b(a, i) { return a[i]++; }
function gm(o) { return o.m(1); }
function ge6(a, n) { var s = 0; for (var i = 0; i < n; i++) { var t = a[i]; if (typeof t === "number") s += t; else s += 1000; } return s; }
function ge7(a, i, o) { return two(o.a, a[i]); }

var fns = [function (x) { return x + 1; }, function (x) { return x * 2; }];
var mo = { m: function (x) { return x + 5; } };
function warm() {
    var s = 0;
    for (var i = 0; i < 2500; i++) {
        var o = { p: i, a: i + 1 };
        s += gf(o) + gf2(o) + gf5(i) + gf7(o);
        gf4(o); gf6(o);
        s += gl([1, 2, 3]) + gl({ length: 4 }) + gl2(i);
        var a = [i, i + 1, i + 2];
        s += ge(a, i % 3) + ge5(i, 1, i & 1) + ge2(fns, i & 1) + ge3(a, 1) + ge3b(a, 2) + gm(mo) + ge6(a, 3);
        ge7(a, 0, o);
    }
    return s;
}
out.push(warm());
if (M >= 1) {
    var vals = [
        function () { return 1.5; }, function () { return "str" + getters; }, function () { return track({ k: 1 }); },
        function () { return undefined; }, function () { return null; }, function () { return true; }, function () { return -0; },
        function () { return track([1, 2]); }, function () { return 7; }, function () { return 2147483648; }, function () { return NaN; },
        function () { return track(function () { return 9; }); }, function () { return Symbol.iterator; }, function () { return 10n; },
    ];
    for (var round = 0; round < 3; round++) {
        for (var vi = 0; vi < vals.length; vi++) {
            var mkv = vals[vi];
            var r = [];
            r.push(show(gf({ p: mkv(), a: 1 })));
            try { r.push(show(gf2({ p: mkv(), a: 1 }))); } catch (e) { r.push(e.constructor.name); }
            r.push(gf4({ a: mkv(), p: mkv() }));
            r.push(show(gf5(mkv())));
            r.push(gf6({ a: mkv(), p: mkv() }));
            r.push(gf7({ p: mkv(), a: 1 }));
            r.push(show(gl({ length: mkv() })));
            r.push(show(gl2(mkv())));
            r.push(show(ge([mkv(), mkv()], 1)));
            r.push(show(ge([mkv(), mkv()], 5)));
            r.push(show(ge5(mkv(), mkv(), 0)));
            r.push(show(ge5(mkv(), mkv(), 2)));
            try { r.push(show(ge3([1, mkv()], 1))); } catch (e) { r.push(e.constructor.name); }
            try { r.push(show(ge3b([1, 2, mkv()], 2))); } catch (e) { r.push(e.constructor.name); }
            r.push(ge6([mkv(), 1, mkv()], 3));
            r.push(ge7([mkv()], 0, { a: mkv() }));
            // through getters: run once per read
            var og = { get p() { getters++; return mkv(); }, a: 1 };
            r.push(show(gf(og)), gf7(og));
            var lg = { get length() { getters++; return mkv(); } };
            r.push(show(gl(lg)));
            // on the prototype
            var op = Object.create({ p: mkv(), a: 2 });
            r.push(show(gf(op)), gf6(op));
            // primitives as the object
            r.push(show(gf("abc")), show(gl("abcd")), show(gf(5)));
            try { gf(null); } catch (e) { r.push(e.constructor.name); }
            try { gl(undefined); } catch (e) { r.push(e.constructor.name); }
            // proxies
            var px = new Proxy({}, { get: function (t, k) { getters++; return mkv(); } });
            r.push(show(gf(px)), show(gl(px)), show(ge(px, 0)));
            // a getter for an index on the prototype of an array, read past the end
            Object.defineProperty(Array.prototype, 4, { get: function () { getters++; return mkv(); }, configurable: true });
            r.push(show(ge([1, 2], 4)), show(ge5(1, 2, 4)), ge6([1, 2, 3, 4], 5));
            delete Array.prototype[4];
            // methods that are not functions
            try { r.push(show(ge2([mkv(), mkv()], 1))); } catch (e) { r.push(e.constructor.name); }
            try { r.push(show(gm({ m: mkv() }))); } catch (e) { r.push(e.constructor.name); }
            // typed arrays, arguments, functions: length
            r.push(gl(new Uint8Array(3)), gl(function (a, b) {}), (function () { return gl(arguments); })(1, 2, 3, 4));
            out.push(r.join(" "));
        }
    }
    out.push("getters " + getters, "live " + live());
    out.push(warm());
}
__out(out.join("\n"));
