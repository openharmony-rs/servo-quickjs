// A variable that one assignment gives typed arrays of one class and another of another: where
// the paths join, the variable is of neither class, and its elements are read as the class of
// the array it holds.
function fill(n, k) {
    var a;
    if (k)
        a = new Uint8Array(n);
    else
        a = new Float64Array(n);
    for (var i = 0; i < n; i++)
        a[i] = i * 1.5 + 0.25;
    var s = 0;
    for (var i = 0; i < n; i++)
        s += a[i];
    return s;
}
var out = [];
for (var r = 0; r < 300; r++)
    out[r & 3] = fill(20 + (r & 7), r & 1);
__out(out.join(" "));
