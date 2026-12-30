// SHA-256 with the library of ../native_kernels.js, whose process() the native kernel (Q86) takes
// where call inlining (Q85) and the kernels are on, and which gets native code too: the kernel
// runs while the kernels are on, the native code while they are off (`kernel` in programs.toml).
(function () {
    var Sha256 = globalThis.NK.Sha256;
    function hex(bytes) {
        var s = "";
        for (var i = 0; i < bytes.length; i++) s += (bytes[i] < 16 ? "0" : "") + bytes[i].toString(16);
        return s;
    }
    var data = new Uint8Array(16384);
    for (var i = 0; i < data.length; i++) data[i] = (i * 31 + 7) & 255;
    var out = [];
    for (var n = 0; n < 4; n++) out.push(hex(new Sha256().update(data.subarray(n * 1001)).digest()));
    out.push(hex(new Sha256().update(new Uint8Array([97, 98, 99])).digest()));
    __out(out.join(" "));
})();
