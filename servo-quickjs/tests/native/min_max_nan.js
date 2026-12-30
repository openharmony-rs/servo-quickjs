// Math.min and Math.max of doubles, NaN among them in either place: the result is NaN.
var xs = [0.5, -1.5, NaN, 2.25, -0, 1e300, NaN, -Infinity];
var ys = [1.25, NaN, 0.75, NaN, 0, -1e300, 3.5, NaN];
function mins(n) {
    var lo = [], hi = [];
    for (var i = 0; i < n; i++) {
        var x = xs[i & 7], y = ys[(i * 3) & 7];
        lo.push(Math.min(x, y));
        hi.push(Math.max(x, y));
    }
    return lo.join() + "|" + hi.join();
}
var out = [];
for (var r = 0; r < 200; r++)
    out[r & 1] = mins(16 + (r & 3));
__out(out.join(" "));
