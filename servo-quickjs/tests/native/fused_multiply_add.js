// x * y - p, where p is x * y rounded: 0 when the multiply and the subtract round separately,
// as in the interpreter; the product's rounding error if a compiler fuses them.
function f(n) {
    var e = 0;
    for (var i = 1; i <= n; i++) {
        var x = i * 0.1, y = 1 / (i + 3);
        var p = x * y;
        var y2 = y + 0;
        e += x * y2 - p;
    }
    return e;
}
var out = [];
for (var k = 0; k < 300; k++)
    out[k & 3] = f(100 + k);
__out(out.join(" "));
