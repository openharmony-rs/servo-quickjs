// The bit operators on numbers (Q80) give what they give on Number objects, which take the generic
// conversion: ints, doubles in and out of the int32 and uint32 ranges, fractions, -0, NaN and the
// infinities, on either side. Doubles beyond 2 ** 63, which no int64 holds, can still have low bits
// that ToInt32 keeps.
(function () {
  const values = [
    0, -0, 1, -1, 7, 31, 32, 33, 0x7fffffff, -0x80000000, 0x80000000, 0x9e3779b9, 0xffffffff,
    0x100000000, 0x100000001, -0x80000001, -0x80000000 - 0.5, -0x80000000 - 1.5, 2.5, -2.5,
    0xffffffff + 0.75, 4294967295.5, 1e10, -1e10, 2 ** 53, -(2 ** 53), 2 ** 64, 2 ** 63 + 2048,
    -(2 ** 63) - 4096, 2 ** 70 + 3 * 2 ** 18, 2 ** 80 + 2 ** 30, NaN, Infinity, -Infinity,
    Number.MIN_VALUE, -Number.MIN_VALUE,
  ];
  const ops = {
    "&": (a, b) => a & b,
    "|": (a, b) => a | b,
    "^": (a, b) => a ^ b,
    "<<": (a, b) => a << b,
    ">>": (a, b) => a >> b,
    ">>>": (a, b) => a >>> b,
  };
  for (const [name, op] of Object.entries(ops)) {
    for (const a of values) {
      for (const b of values) {
        const fast = op(a, b);
        const slow = op(new Number(a), new Number(b));
        if (!Object.is(fast, slow))
          throw new Error(`${a} ${name} ${b}: ${fast}, generic ${slow}`);
      }
    }
  }
  for (const a of values) {
    const fast = ~a;
    const slow = ~new Number(a);
    if (!Object.is(fast, slow))
      throw new Error(`~${a}: ${fast}, generic ${slow}`);
  }
  // uint32 arithmetic as hash functions do it
  let h = 0x811c9dc5;
  for (let i = 0; i < 1000; i++) {
    h = (h ^ (i * 2654435761)) >>> 0;
    h = ((h << 13) | (h >>> 19)) >>> 0;
  }
  if (h !== 193333142)
    throw new Error("hash " + h);
  return "ok";
})();
