// A random program of small functions and calls to them (Q85), from a seed. Its output,
// after the first '|', is the same whether calls are inlined or not; before it, whether
// the stack of an exception has the frame of the function it was thrown in. The calls are
// made by a function whose parameters, `var` locals and closure variables are passed as
// arguments, next to objects whose conversions (valueOf, toString, Symbol.toPrimitive,
// mapped arguments) change those variables.
(function (seed) {
  let state = seed >>> 0;
  function rnd(n) {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    return (state >>> 8) % n;
  }
  function pick(a) {
    return a[rnd(a.length)];
  }
  const consts = ["0", "1", "(-1)", "7", "31", "32", "33", "0x7fffffff", "(-0x80000000)",
    "0xffffffff", "2.5", "(-0)", "NaN", "Infinity", '"s"', '"12"', '""', "true", "null",
    "undefined", "3n"];
  // those that an inlinable function can have
  const inlinableConsts = consts.filter((c) => !["0xffffffff", "2.5", "NaN", "Infinity", "3n"].includes(c));
  const binops = ["+", "-", "*", "/", "%", "**", "<<", ">>", ">>>", "&", "|", "^", "<", "<=",
    ">", ">=", "==", "!=", "===", "!=="];
  const unops = ["- ", "+ ", "~", "!", "typeof "];
  function constant() {
    return rnd(8) ? pick(inlinableConsts) : pick(consts);
  }
  function expr(names, depth, callees) {
    const k = rnd(depth > 2 ? 2 : 7);
    if (k === 0 && names.length)
      return pick(names);
    if (k <= 1)
      return constant();
    if (k === 2)
      return "(" + pick(unops) + expr(names, depth + 1, callees) + ")";
    if (k === 3 && callees.length) {
      const args = [];
      for (let i = 0, n = rnd(5); i < n; i++)
        args.push(expr(names, depth + 1, callees));
      return pick(callees) + "(" + args.join(", ") + ")";
    }
    if (k >= 4 && k <= 5 && names.length)
      // an operator on a parameter, then a read of a parameter
      return "((" + pick(names) + " " + pick(binops) + " " + constant() + ") " +
        pick(binops) + " " + pick(names) + ")";
    return "(" + expr(names, depth + 1, callees) + " " + pick(binops) + " " +
      expr(names, depth + 1, callees) + ")";
  }
  const params = ["a", "b", "c"];
  const fns = [];
  const strict = rnd(4) !== 0;
  let src = (strict ? '"use strict";\n' : "") + "const out = [], log = [];\n" +
    "function say(v) { log.push(String(v)); return v; }\n" +
    "function obj(id) { return { valueOf() { log.push('v' + id); return id; } }; }\n" +
    "function show(v) { return Object.is(v, -0) ? '-0' : typeof v + ':' + String(v); }\n" +
    "function probe(a, b) { return a + b; }\n";
  for (let i = 0; i < 20; i++) {
    const n = rnd(5) ? 2 + rnd(2) : rnd(2);
    const ps = params.slice(0, n);
    const callees = rnd(3) ? fns.slice() : [];
    if (rnd(8) === 0)
      // returns nothing; its code can leave the expression's value on the stack
      src += `function f${i}(${ps.join(", ")}) { ${expr(ps, 0, callees)}; }\n`;
    else if (rnd(3) === 0)
      src += `const f${i} = (${ps.join(", ")}) => ${expr(ps, 0, callees)};\n`;
    else
      src += `function f${i}(${ps.join(", ")}) { return ${expr(ps, 0, callees)}; }\n`;
    fns.push("f" + i);
  }
  // the caller's variables, and objects whose conversions assign them
  const vars = ["p0", "p1", "v0", "v1", "v2"];
  const conversions = [
    (body, r) => `{ valueOf() { ${body}return ${r}; } }`,
    (body, r) => `{ toString() { ${body}return ${r}; }, valueOf: undefined }`,
    (body, r) => `{ [Symbol.toPrimitive](hint) { ${body}return ${r}; } }`,
  ];
  src += "function caller(p0, p1) {\n  var v0 = 5, v1 = -0, v2 = '7';\n  let l0 = 3;\n";
  const mutators = [];
  for (let i = 0; i < 4; i++) {
    // a new value each time
    const body = `log.push('m${i}'); ${pick(vars)} = log.length; `;
    src += `  var m${i} = ${pick(conversions)(body, pick(consts))};\n`;
    mutators.push("m" + i);
  }
  if (!strict) {
    src += "  var args = arguments, am = { valueOf() { log.push('am'); args[0] = 99; return 1; } };\n";
    mutators.push("am");
  }
  function arg(depth) {
    switch (rnd(11)) {
      case 0: case 1: case 2: return pick(vars);
      case 3: case 4: return pick(mutators);
      case 5: return `say(${pick(consts)})`;
      case 6: return `(${pick(vars)} = ${pick(consts)})`;
      case 7: return `${pick(vars)}++`;
      case 8: return `obj(${rnd(10)})`;
      case 9: return depth < 2 ? `${pick(fns)}(${arg(depth + 1)}, ${arg(depth + 1)})` : "l0";
      default: return pick(consts);
    }
  }
  for (let i = 0; i < 100; i++) {
    const args = [];
    for (let j = 0, n = rnd(5); j < n; j++)
      args.push(arg(0));
    const call = `try { out.push(show(${pick(fns)}(${args.join(", ")}))); } catch (e) { out.push('E:' + e.name + ':' + e.message); }`;
    // in a closure, the caller's variables are closure variables
    src += rnd(3) ? `  ${call}\n` : `  (() => { ${call} })();\n`;
    if (rnd(4) === 0)
      src += "  out.push([p0, p1, v0, v1, v2, l0].map(show).join('/'));\n";
  }
  src += "}\n";
  src += `caller(${pick(consts)}, ${pick(consts)});\n`;
  src += "let framed;\ntry { probe(1n, 1); } catch (e) { framed = e.stack.includes('at probe'); }\n";
  src += "return framed + '|' + out.join(';') + '|' + log.join();\n";
  return "(function () {\n" + src + "})()";
})
