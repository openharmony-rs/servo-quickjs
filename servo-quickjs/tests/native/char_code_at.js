// charCodeAt with an argument that is a property read or a call: the method entry is taken over
function tok(s, o) { var h = 0; for (o.i = 0; o.i < s.length; o.i++) h = (h * 31 + s.charCodeAt(o.i)) | 0; return h; }
function idx(i) { return i; }
function tok2(s) { var h = 0; for (var i = 0; i < s.length; i++) h = (h * 33 + s.charCodeAt(idx(i))) | 0; return h; }
var text = "";
for (var k = 0; k < 400; k++) text += "lorem ipsum dolor " + k + " ";
var out = [];
for (var r = 0; r < 20; r++) out.push(tok(text, { i: 0 }), tok2(text));
var d = Object.getOwnPropertyDescriptor(String.prototype, "charCodeAt");
console.log(out[0], out[1], out.length, typeof d.value);
