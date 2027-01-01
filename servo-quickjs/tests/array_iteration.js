// for-of loops and array destructuring over Arrays (Q98): what user code sees of the iteration is
// what the iterator protocol gives, whether or not an iterator object is made. `report()` returns
// "ok" or the cases that differ, once the jobs of the async cases have run.
const AIP = Object.getPrototypeOf([][Symbol.iterator]());
const IP = Object.getPrototypeOf(AIP);
// reading next makes it (a lazy property), which the first loop of a realm does otherwise, with
// an iterator object
const values = Array.prototype.values, next = AIP.next;
const failures = [];
let log = "", pending = 0;

// logs to a string: an array would see the accessors that cases put on Array.prototype
function L(s) {
  log += (log ? " " : "") + s;
}
function errorName(e) {
  return e instanceof Error ? e.constructor.name + (e.message.startsWith("!") ? e.message : "") : String(e);
}
function restore() {
  delete AIP.return;
  delete IP.return;
  delete Object.prototype.return;
  delete Array.prototype[1];
  delete Number.prototype.return;
  Object.defineProperty(AIP, "next", { value: next, writable: true, enumerable: false, configurable: true });
  Object.defineProperty(Array.prototype, Symbol.iterator,
    { value: values, writable: true, enumerable: false, configurable: true });
  Object.setPrototypeOf(IP, Object.prototype);
}
function check(name, want, f) {
  log = "";
  try {
    f();
  } catch (e) {
    L("throw " + errorName(e));
  }
  restore();
  if (log !== want)
    failures.push(name + ": got '" + log + "', want '" + want + "'");
}
async function checkAsync(name, want, f) {
  pending++;
  log = "";
  try {
    await f();
  } catch (e) {
    L("throw " + errorName(e));
  }
  restore();
  if (log !== want)
    failures.push(name + ": got '" + log + "', want '" + want + "'");
  pending--;
}
// a `return` method that logs what the iterator gives next
function logReturn() {
  L("return " + (Object.getPrototypeOf(this) === AIP) + " " + JSON.stringify(this.next()));
  return {};
}

// the lookups of the protocol: Symbol.iterator once, without and with an iterator object
check("iterator accessor", "get 1 2 get 3", () => {
  Object.defineProperty(Array.prototype, Symbol.iterator, { configurable: true, get() { L("get"); return values; } });
  for (const x of [1, 2]) L(x);
  AIP.next = function () { return next.call(this); };
  const [a] = [3];
  L(a);
});
check("other iterators", "own k0 k1 B p get Symbol.iterator 1 2", () => {
  const a = [1, 2];
  a[Symbol.iterator] = function* () { yield "own"; };
  for (const x of a) L(x);
  class B extends Array { *[Symbol.iterator]() { yield "B"; } }
  class P extends Array {}
  Array.prototype[Symbol.iterator] = Array.prototype.keys;
  for (const x of ["a", "b"]) L("k" + x);
  Array.prototype[Symbol.iterator] = values;
  for (const x of B.from([1])) L(x);
  for (const x of P.from(["p"])) L(x);
  const c = [1, 2];
  Object.setPrototypeOf(c, new Proxy(Array.prototype, {
    get(t, k, r) { L("get " + String(k).slice(7, -1)); return Reflect.get(t, k, r); },
  }));
  for (const x of c) L(x);
});
check("next replaced before", "next 1 next 2 next next next 3 4", () => {
  AIP.next = function () { L("next"); return next.call(this); };
  for (const x of [1, 2]) L(x);
  const [a, b] = [3, 4];
  L(a + " " + b);
});
check("next replaced during", "1 2 3", () => {
  for (const x of [1, 2, 3]) {
    L(x);
    AIP.next = function () { L("replaced"); return { done: true }; };
  }
});
check("next getter", "get next 1 2 get next 3", () => {
  Object.defineProperty(AIP, "next", { configurable: true, get() { L("get next"); return next; } });
  for (const x of [1, 2]) L(x);
  const [a] = [3];
  L(a);
});
check("next deleted", "throw TypeError", () => {
  delete AIP.next;
  for (const x of [1]);
});

// closing
check("return on %ArrayIteratorPrototype%", "1 2 return true {\"value\":3,\"done\":false} return true {\"value\":2,\"done\":false} 1", () => {
  AIP.return = logReturn;
  for (const x of [1, 2, 3]) {
    L(x);
    if (x === 2) break;
  }
  const [a] = [1, 2];
  L(a);
  for (const x of [1]);
});
check("return on %IteratorPrototype%", "IP IP", () => {
  IP.return = function () { L("IP"); return {}; };
  for (const x of [1, 2]) break;
  const [a] = [1, 2];
  const [b, c] = [1];
});
check("return getter on Object.prototype", "get get get get", () => {
  Object.defineProperty(Object.prototype, "return", { configurable: true, get() { L("get"); } });
  for (const x of [1, 2]) break;
  for (const x of [1, 2]) try { throw 0; } catch { continue; }
  const [a] = [1, 2];
  const [b] = [1];
  try { for (const x of [1]) throw new Error("!body"); } catch {}
});
check("proxy in the prototype chain", "get return get return get return", () => {
  Object.setPrototypeOf(IP, new Proxy({}, { get(t, k) { L("get " + String(k)); } }));
  for (const x of [1, 2]) break;
  const [a] = [1, 2];
  const [b] = [1];
});
check("return added during the loop", "return true {\"value\":3,\"done\":false}", () => {
  for (const x of [1, 2, 3]) {
    if (x === 1) AIP.return = logReturn;
    if (x === 2) break;
  }
});
check("return results", "ret throw TypeError ret throw Error!ret ret throw Error!body", () => {
  AIP.return = function () { L("ret"); return 1; };
  try { for (const x of [1]) break; } catch (e) { L("throw " + errorName(e)); }
  AIP.return = function () { L("ret"); throw new Error("!ret"); };
  try { for (const x of [1]) break; } catch (e) { L("throw " + errorName(e)); }
  for (const x of [1]) throw new Error("!body");
});
check("throws in steps", "1 throw Error!get throw Error!get2", () => {
  AIP.return = logReturn;
  const a = [1, 2];
  Object.defineProperty(a, 1, { get() { throw new Error("!get"); } });
  try { for (const x of a) L(x); } catch (e) { L("throw " + errorName(e)); }
  const b = [1, 2, 3];
  Object.defineProperty(b, 1, { get() { throw new Error("!get2"); } });
  const [p, q, r] = b;
});
check("throws between steps",
  "return true {\"value\":3,\"done\":false} throw Error!dflt throw Error!dflt2 set 1 set 2 return true {\"value\":3,\"done\":false} throw Error!set", () => {
  AIP.return = logReturn;
  try { const [a, b = (() => { throw new Error("!dflt"); })()] = [1, undefined, 3]; } catch (e) { L("throw " + errorName(e)); }
  try { const [a, b = (() => { throw new Error("!dflt2"); })()] = [1]; } catch (e) { L("throw " + errorName(e)); }
  const o = { set p(v) { L("set " + v); if (v === 2) throw new Error("!set"); } };
  for (o.p of [1, 2, 3]);
});
check("jumps", "1a 1b return true {\"done\":true} 2a 2b return true {\"done\":true} return true {\"done\":true} " +
  "return true {\"value\":4,\"done\":false} return true {\"value\":2,\"done\":false} 4 t1 f1 t2 f2 return true {\"done\":true}", () => {
  AIP.return = logReturn;
  outer: for (const x of [1, 2]) {
    for (const y of ["a", "b"]) {
      L(x + y);
      if (y === "a") continue;
      if (x === 1) continue outer;
      break outer;
    }
  }
  L((() => { for (const x of [1, 2]) for (const y of [3, 4]) return x + y; })());
  for (const x of [1, 2]) {
    try {
      L("t" + x);
      if (x === 2) break;
    } finally {
      L("f" + x);
    }
  }
});

// the array changes
check("changes during the loop", "1 2 3 4 5 | 1:5 3:4 5:3 | 1 0 | 1 2 3 undefined | 1 own 20 3 4 | 0 proto p1 2 proto 9 p1", () => {
  const a = [1, 2];
  for (const x of a) {
    L(x);
    if (a.length < 5) a.push(a.length + 1);
  }
  L("|");
  const b = [1, 2, 3, 4, 5];
  for (const x of b) {
    L(x + ":" + b.length);
    b.shift();
  }
  L("|");
  const c = [1, 2, 3];
  for (const x of c) {
    L(x);
    c.length = 0;
  }
  L(c.length + " |");
  const d = [1, 2, 3, 4];
  for (const x of d) {
    L(x);
    if (x === 1) d[10] = "far";
    if (x === 2) d.length = 4;
    if (x === 3) delete d[3];
  }
  L("|");
  const e = [1, 2, 3];
  Object.defineProperty(e, 1, { get() { L("own"); e.push(4); return 20; } });
  for (const x of e) L(x);
  L("|");
  Object.defineProperty(Array.prototype, 1, { configurable: true, get() { L("proto"); return "p1"; } });
  for (const x of [0, , 2]) L(x);
  const [p, q] = [9, , 8];
  L(p + " " + q);
});
check("not arrays", "length 1 length 2 length 1 2 1 get Symbol.iterator get length get 0 get length get 1 get length", () => {
  (function () {
    Object.defineProperty(arguments, "length", { get() { L("length"); return 2; } });
    for (const x of arguments) L(x);
  })(1, 2, 3);
  const t = new Uint8Array([1, 2]);
  for (const x of t) L(x);
  const [u] = t;
  L(u);
  const p = new Proxy([7, 8], { get(t, k, r) { L("get " + String(k).replace(/^Symbol\(|\)$/g, "")); return Reflect.get(t, k, r); } });
  for (const x of p);
});
// strict-mode arguments are no mapped arguments object, and have their own class
check("strict arguments", "len 1 len 2 len", () => {
  (function () {
    "use strict";
    Object.defineProperty(arguments, "length", { get() { L("len"); return 2; } });
    for (const x of arguments) L(x);
  })(1, 2, 3);
});
check("done stays done", "1 d undefined 2", () => {
  const a = [1];
  const [x, y = (a.push(9), "d"), z] = a;
  L(x + " " + y + " " + z + " " + a.length);
});
// the record below assignment targets and the rest element's array (for_of_next with an offset)
check("pattern offsets", "{\"a\":1,\"b0\":2,\"c\":[3,4]}", () => {
  const o = {};
  let i = 0;
  [o.a, o["b" + i++], ...o.c] = [1, 2, 3, 4];
  L(JSON.stringify(o));
});
// yield* yields the object a return method returns while its done is false
check("generators", "{\"value\":1,\"done\":false} return true {\"value\":2,\"done\":false} {\"value\":7,\"done\":true} " +
  "{\"value\":1,\"done\":false} return true {\"value\":2,\"done\":false} {} 1,2,-2,3,-3 return true {\"done\":true} 10", () => {
  AIP.return = logReturn;
  function* g() { for (const x of [1, 2, 3]) yield x; }
  const it = g();
  L(JSON.stringify(it.next()));
  L(JSON.stringify(it.return(7)));
  function* h() { yield* [1, 2, 3]; }
  const it2 = h();
  L(JSON.stringify(it2.next()));
  L(JSON.stringify(it2.return(9)));
  function* k() { yield* [1]; for (const x of [2, 3]) yield* [x, -x]; }
  L([...k()].join());
  // code in a generator that is not the generator's
  function* m() { yield eval("let s = 0; for (const x of [1, 2]) s += x; const [a, b] = [3, 4]; s + a + b"); }
  L(m().next().value);
});
// last: nothing else runs while its jobs wait
checkAsync("async functions", "11 return true {\"value\":3,\"done\":false} throw Error!async " +
  "return true {\"value\":3,\"done\":false} 1dq return true {\"value\":3,\"done\":false} early " +
  "return true {\"value\":2,\"done\":false} throw Error!rejected " +
  "{\"value\":1,\"done\":false} return true {\"value\":2,\"done\":false} {\"value\":\"r\",\"done\":true}", async () => {
  AIP.return = logReturn;
  // a return method on Number.prototype would see the index of a record without an iterator
  Number.prototype.return = function () { L("Number " + this); return {}; };
  L(await (async (a) => { let s = 0; for (const x of a) { s += await x; if (x === 2) a.push(5); } return s; })([1, 2, 3]));
  try { await (async (a) => { for (const x of a) { await null; if (x === 2) throw new Error("!async"); } })([1, 2, 3]); }
  catch (e) { L("throw " + errorName(e)); }
  L(await (async () => { const [p, q = await Promise.resolve("dq")] = [1, undefined, 3]; return p + q; })());
  L(await (async (a) => { for (const x of a) { await null; if (x === 2) return "early"; } })([1, 2, 3]));
  try { await (async (a) => { for (const x of a) await Promise.reject(new Error("!rejected")); })([1, 2]); }
  catch (e) { L("throw " + errorName(e)); }
  async function* ag() { for (const x of [1, 2, 3]) { yield x; if (x === 1) return "r"; } }
  const it = ag();
  L(JSON.stringify(await it.next()));
  L(JSON.stringify(await it.next()));
});

function report() {
  return pending ? "pending" : failures.length ? failures.join("\n") : "ok";
}
report();
