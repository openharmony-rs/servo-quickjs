// Fused case tests (Q75): `dup push_i32(k) strict_eq` and `dup push_atom_value(a) strict_eq` are
// one instruction; strict equality must still hold for every kind of value. Negative constants
// (`case -1`) are still a constant and a negation when the label resolver meets the `dup`, so their
// tests stay as they were.
function check(name, got, want) {
    if (got !== want)
        throw new Error(name + ": got " + got + ", want " + want);
}
function ints(v) {
    switch (v) {
    case 0: return "zero";
    case 9: return "nine";
    case -1: return "minus";
    case 127: return "127";
    case 128: return "128";
    case 70000: return "big";
    case -2147483648: return "min";
    case 2147483647: return "max";
    default: return "other";
    }
}
var intCases = [
    [0, "zero"], [-0, "zero"], [9, "nine"], [9.0, "nine"], [9.5, "other"], [NaN, "other"],
    [Infinity, "other"], [-1, "minus"], [127, "127"], [128, "128"], [70000, "big"],
    [-2147483648, "min"], [2147483647, "max"], [2147483648, "other"], [4294967296 + 9, "other"],
    ["9", "other"], ["0", "other"], [9n, "other"], [0n, "other"], [null, "other"],
    [undefined, "other"], [true, "other"], [false, "other"], [{}, "other"], [[9], "other"],
    [new Number(9), "other"], [Symbol(), "other"], [9 + 1e-15, "other"], [18 / 2, "nine"],
];
var long = "x".repeat(600);
function strs(v) {
    switch (v) {
    case "Program": return "P";
    case "": return "empty";
    case "123": return "num";
    case "\u00e9t\u00e9": return "wide";
    case "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx": return "long";
    case "constructor": return "ctor";
    default: return "other";
    }
}
var sym = Symbol("Program");
// ropes: a concatenation makes one when its right part has more than 512 characters or its left
// part more than 8192
var strCases = [
    ["Program", "P"], ["Prog" + "ram".toString(), "P"], [["Pro", "gram"].join(""), "P"],
    ["Programs".slice(0, 7), "P"], ["program", "other"], ["Progra", "other"], ["", "empty"],
    ["123", "num"], [String(123), "num"], [123, "other"], ["\u00e9t\u00e9", "wide"],
    ["\u00e9" + "t\u00e9", "wide"], [long, "long"], ["x".repeat(300) + "x".repeat(300), "long"],
    ["x".repeat(50) + "x".repeat(550), "long"], ["x".repeat(9000) + "x", "other"],
    ["y".repeat(50) + "x".repeat(550), "other"], [long + "x", "other"], [new String("Program"), "other"],
    [sym, "other"], [undefined, "other"], [null, "other"],
    [{ toString() { return "Program"; } }, "other"], ["constructor", "ctor"],
    [Object.keys({ constructor: 1 })[0], "ctor"],
];
function fallthrough(v) {
    var out = "";
    switch (v) {
    case 1: out += "a";
    case 2: out += "b"; break;
    case "1": out += "s";
    default: out += "d";
    case 3: out += "c";
    }
    return out;
}
// strings that became the atom of a property key and were then appended to: in place, that would
// change the text of the atom, which string cases compare by pointer (strings of several lengths,
// so that some allocations have room for one more character)
function appended() {
    var misses = 0;
    for (var len = 1; len <= 48; len++) {
        var text = "";
        for (var i = 0; i < len; i++)
            text += String.fromCharCode(97 + (i * 7 + len) % 26);
        text += "Q";
        var sw = new Function("v", "switch (v) { case '" + text + "d': return 'match'; } return 'default';");
        var s = text.split("").join("");
        var o = {};
        o[s] = 1;
        delete o[s];
        o = null;
        s += "d";
        if (sw(s) !== "match")
            misses++;
    }
    return misses;
}
function run() {
    check("appended atoms", appended(), 0);
    for (var round = 0; round < 3; round++) {
        for (var [v, want] of intCases)
            check("ints(" + String(v) + ")", ints(v), want);
        for (var [v, want] of strCases)
            check("strs(" + (typeof v === "symbol" ? "symbol" : String(v).slice(0, 20)) + ")", strs(v), want);
        check("fall 1", fallthrough(1), "ab");
        check("fall 2", fallthrough(2), "b");
        check("fall 3", fallthrough(3), "c");
        check("fall '1'", fallthrough("1"), "sdc");
        check("fall 4", fallthrough(4), "dc");
    }
    var f = new Function("v", "switch (v) { case 5: return 1; case 'five': return 2; } return 0;");
    check("new Function", [f(5), f("five"), f("5"), f(5.0)].join(), "1,2,0,1");
    check("eval", eval("(function (v) { switch (v) { case -7: return 'm'; case 'k': return 'k'; } return '-'; })")(-7), "m");
    return "ok";
}
run();
