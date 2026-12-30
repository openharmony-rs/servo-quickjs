// property caches: a put that adds, with the prototype's property changed afterwards
var out = [];
function P() {}
P.prototype.x = 1;
function setx(o, v) { o.x = v; return o; }
var hits = 0;
for (var i = 0; i < 3000; i++) setx(new P(), i);
Object.defineProperty(P.prototype, "x", { set: function (v) { hits++; }, get: function () { return "getter"; }, configurable: true });
var o = setx(new P(), 5);
out.push("setter", hits, o.x, Object.keys(o).length);
function Q() {}
Q.prototype.y = 1;
function sety(o, v) { "use strict"; try { o.y = v; return "ok:" + Object.keys(o).length; } catch (e) { return e.constructor.name; } }
for (var i = 0; i < 3000; i++) sety(new Q(), i);
Object.freeze(Q.prototype);
out.push("frozen", sety(new Q(), 5));
function R() {}
R.prototype.z = 1;
function setz(o, v) { o.z = v; return Object.keys(o).length; }
for (var i = 0; i < 3000; i++) setz(new R(), i);
Object.defineProperty(R.prototype, "z", { value: 7, writable: false });
out.push("readonly", setz(new R(), 5));
// gets: holder's property becomes an accessor, an intermediate prototype gains the property, prototype swapped
function G() {}
G.prototype.v = 3;
function getv(o) { return o.v; }
var s = 0;
for (var i = 0; i < 3000; i++) s += getv(new G());
Object.defineProperty(G.prototype, "v", { get: function () { return 40; }, configurable: true });
out.push("getacc", s, getv(new G()));
function H() {}
H.prototype = Object.create({ w: 1 });
function getw(o) { return o.w; }
var hh = new H();
for (var i = 0; i < 3000; i++) s += getw(hh);
H.prototype.w = 20;
out.push("mid", getw(hh));
delete H.prototype.w;
out.push(getw(hh));
Object.setPrototypeOf(H.prototype, { w: 300 });
out.push(getw(hh));
Object.setPrototypeOf(hh, { w: 4000 });
out.push(getw(hh));
// missing property that appears on Object.prototype
function getm(o) { return o.missing; }
var plain = { a: 1 };
for (var i = 0; i < 3000; i++) getm(plain);
Object.prototype.missing = "now";
out.push("miss", getm(plain), getm([]), getm(function () {}));
delete Object.prototype.missing;
out.push(getm(plain));
// same shape, different class: a proxy and Object.create(null)
function getq(o) { return o.q; }
var bare = Object.create(null);
for (var i = 0; i < 3000; i++) getq(bare);
out.push("proxy", getq(new Proxy(Object.create(null), { get: function () { return "trap"; } })));
// typed array length through the cache, then detached
function talen(t) { return t.length; }
var ta = new Uint8Array(16);
for (var i = 0; i < 3000; i++) s += talen(ta);
ta.buffer.transfer();
out.push("talen", talen(ta), talen(new Uint8Array(3)), talen({ length: "L" }));
Object.defineProperty(Object.getPrototypeOf(Uint8Array.prototype), "length", { get: function () { return "patched"; }, configurable: true });
out.push(talen(new Uint8Array(3)));
// array length not writable, sealed objects
function setlen(a, n) { "use strict"; try { a.length = n; return a.length; } catch (e) { return e.constructor.name; } }
for (var i = 0; i < 3000; i++) setlen([1, 2, 3], 2);
var fa = [1, 2, 3]; Object.defineProperty(fa, "length", { writable: false });
out.push("len", setlen(fa, 1), setlen([1, 2, 3], 1));
function setp(o, v) { "use strict"; try { o.p = v; return o.p; } catch (e) { return e.constructor.name; } }
for (var i = 0; i < 3000; i++) setp({}, i);
out.push("ext", setp(Object.preventExtensions({}), 1), setp(Object.freeze({ p: 0 }), 1), setp({ p: 0 }, 1));
console.log(out.join(" | "));
