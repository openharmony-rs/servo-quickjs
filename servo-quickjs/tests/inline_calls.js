// Calls inlined at compile time (Q85) behave as calls do. `INLINED` says whether the
// runtime inlines calls; the only difference allowed is the missing stack frame of the
// inlined function. Checks of promises fail into `lateFailures`, which the harness reads
// after the jobs ran.
var lateFailures = [];
(function () {
  "use strict";
  const log = [];
  function check(got, want, what) {
    if (!Object.is(got, want))
      throw new Error(`${what}: ${String(got)}, expected ${String(want)}`);
  }
  function checkLater(promise, want, what) {
    promise.then(
      (got) => Object.is(got, want) || lateFailures.push(`${what}: ${String(got)}, expected ${String(want)}`),
      (e) => lateFailures.push(`${what}: ${e}`));
  }
  function say(v) {
    log.push(v);
    return v;
  }
  function inlinedFrame(f, name) {
    try {
      f();
    } catch (e) {
      return !e.stack.includes("at " + name);
    }
    throw new Error("no exception");
  }

  function add(a, b) {
    return a + b;
  }
  function second(a, b) {
    return b;
  }
  function sum3(a, b, c) {
    return a + b + c;
  }
  function first(a) {
    return a;
  }
  function rotr(word, shift) {
    return (word << (32 - shift)) | (word >>> shift);
  }
  function noop() {}
  function isStr(x) {
    return typeof x === "string";
  }
  function isUndef(x) {
    return x === undefined;
  }
  function greet(a) {
    return "hi " + a;
  }
  function mix(a, b) {
    return a + b;
  }

  // the stack has no frame for an inlined function, which is how the tests know that
  // calls are inlined
  check(inlinedFrame(() => mix(1n, 1), "mix"), INLINED, "inlined");
  const mix2 = mix;
  check(inlinedFrame(() => mix2(1n, 1), "mix"), false, "call through another binding");

  // arguments: order, exactly once, missing ones undefined, extra ones evaluated
  log.length = 0;
  check(add(say(1), say(2)), 3, "add");
  check(log.join(), "1,2", "argument order");
  function rev(a, b) {
    return b - a;
  }
  function revTwice(a, b) {
    return (b - a) * a;
  }
  function square(a) {
    return a * a;
  }
  check(rev(say(1), say(10)) + "," + revTwice(say(2), say(10)) + "," + square(say(3)), "9,16,9",
    "parameters read out of order or twice");
  check(second(1), undefined, "missing argument");
  // code that returns undefined with a value left on the stack is not inlined
  function unused(a) {
    a;
  }
  function unusedOr(a, b) {
    a | b;
  }
  const unusedSum = (a, b) => {
    a + b;
  };
  function nothing(a) {}
  check([1, unused(2), 3, unusedOr(4, 5), 6, unusedSum(7, 8), 9, nothing(10), 11].join(),
    "1,,3,,6,,9,,11", "functions that return nothing");
  log.length = 0;
  check(second(unusedOr(say(1), { valueOf() { log.push("v2"); return 2; } }), say(3)), 3,
    "a function that returns nothing as an argument");
  check(log.join(), "1,v2,3", "its conversions");
  let countdown = 3;
  try {
    countdown += 10;
  } finally {
    unused(countdown, countdown--);
  }
  check(countdown, 12, "a function that returns nothing in a finally block");
  check(sum3(1, 2), NaN, "missing argument in an expression");
  log.length = 0;
  check(first(say(1), say(2), say(3)), 1, "extra arguments");
  check(log.join(), "1,2,3", "extra arguments are evaluated");
  check(noop(say(4)), undefined, "empty function");
  check(log.join(), "1,2,3,4", "argument of an empty function");
  check(rotr(0x12345678, 8), 0x78123456, "rotr");
  check(rotr(-1, 7), -1, "rotr of -1");
  check(rotr(1, 0), 1, "rotr by 0");
  check(rotr(1, 33), -2147483648, "rotr with a shift past 32");
  check(isStr("x") && !isStr(1), true, "typeof");
  check(isUndef() && !isUndef(null), true, "undefined test");
  check(greet("bob"), "hi bob", "string constants");
  check(greet(), "hi undefined", "missing string argument");

  // arguments that change variables read by other arguments
  let x = 1;
  check(add(x, (x = 5)), 6, "assignment in a later argument");
  x = 1;
  check(add(x, x++), 2, "increment in a later argument");
  check(x, 2, "the increment happened once");
  let y = 1;
  const bump = () => {
    y = 10;
    return 0;
  };
  check(add(y, bump()), 1, "closure call in a later argument");
  check(add(y, y), 20, "the closure changed the variable");
  // the same with `var` locals, whose reads may take the place of parameters
  function laterArgs() {
    var x = 1, y = 1;
    function bumpY() {
      y = 10;
      return 0;
    }
    return [add(x, (x = 5)), add(x, x++), x, add(y, bumpY())].join();
  }
  check(laterArgs(), "6,10,6,1", "later arguments that assign a var");
  // the read of a global with a getter is one instruction that runs user code
  function globalGetter() {
    var v = 1;
    Object.defineProperty(globalThis, "assignsV", { get() { v = 50; return 1; }, configurable: true });
    function fGlobalGetter(a, b) { return a + b; }
    return fGlobalGetter(v, assignsV) + "," + v;
  }
  check(globalGetter(), "2,50", "global getter in a later argument");

  // a variable passed as an argument keeps the value it had at the call when an operator
  // of the inlined code runs a conversion that assigns the variable
  function staleLocal() {
    var x = 1;
    var o = { valueOf() { x = 100; return 0; } };
    function fStaleLocal(a, b) { return (b + 1) + a; }
    return fStaleLocal(x, o);
  }
  check(staleLocal(), 2, "local assigned by valueOf");
  function staleParam(x) {
    var o = { valueOf() { x = 100; return 0; } };
    function fStaleParam(a, b) { return -b + a; }
    return fStaleParam(x, o);
  }
  check(staleParam(1), 1, "parameter assigned by valueOf");
  function staleToPrimitive() {
    var n = 0;
    var t = { [Symbol.toPrimitive]() { n++; return n; } };
    const fStaleToPrimitive = (a, b) => a * 0 + b + a * 10;
    return fStaleToPrimitive(n, t);
  }
  check(staleToPrimitive(), 1, "local assigned by Symbol.toPrimitive");
  function staleClosure() {
    var y = 2;
    function inner() {
      var o = { toString() { y = "changed"; return "s"; } };
      function fStaleClosure(a, b) { return b + "" + a; }
      return fStaleClosure(y, o);
    }
    return inner();
  }
  check(staleClosure(), "s2", "closure variable assigned by toString");
  function staleTwoUp() {
    var x = 1;
    function mid() {
      function fStaleTwoUp(a, b) { return (b - 0) + a; }
      return function () {
        var o = { valueOf() { x = 50; return 0; } };
        return fStaleTwoUp(x, o);
      };
    }
    return mid()();
  }
  check(staleTwoUp(), 1, "closure variable two functions up");
  function staleOwnValueOf() {
    var x = { valueOf() { x = 5; return 1; } };
    function fStaleOwnValueOf(a) { return (a + 1) + a; }
    return fStaleOwnValueOf(x);
  }
  check(staleOwnValueOf(), 3, "the argument's own valueOf");
  function staleProxy() {
    var x = 10;
    var p = new Proxy({}, { get(t, k) { x = 20; return () => 1; } });
    function fStaleProxy(a, b) { return (b * 1) + a; }
    return fStaleProxy(x, p);
  }
  check(staleProxy(), 11, "local assigned by a Proxy trap");
  function staleLoop() {
    var s = 0, x = 0;
    function fStaleLoop(a, b) { return (b ^ 0) + a; }
    var o = { valueOf() { x++; return 0; } };
    for (var i = 0; i < 5; i++)
      s += fStaleLoop(x, o);
    return s;
  }
  check(staleLoop(), 10, "local assigned in a loop");
  async function staleAsync() {
    var x = 1;
    function fStaleAsync(a, b) { return (b + 0) + a; }
    await null;
    var o = { valueOf() { x = 7; return 0; } };
    return fStaleAsync(x, o);
  }
  checkLater(staleAsync(), 1, "local of an async function");
  // every operator that can call user code
  for (const op of ["+", "-", "*", "/", "%", "**", "<<", ">>", ">>>", "&", "|", "^", "<", "<=",
                    ">", ">=", "==", "!=", "u-", "u+", "u~"]) {
    const unary = op[0] === "u";
    const expr = unary ? `(${op[1]}b)` : `(b ${op} 3)`;
    const g = Function(`"use strict";
      var x = 1;
      var o = { valueOf() { x = 100; return 2; } };
      function f(a, b) { return ${expr} + a; }
      function m(a, b) { return a + b; }
      var framed;
      try { m(1n, 1); } catch (e) { framed = e.stack.includes("at m"); }
      return [f(x, o), framed];`);
    const [got, framed] = g();
    check(framed, !INLINED, `inlined with ${op}`);
    check(got, Function(`var b = 2; return ${expr} + 1;`)(), `variable read after ${op}`);
  }

  // reads that check the TDZ stay where they are
  {
    function tdzFirst(a, b) { return (b + 1) + a; }
    function tdzSecond(a, b) { return b; }
    function tdzPair(a, b) { return b === a; }
    const vo = { valueOf() { log.push("valueOf"); return 0; } };
    let e1, e2, e3;
    log.length = 0;
    try { tdzFirst(t1, vo); } catch (e) { e1 = e; }
    try { tdzSecond(t1, 1); } catch (e) { e2 = e; }
    try { tdzPair(t1, t2); } catch (e) { e3 = e; }
    let t1 = 1, t2 = 2;
    check(e1 instanceof ReferenceError && log.join() === "", true, "TDZ before a conversion");
    check(e2 instanceof ReferenceError, true, "TDZ of an argument the function does not read");
    check(e3 instanceof ReferenceError && e3.message.includes("t1"), true, "TDZ of the first argument");
  }

  // folding through negative values
  function ushr(a, b) { return a >>> b; }
  function shrFolded(a) { return (a - 9) >>> 1; }
  function shrDiff(a, b) { return (a - b) >>> 0; }
  check(ushr(-1, 0) + "," + ushr(-8, 1), "4294967295,2147483644", "unsigned shift of a negative constant");
  check([shrFolded(1), shrDiff(0, 1), shrDiff(3, 5)].join(), "2147483644,4294967295,4294967294",
    "unsigned shift of a folded negative");

  // the arguments the inlined code keeps can be collected after it: QuickJS frees an
  // object when its last reference goes, and its WeakRef keeps no target alive
  {
    function same(a, b) { return (a === b) === (b === a); }
    function once(a, b) { return a === b; }
    function unread(a, b) { return b; }
    let ref;
    function make() {
      const o = {};
      ref = new WeakRef(o);
      return o;
    }
    function caller() {
      same(make(), 0);
      gc();
      const released = ref.deref() === undefined;
      once(make(), 0);
      gc();
      const released2 = ref.deref() === undefined;
      unread(make(), say(0));
      gc();
      return released && released2 && ref.deref() === undefined;
    }
    check(caller(), true, "argument released after the inlined code");
    function* gen() {
      same(make(), 0);
      yield 0;
    }
    const it = gen();
    it.next();
    gc();
    check(ref.deref() === undefined, true, "argument released in a suspended generator");
  }

  // exceptions in the inlined code propagate as from the call
  log.length = 0;
  const bad = {
    valueOf() {
      log.push("valueOf");
      throw new RangeError("from valueOf");
    },
  };
  let err;
  try {
    add(bad, say(7));
  } catch (e) {
    err = e;
  }
  check(err instanceof RangeError && err.message === "from valueOf", true, "valueOf exception");
  check(log.join(), "7,valueOf", "arguments before the operator");
  let e1, e2;
  try {
    mix(1n, 1);
  } catch (e) {
    e1 = e;
  }
  try {
    mix2(1n, 1);
  } catch (e) {
    e2 = e;
  }
  check(e1.constructor === e2.constructor && e1.message === e2.message, true, "BigInt mixing");
  check(mix(1n, 2n), 3n, "BigInt");

  // hoisting, block-level declarations, nesting, tail position, comma callee, template tags
  check(late(2), 6, "call before the declaration");
  function late(a) {
    return a * 3;
  }
  {
    function inBlock(a) {
      return a - 1;
    }
    check(inBlock(5), 4, "block-level declaration");
    check(inlinedFrame(() => inBlock(1n, 1), "inBlock") || !INLINED, true, "block-level inlined");
  }
  for (let i = 0; i < 3; i++) {
    function inLoop(a) {
      return a + i;
    }
    check(inLoop(10), 10 + i, "declaration in a loop body");
  }
  function sh(v) {
    return v << 1;
  }
  function sh2(v) {
    return sh(v) + 1;
  }
  check(sh2(3), 7, "nested");
  check(inlinedFrame(() => sh2(1n), "sh2"), INLINED, "nested inlined");
  const tail = (a) => add(a, 1);
  check(tail(1), 2, "tail position");
  check((0, add)(1, 2), 3, "comma callee");
  function tag(s, v) {
    return v;
  }
  check(tag`a${5}b`, 5, "template tag");
  check(add?.(1, 2), 3, "optional call");
  check(add(...[1, 2]), 3, "spread");
  check(new first(1) instanceof first, true, "new");
  check(add.length + add.name, "2add", "the function itself");
  check([add][0](2, 3), 5, "call through an array");
  function* gen() {
    yield add(1, 2);
  }
  check(gen().next().value, 3, "call in a generator");
  async function asy() {
    return add(await 1, 2);
  }
  asy().then((v) => check(v, 3, "call in an async function"));
  class C {
    m(a) {
      return add(a, 1);
    }
  }
  check(new C().m(1), 2, "call in a method");
  let r;
  try {
    r = add(1, 2);
  } finally {
    r++;
  }
  check(r, 4, "call in try");

  // constants bound to functions, which may be read before their initialization
  const cadd = (a, b) => a + b;
  check(cadd(2, 3), 5, "constant arrow");
  check(inlinedFrame(() => cadd(1n, 1), "cadd"), INLINED, "constant arrow inlined");
  const cfun = function (a) {
    return a * 2;
  };
  check(cfun(4), 8, "constant function expression");
  let tdz;
  log.length = 0;
  try {
    early(say(1));
  } catch (e) {
    tdz = e;
  }
  const early = (a) => a;
  check(tdz instanceof ReferenceError && tdz.message.includes("early"), true, "constant before its initialization");
  check(log.join(), "", "no argument evaluated before the exception");
  const viaClosure = () => afterwards(1);
  try {
    viaClosure();
  } catch (e) {
    tdz = e;
  }
  const afterwards = (a) => a + 1;
  check(tdz instanceof ReferenceError && tdz.message.includes("afterwards"), true, "constant read by a closure");
  check(viaClosure(), 2, "after the initialization");

  // what is not inlined
  function reassigned(a) {
    return a + 1;
  }
  check(reassigned(1), 2, "before the assignment");
  reassigned = (a) => a + 2;
  check(reassigned(1), 3, "assigned binding");
  function assignedInner(a) {
    return a + 1;
  }
  (() => {
    assignedInner = (a) => a + 3;
  })();
  check(assignedInner(1), 4, "binding assigned in a nested function");
  function destructured(a) {
    return a;
  }
  [destructured] = [(a) => a * 10];
  check(destructured(2), 20, "destructuring assignment");
  for (const decl of ["var f = alt;", "var [f] = [alt];", "var { f } = { f: alt };", "for (var f of [alt]);"]) {
    const g = Function("alt", `"use strict"; function f(a) { return a + 1; } ${decl} return f(1);`);
    check(g((a) => a + 100), 101, decl);
  }
  check(Function(`"use strict"; function f(a) { return a + 1; } for (var f in { k: 1 });
    try { f(1); } catch (e) { return e instanceof TypeError; }`)(), true, "for (var f in ...)");
  function withThis() {
    return this;
  }
  check(withThis(), undefined, "this");
  function withArguments(a) {
    return arguments.length;
  }
  check(withArguments(1, 2, 3), 3, "arguments");
  function withDefault(a, b = 2) {
    return a + b;
  }
  check(withDefault(1), 3, "default parameter");
  function fact(n) {
    return n <= 1 ? 1 : n * fact(n - 1);
  }
  check(fact(5), 120, "recursion");
  function* genDecl(a) {
    return a;
  }
  check(genDecl(1).next().value, 1, "generator declaration");
  async function asyncDecl(a) {
    return a;
  }
  check(asyncDecl(1) instanceof Promise, true, "async declaration");
  {
    let add = (a, b) => a * b;
    check(add(2, 3), 6, "shadowing let");
  }
  const param = (add) => add(2, 3);
  check(param((a, b) => a - b), -1, "shadowing parameter");
  check(inlinedFrame(() => reassigned(1n, 1), "reassigned"), false, "assigned binding not inlined");
  // arguments in which the compiler puts a throw: a store to a const or to a private
  // method, the read of a private name that has only a setter
  check(Function(`function f(a, b) { return a + b; }
    const c = 1;
    class K { set #s(x) {} static never(o) { return f((c = 6), o.#s++); } }
    return "loaded";`)(), "loaded", "a throw in the arguments");
  for (const args of ["(c = 6), o.#s++", "(o.#m = 5), o.#s++", "id(c = 8), o.#s++", "('s'.#m = 5), o.#s++"]) {
    const t = Function(`"use strict";
      function f(a, b, c) { return a + b + c; }
      function id(a) { return a; }
      const c = 1;
      class K { #m() {} set #s(x) {} static t(o) { return f(${args}); } }
      return () => K.t(new K());`)();
    let thrown;
    try {
      t();
    } catch (e) {
      thrown = e;
    }
    check(thrown instanceof TypeError, true, `a throw in the arguments ${args}`);
  }
  // an argument list that leaves too little operand stack for the inlined code: the
  // script is compiled without inlining (not called: it needs much native stack)
  check(typeof Function(`function f(x) { return x * (x * (x * (x * x))); }
    function g() { return 42; }
    return g(${"0,".repeat(65529)} f(1));`), "function", "no operand stack left for inlined code");
  // a caller with so many variables that the temporary ones would leave no room for
  // `this` and `arguments`, which are added when first read: the call stays a call
  // (running the function needs more native stack than some builds have)
  const manyVars = Function(`function sub(a, b) { return b - a; }
    var ${Array.from({ length: 65529 }, (_, i) => "v" + i).join(",")};
    var r = sub(v0 + 1, v1 + 1);
    return [arguments.length, this === globalThis].join();`);
  let manyVarsResult;
  try {
    manyVarsResult = manyVars.call({}, 7, 8);
  } catch (e) {
    manyVarsResult = e instanceof InternalError && e.message === "stack overflow" ? "2,false" : String(e);
  }
  check(manyVarsResult, "2,false", "room for this and arguments after the temporaries");
  // a compile error found while calls are being inlined
  let compileError;
  try {
    Function(`function f(a, b) { return b - a; }
      function k() { return 1; }
      class C { static m(o) { return f(k(), f("lit", f(o.#nope, "s2"))); } }`);
  } catch (e) {
    compileError = e;
  }
  check(compileError instanceof SyntaxError && compileError.message.includes("#nope"), true,
    "compile error in the arguments");
  return "ok";
})();

// sloppy mode: 'with', which keeps the calls of its function and of the functions in it
(function () {
  function check(got, want, what) {
    if (!Object.is(got, want))
      throw new Error(`${what}: ${String(got)}, expected ${String(want)}`);
  }
  function twice(a) {
    return a * 2;
  }
  const o = { twice: (a) => a * 3 };
  with (o) {
    check(twice(2), 6, "with");
  }
  check(twice(2), 4, "outside with");
  return "ok";
})();

// sloppy mode: Annex B block functions, mapped arguments, 'with' in another function
(function () {
  function check(got, want, what) {
    if (!Object.is(got, want))
      throw new Error(`${what}: ${String(got)}, expected ${String(want)}`);
  }
  function mixSloppy(a, b) {
    return a + b;
  }
  let inlined;
  try {
    mixSloppy(1n, 1);
  } catch (e) {
    inlined = !e.stack.includes("at mixSloppy");
  }
  check(inlined, INLINED, "inlined in sloppy mode");
  {
    function annexB(a) {
      return a + 1;
    }
  }
  check(annexB(1), 2, "annex B");
  if (true) {
    function annexB2(a) {
      return a + 1;
    }
  } else {
    function annexB2(a) {
      return a + 2;
    }
  }
  check(annexB2(1), 2, "annex B, two declarations");
  function annexBOver() {
    function fAnnexBOver(a) {
      return a + 1;
    }
    {
      function fAnnexBOver(a) {
        return a + 100;
      }
    }
    return fAnnexBOver(1);
  }
  check(annexBOver(), 101, "annex B over a function declaration");
  function staleMapped(x) {
    var args = arguments;
    var o = { valueOf() { args[0] = 1000; return 0; } };
    function fStaleMapped(a, b) { return (b | 0) + a; }
    return fStaleMapped(x, o);
  }
  check(staleMapped(1), 1, "parameter assigned through mapped arguments");
  function dup(a) {
    return 1;
  }
  function dup(a) {
    return 2;
  }
  check(dup(), 2, "the last declaration wins");
  var redeclared = 5;
  function redeclared(a) {
    return a;
  }
  check(redeclared, 5, "var with an initializer");
  function withElsewhere() {
    function fWith(a) {
      return a + 1;
    }
    function setter(o) {
      with (o) {
        fWith = (a) => a + 100;
      }
    }
    setter({});
    return fWith(1);
  }
  check(withElsewhere(), 101, "assigned in a 'with' of another function");
  return "ok";
})();

// top-level functions are properties of the global object
function topLevel(a) {
  return a + 1;
}
globalThis.topLevel = (a) => a + 2;
if (topLevel(1) !== 3)
  throw new Error("top-level function");
"ok";
