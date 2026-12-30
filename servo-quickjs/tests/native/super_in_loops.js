// generator and async methods that use `super` inside a loop that native code takes over
class A { foo() { return 1; } get bar() { return 2; } }
class B extends A {
    *gen(n) { for (var i = 0; i < n; i++) { if (i % 1000 === 999) yield i; this.acc = (this.acc | 0) + super.foo(); } return "g"; }
    async am(n) { var s = 0; for (var i = 0; i < n; i++) { s += super.foo() + super.bar; } return s; }
}
var b = new B();
var out = [];
function runGen(n) { var s = 0; for (var v of b.gen(n)) s += v; return s; }
async function main() {
    for (var r = 0; r < 3; r++) { out.push(runGen(30000), b.acc, await b.am(30000)); }
    console.log(out.join(" | "));
}
main().catch(function (e) { console.log("failed " + e); });
