//! Shape checks for the Picasa-parity sliders across their complete ranges.

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_edit::{Op, OpKind, RenderVersion};
use picasa_parity::{dmean, fixture_dmean, mad, render_fixture};

const STEPS: usize = 10;
const ROUNDING_SLACK: f64 = 0.25;

type Slider = fn(f32) -> Op;

fn sliders() -> [(&'static str, OpKind, Slider); 5] {
    [
        ("shadows", OpKind::Shadows, Op::Shadows),
        ("highlights", OpKind::Highlights, Op::Highlights),
        ("fill light", OpKind::FillLight, Op::FillLight),
        (
            "colour temperature",
            OpKind::ColorTemperature,
            Op::ColorTemperature,
        ),
        ("warmify", OpKind::Warmify, Op::Warmify),
    ]
}

fn sweep(kind: OpKind) -> impl Iterator<Item = f32> {
    let bounds = kind.bounds().expect("slider has scalar bounds");
    (0..=STEPS).map(move |step| bounds.min + (bounds.max - bounds.min) * step as f32 / STEPS as f32)
}

fn one_direction(values: &[f64]) -> bool {
    let rising = values
        .windows(2)
        .all(|pair| pair[1] >= pair[0] - ROUNDING_SLACK);
    let falling = values
        .windows(2)
        .all(|pair| pair[1] <= pair[0] + ROUNDING_SLACK);
    rising || falling
}

fn is_solid_rgb(rgba: &[u8], value: u8) -> bool {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .all(|pixel| pixel[..3].iter().all(|channel| *channel == value))
}

#[test]
fn parity_slider_neutral_values_match_no_edit_render() {
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let baseline = render_fixture(version, &[]);
        for (name, kind, slider) in sliders() {
            let neutral = kind.identity().expect("slider has an identity");
            let out = render_fixture(version, &[slider(neutral)]);
            assert_eq!(dmean(&baseline, &out), [0.0; 3], "{version:?} {name}");
            assert_eq!(mad(&baseline, &out), 0.0, "{version:?} {name}");
            assert_eq!(out, baseline, "{version:?} {name}");
        }
    }
}

#[test]
fn parity_slider_sweeps_have_one_mean_direction() {
    // Per channel: a colour slider moves red and blue in opposite ways, so the
    // sum of the three means is not a direction. Each channel alone must be
    // monotonic across the sweep.
    for version in [RenderVersion::V4, RenderVersion::V5] {
        for (name, kind, slider) in sliders() {
            let means: Vec<[f64; 3]> = sweep(kind)
                .map(|value| fixture_dmean(version, &[slider(value)]))
                .collect();
            for channel in 0..3 {
                let series: Vec<f64> = means.iter().map(|mean| mean[channel]).collect();
                assert!(
                    one_direction(&series),
                    "{version:?} {name} channel {channel} reverses across its range: {series:?}"
                );
            }
        }
    }
}

#[test]
fn parity_colour_temperature_warms_and_cools_rgb_means() {
    let bounds = OpKind::ColorTemperature
        .bounds()
        .expect("colour temperature has scalar bounds");
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let cool = fixture_dmean(version, &[Op::ColorTemperature(bounds.min)]);
        assert!(
            cool[0] < 0.0 && cool[2] > 0.0,
            "{version:?} negative colour temperature: {cool:?}"
        );
        let warm = fixture_dmean(version, &[Op::ColorTemperature(bounds.max)]);
        assert!(
            warm[0] > 0.0 && warm[2] < 0.0,
            "{version:?} positive colour temperature: {warm:?}"
        );
    }
}

#[test]
fn parity_slider_sweeps_never_produce_solid_rgb_output() {
    for version in [RenderVersion::V4, RenderVersion::V5] {
        for (name, kind, slider) in sliders() {
            for value in sweep(kind) {
                let out = render_fixture(version, &[slider(value)]);
                assert!(
                    !is_solid_rgb(&out, 0) && !is_solid_rgb(&out, 255),
                    "{version:?} {name} at {value} is solid RGB"
                );
            }
        }
    }
}
