// Views of different element types, or of one type at different offsets, on one buffer: a write
// through one view changes what the others read, also in native code, whose C compiler must not
// assume that elements of different C types are different memory.
function i32f32(i, f) { i[0] = 123; f[0] = 0; return i[0]; }
function f32i32(f, i) { f[0] = 1.5; i[0] = 0; return f[0]; }
function i16u32(s, u) { s[1] = 7; u[0] = 0x10002; return s[1]; }
function u32i16(u, s) { u[1] = 0x50006; s[3] = 9; return u[1]; }
function f64hi(d, i) { d[0] = 1.5; i[1] = 0x40000000; return d[0]; }
function f64lo(d, i) { d[1] = 2.5; i[2] = 1; return d[1]; }
function i32f64(i, d) { i[1] = 77; d[0] = -0.5; return i[1]; }
function u8u32(b, u) { b[1] = 5; u[0] = 0x1020304; return b[1]; }
function u32u8(u, b) { u[0] = 0x1020304; b[0] = 9; return u[0]; }
function shifted(a, b) { a[1] = 5; b[0] = 6; return a[1]; }
// a read before the other view's write and the same read after it
function twice(i, f) { i[2] = 1; var a = i[2]; f[2] = 2; return a + i[2]; }
function viaView(i, v) { i[3] = 123; v.setFloat32(12, 0, true); return i[3]; }
function loop(i, f, n) { var s = 0; for (var k = 0; k < n; k++) { i[k] = k; f[k] = 0.5; s = (s + i[k]) | 0; } return s; }
function loopRev(f, i, n) { var s = 0; for (var k = 0; k < n; k++) { f[k] = k + 0.25; i[k] = k; s += f[k]; } return s; }
// views read from properties into locals
function locals(o) { var i = o.i, d = o.d, s = 0; for (var k = 0; k < 4; k++) { i[2 * k] = k; d[k] = 0.5; s += i[2 * k]; } return s; }
var buf = new ArrayBuffer(32);
var i32 = new Int32Array(buf), f32 = new Float32Array(buf), i16 = new Int16Array(buf), u32 = new Uint32Array(buf);
var f64 = new Float64Array(buf), u8 = new Uint8Array(buf), i32b = new Int32Array(buf, 4), view = new DataView(buf);
var o = { i: i32, d: f64 };
var sums = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
for (var r = 0; r < 10000; r++) {
    sums[0] += i32f32(i32, f32);
    sums[1] += f32i32(f32, i32);
    sums[2] += i16u32(i16, u32);
    sums[3] += u32i16(u32, i16);
    sums[4] += f64hi(f64, i32);
    sums[5] += f64lo(f64, i32);
    sums[6] += i32f64(i32, f64);
    sums[7] += u8u32(u8, u32);
    sums[8] += u32u8(u32, u8);
    sums[9] += shifted(i32, i32b);
    sums[10] += twice(i32, f32);
    sums[11] += viaView(i32, view);
    sums[12] += loop(i32, f32, 8);
    sums[13] += loopRev(f32, i32, 8);
    sums[14] += locals(o);
}
__out("overlap " + sums.join(" "));
