// a fingerprint that occurs twice in the profile (the same source text in two places), and functions whose generated
// code is the same text except for the property names
function getA(o) { return o.𠮷; }
function getB(o) { return o.𠮸; }
function strB(o) { return o.𠮸; }
var obj = { 𠮷: 1, 𠮸: 2 }, sobj = { 𠮸: "there" };
var s = 0, t = "";
for (var i = 0; i < 3000; i++) { s += getA(obj); s += getB(obj); }
for (var i = 0; i < 9000; i++) { t = strB(sobj); }
__out(s + " " + t + " " + getA(obj) + " " + getB(obj) + " " + strB(obj));
