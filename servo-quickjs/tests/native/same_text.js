// two functions whose bytecode differs only in a property name: each must read and write its own property, also
// where their generated code is the same text and its caches are keyed on the shape only
var out = [];
function getA(o) { return o.aa; }
function getB(o) { return o.bb; }
var obj = { aa: 1, bb: 2 };
var s = 0;
for (var i = 0; i < 3000; i++) { s += getA(obj); s += getB(obj); }
out.push("get", s, getA(obj), getB(obj));
function setA(o, v) { o.aa = v; }
function setB(o, v) { o.bb = v; }
var obj2 = { aa: 0, bb: 0 };
for (var i = 0; i < 3000; i++) { setA(obj2, i); setB(obj2, -i); }
out.push("put", obj2.aa, obj2.bb);
// a put that adds: the second function adds its own name where the cache says "adds" for the first
function addA(o, v) { o.pa = v; }
function addB(o, v) { o.pb = v; }
for (var i = 0; i < 3000; i++) { addA({}, i); addB({}, i); }
var e = {};
addA(e, 1); addB(e, 2);
out.push("add", JSON.stringify(e));
// missing property cached as undefined for one name, present under the other
function missA(o) { return o.ma; }
function missB(o) { return o.mb; }
var m = { mb: "there" };
for (var i = 0; i < 3000; i++) { missA(m); missB(m); }
out.push("miss", String(missA(m)), String(missB(m)));
__out(out.join(" | "));
