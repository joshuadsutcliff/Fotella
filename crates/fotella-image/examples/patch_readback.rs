//! Read a lightbox screenshot back: list every colour covering at least
//! `min` pixels (default 4000), largest first. The spike's patches are 160
//! pixels square, so each shows as one dominant colour whose value is what
//! the app handed the compositor.
//!
//! `cargo run -p fotella-image --example patch_readback -- shot.png [min]`

use std::collections::HashMap;

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: patch_readback <png> [min]");
    let min: usize = std::env::args()
        .nth(2)
        .map_or(4000, |m| m.parse().expect("min"));
    let img = image::open(&path).expect("open").to_rgba8();
    let mut counts: HashMap<[u8; 4], usize> = HashMap::new();
    for p in img.pixels() {
        *counts.entry(p.0).or_default() += 1;
    }
    let mut big: Vec<_> = counts.into_iter().filter(|&(_, n)| n >= min).collect();
    big.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    println!("{path}: {}x{}", img.width(), img.height());
    for (c, n) in big {
        println!("{n:>8} px  rgba {c:?}");
    }
}
