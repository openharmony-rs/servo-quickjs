// a stack entry that aliases a variable while a guarded store to that variable fails:
// the objects must all be freed afterwards (counted through WeakRefs)
var mode = typeof __mode === "number" ? __mode : 0;
function al(o) { var x = o; if (x === null) return 0; return [x, x = o.p]; }
var refs = [];
function drive(n) {
    var s = 0;
    for (var i = 0; i < n; i++) {
        var o = { p: (mode && i % 3 === 0) ? { q: 1 } : i };
        if (i % 3 === 0) refs.push(new WeakRef(o));
        var r = al(o);
        s += typeof r[1] === "number" ? r[1] : 1000;
        s += r[0] === o ? 1 : -100000;
        r = null; o = null;
    }
    return s;
}
var total = drive(3000), alive = 0;
for (var i = 0; i < refs.length; i++) if (refs[i].deref() !== undefined) alive++;
console.log(total, "still alive:", alive, "of", refs.length);
