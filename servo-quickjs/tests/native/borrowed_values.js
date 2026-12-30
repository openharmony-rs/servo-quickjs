// values borrowed from globals while an out-of-range array access runs a getter that replaces them
var g = { v: 1 };
var holder = [function () { return this.tag; }];
holder.tag = "h0";
function two(a, b) { return a.v + ":" + b; }
function useBelow(a, i) { return two(g, a[i]); }
function methodOnElement(i) { return holder[i](); }
function putBelow(a, i, v) { return two(g, (a[i] = v)); }
var res = "";
for (var r = 0; r < 400; r++) {
    res = useBelow([1, 2, 3], 1) + " " + useBelow([1, 2, 3], 9) + " " + methodOnElement(0) + " " + putBelow([1, 2], 1, 5) + " " + putBelow([1, 2], 2, 6);
    if (r >= 300) {
        Object.defineProperty(Array.prototype, 6, { get: function () { g = { v: "new" + r }; return "got"; }, set: function (x) { g = { v: "set" + r }; }, configurable: true });
        Object.defineProperty(Array.prototype, 4, { get: function () { holder = [null]; holder.tag = "gone"; return function () { return this.tag + "!"; }; }, configurable: true });
        res += " / " + useBelow([1, 2, 3], 6);
        g = { v: "fresh" + r };
        res += " " + putBelow([1, 2, 3, 4, 5, 6], 6, 1);
        res += " " + methodOnElement(4);
        holder = [function () { return this.tag; }]; holder.tag = "h" + r;
        g = { v: 1 };
        delete Array.prototype[6]; delete Array.prototype[4];
    }
}
console.log(res);
