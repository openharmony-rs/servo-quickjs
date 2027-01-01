// A search for a regexp whose pattern starts with a character matched exactly skips to each
// position of that character (Q97). It must find what the search loop finds: the match at the
// first position, in order, where the regexp matches sticky.
function check(name, got, want) {
    got = JSON.stringify(got);
    want = JSON.stringify(want);
    if (got !== want)
        throw new Error(name + ": got " + got + ", want " + want);
}

function isHi(c) { return c >= 0xd800 && c <= 0xdbff; }
function isLo(c) { return c >= 0xdc00 && c <= 0xdfff; }

// what a search from 'start' finds: the sticky form tried at each position, moving by code points
// with u or v (and first out of the middle of a pair), as the search loop does
function search(re, text, start) {
    var y = new RegExp(re.source, re.flags.replace("g", "") + "y");
    var u = re.unicode || re.unicodeSets;
    var i = start;
    if (u && i > 0 && i < text.length && isLo(text.charCodeAt(i)) && isHi(text.charCodeAt(i - 1)))
        i--;
    while (i <= text.length) {
        y.lastIndex = i;
        var m = y.exec(text);
        if (m)
            return m;
        i += u && isHi(text.charCodeAt(i)) && isLo(text.charCodeAt(i + 1)) ? 2 : 1;
    }
    return null;
}

function result(m) {
    if (!m)
        return null;
    var r = [m.index].concat(Array.from(m));
    if (m.groups)
        r.push(Object.assign({}, m.groups));
    return r;
}

// exec from 'start' (lastIndex, for g), checked against search()
function exec(name, re, text, start) {
    re.lastIndex = start;
    var got = result(re.exec(text));
    check(name + " (search)", got, result(search(re, text, re.global ? start : 0)));
    return got;
}

// every form of the start of a pattern, each with a text where skipping to the wrong character, or
// not clearing the captures of a failed attempt, gives another result
var forms = [
    ["ab", "", "xaxab", [3, "ab"]],
    ["a*b", "", "xb", [1, "b"]],
    ["a?b", "", "xb", [1, "b"]],
    ["a??b", "", "xb", [1, "b"]],
    ["a*?b", "", "xb", [1, "b"]],
    ["a{0,2}b", "", "xb", [1, "b"]],
    ["a{0}b", "", "ab", [1, "b"]],
    ["(a){0}b", "", "ab", [1, "b", undefined]],
    ["a+b", "", "xaab", [1, "aab"]],
    ["a+?b", "", "xaab", [1, "aab"]],
    ["a{1,}b", "", "xaab", [1, "aab"]],
    ["a{1}b", "", "xab", [1, "ab"]],
    ["a{2,3}b", "", "xaab", [1, "aab"]],
    ["ab|c", "", "xc", [1, "c"]],
    ["(?:ab|c)d", "", "xcd", [1, "cd"]],
    ["(a)b", "", "xab", [1, "ab", "a"]],
    ["(?<n>a)b", "", "xab", [1, "ab", "a", { n: "a" }]],
    ["(?:a)b", "", "xab", [1, "ab"]],
    ["(?:)b", "", "xb", [1, "b"]],
    ["(?:a|)b", "", "xb", [1, "b"]],
    ["(?=b)b", "", "ab", [1, "b"]],
    ["(?!a)b", "", "ab", [1, "b"]],
    ["(?<=a)b", "", "ab", [1, "b"]],
    ["(?<!x)b", "", "xbb", [2, "b"]],
    ["b(?<=ab)", "", "bab", [2, "b"]],
    ["\\1(a)", "", "xa", [1, "a", "a"]],
    ["\\k<n>(?<n>a)", "", "xa", [1, "a", "a", { n: "a" }]],
    ["[a]b", "", "xab", [1, "ab"]],
    ["\\sb", "", "x b", [1, " b"]],
    [".b", "", "xab", [1, "ab"]],
    ["^a", "m", "x\na", [2, "a"]],
    ["\\ba", "", "xa a", [3, "a"]],
    ["(?i:a)b", "", "Ab", [0, "Ab"]],
    ["ab", "i", "xAB", [1, "AB"]],
    ["ab", "i", "xab", [1, "ab"]],
    ["(?-i:a)b", "i", "AbaB", [2, "aB"]],
    ["(?s:a.)b", "", "a\nb", [0, "a\nb"]],
    ["a.b", "s", "xa\nb", [1, "a\nb"]],
    ["a$", "m", "ab\na\n", [3, "a"]],
    // surrogate halves: with u, the low half of a pair is never where a match starts
    ["\\uDE00", "u", "\uD83D\uDE00", null],
    ["\\uDE00", "", "\uD83D\uDE00", [1, "\uDE00"]],
    ["\\uD83D", "u", "\uD83D\uDE00\uD83D", [2, "\uD83D"]],
    ["\uD83D\uDE00", "u", "x\uD83D\uDE00", [1, "\uD83D\uDE00"]],
    ["\uD83D\uDE00", "", "x\uD83D\uDE00", [1, "\uD83D\uDE00"]],
    // a failed attempt before a pair, with u
    ["ab", "u", "a\uD83D\uDE00ab", [3, "ab"]],
    ["[\\q{ab}]c", "v", "xabc", [1, "abc"]],
    ["[\\q{ab|c}]d", "v", "xcd", [1, "cd"]],
    // captures set by a failed attempt, in an alternative, in a lookahead, and read by a back
    // reference in the group itself
    ["a(?:x|(b))c", "", "abdaxc", [3, "axc", undefined]],
    ["a(?:x|(?=(b))b)c", "", "abdaxc", [3, "axc", undefined]],
    ["a(?:x|(\\1[ab][ab]))c", "", "aaaac", [1, "aaac", "aa"]],
    // a character above 0xff in 8-bit text, one below in 16-bit text, NUL, the empty text
    ["\u4e2d", "", "abc", null],
    ["\u4e2d", "", "a\u4e2d", [1, "\u4e2d"]],
    ["ab", "", "\u4e2dab", [1, "ab"]],
    ["\\0a", "", "x\0a", [1, "\0a"]],
    ["a", "", "", null],
];

function run() {
    for (var [source, flags, text, want] of forms) {
        var name = "/" + source + "/" + flags + " on " + JSON.stringify(text);
        check(name, exec(name, new RegExp(source, flags), text, 0), want);
        check(name + "g", exec(name + "g", new RegExp(source, flags + "g"), text, 0), want);
    }
    check("/ab/g from lastIndex 1", exec("/ab/g from lastIndex 1", /ab/g, "abxab", 1), [3, "ab"]);
    // from inside a pair, with u: the attempt at 2 sets n and fails, the next is one unit further;
    // the properties are read directly, as JSON leaves undefined ones out
    var re = /a(?:x|(?<n>a))c/dgu;
    re.lastIndex = 1;
    var m = re.exec("\uD83D\uDE00aaxc");
    check("named group after a failed attempt",
          m && [m.index, m[0], m.length, m[1] === undefined, "n" in m.groups, m.groups.n === undefined,
                m.indices[0], m.indices[1] === undefined, "n" in m.indices.groups,
                m.indices.groups.n === undefined, re.lastIndex],
          [3, "axc", 2, true, true, true, [3, 6], true, true, true, 6]);
    check("then a miss", [re.exec("\uD83D\uDE00aaxc"), re.lastIndex], [null, 0]);
    // the second caller, global replace with a string (js_regexp_replace)
    check("replace", "abdaxcaxc".replace(/a(?:x|(b))c/g, "[$1]"), "abd[][]");
    return "ok";
}
run();
