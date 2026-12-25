// Kernels that model the hot loops of generated-UI pages: decoding, mesh building, tokenising, tree building.
// Each entry: { name, setup() -> state, run(state) -> checksum }.
var KERNELS = [];

// 1. PNG row unfilter (filter types 1..4) over a Uint8Array, 4 bytes per pixel.
KERNELS.push({
    name: "png_unfilter",
    setup: function () {
        var w = 512, h = 384, bpp = 4, stride = w * bpp;
        var src = new Uint8Array((stride + 1) * h);
        var x = 12345;
        for (var i = 0; i < src.length; i++) {
            x = (x * 1103515245 + 12345) & 0x7fffffff;
            src[i] = x >>> 16;
        }
        for (var y = 0; y < h; y++) src[y * (stride + 1)] = 1 + (y & 3);
        return { w: w, h: h, bpp: bpp, src: src, out: new Uint8Array(stride * h) };
    },
    run: function (s) {
        var bpp = s.bpp, stride = s.w * bpp, src = s.src, out = s.out, h = s.h;
        var sp = 0, dp = 0;
        for (var y = 0; y < h; y++) {
            var ft = src[sp++];
            var up = dp - stride;
            var i, a, b, c, p, pa, pb, pc;
            if (ft === 1) {
                for (i = 0; i < bpp; i++) out[dp + i] = src[sp + i];
                for (; i < stride; i++) out[dp + i] = (src[sp + i] + out[dp + i - bpp]) & 255;
            } else if (ft === 2) {
                for (i = 0; i < stride; i++) out[dp + i] = (src[sp + i] + (y ? out[up + i] : 0)) & 255;
            } else if (ft === 3) {
                for (i = 0; i < stride; i++) {
                    a = i >= bpp ? out[dp + i - bpp] : 0;
                    b = y ? out[up + i] : 0;
                    out[dp + i] = (src[sp + i] + ((a + b) >> 1)) & 255;
                }
            } else {
                for (i = 0; i < stride; i++) {
                    a = i >= bpp ? out[dp + i - bpp] : 0;
                    b = y ? out[up + i] : 0;
                    c = i >= bpp && y ? out[up + i - bpp] : 0;
                    p = a + b - c;
                    pa = p > a ? p - a : a - p;
                    pb = p > b ? p - b : b - p;
                    pc = p > c ? p - c : c - p;
                    out[dp + i] = (src[sp + i] + (pa <= pb && pa <= pc ? a : pb <= pc ? b : c)) & 255;
                }
            }
            sp += stride;
            dp += stride;
        }
        var sum = 0;
        for (var k = 0; k < out.length; k += 97) sum = (sum + out[k] * (k & 15)) | 0;
        return sum;
    }
});

// 2. Binary string to bytes: the charCodeAt copy loop.
KERNELS.push({
    name: "str_to_bytes",
    setup: function () {
        var parts = [], x = 7;
        for (var i = 0; i < 4096; i++) {
            x = (x * 1103515245 + 12345) & 0x7fffffff;
            parts.push(String.fromCharCode((x >>> 16) & 255));
        }
        var chunk = parts.join(""), s = "";
        for (var j = 0; j < 256; j++) s += chunk;
        return { s: s.slice(0), out: new Uint8Array(s.length) };
    },
    run: function (st) {
        var s = st.s, out = st.out, n = s.length;
        for (var i = 0; i < n; i++) out[i] = s.charCodeAt(i);
        return out[1] + out[n >> 1] + out[n - 1] + n;
    }
});

// 3. base64 decode with a lookup table.
KERNELS.push({
    name: "base64_decode",
    setup: function () {
        var abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        var lut = new Uint8Array(256);
        for (var i = 0; i < 64; i++) lut[abc.charCodeAt(i)] = i;
        var parts = [], x = 99;
        for (var j = 0; j < 8192; j++) {
            x = (x * 1103515245 + 12345) & 0x7fffffff;
            parts.push(abc[(x >>> 16) & 63]);
        }
        var chunk = parts.join(""), s = "";
        for (var k = 0; k < 64; k++) s += chunk;
        return { s: s.slice(0), lut: lut, out: new Uint8Array(s.length / 4 * 3) };
    },
    run: function (st) {
        var s = st.s, lut = st.lut, out = st.out, n = s.length, o = 0;
        for (var i = 0; i < n; i += 4) {
            var v = (lut[s.charCodeAt(i)] << 18) | (lut[s.charCodeAt(i + 1)] << 12) |
                (lut[s.charCodeAt(i + 2)] << 6) | lut[s.charCodeAt(i + 3)];
            out[o++] = v >> 16;
            out[o++] = (v >> 8) & 255;
            out[o++] = v & 255;
        }
        return out[0] + out[o >> 1] + out[o - 1] + o;
    }
});

// 4. Triangle partition: bucket triangles of an indexed mesh by centroid cell, counting sort.
KERNELS.push({
    name: "mesh_partition",
    setup: function () {
        var nv = 60000, nt = 120000, x = 4242;
        var pos = new Float32Array(nv * 3), idx = new Uint32Array(nt * 3);
        for (var i = 0; i < pos.length; i++) {
            x = (x * 1103515245 + 12345) & 0x7fffffff;
            pos[i] = (x >>> 8) / 8388608 * 2 - 1;
        }
        for (var j = 0; j < idx.length; j++) {
            x = (x * 1103515245 + 12345) & 0x7fffffff;
            idx[j] = (x >>> 8) % nv;
        }
        return { pos: pos, idx: idx, nt: nt, grid: 16,
                 cell: new Uint32Array(nt), count: new Uint32Array(16 * 16 * 16 + 1),
                 out: new Uint32Array(nt * 3) };
    },
    run: function (s) {
        var pos = s.pos, idx = s.idx, nt = s.nt, g = s.grid, cell = s.cell, count = s.count, out = s.out;
        var ncell = g * g * g, t, c;
        for (c = 0; c <= ncell; c++) count[c] = 0;
        for (t = 0; t < nt; t++) {
            var a = idx[t * 3] * 3, b = idx[t * 3 + 1] * 3, d = idx[t * 3 + 2] * 3;
            var cx = (pos[a] + pos[b] + pos[d]) / 3;
            var cy = (pos[a + 1] + pos[b + 1] + pos[d + 1]) / 3;
            var cz = (pos[a + 2] + pos[b + 2] + pos[d + 2]) / 3;
            var ix = Math.min(g - 1, Math.floor((cx + 1) * 0.5 * g));
            var iy = Math.min(g - 1, Math.floor((cy + 1) * 0.5 * g));
            var iz = Math.min(g - 1, Math.floor((cz + 1) * 0.5 * g));
            c = (iz * g + iy) * g + ix;
            cell[t] = c;
            count[c + 1]++;
        }
        for (c = 0; c < ncell; c++) count[c + 1] += count[c];
        for (t = 0; t < nt; t++) {
            var o = count[cell[t]]++ * 3;
            out[o] = idx[t * 3];
            out[o + 1] = idx[t * 3 + 1];
            out[o + 2] = idx[t * 3 + 2];
        }
        return (out[0] + out[nt] + out[nt * 3 - 1] + count[ncell >> 1]) | 0;
    }
});

// 5. Int32 mixing over a typed array (hash-like: shifts, xor, adds).
KERNELS.push({
    name: "int_mix",
    setup: function () {
        var w = new Int32Array(16384);
        for (var i = 0; i < w.length; i++) w[i] = (i * 2654435761) | 0;
        return { w: w };
    },
    run: function (s) {
        var w = s.w, n = w.length, h = 0x811c9dc5 | 0;
        for (var r = 0; r < 24; r++) {
            for (var i = 0; i < n; i++) {
                var v = w[i];
                v ^= v << 13; v ^= v >>> 17; v ^= v << 5;
                h = (Math.imul(h ^ v, 16777619) + ((h >>> 7) | (h << 25))) | 0;
                w[i] = v + r;
            }
        }
        return h;
    }
});

// 6. Float64 n-body step on plain objects (property reads and writes of doubles).
KERNELS.push({
    name: "nbody_objects",
    setup: function () {
        var bodies = [];
        for (var i = 0; i < 24; i++) {
            bodies.push({ x: ((i * 37) % 19 - 9) * 1.125, y: ((i * 53) % 23 - 11) * 0.875, z: i * 0.5,
                          vx: 0, vy: 0, vz: 0, m: 1 + (i % 5) });
        }
        return { bodies: bodies };
    },
    run: function (s) {
        var bs = s.bodies, n = bs.length, dt = 0.01;
        for (var step = 0; step < 300; step++) {
            for (var i = 0; i < n; i++) {
                var bi = bs[i];
                for (var j = i + 1; j < n; j++) {
                    var bj = bs[j];
                    var dx = bi.x - bj.x, dy = bi.y - bj.y, dz = bi.z - bj.z;
                    var d2 = dx * dx + dy * dy + dz * dz + 0.01;
                    var mag = dt / (d2 * Math.sqrt(d2));
                    bi.vx -= dx * bj.m * mag; bi.vy -= dy * bj.m * mag; bi.vz -= dz * bj.m * mag;
                    bj.vx += dx * bi.m * mag; bj.vy += dy * bi.m * mag; bj.vz += dz * bi.m * mag;
                }
            }
            for (var k = 0; k < n; k++) {
                var b = bs[k];
                b.x += dt * b.vx; b.y += dt * b.vy; b.z += dt * b.vz;
            }
        }
        var e = 0;
        for (var q = 0; q < n; q++) e += bs[q].x + bs[q].y + bs[q].z;
        return Math.round(e * 1e6);
    }
});

// 7. Calls: small functions, closures and methods.
KERNELS.push({
    name: "calls",
    setup: function () {
        function Vec(x, y) { this.x = x; this.y = y; }
        Vec.prototype.add = function (o) { return new Vec(this.x + o.x, this.y + o.y); };
        Vec.prototype.dot = function (o) { return this.x * o.x + this.y * o.y; };
        function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
        function makeAdder(k) { return function (v) { return v + k; }; }
        return { Vec: Vec, fib: fib, add3: makeAdder(3) };
    },
    run: function (s) {
        var Vec = s.Vec, add3 = s.add3, acc = 0, v = new Vec(1, 2), d = new Vec(0.5, 0.25);
        acc += s.fib(24);
        for (var i = 0; i < 150000; i++) {
            v = v.add(d);
            acc = add3(acc) + (v.dot(d) > 1e9 ? 1 : 0);
        }
        return Math.round(acc + v.x);
    }
});

// 8. Tokenizer: charCodeAt scanning with a switch, substring and object creation (parser front end shape).
KERNELS.push({
    name: "tokenize",
    setup: function () {
        var line = "const value_1 = compute(alpha + 42.5, 'text', beta[3]) * (gamma - 7); // note\n";
        var src = "";
        for (var i = 0; i < 2500; i++) src += line;
        return { src: src.slice(0) };
    },
    run: function (s) {
        var src = s.src, n = src.length, i = 0, count = 0, idents = 0, numsum = 0, last = null;
        while (i < n) {
            var c = src.charCodeAt(i);
            if (c === 32 || c === 10 || c === 9) { i++; continue; }
            var start = i, type;
            if ((c >= 97 && c <= 122) || (c >= 65 && c <= 90) || c === 95) {
                i++;
                while (i < n) {
                    c = src.charCodeAt(i);
                    if ((c >= 97 && c <= 122) || (c >= 65 && c <= 90) || c === 95 || (c >= 48 && c <= 57)) i++;
                    else break;
                }
                type = 1; idents++;
            } else if (c >= 48 && c <= 57) {
                i++;
                while (i < n) {
                    c = src.charCodeAt(i);
                    if ((c >= 48 && c <= 57) || c === 46) i++; else break;
                }
                type = 2;
            } else if (c === 39) {
                i++;
                while (i < n && src.charCodeAt(i) !== 39) i++;
                i++; type = 3;
            } else if (c === 47 && src.charCodeAt(i + 1) === 47) {
                while (i < n && src.charCodeAt(i) !== 10) i++;
                type = 4;
            } else {
                i++; type = 5;
            }
            last = { type: type, start: start, end: i, value: type <= 2 ? src.slice(start, i) : null };
            if (type === 2) numsum += +last.value;
            count++;
        }
        return count * 31 + idents + Math.round(numsum) + last.end;
    }
});

// 9. String building: template-like concatenation, join, and a keyed object.
KERNELS.push({
    name: "string_build",
    setup: function () { return {}; },
    run: function () {
        var out = [], attrs = {}, total = 0;
        for (var i = 0; i < 20000; i++) {
            var tag = i % 3 === 0 ? "div" : i % 3 === 1 ? "span" : "p";
            var key = "k" + (i & 127);
            attrs[key] = (attrs[key] | 0) + 1;
            var s = "<" + tag + " id=\"n" + i + "\" class=\"c" + (i & 7) + "\">" + key + "</" + tag + ">";
            total += s.length;
            if ((i & 15) === 0) out.push(s);
        }
        var joined = out.join("\n");
        return total + joined.length + attrs.k5;
    }
});

// 10. Object graph walk: virtual-DOM-like tree creation and a recursive diff/visit.
KERNELS.push({
    name: "vnode_tree",
    setup: function () {
        function h(type, props, children) { return { type: type, props: props, children: children, key: null, el: null }; }
        function build(depth, seed) {
            if (depth === 0) return h("text", { value: "t" + seed }, null);
            var kids = [];
            for (var i = 0; i < 4; i++) kids.push(build(depth - 1, seed * 4 + i));
            return h(depth & 1 ? "div" : "section", { id: "n" + seed, cls: seed & 3, on: null }, kids);
        }
        function diff(a, b) {
            var n = 0;
            if (a.type !== b.type) return 1;
            var pa = a.props, pb = b.props;
            for (var k in pa) if (pa[k] !== pb[k]) n++;
            var ca = a.children, cb = b.children;
            if (ca && cb) {
                var len = ca.length < cb.length ? ca.length : cb.length;
                for (var i = 0; i < len; i++) n += diff(ca[i], cb[i]);
            }
            return n;
        }
        return { build: build, diff: diff };
    },
    run: function (s) {
        var a = s.build(6, 1), b = s.build(6, 2);
        return s.diff(a, b) + s.diff(a, a);
    }
});

// 11. Map/array workload: dependency-tracking shape (Map of Sets, array push/pop, closures).
KERNELS.push({
    name: "reactive_map",
    setup: function () { return {}; },
    run: function () {
        var deps = new Map(), queue = [], ran = 0;
        function track(key, fn) {
            var set = deps.get(key);
            if (!set) { set = new Set(); deps.set(key, set); }
            set.add(fn);
        }
        function trigger(key) {
            var set = deps.get(key);
            if (set) set.forEach(function (fn) { queue.push(fn); });
        }
        var effects = [];
        for (var i = 0; i < 200; i++) {
            (function (i) { effects.push(function () { ran += i & 7; }); })(i);
        }
        for (var k = 0; k < 400; k++) track("p" + (k % 50), effects[k % 200]);
        for (var r = 0; r < 300; r++) {
            trigger("p" + (r % 50));
            while (queue.length) queue.pop()();
        }
        return ran + deps.size;
    }
});

// 12. Float matrix multiply over Float64Array (4x4 chains, three.js-like math).
KERNELS.push({
    name: "mat4_mul",
    setup: function () {
        var a = new Float64Array(16), b = new Float64Array(16), o = new Float64Array(16);
        for (var i = 0; i < 16; i++) { a[i] = ((i * 7 + 3) % 17 - 8) / 8; b[i] = ((i * 5 + 1) % 13 - 6) / 8; }
        return { a: a, b: b, o: o };
    },
    run: function (s) {
        var a = s.a, b = s.b, o = s.o, acc = 0;
        for (var n = 0; n < 40000; n++) {
            for (var r = 0; r < 4; r++) {
                for (var c = 0; c < 4; c++) {
                    o[r * 4 + c] = a[r * 4] * b[c] + a[r * 4 + 1] * b[4 + c] +
                        a[r * 4 + 2] * b[8 + c] + a[r * 4 + 3] * b[12 + c];
                }
            }
            acc += o[n & 15];
            b[n & 15] = o[(n + 5) & 15] * 0.5;
        }
        return Math.round(acc * 1e3);
    }
});
