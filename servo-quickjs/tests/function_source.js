// Function.prototype.toString gives each function's own source text (Q81: ranges of one copy of the
// script's text), for every kind of function, nested ones, classes and eval and Function code.
function plain(a, b) { return a + b; }
const expr = function named(x) { return x * 2; };
const arrow = (x) => x + 1;
const obj = { method(y) { return y; }, get prop() { return 1; }, async *gen() { yield 1; } };
class Base { constructor(v) { this.v = v; } m() { return this.v; } static s() {} }
class Derived extends Base {}
function outer() {
  function inner() { return "inner"; }
  return inner;
}
async function asyncFn() { await 0; }
function* genFn() { yield 1; }
const viaEval = eval("(function fromEval(q) { return q; })");
const viaFunction = new Function("a", "b", "return a - b");
const unicode = function () { return "é€☃"; };

function check() {
  const expected = [
    [plain, "function plain(a, b) { return a + b; }"],
    [expr, "function named(x) { return x * 2; }"],
    [arrow, "(x) => x + 1"],
    [obj.method, "method(y) { return y; }"],
    [Object.getOwnPropertyDescriptor(obj, "prop").get, "get prop() { return 1; }"],
    [obj.gen, "async *gen() { yield 1; }"],
    [Base, "class Base { constructor(v) { this.v = v; } m() { return this.v; } static s() {} }"],
    [Base.prototype.m, "m() { return this.v; }"],
    [Base.s, "s() {}"],
    [Derived, "class Derived extends Base {}"],
    [outer(), 'function inner() { return "inner"; }'],
    [asyncFn, "async function asyncFn() { await 0; }"],
    [genFn, "function* genFn() { yield 1; }"],
    [viaEval, "function fromEval(q) { return q; }"],
    [viaFunction, "function anonymous(a,b\n) {\nreturn a - b\n}"],
    [unicode, 'function () { return "é€☃"; }'],
  ];
  for (const [f, text] of expected) {
    const got = Function.prototype.toString.call(f);
    if (got !== text)
      return "expected " + JSON.stringify(text) + ", got " + JSON.stringify(got);
  }
  return "ok";
}
check();
