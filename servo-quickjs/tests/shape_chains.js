// Objects built alike share chains of hashed shapes (Q65). Each object's own properties,
// attributes, prototype and extensibility must stay its own when another object built the same
// way is changed, before and after the chains form. Returns "ok" or the first difference.
(function () {
    const failures = [];
    function check(what, got, expected) {
        if (got !== expected)
            failures.push(what + ": got " + got + ", expected " + expected);
    }
    function describe(o) {
        return Object.getOwnPropertyNames(o).map(k => {
            const d = Object.getOwnPropertyDescriptor(o, k);
            const v = "value" in d ? String(d.value) : (d.get ? "get" : "") + (d.set ? "set" : "");
            return k + "=" + v + (d.writable ? "w" : "") + (d.enumerable ? "e" : "") + (d.configurable ? "c" : "");
        }).join(",") + (Object.isExtensible(o) ? "" : " sealed:" + Object.isSealed(o) + " frozen:" + Object.isFrozen(o));
    }

    function Point(i) {
        this.a = i; this.b = i + 1; this.c = i + 2; this.d = i + 3;
        this.e = i + 4; this.f = i + 5; this.g = i + 6; this.h = i + 7;
    }
    const literal = i => ({ a: i, b: i + 1, c: i + 2, d: i + 3, e: i + 4, f: i + 5, g: i + 6, h: i + 7 });
    const assigned = i => { const o = {}; for (const k of "abcdefgh") o[k] = i + k.charCodeAt(0) - 97; return o; };
    const plain = i => "a=" + i + "wec,b=" + (i + 1) + "wec,c=" + (i + 2) + "wec,d=" + (i + 3) + "wec,e=" +
        (i + 4) + "wec,f=" + (i + 5) + "wec,g=" + (i + 6) + "wec,h=" + (i + 7) + "wec";

    for (const [name, make, proto] of [["constructor", i => new Point(i), Point.prototype],
                                       ["literal", literal, Object.prototype],
                                       ["assigned", assigned, Object.prototype]]) {
        const objs = [];
        for (let i = 0; i < 40; i++)
            objs.push(make(i));
        for (let i = 0; i < 40; i++)
            check(name + " " + i, describe(objs[i]), plain(i));

        // each change to one object, applied to an object at a different step of the chain
        delete objs[3].c;
        objs[4].a = "x";
        Object.defineProperty(objs[5], "d", { writable: false });
        Object.defineProperty(objs[6], "e", { enumerable: false });
        Object.defineProperty(objs[7], "b", { get() { return "got"; }, configurable: true, enumerable: true });
        Object.defineProperty(objs[8], "h", { set(v) {}, configurable: false, enumerable: true });
        Object.setPrototypeOf(objs[9], { inherited: 1 });
        Object.preventExtensions(objs[10]);
        Object.freeze(objs[11]);
        Object.seal(objs[12]);
        objs[13].z = "extra";
        delete objs[14].h;
        objs[14].h = "again";
        delete objs[15].a;
        delete objs[15].b;

        const expected = objs.map((o, i) => plain(i));
        expected[3] = expected[3].replace(/c=[^,]*,/, "");
        expected[4] = expected[4].replace(/^a=\d+/, "a=x");
        expected[5] = expected[5].replace(/d=(\d+)wec/, "d=$1ec");
        expected[6] = expected[6].replace(/e=(\d+)wec/, "e=$1wc");
        expected[7] = expected[7].replace(/b=\d+wec/, "b=getec");
        expected[8] = expected[8].replace(/h=\d+wec/, "h=sete");
        expected[10] += " sealed:false frozen:false";
        expected[11] = expected[11].replace(/wec/g, "e") + " sealed:true frozen:true";
        expected[12] = expected[12].replace(/wec/g, "we") + " sealed:true frozen:false";
        expected[13] += ",z=extrawec";
        expected[14] = expected[14].replace(/,h=\d+wec/, "") + ",h=againwec";
        expected[15] = expected[15].replace(/^a=\d+wec,b=\d+wec,/, "");
        for (let i = 0; i < 40; i++)
            check(name + " changed " + i, describe(objs[i]), expected[i]);
        check(name + " proto of 9", Object.getPrototypeOf(objs[9]).inherited, 1);
        for (let i = 0; i < 40; i++) {
            if (i !== 9)
                check(name + " proto " + i, Object.getPrototypeOf(objs[i]) === proto, true);
        }
        check(name + " getter", objs[7].b, "got");
        objs[5].d = "ignored";
        check(name + " read-only", objs[5].d, 8);
        objs[10].y = 1;
        check(name + " not extensible", objs[10].y, undefined);

        // objects built after the changes, before and after a GC empties the ring
        for (const round of [0, 1]) {
            if (round)
                gc();
            for (let i = 0; i < 20; i++) {
                const o = make(100 + i);
                check(name + " after " + round + " " + i, describe(o), plain(100 + i));
                check(name + " proto after " + round + " " + i, Object.getPrototypeOf(o) === proto, true);
                o.extra = i;
                check(name + " grown " + round + " " + i, Object.keys(o).join(""), "abcdefghextra");
            }
        }
        // the changed objects kept their own state
        for (let i = 0; i < 40; i++)
            check(name + " still " + i, describe(objs[i]), expected[i]);
    }

    // a key sequence that leaves a chain part way, built in both orders, and accessors in the
    // middle of the sequence
    const mixed = [];
    for (let i = 0; i < 30; i++) {
        const o = { a: i, b: i };
        if (i % 3 === 0) o.c = i; else o.d = i;
        if (i % 5 === 0) Object.defineProperty(o, "e", { get() { return "e" + i; }, enumerable: true, configurable: true });
        else o.e = i;
        o.f = i;
        mixed.push(o);
    }
    for (let i = 0; i < 30; i++) {
        const keys = "ab" + (i % 3 === 0 ? "c" : "d") + "ef";
        check("mixed keys " + i, Object.keys(mixed[i]).join(""), keys);
        check("mixed e " + i, mixed[i].e, i % 5 === 0 ? "e" + i : i);
        check("mixed f " + i, mixed[i].f, i);
    }

    // more properties than a chain keeps, and dictionaries without a prototype
    const big = [];
    for (let i = 0; i < 12; i++) {
        const o = Object.create(null);
        for (let j = 0; j < 40; j++) o["p" + j] = i * 100 + j;
        big.push(o);
    }
    delete big[2].p20;
    for (let i = 0; i < 12; i++) {
        let sum = 0;
        for (const k in big[i]) sum += big[i][k];
        check("big " + i, sum, i * 4000 + 780 - (i === 2 ? 220 : 0));
        check("big proto " + i, Object.getPrototypeOf(big[i]), null);
    }

    // classes with fields and short-lived objects, with GCs in between
    class Item {
        x = 1;
        y = 2;
        constructor(z) { this.z = z; }
    }
    let total = 0;
    for (let i = 0; i < 2000; i++) {
        const it = new Item(i);
        total += it.x + it.y + it.z;
        if (i % 500 === 0)
            gc();
    }
    check("class fields", total, 2000 * 3 + 1999 * 1000);

    return failures.length ? failures.slice(0, 5).join("; ") : "ok";
})()
