//! Byte-stability pin for render versions 3, 4 and 5 under Auto Color.
//!
//! Render version 6 changes how new Auto Color edits estimate the white. It
//! must not move a single byte of any older record. This test renders fixed
//! synthetic buffers and the test1 fixture through the v3, v4 and v5 Auto Color
//! paths (the kernel's `auto_color_sampled`, and fixed stored gains) and pins
//! the SHA-256 of every output. A change here means a saved edit changed.
//! Never re-bless an expected hash: add a render version instead.
//!
//! No `/Users` path, no environment variable.

// Per-channel indexing and 4-byte pixel chunking are the clearest form here.
#![allow(clippy::chunks_exact_to_as_chunks, clippy::needless_range_loop)]

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_edit::{
    auto_color_sampled, migrate_final_crop, promote_v1_to_final_crop, render, EditStack,
    FloatStack, NeutralBalance, Op, RenderVersion, Rendered, StackRecord,
};
use picasa_parity::{load_fixture, FIXTURE_H, FIXTURE_W, SOURCE_ID};

// ---------------------------------------------------------------------------
// SHA-256 (the lockfile has no sha2 and tests may not add a package).
// ---------------------------------------------------------------------------

#[rustfmt::skip]
const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, c) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA_K[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(v[i]);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

// ---------------------------------------------------------------------------
// Pixels, orientation, statistics.

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
}

/// A noisy tinted surface: `base` plus a per-channel tint plus uniform noise.
fn tinted(w: u32, h: u32, tint: [i32; 3], seed: u64) -> Vec<u8> {
    let mut rng = Lcg(seed);
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let base = 90 + ((x * 60) / w + (y * 40) / h) as i32;
            for t in tint {
                let n = (rng.next() % 17) as i32 - 8;
                v.push((base + t + n).clamp(0, 255) as u8);
            }
            v.push(255);
        }
    }
    v
}

/// Two populations: a warm surface and a cool one, so the white estimate has to
/// pick between cells.
fn two_surfaces(w: u32, h: u32, seed: u64) -> Vec<u8> {
    let mut v = tinted(w, h, [20, 0, -14], seed);
    let cool = tinted(w, h, [4, 0, -3], seed ^ 0xABCD);
    for (i, px) in v.chunks_exact_mut(4).enumerate() {
        if (i as u32 % w) >= w / 3 {
            px.copy_from_slice(&cool[i * 4..i * 4 + 4]);
        }
    }
    v
}

fn round4(g: f32) -> f32 {
    (g * 1e4).round() / 1e4
}

fn render_gains(
    version: RenderVersion,
    gains: Option<NeutralBalance>,
    w: u32,
    h: u32,
    rgba: &[u8],
) -> Vec<u8> {
    let ops: Vec<Op> = gains.map(Op::NeutralBalance).into_iter().collect();
    let record = match version {
        RenderVersion::V3 => {
            let v2 = StackRecord::V2(FloatStack::from_ops(ops).unwrap());
            migrate_final_crop(&v2, w, h).unwrap()
        }
        RenderVersion::V4 => StackRecord::V1(EditStack::from_ops(ops).unwrap().with_parity(true)),
        RenderVersion::V5 => {
            let s = EditStack::from_ops(ops).unwrap().with_parity(true);
            promote_v1_to_final_crop(&s, w, h).unwrap()
        }
        v => panic!("not a pinned version: {v:?}"),
    };
    assert_eq!(record.render_version(), version);
    match render(&record, w, h, rgba, SOURCE_ID).unwrap() {
        Rendered::Byte { rgba, .. } => rgba,
        Rendered::Float(img) => img.to_srgb8(),
    }
}

/// `(label, sha256)` of every pinned output, in a fixed order.
fn pins() -> Vec<(String, String)> {
    let (tw, th) = (FIXTURE_W, FIXTURE_H);
    let inputs: Vec<(&str, u32, u32, Vec<u8>)> = vec![
        ("test1", tw, th, load_fixture()),
        ("warm", 160, 120, tinted(160, 120, [10, 0, -12], 1)),
        ("cool", 160, 120, tinted(160, 120, [-8, 0, 11], 2)),
        ("two", 192, 96, two_surfaces(192, 96, 3)),
        ("grey", 64, 64, tinted(64, 64, [0, 0, 0], 4)),
    ];
    let fixed = NeutralBalance {
        l: round4(1.0612),
        m: round4(0.9917),
        s: round4(0.9338),
    };
    let mut out = Vec::new();
    for (name, w, h, rgba) in &inputs {
        for version in [RenderVersion::V3, RenderVersion::V4, RenderVersion::V5] {
            let parity = version != RenderVersion::V3;
            let raw = auto_color_sampled(rgba, parity, 1.0).map(|b| NeutralBalance {
                l: round4(b.l),
                m: round4(b.m),
                s: round4(b.s),
            });
            let o = render_gains(version, raw, *w, *h, rgba);
            out.push((format!("{name} v{} auto", version.as_u32()), sha256_hex(&o)));
            let o = render_gains(version, Some(fixed), *w, *h, rgba);
            out.push((
                format!("{name} v{} fixed", version.as_u32()),
                sha256_hex(&o),
            ));
        }
    }
    out
}

const PINNED: &[(&str, &str)] = &[
    (
        "test1 v3 auto",
        "f0b3546bc8e7c390309335d9b54c747c81295d07617099e42d63cbd1c652c2a4",
    ),
    (
        "test1 v3 fixed",
        "97ade1efd579844b680e7a175203ea31bebb4951616d07b7ff84b907f1ec176d",
    ),
    (
        "test1 v4 auto",
        "f0b3546bc8e7c390309335d9b54c747c81295d07617099e42d63cbd1c652c2a4",
    ),
    (
        "test1 v4 fixed",
        "1586bf87fed7150334ae5af0db3ec167d351715710f0fe8d8e6a9c9d6f296cc3",
    ),
    (
        "test1 v5 auto",
        "f0b3546bc8e7c390309335d9b54c747c81295d07617099e42d63cbd1c652c2a4",
    ),
    (
        "test1 v5 fixed",
        "1586bf87fed7150334ae5af0db3ec167d351715710f0fe8d8e6a9c9d6f296cc3",
    ),
    (
        "warm v3 auto",
        "87892f63fd591d64de33ca9a9913148aa912a9ab3555786b94b719015988a344",
    ),
    (
        "warm v3 fixed",
        "fab40e89afebfb0f9803b97dfde65ba4f7d5f9e9ddb43bf5bc8821189f81f1fe",
    ),
    (
        "warm v4 auto",
        "f40235a77056ab15bcf79e2c76f283d27004eeb7ce6666edece996012dbdf3d2",
    ),
    (
        "warm v4 fixed",
        "6272973fe847a65a62c5e243c07beb9adf7a763f4de8c68692d10dcd26ee4a30",
    ),
    (
        "warm v5 auto",
        "f40235a77056ab15bcf79e2c76f283d27004eeb7ce6666edece996012dbdf3d2",
    ),
    (
        "warm v5 fixed",
        "6272973fe847a65a62c5e243c07beb9adf7a763f4de8c68692d10dcd26ee4a30",
    ),
    (
        "cool v3 auto",
        "24294e1495c39e00b26c9941fc82a489da9f39a0dd49dc58c356f1b06268b25a",
    ),
    (
        "cool v3 fixed",
        "dfb53fe449c02086d58f0ecacf085fefbc55ceb0c2cdf25d0c932a416e061932",
    ),
    (
        "cool v4 auto",
        "5896c2a75d95fe167f95f4a940cbaa819ccda8859056d9422771977d5120933c",
    ),
    (
        "cool v4 fixed",
        "fa8e51de449e984f5fa10118a1cc1526f4c3dd7c3dbe5b55516931517651874f",
    ),
    (
        "cool v5 auto",
        "5896c2a75d95fe167f95f4a940cbaa819ccda8859056d9422771977d5120933c",
    ),
    (
        "cool v5 fixed",
        "fa8e51de449e984f5fa10118a1cc1526f4c3dd7c3dbe5b55516931517651874f",
    ),
    (
        "two v3 auto",
        "206a8cccb893ae9fd26c84329f00465e0fca3aacd7ad537aab59e491a2ad3c52",
    ),
    (
        "two v3 fixed",
        "99e4b7fc7c4bc0b14b1255b642c6a8592735d0a9c2386f860858de377117ac3f",
    ),
    (
        "two v4 auto",
        "6c8f01457e62c21ff04dd9c9c8bdfe9dcde71c20b341b6314cf920db08c0e92a",
    ),
    (
        "two v4 fixed",
        "d2da29899a683380c4fda95b526aebdd6f09cf60973003b7e17b31cdf02e4b06",
    ),
    (
        "two v5 auto",
        "6c8f01457e62c21ff04dd9c9c8bdfe9dcde71c20b341b6314cf920db08c0e92a",
    ),
    (
        "two v5 fixed",
        "d2da29899a683380c4fda95b526aebdd6f09cf60973003b7e17b31cdf02e4b06",
    ),
    (
        "grey v3 auto",
        "4021d2f04313fcb1d9893c8e56fb12c5fc8244d46539133ffbcbb3f208e73514",
    ),
    (
        "grey v3 fixed",
        "7c62e42fd843d5805e73e2fd50b0003c94818e4ea2ecc0faa125dd762768097e",
    ),
    (
        "grey v4 auto",
        "4021d2f04313fcb1d9893c8e56fb12c5fc8244d46539133ffbcbb3f208e73514",
    ),
    (
        "grey v4 fixed",
        "41e915a52ce4ea67ae7de8be2299b68fc176cb5cd511c838f145085486908a5d",
    ),
    (
        "grey v5 auto",
        "4021d2f04313fcb1d9893c8e56fb12c5fc8244d46539133ffbcbb3f208e73514",
    ),
    (
        "grey v5 fixed",
        "41e915a52ce4ea67ae7de8be2299b68fc176cb5cd511c838f145085486908a5d",
    ),
];

#[test]
fn v3_v4_v5_auto_color_output_is_byte_stable() {
    let got = pins();
    if PINNED.is_empty() {
        for (k, v) in &got {
            println!("    (\"{k}\", \"{v}\"),");
        }
        panic!("no pins recorded");
    }
    assert_eq!(got.len(), PINNED.len());
    for ((k, v), (pk, pv)) in got.iter().zip(PINNED) {
        assert_eq!(k, pk);
        assert_eq!(v, pv, "{k}: render output changed");
    }
}
