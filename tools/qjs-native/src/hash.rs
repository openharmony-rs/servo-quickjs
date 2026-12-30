//! The fingerprint and the SHA-256 by which the engine finds the native code of a function:
//! what `js_native_hash_function()` of `quickjs-native.h` computes from the bytecode, here
//! from what the profile says of it, which is what the code is made from. The two have to be
//! the same definition: a function whose values differ from the profile's gets no code, and
//! `just test-native` fails when a function that got code does not find it in the engine.

use crate::model::{Atom, Const, Func, OpTable};

/// The `JSValue` tags of the constants the engine hashes (`JS_TAG_x`), which the generated
/// code checks (`main.rs`).
pub const TAG_INT: i32 = 0;
pub const TAG_FLOAT64: i32 = 8;
pub const TAG_STRING: i32 = -5;
pub const TAG_FUNCTION_BYTECODE: i32 = -2;
/// `JS_ATOM_TYPE_STRING`, also checked.
pub const ATOM_TYPE_STRING: i64 = 1;

/// The values `js_native_hash()` is called with, in order.
pub fn function_words(t: &OpTable, f: &Func) -> Result<Vec<u64>, String> {
    let mut w = Vec::new();
    w.push(f.bytecode.len() as u64);
    w.push(
        f.arg_count as u64
            | (f.var_count as u64) << 16
            | (f.stack_size as u64) << 32
            | (f.var_ref_count as u64) << 48,
    );
    w.push(
        f.closure_vars.len() as u64
            | (f.cpool.len() as u64) << 16
            | (f.js_mode as u64) << 40
            | (f.func_kind as u64) << 48
            | (f.flags[0] as u64) << 52
            | (f.flags[1] as u64) << 53
            | (f.flags[2] as u64) << 54
            | (f.flags[3] as u64) << 55,
    );
    for v in &f.vardefs {
        w.push(
            v.captured as u64
                | (v.lexical as u64) << 1
                | (v.is_const as u64) << 2
                | (v.kind as u64) << 3
                | (v.ref_idx as u64) << 8,
        );
    }
    for c in &f.closure_vars {
        w.push(
            c.ty as u64
                | (c.lexical as u64) << 3
                | (c.is_const as u64) << 4
                | (c.kind as u64) << 5
                | (c.idx as u64) << 9,
        );
    }
    let b = &f.bytecode;
    let mut pos = 0;
    while pos < b.len() {
        let op = b[pos] as usize;
        let oi = t
            .ops
            .get(op)
            .ok_or_else(|| format!("bad opcode {op} at {pos}"))?;
        if oi.size == 0 || pos + oi.size > b.len() {
            return Err(format!("truncated instruction at {pos}"));
        }
        w.push(t.norm(op) as u64);
        let first = if oi.fmt.starts_with("atom") {
            let a = f
                .atoms
                .get(&pos)
                .ok_or_else(|| format!("no atom at {pos}"))?;
            atom_words(&mut w, a);
            5
        } else {
            1
        };
        if oi.size < first {
            return Err(format!(
                "opcode {} of size {} and format {}",
                oi.name, oi.size, oi.fmt
            ));
        }
        for &x in &b[pos + first..pos + oi.size] {
            w.push(x as u64);
        }
        pos += oi.size;
    }
    for c in &f.cpool {
        match c {
            Const::Int(v) => {
                w.push(TAG_INT as u32 as u64);
                w.push(*v as u32 as u64);
            }
            Const::Float(v) => {
                w.push(TAG_FLOAT64 as u32 as u64);
                w.push(v.to_bits());
            }
            Const::Str { wide, chars } => {
                w.push(TAG_STRING as u32 as u64);
                string_words(&mut w, *wide, chars);
            }
            Const::Func { len, args } => {
                w.push(TAG_FUNCTION_BYTECODE as u32 as u64);
                w.push(*len as u64 | (*args as u64) << 32);
            }
            Const::Other(tag) => w.push(*tag as u32 as u64),
        }
    }
    Ok(w)
}

fn string_words(w: &mut Vec<u64>, wide: bool, chars: &[u16]) {
    w.push(chars.len() as u64 | (wide as u64) << 32);
    w.extend(chars.iter().map(|&c| c as u64));
}

fn atom_words(w: &mut Vec<u64>, a: &Atom) {
    match a {
        Atom::Int(v) => {
            w.push(0x100);
            w.push(*v as u64);
        }
        Atom::Free => w.push(0x101),
        Atom::Str { ty, wide, chars } => {
            w.push(*ty as u64);
            string_words(w, *wide, chars);
        }
    }
}

/// `js_native_fingerprint()`
pub fn fingerprint(words: &[u64]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &v in words {
        h ^= v;
        h = h.wrapping_mul(0x100000001b3);
        h ^= h >> 29;
    }
    if h == 0 {
        1
    } else {
        h
    }
}

/// `js_native_sha()`: the first 16 bytes of the SHA-256 of the words, each as 8 bytes, least
/// significant first.
pub fn sha16(words: &[u64]) -> [u8; 16] {
    let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
    let d = sha256(&bytes);
    let mut out = [0; 16];
    out.copy_from_slice(&d[..16]);
    out
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut st: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[4 * i],
                block[4 * i + 1],
                block[4 * i + 2],
                block[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = st;
        for i in 0..64 {
            let t1 = h
                .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let t2 = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22))
                .wrapping_add((a & b) ^ (a & c) ^ (b & c));
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (s, v) in st.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }
    let mut out = [0; 32];
    for (i, s) in st.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&s.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn sha256_of_known_messages() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // two blocks of padding
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            hex(&sha256(b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu")),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );
    }

    #[test]
    fn sha16_hashes_words_least_significant_byte_first() {
        let bytes: Vec<u8> = [1u64, 0x0102030405060708]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(sha16(&[1, 0x0102030405060708])[..], sha256(&bytes)[..16]);
    }

    #[test]
    fn an_atom_opcode_too_short_for_its_atom_is_an_error() {
        let mut p = crate::model::tests::profile(vec![]);
        p.tables[0].ops[0].size = 2;
        p.tables[0].ops[0].fmt = "atom_new".into();
        let mut f = crate::model::tests::func(0, 0, vec![0, 0], 1);
        f.atoms.insert(0, crate::model::Atom::Free);
        assert!(function_words(&p.tables[0], &f)
            .unwrap_err()
            .contains("size 2"));
    }
}
