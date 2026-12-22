// The SHA-256 kernel (Q86) on the block function of @noble/hashes 2.x (MIT; its structure,
// rewritten): the same digests, and the bytecode wherever the kernel's inputs are not as expected.
// The value: "<cases whose kernel runs were not as expected>|<results>", the results the same with
// the kernel or without. A host that defines kernelRuns() (how many times a kernel ran) and
// KERNEL_APPLIES (whether the kernel can run: it is on, and so is call inlining) gets the cases
// listed in which the kernel ran although it must not, or did not run although it can.
(function () {
  'use strict';

  function rotr(word, shift) {
    return (word << (32 - shift)) | (word >>> shift);
  }
  function Chi(a, b, c) {
    return (a & b) ^ (~a & c);
  }
  function Maj(a, b, c) {
    return (a & b) ^ (a & c) ^ (b & c);
  }
  function isBytes(a) {
    return a instanceof Uint8Array || (ArrayBuffer.isView(a) && a.constructor.name === 'Uint8Array');
  }
  function abytes(value, length, title = '') {
    if (isBytes(value) && (length === undefined || value.length === length)) return value;
    throw new TypeError(title + 'expected Uint8Array');
  }
  function aexists(instance, checkFinished = true) {
    if (instance.destroyed) throw new Error('hash was destroyed');
    if (checkFinished && instance.finished) throw new Error('digest() was already called');
  }
  function aoutput(out, instance) {
    abytes(out, undefined, 'output');
    const min = instance.outputLen;
    if (!(out.length >= min)) throw new RangeError('"output" expected length >= ' + min);
  }
  function clean(...arrays) {
    for (let i = 0; i < arrays.length; i++) arrays[i].fill(0);
  }
  function createView(arr) {
    return new DataView(arr.buffer, arr.byteOffset, arr.byteLength);
  }
  function fromNumH(n) {
    return Math.floor(n / 4294967296) >>> 0;
  }
  function fromNumL(n) {
    return n >>> 0;
  }
  function setU64FromNum(view, byteOffset, n, isLE) {
    const h = fromNumH(n);
    const l = fromNumL(n);
    view.setUint32(byteOffset, isLE ? l : h, isLE);
    view.setUint32(byteOffset + 4, isLE ? h : l, isLE);
  }

  class HashMD {
    blockLen;
    outputLen;
    canXOF = false;
    padOffset;
    isLE;
    buffer;
    view;
    finished = false;
    length = 0;
    pos = 0;
    destroyed = false;
    constructor(blockLen, outputLen, padOffset, isLE) {
      this.blockLen = blockLen;
      this.outputLen = outputLen;
      this.padOffset = padOffset;
      this.isLE = isLE;
      this.buffer = new Uint8Array(blockLen);
      this.view = createView(this.buffer);
    }
    update(data) {
      aexists(this);
      abytes(data);
      const { view, buffer, blockLen } = this;
      const len = data.length;
      let processed = false;
      for (let pos = 0; pos < len;) {
        const take = Math.min(blockLen - this.pos, len - pos);
        if (take === blockLen) {
          const dataView = createView(data);
          for (; blockLen <= len - pos; pos += blockLen) this.process(dataView, pos);
          processed = true;
          continue;
        }
        buffer.set(pos === 0 && take === len ? data : data.subarray(pos, pos + take), this.pos);
        this.pos += take;
        pos += take;
        if (this.pos === blockLen) {
          this.process(view, 0);
          this.pos = 0;
          processed = true;
        }
      }
      this.length += data.length;
      if (processed) this.roundClean();
      return this;
    }
    digestInto(out) {
      aexists(this);
      aoutput(out, this);
      this.finished = true;
      const { buffer, view, blockLen, isLE } = this;
      let { pos } = this;
      buffer[pos++] = 0b10000000;
      buffer.fill(0, pos);
      if (this.padOffset > blockLen - pos) {
        this.process(view, 0);
        buffer.fill(0);
      }
      setU64FromNum(view, blockLen - 8, this.length * 8, isLE);
      this.process(view, 0);
      this.roundClean();
      const oview = out === buffer ? view : createView(out);
      const len = this.outputLen;
      const outLen = len / 4;
      const state = this.get();
      if (len % 4 || outLen > state.length) throw new Error('invalid outputLen');
      for (let i = 0; i < outLen; i++) oview.setUint32(4 * i, state[i], isLE);
    }
    digest() {
      const { buffer, outputLen } = this;
      this.digestInto(buffer);
      const res = buffer.slice(0, outputLen);
      this.destroy();
      return res;
    }
  }

  const SHA256_IV = Uint32Array.from([
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
  ]);
  const SHA256_K = Uint32Array.from([
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
  ]);
  const SHA256_W = new Uint32Array(64);

  class SHA2_32B extends HashMD {
    A = 0;
    B = 0;
    C = 0;
    D = 0;
    E = 0;
    F = 0;
    G = 0;
    H = 0;
    constructor(outputLen, IV) {
      super(64, outputLen, 8, false);
      this.A = IV[0] | 0;
      this.B = IV[1] | 0;
      this.C = IV[2] | 0;
      this.D = IV[3] | 0;
      this.E = IV[4] | 0;
      this.F = IV[5] | 0;
      this.G = IV[6] | 0;
      this.H = IV[7] | 0;
    }
    get() {
      const { A, B, C, D, E, F, G, H } = this;
      return [A, B, C, D, E, F, G, H];
    }
    set(A, B, C, D, E, F, G, H) {
      this.A = A | 0;
      this.B = B | 0;
      this.C = C | 0;
      this.D = D | 0;
      this.E = E | 0;
      this.F = F | 0;
      this.G = G | 0;
      this.H = H | 0;
    }
    process(view, offset) {
      for (let i = 0; i < 16; i++, offset += 4) SHA256_W[i] = view.getUint32(offset, false);
      for (let i = 16; i < 64; i++) {
        const W15 = SHA256_W[i - 15];
        const W2 = SHA256_W[i - 2];
        const s0 = rotr(W15, 7) ^ rotr(W15, 18) ^ (W15 >>> 3);
        const s1 = rotr(W2, 17) ^ rotr(W2, 19) ^ (W2 >>> 10);
        SHA256_W[i] = (s1 + SHA256_W[i - 7] + s0 + SHA256_W[i - 16]) | 0;
      }
      let { A, B, C, D, E, F, G, H } = this;
      for (let i = 0; i < 64; i++) {
        const sigma1 = rotr(E, 6) ^ rotr(E, 11) ^ rotr(E, 25);
        const T1 = (H + sigma1 + Chi(E, F, G) + SHA256_K[i] + SHA256_W[i]) | 0;
        const sigma0 = rotr(A, 2) ^ rotr(A, 13) ^ rotr(A, 22);
        const T2 = (sigma0 + Maj(A, B, C)) | 0;
        H = G;
        G = F;
        F = E;
        E = (D + T1) | 0;
        D = C;
        C = B;
        B = A;
        A = (T1 + T2) | 0;
      }
      A = (A + this.A) | 0;
      B = (B + this.B) | 0;
      C = (C + this.C) | 0;
      D = (D + this.D) | 0;
      E = (E + this.E) | 0;
      F = (F + this.F) | 0;
      G = (G + this.G) | 0;
      H = (H + this.H) | 0;
      this.set(A, B, C, D, E, F, G, H);
    }
    roundClean() {
      clean(SHA256_W);
    }
    destroy() {
      this.destroyed = true;
      this.set(0, 0, 0, 0, 0, 0, 0, 0);
      clean(this.buffer);
    }
  }
  class _SHA256 extends SHA2_32B {
    constructor() {
      super(32, SHA256_IV);
    }
  }
  function createHasher(hashCons) {
    const hashC = (msg, opts) => hashCons(opts).update(msg).digest();
    const tmp = hashCons(undefined);
    hashC.outputLen = tmp.outputLen;
    hashC.blockLen = tmp.blockLen;
    hashC.create = (opts) => hashCons(opts);
    return Object.freeze(hashC);
  }
  const sha256 = createHasher(() => new _SHA256());

  // the test
  const kernelRuns = globalThis.kernelRuns;
  const applies = globalThis.KERNEL_APPLIES === true;
  const unexpected = [];
  const out = [];
  function hex(bytes) {
    let s = '';
    for (let i = 0; i < bytes.length; i++) s += bytes[i].toString(16).padStart(2, '0');
    return s;
  }
  function ascii(s) {
    return Uint8Array.from(s, (c) => c.charCodeAt(0));
  }
  function check(got, want) {
    if (got !== want) throw new Error(`${got}, expected ${want}`);
    return got;
  }
  // records what f() gives, and whether the kernel ran in it as expected: 'kernel' is whether it
  // runs when it can
  function rec(what, kernel, f) {
    const before = kernelRuns ? kernelRuns() : 0;
    try {
      out.push(what + ':' + f());
    } catch (e) {
      out.push(what + ':' + e.name + ':' + e.message);
    }
    if (kernelRuns && kernelRuns() > before !== (applies && kernel)) unexpected.push(what);
  }
  function state(h) {
    return h.get().map((v) => v >>> 0).join(',');
  }
  function schedule() {
    return Array.from(SHA256_W, (w) => w.toString(16)).join(',');
  }
  const block = new Uint8Array(64).map((_, i) => i * 7 + 1);
  // the library's process() and helpers compiled again, with other bindings or code, by indirect
  // eval: with the switches as they are when it runs
  const PROCESS = SHA2_32B.prototype.process.toString();
  const HELPERS = [rotr, Chi, Maj].join('\n');
  function variant(o = {}) {
    const source = `(function () {
      'use strict';
      const env = {};
      ${o.helpers ?? HELPERS}
      ${o.pre ?? ''}
      const SHA256_K = ${o.k ?? `Uint32Array.from([${SHA256_K.join(',')}])`};
      const SHA256_W = ${o.w ?? 'new Uint32Array(64)'};
      class Hash {
        A = 0; B = 0; C = 0; D = 0; E = 0; F = 0; G = 0; H = 0;
        constructor() { this.set(${SHA256_IV.join(',')}); }
        get() { const { A, B, C, D, E, F, G, H } = this; return [A, B, C, D, E, F, G, H]; }
        set(A, B, C, D, E, F, G, H) {
          this.A = A | 0; this.B = B | 0; this.C = C | 0; this.D = D | 0;
          this.E = E | 0; this.F = F | 0; this.G = G | 0; this.H = H | 0;
        }
        ${o.process ?? PROCESS}
      }
      ${o.post ?? ''}
      return { Hash, W: () => Array.from({ length: 64 }, (_, i) => String(SHA256_W[i])).join(','), env };
    })()`;
    return (0, eval)(source);
  }
  // assigned somewhere, the helpers are not inlined (Q85): process() then calls them
  const NOT_INLINED = 'if (env.never) rotr = Chi = Maj = null;';
  function replaceOnce(text, from, to) {
    if (text.split(from).length !== 2) throw new Error('not once: ' + from);
    return text.replace(from, to);
  }
  // runs process() of a variant on the block, and gives the state and W
  function runVariant(o, view = createView(block), offset = 0) {
    const lib = variant(o);
    const h = new lib.Hash();
    h.process(view, offset);
    return state(h) + ' W ' + lib.W();
  }

  // getUint32 is created when it is first read; until then the bytecode runs
  void DataView.prototype.getUint32;
  // for a host's own tests: the library, without running the cases
  if (globalThis.NK_LIBRARY_ONLY === true) {
    globalThis.NK = { Sha256: _SHA256, createView, state, block, variant };
    return 'library';
  }

  // Helpers that are not inlined, whose calls run user code: the bytecode runs. The first case
  // is the first call of the runtime that a kernel could take, where the kernel used to compare
  // itself with the bytecode: Maj frees the buffer of SHA256_W in the middle of that bytecode.
  const majOnCall = (n, what) => replaceOnce(HELPERS, 'function Maj(a, b, c) {',
    `function Maj(a, b, c) {\n if (++env.n === ${n}) ${what};`);
  rec('not inlined, Maj frees a large SHA256_W', false, () => runVariant({
    pre: 'const wbuf = new ArrayBuffer(1 << 20); env.wbuf = wbuf; env.n = 0;',
    w: 'new Uint32Array(wbuf)',
    helpers: majOnCall(64, 'env.wbuf.transfer()'),
    post: NOT_INLINED,
  }));
  rec('not inlined, Maj grows the buffer of SHA256_W', false, () => runVariant({
    pre: 'const rab = new ArrayBuffer(256, { maxByteLength: 1 << 20 }); env.rab = rab; env.n = 0;',
    w: 'new Uint32Array(rab)',
    helpers: majOnCall(64, 'env.rab.resize(1 << 20)'),
    post: NOT_INLINED,
  }));
  rec('not inlined, helpers replaced', false, () => {
    const lib = variant({
      post: NOT_INLINED + ' env.setRotr = (f) => { rotr = f; }; env.setMaj = (f) => { Maj = f; };',
    });
    const v = createView(block);
    const h0 = new lib.Hash();
    h0.process(v, 0);
    let calls = 0;
    lib.env.setRotr((w, s) => { calls++; return (w << (32 - s)) | (w >>> s); });
    const h1 = new lib.Hash();
    h1.process(v, 0);
    lib.env.setRotr((w, s) => ((w >>> s) | (w << (32 - s))) ^ 1);
    const h2 = new lib.Hash();
    h2.process(v, 0);
    const w2 = lib.W();
    lib.env.setMaj(() => { throw new Error('from Maj'); });
    let thrown = 'nothing';
    try {
      new lib.Hash().process(v, 0);
    } catch (e) {
      thrown = e.message;
    }
    return [state(h0), state(h1), calls, state(h2), w2, thrown].join(' ');
  });
  rec('not inlined', false, () => runVariant({ post: NOT_INLINED }));

  rec('empty', true, () => check(hex(sha256(ascii(''))),
    'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'));
  rec('abc', true, () => check(hex(sha256(ascii('abc'))),
    'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad'));
  rec('two blocks', true, () => check(hex(sha256(ascii('abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq'))),
    '248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1'));
  rec('a million a', true, () => check(hex(sha256(new Uint8Array(1000000).fill(97))),
    'cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0'));
  for (let n = 0; n < 300; n += 7)
    rec('len' + n, true, () => hex(sha256(new Uint8Array(n).map((_, i) => (i * 31 + n) & 255))));

  rec('state and W', true, () => {
    const h = new _SHA256();
    h.process(createView(block), 0);
    return state(h) + ' W ' + schedule();
  });
  rec('state and W, offset 4 into a longer view', true, () => {
    const h = new _SHA256();
    const bytes = new Uint8Array(80).map((_, i) => i * 13 + 5);
    h.process(createView(bytes), 4);
    return state(h) + ' W ' + schedule();
  });

  // inputs the kernel does not take, where the bytecode runs
  rec('accessor', false, () => {
    const h = new _SHA256();
    Object.defineProperty(h, 'A', { value: h.A, writable: true, enumerable: true, configurable: false });
    Object.defineProperty(h, 'H', { get() { return 0x5be0cd19; }, set(v) {}, configurable: true });
    h.process(createView(block), 0);
    return state(h);
  });
  rec('double field', false, () => {
    const h = new _SHA256();
    h.A = 1.5;
    h.process(createView(block), 0);
    return state(h);
  });
  rec('proxy', false, () => {
    const h = new _SHA256();
    h.process.call(new Proxy(h, {}), createView(block), 0);
    return state(h);
  });
  rec('fake view', false, () => {
    const h = new _SHA256();
    h.process({ getUint32: (o, le) => o * 3 + (le ? 1 : 0) }, 4);
    return state(h);
  });
  rec('own getUint32', false, () => {
    const h = new _SHA256();
    const v = createView(block);
    let calls = 0;
    v.getUint32 = function (o, le) { calls++; return DataView.prototype.getUint32.call(this, o, le); };
    h.process(v, 0);
    return state(h) + ' calls ' + calls;
  });
  rec('patched getUint32', false, () => {
    const h = new _SHA256();
    const orig = DataView.prototype.getUint32;
    let calls = 0;
    DataView.prototype.getUint32 = function (o, le) { calls++; return orig.call(this, o, le); };
    try {
      h.process(createView(block), 0);
    } finally {
      DataView.prototype.getUint32 = orig;
    }
    return state(h) + ' calls ' + calls;
  });
  for (const name of ['setUint32', 'getInt32', 'getUint16']) {
    rec('getUint32 is ' + name, false, () => {
      const h = new _SHA256();
      const bytes = block.slice();
      const v = createView(bytes);
      v.getUint32 = DataView.prototype[name];
      h.process(v, 0);
      return state(h) + ' W ' + schedule() + ' block ' + hex(bytes);
    });
  }
  rec('out of range', false, () => {
    const h = new _SHA256();
    h.process(createView(block), 8);
    return state(h);
  });
  rec('string offset', false, () => {
    const h = new _SHA256();
    h.process(createView(block), '0');
    return state(h);
  });
  rec('detached', false, () => {
    const h = new _SHA256();
    const b = new ArrayBuffer(64);
    const v = new DataView(b);
    b.transfer();
    h.process(v, 0);
    return state(h);
  });
  rec('set throws', true, () => {
    class Thrower extends _SHA256 {
      set() {
        throw new Error('from set');
      }
    }
    new Thrower().process(createView(block), 0);
    return 'no exception';
  });
  rec('set of the receiver', true, () => {
    const h = new _SHA256();
    const seen = [];
    h.set = (...args) => seen.push(args.join(','));
    h.process(createView(block), 0);
    return seen.join(';') + ' ' + state(h);
  });

  // set() is called by the bytecode's own call: the same position of process() in a stack or an
  // error, and the same native stack, as on a receiver the kernel does not take (a double A)
  const position = (stack) => /process\W+(\S*?:\d+:\d+)/.exec(stack)?.[1];
  const sameAsBytecode = (f) => {
    const a = f(new _SHA256());
    const b = new _SHA256();
    b.A = 0.5;
    const c = f(b);
    return a !== undefined && a === c ? 'same' : a + ' / ' + c;
  };
  rec('position seen from set()', true, () => sameAsBytecode((h) => {
    let where;
    h.set = function (...args) {
      where = position(new Error().stack);
      SHA2_32B.prototype.set.apply(this, args);
    };
    h.process(createView(block), 0);
    return where;
  }));
  rec('position of an error in a native set()', true, () => sameAsBytecode((h) => {
    h.set = Map.prototype.set;
    try {
      h.process(createView(block), 0);
    } catch (e) {
      return e.name + ' ' + position(e.stack);
    }
  }));
  if (kernelRuns) {
    rec('stack left to set()', true, () => {
      const h = new _SHA256();
      let depth = 0;
      h.set = function (...args) {
        const down = () => {
          depth++;
          down();
        };
        try {
          down();
        } catch (e) {
          // the stack overflow
        }
        SHA2_32B.prototype.set.apply(this, args);
      };
      h.process(createView(block), 0);
      return depth + ' ' + state(h);
    });
  }
  // a call of process() at each stack limit, up to past where the kernel runs
  if (typeof globalThis.withStackLimit === 'function') {
    rec('near the stack limit', true, () => {
      const view = createView(block);
      const rows = [];
      let end = 1 << 20;
      for (let n = 16; n < end; n += 16) {
        clean(SHA256_W);
        const h = new _SHA256();
        let r;
        try {
          globalThis.withStackLimit(n, () => h.process(view, 0));
          r = 'ok ' + state(h);
          if (end === 1 << 20) end = n + 40960;
        } catch (e) {
          r = e.name + ': ' + e.message;
        }
        r += ' W ' + schedule();
        if (rows.length && rows[rows.length - 1][1] === r) rows[rows.length - 1][2] = n;
        else rows.push([n, r, n]);
      }
      return rows.map(([a, r, b]) => a + '..' + b + ': ' + r).join('; ');
    });
  }

  // SHA256_W, SHA256_K and the block that share bytes, where the bytecode reads what it wrote
  const K_SOURCE = `Uint32Array.from([${SHA256_K.join(',')}])`;
  rec('W is K', false, () => runVariant({ w: 'SHA256_K' }));
  rec('W overlaps K', false, () => runVariant({
    pre: 'const kw = new Uint32Array(80);',
    k: `(kw.set(${K_SOURCE}, 16), new Uint32Array(kw.buffer, 64, 64))`,
    w: 'new Uint32Array(kw.buffer, 0, 64)',
  }));
  // the block at 'offset' of a buffer shared with W ('w') or K ('k'), which holds 'block' there
  // unless 'keep'
  function sharedBlock(what, w, k, offset, keep) {
    rec(what, false, () => {
      const lib = variant({ pre: 'const shared = new ArrayBuffer(1024); env.shared = shared;', w, k });
      if (!keep) new Uint8Array(lib.env.shared, offset, 64).set(block);
      const h = new lib.Hash();
      h.process(new DataView(lib.env.shared), offset);
      return state(h) + ' W ' + lib.W();
    });
  }
  sharedBlock('W over the block', 'new Uint32Array(shared, 4, 64)', undefined, 0);
  sharedBlock('the block in W', 'new Uint32Array(shared, 0, 64)', undefined, 128);
  sharedBlock('the block at the end of W', 'new Uint32Array(shared, 0, 64)', undefined, 255);
  sharedBlock('the block in K', undefined,
    `(new Uint32Array(shared, 512, 64).set(${K_SOURCE}), new Uint32Array(shared, 512, 64))`, 700, true);

  // the kernel has the constants of SHA-256: with others in SHA256_K the bytecode runs
  rec('another constant in K', false, () => {
    const k = Array.from(SHA256_K);
    k[5] ^= 1;
    return runVariant({ k: `Uint32Array.from([${k.join(',')}])` });
  });
  // such a function does not get as far as the kernel's check of itself, which would turn the
  // kernel off for the library too
  rec('the library after it', true, () => hex(sha256(ascii('abc'))));

  // the same numbers of variables and closure variables, other code
  rec('other code', false, () => runVariant({
    process: replaceOnce(PROCESS, 'rotr(E, 6)', 'rotr(E, 7)'),
  }));

  // a debugger that starts after the code was compiled (hosts with breakpoints and frame hooks)
  if (typeof globalThis.setBreakpoint === 'function') {
    const process = SHA2_32B.prototype.process;
    const one = () => {
      const h = new _SHA256();
      h.process(createView(block), 0);
      return state(h);
    };
    rec('breakpoint at the start', false, () => {
      globalThis.setBreakpoint(process, 0);
      try {
        return one();
      } finally {
        globalThis.clearBreakpoint(process, 0);
      }
    });
    rec('breakpoint cleared', true, one);
    rec('frame hooks', false, () => {
      globalThis.frameHooks(true);
      try {
        return one();
      } finally {
        globalThis.frameHooks(false);
      }
    });
    rec('frame hooks removed', true, one);
  }
  return unexpected.join(',') + '|' + out.join('\n');
})()
