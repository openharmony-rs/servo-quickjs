// as same_text.js, with property names that print the same in the comments of the generated code ("*/" is
// written as "* /")
var out = [];
function getA(o) { var { "k*/": v } = o; return v; }
function getB(o) { var { "k* /": v } = o; return v; }
var obj = { "k*/": 1, "k* /": 2 };
var s = 0;
for (var i = 0; i < 3000; i++) { s += getA(obj); s += getB(obj); }
out.push("get", s, getA(obj), getB(obj));
function setA(o, v) { ({ "k*/": o.t } = v); }
function setB(o, v) { ({ "k* /": o.t } = v); }
var src = { "k*/": 10, "k* /": 20 }, dst = { t: 0 };
var s2 = 0;
for (var i = 0; i < 3000; i++) { setA(dst, src); s2 += dst.t; setB(dst, src); s2 += dst.t; }
out.push("get2", s2);
__out(out.join(" | "));
