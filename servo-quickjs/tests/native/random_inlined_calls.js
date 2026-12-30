// A program of ../inline_random.js, whose text is __generator, from the seed __seed: small
// functions whose calls call inlining (Q85) can inline, next to conversions that assign the
// caller's variables. It runs 20 times so that its functions get native code; in the checked
// runs (__mode 1) the caller's arguments take other values from the tenth run on.
var src = (0, eval)(__generator)(__seed).replace(/\ncaller\([^\n]*\);\n/, "\ncaller(__a, __b);\n");
var tame = [1, 2, 3, 7, 31, 0];
var wild = [-0, 0.5, NaN, "12", null, undefined, 0x7fffffff, { valueOf() { return 4; } }, 2147483648, 3n];
var res = [];
for (var rep = 0; rep < 20; rep++) {
    var w = __mode && rep >= 10;
    globalThis.__a = w ? wild[rep % wild.length] : tame[rep % tame.length];
    globalThis.__b = w ? wild[(rep * 3) % wild.length] : tame[(rep + 2) % tame.length];
    try {
        res.push((0, eval)(src));
    } catch (e) {
        res.push("E" + e.name);
    }
}
__out(res.join("\n"));
