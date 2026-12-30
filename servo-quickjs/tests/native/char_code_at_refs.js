// charCodeAt whose argument is a property read: each call keeps a reference to the builtin function
function tok(s, o, n) { var h = 0; for (o.i = 0; o.i < n; o.i++) h = (h + s.charCodeAt(o.i & 15)) | 0; return h; }
var s = "abcdefghijklmnopqrstuvwxyz".split("").join("");
var n = typeof __n === "number" ? __n : 2000;
var reps = typeof __reps === "number" ? __reps : 44;
var h = 0;
for (var r = 0; r < reps; r++) h = (h + tok(s, { i: 0 }, n)) | 0;
console.log(h);
var f = String.prototype.charCodeAt;
f = null;
console.log("x".charCodeAt(0), typeof String.prototype.charCodeAt, String.prototype.charCodeAt.name);
