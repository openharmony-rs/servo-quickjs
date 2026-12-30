// typed array length in loop conditions, object fields holding typed arrays, DataView
(function () {
    function Reader(buf) { this.buf = buf; this.pos = 0; }
    Reader.prototype.u8 = function () { return this.buf[this.pos++]; };
    var a = new Uint8Array(200000), x = 1;
    for (var i = 0; i < a.length; i++) { x = (x * 75 + 74) % 65537; a[i] = x; }
    function sum(arr) { var s = 0; for (var i = 0; i < arr.length; i++) s = (s + arr[i] * (i & 7)) | 0; return s; }
    function viaReader(arr) { var r = new Reader(arr), s = 0; while (r.pos < r.buf.length) s = (s + r.u8()) | 0; return s; }
    function viaView(arr) { var v = new DataView(arr.buffer), s = 0; for (var i = 0; i + 4 <= v.byteLength; i += 4) s = (s + v.getUint32(i, false)) | 0; return s; }
    var r1 = 0, r2 = 0, r3 = 0;
    for (var k = 0; k < 5; k++) { r1 += sum(a); r2 += viaReader(a); r3 += viaView(a); }
    var o = { length: 5 }, plain = 0;
    for (var j = 0; j < 1000; j++) plain += o.length + [1, 2, 3].length + "abcd".length;
    __out("lengths " + r1 + " " + r2 + " " + r3 + " " + plain);
})();
