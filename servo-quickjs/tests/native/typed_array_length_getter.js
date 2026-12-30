// The 'length' getter of %TypedArray%.prototype replaced in place by another accessor: a cache of
// native code that saw the builtin getter must call the new one.
(function () {
    function f(ta, n) {
        var s = 0;
        for (var i = 0; i < n; i++) s += ta.length;
        return s;
    }
    var ta = new Uint8Array(10);
    var r = 0;
    for (var k = 0; k < 300; k++) r += f(ta, 100);
    __out("before " + r);
    var TAP = Object.getPrototypeOf(Uint8Array.prototype);
    Object.defineProperty(TAP, "length", { get: function () { return 42; }, configurable: true });
    __out("after " + f(ta, 10));
})();
