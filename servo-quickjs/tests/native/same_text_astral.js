// as same_text_comment.js, with property names outside the BMP: the profile writes them as \ud8xx\udcxx, the
// translator's JSON reader turns each half into U+FFFD, so all such names of the same length print the same
var out = [];
function getA(o) { return o.𠮷; }
function getB(o) { return o.𠮸; }
var obj = { 𠮷: 1, 𠮸: 2 };
var s = 0;
for (var i = 0; i < 3000; i++) { s += getA(obj); s += getB(obj); }
out.push("get", s, getA(obj), getB(obj));
function setA(o, v) { o.𠮷 = v; }
function setB(o, v) { o.𠮸 = v; }
var obj2 = { 𠮷: 0, 𠮸: 0 };
for (var i = 0; i < 3000; i++) { setA(obj2, i); setB(obj2, i + 1); }
out.push("put", obj2.𠮷, obj2.𠮸);
// a put that adds: cached for one name, used for the other on an object that already has it, and through a setter
function addA(o, v) { o.𠮷 = v; return 1; }
function addB(o, v) { o.𠮸 = v; return 1; }
function P() { this.𠮸 = "own"; }
var hits = 0;
function S() {}
Object.defineProperty(S.prototype, "𠮸", { set: function (v) { hits++; }, get: function () { return "getter"; }, configurable: true });
for (var i = 0; i < 3000; i++) { addA(new P(), i); addA(new S(), i); }
var p = new P(); addB(p, "new");
var q = new S(); addB(q, "new");
out.push("add", Object.keys(p).length, JSON.stringify(Object.keys(p)), p.𠮸, hits, Object.keys(q).length, q.𠮸);
function missA(o) { return o.𠮷 === undefined; }
function missB(o) { return o.𠮸 === undefined; }
var m = { 𠮸: "there" };
for (var i = 0; i < 3000; i++) { missA(m); missB(m); }
out.push("miss", String(missA(m)), String(missB(m)));
__out(out.join(" | "));
