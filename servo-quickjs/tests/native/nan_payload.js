// NaN payloads read from typed arrays: the interpreter boxes every number it reads, which
// gives the one NaN it has; native code keeps the double unboxed, and has to store that NaN too.
var N = 64;
var src = new Float64Array(N);
var srcw = new Uint32Array(src.buffer);
for (var i = 0; i < N; i++) {
    srcw[2 * i] = i + 1;
    // also in the bits that a Float32Array keeps
    srcw[2 * i + 1] = 0x7ff80000 | (i + 1) << 8;
}
var dst = new Float64Array(N);
var dstw = new Uint32Array(dst.buffer);
var dst32 = new Float32Array(N);
var dst32w = new Uint32Array(dst32.buffer);
function copy(a, b, n) {
    for (var i = 0; i < n; i++)
        b[i] = a[i];
}
function copy_add(a, b, n) {
    for (var i = 0; i < n; i++)
        b[i] = a[i] + 1;
}
// other code than copy_add's, which would be the same function to the tier
function copy_add32(a, b, n) {
    for (var i = 0; i < n; i++)
        b[i] = a[i] + 2;
}
var k;
for (k = 0; k < 3000; k++) copy(src, dst, N);
__out("copy " + dstw[0].toString(16) + " " + dstw[1].toString(16));
for (k = 0; k < 3000; k++) copy_add(src, dst, N);
__out("copy_add " + dstw[0].toString(16) + " " + dstw[1].toString(16));
for (k = 0; k < 3000; k++) copy_add32(src, dst32, N);
__out("copy_add32 " + dst32w[0].toString(16));
