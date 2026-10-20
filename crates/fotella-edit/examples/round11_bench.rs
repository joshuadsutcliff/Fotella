use std::hint::black_box;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fotella_edit::{apply, neutral_balance_from_sample, EditStack, FilmGrain, Op, Tint};
use fotella_image::decode_file;

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .expect("usage: round11_bench PHOTO");
    let photo = decode_file(&path).expect("decode benchmark photo");
    println!(
        "photo={} dimensions={}x{} pixels={}",
        path.display(),
        photo.width,
        photo.height,
        photo.pixel_count()
    );

    let sample_at = ((photo.height / 2 * photo.width + photo.width / 2) * 4) as usize;
    let sample = [
        photo.rgba[sample_at],
        photo.rgba[sample_at + 1],
        photo.rgba[sample_at + 2],
    ];
    let operations = [
        ("fill_light", Op::FillLight(0.5)),
        ("highlights", Op::Highlights(0.5)),
        ("shadows", Op::Shadows(0.5)),
        ("color_temperature", Op::ColorTemperature(0.5)),
        (
            "neutral_balance",
            Op::NeutralBalance(neutral_balance_from_sample(sample)),
        ),
        ("sharpen", Op::Sharpen(1.0)),
        ("sepia", Op::Sepia(1.0)),
        ("tint", Op::Tint(Tint::new([40, 120, 220], 1.0).unwrap())),
        (
            "film_grain",
            Op::FilmGrain(FilmGrain::new(0.5, 0x1234_5678).unwrap()),
        ),
    ];

    for (name, op) in operations {
        let mut stack = EditStack::new();
        stack.set(op).unwrap();
        black_box(apply(&stack, photo.width, photo.height, &photo.rgba, 0));
        let mut samples = Vec::with_capacity(5);
        for _ in 0..5 {
            let start = Instant::now();
            black_box(apply(&stack, photo.width, photo.height, &photo.rgba, 0));
            samples.push(start.elapsed());
        }
        samples.sort_unstable();
        println!("{name} median_ms={:.3}", millis(samples[2]));
    }
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
