// loops entered from the interpreter: async functions, generators, plain functions with long loops
function paeth(a, b, c) { var p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c); return pa <= pb && pa <= pc ? a : pb <= pc ? b : c; }
async function unfilter(src, w, h) {
    var out = new Uint8Array(w * h);
    await null;
    for (var y = 0; y < h; y++) {
        for (var x = 0; x < w; x++) {
            var i = y * w + x;
            var a = x ? out[i - 1] : 0, b = y ? out[i - w] : 0, c = x && y ? out[i - w - 1] : 0;
            out[i] = src[i] + paeth(a, b, c);
        }
        if ((y & 15) === 15) await null;
    }
    var s = 0;
    for (var k = 0; k < out.length; k++) s = (s * 31 + out[k]) | 0;
    return s;
}
function* fib(n) { var a = 0, b = 1; for (var i = 0; i < n; i++) { yield a; var t = a + b; a = b; b = t % 1000003; } return "done"; }
function sumGen(n) { var s = 0; for (var v of fib(n)) s = (s + v) % 1000000007; return s; }
function* walk(arr) { var acc = 0.5; for (var i = 0; i < arr.length; i++) { acc += arr[i]; if (i % 7 === 0) { var got = yield acc; if (got) acc = 0; } } return acc; }
function drive(n) { var a = []; for (var i = 0; i < n; i++) a.push(i * 0.25); var g = walk(a), r, s = 0, k = 0; while (!(r = g.next(k++ % 5 === 0)).done) s += r.value; return s + r.value; }
// a loop that changes the types of its variables on the way
function shifty(n) { var x = 0, y, z = "s", t; for (var i = 0; i < n; i++) { if (i === 4000) x = 0.5; if (i === 9000) { y = i; z = [i]; } if (i > 12000) { let u = i; t = function () { return u; }; } x += i; } return x + ":" + y + ":" + z + ":" + (t ? t() : t); }
function tdz(n) { var s = 0; for (var i = 0; i < n; i++) { if (i === n - 1) { try { s += q; } catch (e) { s = "tdz " + s; } } } let q = 1; return s + q; }
function withTry(n) { var s = 0; for (var i = 0; i < n; i++) { try { if (i % 5000 === 4999) throw new Error("e" + i); s += i; } catch (e) { s -= 1; } finally { s += 2; } } return s; }
function forIn(o, n) { var s = ""; for (var r = 0; r < n; r++) for (var k in o) { if (s.length < 40) s += k; } return s; }
function nest(n) { var c = 0; outer: for (var i = 0; i < n; i++) { for (var j = 0; j < 300; j++) { if (j > i) continue outer; c += j & 3; } } return c; }
async function asyncGenUser(n) { async function* ag() { for (var i = 0; i < n; i++) { if (i % 1000 === 0) await null; yield i * 2; } } var s = 0; for await (var v of ag()) s += v; return s; }
async function main() {
    var w = 96, h = 64, src = new Uint8Array(w * h);
    for (var i = 0; i < src.length; i++) src[i] = (i * 7 + (i >> 3)) & 255;
    var out = [];
    for (var r = 0; r < 6; r++) {
        out.length = 0;
        out.push(await unfilter(src, w, h), sumGen(30000), drive(20000), shifty(15000), tdz(20000), withTry(20000), forIn({ a: 1, b: 2, c: 3 }, 9000), nest(400), await asyncGenUser(5000));
    }
    console.log(out.join(" | "));
}
main().catch(function (e) { console.log("failed " + e + "\n" + e.stack); });
