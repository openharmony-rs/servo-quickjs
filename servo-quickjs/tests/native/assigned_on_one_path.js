// Variables assigned on one path and not on the other: where the paths join, each may still be
// undefined, whichever path the analysis met first.
function one(k) {
    var x, y;
    if (k)
        x = 5;
    else
        y = 7;
    var s = 0;
    for (var i = 0; i < 3; i++)
        s += i;
    return [x, y, s].join("/");
}
var out = [];
for (var r = 0; r < 300; r++)
    out[r & 3] = one(r & 1);
__out(out.join(" "));
