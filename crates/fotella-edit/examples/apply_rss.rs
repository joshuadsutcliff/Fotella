//! Day-1 measurement harness for WI-12 (step 23).
//!
//! Peak resident memory is read by the caller from kernel accounting
//! (`/usr/bin/time -l` on macOS, `/usr/bin/time -v` on Linux), not from a
//! polling sampler. This program only sets up one run.
//!
//! ```text
//! apply_rss prep JPEG OUT.rgba          decode, write raw RGBA, print "W H"
//! apply_rss run RGBA W H STACK          read raw RGBA, run `apply` once
//! ```
//!
//! `STACK` is `none` (read only, the baseline), `tone`, `crop`, `straighten`,
//! `str3` (straighten alone, 3 degrees), `str45` (straighten alone,
//! 45 degrees), `heavy`, or one op group alone: `sharpen`, `soft`, `glow`, `text`.

use std::hint::black_box;
use std::path::PathBuf;

use fotella_edit::{apply, CropRect, EditStack, Glow, Op, SoftFocus, TextBox};

fn stack_for(name: &str) -> Option<EditStack> {
    let mut stack = EditStack::new();
    let tone = |s: &mut EditStack| {
        s.set(Op::Exposure(0.25)).unwrap();
        s.set(Op::Contrast(1.2)).unwrap();
        s.set(Op::Saturation(1.1)).unwrap();
    };
    let crop = |s: &mut EditStack| {
        let rect = CropRect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        };
        s.set(Op::Crop(rect)).unwrap();
    };
    let straighten = |s: &mut EditStack| s.set(Op::Straighten(3.0)).unwrap();
    let soft = |s: &mut EditStack| {
        s.set(Op::SoftFocus(
            SoftFocus::new(0.6, 0.3, 0.5, 0.5, 0.5).unwrap(),
        ))
        .unwrap();
    };
    let glow = |s: &mut EditStack| {
        s.set(Op::Glow(Glow::new(0.5, 0.35).unwrap())).unwrap();
    };
    let text = |s: &mut EditStack| {
        let text = TextBox::new("Fotella", "sans-serif").unwrap();
        s.set(Op::Text(text)).unwrap();
    };
    match name {
        "none" => {}
        "tone" => tone(&mut stack),
        "crop" => {
            tone(&mut stack);
            crop(&mut stack);
        }
        "straighten" => {
            tone(&mut stack);
            crop(&mut stack);
            straighten(&mut stack);
        }
        "str3" => {
            tone(&mut stack);
            stack.set(Op::Straighten(3.0)).unwrap();
        }
        "str45" => {
            tone(&mut stack);
            stack.set(Op::Straighten(45.0)).unwrap();
        }
        "heavy" => {
            tone(&mut stack);
            crop(&mut stack);
            straighten(&mut stack);
            soft(&mut stack);
            glow(&mut stack);
            text(&mut stack);
        }
        "sharpen" => {
            tone(&mut stack);
            stack.set(Op::Sharpen(1.0)).unwrap();
        }
        "soft" => {
            tone(&mut stack);
            soft(&mut stack);
        }
        "glow" => {
            tone(&mut stack);
            glow(&mut stack);
        }
        "text" => {
            tone(&mut stack);
            text(&mut stack);
        }
        _ => return None,
    }
    Some(stack)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("prep") if args.len() == 3 => {
            let photo = fotella_image::decode_file(PathBuf::from(&args[1])).expect("decode");
            std::fs::write(&args[2], &photo.rgba).expect("write rgba");
            println!("{} {}", photo.width, photo.height);
        }
        Some("run") if args.len() == 5 => {
            let width: u32 = args[2].parse().expect("width");
            let height: u32 = args[3].parse().expect("height");
            let stack = stack_for(&args[4]).expect("unknown stack");
            let rgba = std::fs::read(&args[1]).expect("read rgba");
            assert_eq!(rgba.len() as u64, u64::from(width) * u64::from(height) * 4);
            if args[4] != "none" {
                let (w, h, out) = apply(&stack, width, height, &rgba, 7);
                black_box((w, h, out.len()));
            }
        }
        _ => {
            eprintln!("usage: apply_rss prep JPEG OUT.rgba | run RGBA W H STACK");
            std::process::exit(2);
        }
    }
}
