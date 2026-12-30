// generators and async functions with loops, closed or thrown into while suspended inside them
function* counter(n, log) { var s = 0; try { for (var i = 0; i < n; i++) { s += i; if (i % 3000 === 2999) { var got = yield s; if (got) s = 0; } } } finally { log.push("fin" + (s % 1000)); } return s; }
function* inner(n) { var a = 1.5; for (var i = 0; i < n; i++) { a = a * 1.0001 + i; if ((i & 2047) === 2047) yield a | 0; } return "in" + (a | 0); }
function* outer(n) { var t = 0; for (var k = 0; k < 3; k++) { var r = yield* inner(n); t += r.length; for (var j = 0; j < 5000; j++) t = (t + j) | 0; } return t; }
function* twoLoops(n) { var x = 0; for (var i = 0; i < n; i++) x += i & 7; yield x; for (var j = 0; j < n; j++) { x ^= j; if (j === 7000) { try { yield x; } catch (e) { x = -1; yield "caught " + e; } } } return x; }
async function* agen(n) { var s = 0; for (var i = 0; i < n; i++) { s = (s * 3 + i) % 65521; if (i % 4000 === 0) await null; if (i % 2500 === 0) yield s; } return s; }
async function user(n) { var t = 0; for await (var v of agen(n)) { for (var q = 0; q < 2000; q++) t = (t + v + q) % 1000003; } return t; }
async function awaitInLoop(n) { var s = "", acc = 0; for (var i = 0; i < n; i++) { acc += i; if (i % 3000 === 0) { try { s += await (i % 6000 === 0 ? Promise.reject("r" + i) : Promise.resolve("ok")); } catch (e) { s += e; } finally { s += "."; } } } return s + acc; }
async function main() {
    var out = [];
    for (var r = 0; r < 3; r++) {
        var log = [], g = counter(20000, log), v, t = 0, k = 0;
        while (!(v = g.next(k++ === 2)).done) t += v.value;
        out.push(t, v.value, log.join(","));
        log = []; g = counter(20000, log); g.next(); g.next();
        out.push(JSON.stringify(g.return("early")), log.join(","), JSON.stringify(g.next()));
        log = []; g = counter(20000, log); g.next();
        try { g.throw(new Error("boom")); } catch (e) { out.push(e.message); }
        out.push(log.join(","));
        log = []; t = 0; for (v of counter(20000, log)) { t += v; if (t > 100) break; }
        out.push(t, log.join(","));
        t = 0; g = outer(9000); while (!(v = g.next()).done) t += v.value; out.push(t, v.value);
        g = twoLoops(9000); out.push(g.next().value, g.next().value, g.throw("T").value, JSON.stringify(g.next()));
        g = twoLoops(9000); g.next(); g.next(); out.push(JSON.stringify(g.return(5)));
        out.push(await user(9000), await awaitInLoop(13000));
    }
    console.log(out.join(" | "));
}
main().catch(function (e) { console.log("failed " + e + "\n" + e.stack); });
