// small functions profiled with tame values (__mode 0) and run with every kind of value (__mode 1)
var mode = typeof __mode === "number" ? __mode : 0;
var tame = [1, 2, 3, 5, 8, 13, 21, 34];
var wild = [0, -0, 1, -1, 0.5, -1.5, NaN, Infinity, -Infinity, 2147483647, -2147483648, 2147483648, 4294967295, 4294967296, 1e21, -1e-7,
    9007199254740993, "7", "", "abc", " 12 ", null, undefined, true, false, { valueOf: function () { return 42; } },
    { toString: function () { return "9"; } }, [], [5], 10n, Symbol.iterator, function () {}];
var vals = mode ? wild.concat(tame) : tame;
function show(v) { try { if (typeof v === "number") return Object.is(v, -0) ? "-0" : String(v); if (typeof v === "bigint") return v + "n"; if (typeof v === "symbol") return "sym"; if (typeof v === "function") return "fn"; if (typeof v === "object" && v) return "obj"; return typeof v + ":" + String(v); } catch (e) { return "showerr"; } }
function guard(f, a, b) { try { return show(f(a, b)); } catch (e) { return e.constructor.name; } }
var F = {
    add: function (a, b) { return a + b; }, sub: function (a, b) { return a - b; }, mul: function (a, b) { return a * b; },
    div: function (a, b) { return a / b; }, mod: function (a, b) { return a % b; }, and: function (a, b) { return a & b; },
    or: function (a, b) { return a | b; }, xor: function (a, b) { return a ^ b; }, shl: function (a, b) { return a << b; },
    sar: function (a, b) { return a >> b; }, shr: function (a, b) { return a >>> b; }, lt: function (a, b) { return a < b; },
    lte: function (a, b) { return a <= b; }, gt: function (a, b) { return a > b; }, gte: function (a, b) { return a >= b; },
    eq: function (a, b) { return a == b; }, neq: function (a, b) { return a != b; }, seq: function (a, b) { return a === b; },
    sneq: function (a, b) { return a !== b; }, neg: function (a, b) { return -a; }, plus: function (a, b) { return +a; },
    not: function (a, b) { return ~a; }, lnot: function (a, b) { return !a; }, inc: function (a, b) { var x = a; x++; return x; },
    dec: function (a, b) { var x = a; --x; return x; }, postinc: function (a, b) { var x = a; var y = x++; return y; },
    addloc: function (a, b) { var x = a; x += b; return x; }, incloc: function (a, b) { var x = a; for (var i = 0; i < 3; i++) x++; return x; },
    cond: function (a, b) { return a ? 1 : 2; }, floor: function (a, b) { return Math.floor(a); }, ceil: function (a, b) { return Math.ceil(a); },
    round: function (a, b) { return Math.round(a); }, trunc: function (a, b) { return Math.trunc(a); }, abs: function (a, b) { return Math.abs(a); },
    sqrt: function (a, b) { return Math.sqrt(a); }, fround: function (a, b) { return Math.fround(a); }, min: function (a, b) { return Math.min(a, b); },
    max: function (a, b) { return Math.max(a, b); }, imul: function (a, b) { return Math.imul(a, b); }, pow: function (a, b) { return Math.pow(a, b); },
    atan2: function (a, b) { return Math.atan2(a, b); },
    u8: function (a, b) { var t = new Uint8Array(4); t[1] = a; t[b] = a; return t[1] + ":" + t[b] + ":" + t[0]; },
    u8c: function (a, b) { var t = new Uint8ClampedArray(4); t[1] = a; return t[1] + ":" + t[b]; },
    i16: function (a, b) { var t = new Int16Array(4); t[2] = a; return t[2] + ":" + t[b]; },
    u32: function (a, b) { var t = new Uint32Array(4); t[2] = a; return t[2] + ":" + t[b]; },
    f32: function (a, b) { var t = new Float32Array(4); t[2] = a; return t[2] + ":" + t[b]; },
    f64: function (a, b) { var t = new Float64Array(4); t[2] = a; t[3] = -a; return t[2] + ":" + t[3] + ":" + t[b]; },
    arr: function (a, b) { var t = [10, 20, 30]; t[1] = a; var r = t[b]; t[b] = 7; return show(r) + ":" + t.length; },
    str: function (a, b) { var s = "hello"; return s.charCodeAt(a) + ":" + s.length + ":" + s[b]; },
    strv: function (a, b) { var s = a; return s.length + ":" + s.charCodeAt(0); },
    prop: function (a, b) { var o = { k: a }; o.k2 = b; return show(o.k) + show(o.k2); },
    loop: function (a, b) { var s = 0; for (var i = 0; i < 5; i++) s += a; return s; },
    loopd: function (a, b) { var s = 0.5; for (var i = 0; i < 5; i++) s = s * a + b; return s; },
    local: function (a, b) { var x = a, y = b, z; if (x) z = y; return show(z) + show(x); },
};
var names = Object.keys(F);
var lines = [];
for (var rep = 0; rep < (mode ? 3 : 40); rep++) {
    lines.length = 0;
    for (var n = 0; n < names.length; n++) {
        var f = F[names[n]], row = names[n] + ":";
        for (var i = 0; i < vals.length; i++) for (var j = 0; j < vals.length; j += (mode ? 3 : 1)) row += " " + guard(f, vals[i], vals[(j + i) % vals.length]);
        lines.push(row);
    }
}
console.log(lines.join("\n"));
