//! The video frame contract: colour description, timing, leases, the queue
//! and the capture seam into still editing.

use std::num::NonZeroU32;

use fotella_core::{MemoryGovernor, MemoryKind};
use fotella_edit::{execute_plan, plan_float_work, FloatStack, FloatWork, Op, Output, StackRecord};
use fotella_video::{
    capture_still, ChromaSubsampling, ColourPrimaries, ColourRange, ExternalTexture, FrameQueue,
    MatrixCoefficients, MediaTime, TransferCharacteristic, VideoColour, VideoError, VideoFrame,
    YuvFormat,
};

const TIMESCALE: NonZeroU32 = NonZeroU32::new(90_000).unwrap();

fn at(frame: i64) -> MediaTime {
    MediaTime::new(frame * 3003, TIMESCALE)
}

/// Inverse BT.709 OETF, written here independently of the crate.
fn bt709_to_linear(v: f64) -> f64 {
    if v < 0.081 {
        v / 4.5
    } else {
        ((v + 0.099) / 1.099).powf(1.0 / 0.45)
    }
}

fn frame8(
    governor: &MemoryGovernor,
    sub: ChromaSubsampling,
    (w, h): (u32, u32),
    colour: VideoColour,
    (y, cb, cr): (u8, u8, u8),
) -> VideoFrame {
    let mut f = VideoFrame::alloc_yuv(
        governor,
        YuvFormat {
            subsampling: sub,
            bits: 8,
        },
        w,
        h,
        colour,
        at(7),
        at(1),
    )
    .unwrap();
    let (py, pcb, pcr) = f.planes8_mut().unwrap();
    py.fill(y);
    pcb.fill(cb);
    pcr.fill(cr);
    f
}

fn settled(governor: &MemoryGovernor) -> bool {
    governor.snapshot().is_settled()
}

#[test]
fn a_limited_range_bt709_grey_captures_to_its_linear_value() {
    let governor = MemoryGovernor::new(1 << 20).unwrap();
    let frame = frame8(
        &governor,
        ChromaSubsampling::Yuv420,
        (4, 2),
        VideoColour::BT709_LIMITED,
        (126, 128, 128),
    );
    // Luma 4 x 2, two chroma planes of 2 x 1.
    assert_eq!(frame.leased_bytes(), 8 + 2 * 2);
    assert_eq!(governor.active_bytes_for(MemoryKind::Queue), 12);
    let still = capture_still(&frame, &governor).unwrap();
    let want = bt709_to_linear((126.0 - 16.0) / 219.0);
    for p in still.image().pixels() {
        for c in &p[..3] {
            assert!((f64::from(*c) - want).abs() < 1e-6, "{p:?} against {want}");
        }
        assert_eq!(p[3], 1.0);
    }
    assert_eq!(still.leased_bytes(), 4 * 2 * 16);
    assert_eq!((still.timestamp, still.duration), (at(7), at(1)));
    assert_eq!(still.colour, VideoColour::BT709_LIMITED);
    let texts: Vec<&str> = still.diagnostics.iter().map(|d| d.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "the BT.709 transfer is inverted as the BT.709 OETF, giving scene light, not as BT.1886 display light",
            "chroma is upsampled by repeating each chroma sample, not by interpolation",
        ]
    );
    drop((still, frame));
    assert!(settled(&governor));
}

#[test]
fn range_and_matrix_follow_the_frame_description() {
    let governor = MemoryGovernor::new(1 << 20).unwrap();
    // BT.709 red, limited range: (63, 102, 240).
    let red = frame8(
        &governor,
        ChromaSubsampling::Yuv444,
        (1, 1),
        VideoColour::BT709_LIMITED,
        (63, 102, 240),
    );
    let px = capture_still(&red, &governor).unwrap().image().pixels()[0];
    for (got, want) in px[..3].iter().zip([1.0f32, 0.0, 0.0]) {
        assert!((got - want).abs() < 0.02, "BT.709 red captured as {px:?}");
    }

    // Code 16 is black in limited range and not in full range.
    let full = VideoColour {
        range: ColourRange::Full,
        ..VideoColour::BT709_LIMITED
    };
    let limited_black = frame8(
        &governor,
        ChromaSubsampling::Yuv444,
        (1, 1),
        VideoColour::BT709_LIMITED,
        (16, 128, 128),
    );
    let full_16 = frame8(
        &governor,
        ChromaSubsampling::Yuv444,
        (1, 1),
        full,
        (16, 128, 128),
    );
    let a = capture_still(&limited_black, &governor)
        .unwrap()
        .image()
        .pixels()[0];
    let b = capture_still(&full_16, &governor).unwrap().image().pixels()[0];
    assert!(a[0].abs() < 1e-6, "{a:?}");
    let want = bt709_to_linear(16.0 / 255.0);
    assert!(
        (f64::from(b[0]) - want).abs() < 1e-6,
        "{b:?} against {want}"
    );

    // The same codes under BT.601 coefficients are a different colour.
    let bt601 = VideoColour {
        matrix: MatrixCoefficients::Bt601,
        ..VideoColour::BT709_LIMITED
    };
    let red601 = frame8(
        &governor,
        ChromaSubsampling::Yuv444,
        (1, 1),
        bt601,
        (63, 102, 240),
    );
    let c = capture_still(&red601, &governor).unwrap().image().pixels()[0];
    assert!((c[1] - px[1]).abs() > 0.01, "601 {c:?} against 709 {px:?}");
}

#[test]
fn ten_bit_codes_and_wide_primaries_survive_capture() {
    let governor = MemoryGovernor::new(1 << 20).unwrap();
    let bt2020_full = VideoColour {
        primaries: ColourPrimaries::Bt2020,
        transfer: TransferCharacteristic::Bt709,
        matrix: MatrixCoefficients::Bt2020Ncl,
        range: ColourRange::Full,
    };
    let mut f = VideoFrame::alloc_yuv(
        &governor,
        YuvFormat {
            subsampling: ChromaSubsampling::Yuv444,
            bits: 10,
        },
        3,
        1,
        bt2020_full,
        at(0),
        at(1),
    )
    .unwrap();
    assert_eq!(f.leased_bytes(), 3 * 3 * 2);
    {
        let (y, cb, cr) = f.planes16_mut().unwrap();
        // Adjacent 10-bit grey codes share their top eight bits.
        y[..2].copy_from_slice(&[502, 503]);
        cb[..2].copy_from_slice(&[512, 512]);
        cr[..2].copy_from_slice(&[512, 512]);
        // BT.2020 green, full range: Y' 0.678, Cb -0.3604, Cr -0.4598.
        y[2] = 694;
        cb[2] = 143;
        cr[2] = 42;
    }
    let still = capture_still(&f, &governor).unwrap();
    let px = still.image().pixels();
    assert_eq!(502 >> 2, 503 >> 2, "the pair narrows to one 8-bit code");
    assert!(
        px[1][1] > px[0][1],
        "10-bit codes 502 and 503 collapsed: {:?}",
        &px[..2]
    );
    let want = [
        bt709_to_linear(502.0 / 1023.0),
        bt709_to_linear(503.0 / 1023.0),
    ];
    for (p, w) in px[..2].iter().zip(want) {
        assert!((f64::from(p[1]) - w).abs() < 1e-6, "{p:?} against {w}");
    }
    // BT.2020 green in linear Rec.709 is the second column of the BT.2087
    // matrix, (-0.5876, 1.1329, -0.1006): red and blue stay negative.
    for (got, want) in px[2][..3].iter().zip([-0.5876f32, 1.1329, -0.1006]) {
        assert!(
            (got - want).abs() < 0.01,
            "BT.2020 green captured as {:?}",
            px[2]
        );
    }
}

#[test]
fn frames_lease_before_they_exist_and_the_queue_gives_them_back() {
    let format = YuvFormat {
        subsampling: ChromaSubsampling::Yuv420,
        bits: 8,
    };
    let bytes = VideoFrame::plane_bytes(format, 64, 32).unwrap();
    assert_eq!(bytes, 64 * 32 + 2 * 32 * 16);

    let short = MemoryGovernor::new(bytes - 1).unwrap();
    let err = VideoFrame::alloc_yuv(
        &short,
        format,
        64,
        32,
        VideoColour::BT709_LIMITED,
        at(0),
        at(1),
    )
    .unwrap_err();
    assert!(matches!(err, VideoError::Memory(_)), "{err}");
    assert!(settled(&short));

    let governor = MemoryGovernor::new(1 << 20).unwrap();
    let queue = FrameQueue::new(&governor, 2, 3 * bytes);
    for i in 0..2 {
        let f = VideoFrame::alloc_yuv(
            &governor,
            format,
            64,
            32,
            VideoColour::BT709_LIMITED,
            at(i),
            at(1),
        )
        .unwrap();
        queue.push(f).unwrap();
    }
    assert_eq!(queue.queued_bytes(), 2 * bytes);
    let third = VideoFrame::alloc_yuv(
        &governor,
        format,
        64,
        32,
        VideoColour::BT709_LIMITED,
        at(2),
        at(1),
    )
    .unwrap();
    let (err, back) = *queue.push(third).unwrap_err();
    assert!(
        matches!(
            err,
            VideoError::QueueFull {
                queued_frames: 2,
                ..
            }
        ),
        "{err}"
    );
    assert_eq!(
        back.timestamp(),
        at(2),
        "a refused frame comes back to the caller"
    );
    drop(back);
    assert_eq!(
        queue.pop().unwrap().timestamp(),
        at(0),
        "first in, first out"
    );

    // A still job under pressure takes the queued frames back.
    assert_eq!(governor.active_bytes_for(MemoryKind::Queue), bytes);
    let relieved = governor.relieve_pressure();
    assert_eq!(relieved, bytes);
    assert!(queue.is_empty());
    assert!(settled(&governor));

    // The byte ceiling binds before the frame ceiling.
    let tight = FrameQueue::new(&governor, 10, bytes + 1);
    let a = VideoFrame::alloc_yuv(
        &governor,
        format,
        64,
        32,
        VideoColour::BT709_LIMITED,
        at(0),
        at(1),
    )
    .unwrap();
    let b = VideoFrame::alloc_yuv(
        &governor,
        format,
        64,
        32,
        VideoColour::BT709_LIMITED,
        at(1),
        at(1),
    )
    .unwrap();
    tight.push(a).unwrap();
    assert!(matches!(
        tight.push(b).unwrap_err().0,
        VideoError::QueueFull {
            queued_frames: 1,
            ..
        }
    ));
    drop(tight);
    assert!(settled(&governor));
}

#[test]
fn textures_lease_their_bytes_and_unsupported_captures_say_why() {
    let governor = MemoryGovernor::new(1 << 24).unwrap();
    let texture = ExternalTexture {
        handle: 0xBEEF,
        format: "NV12".into(),
        width: 1920,
        height: 1080,
        requested_bytes: 1920 * 1080 * 3 / 2,
    };
    let short = MemoryGovernor::new(texture.requested_bytes - 1).unwrap();
    assert!(matches!(
        VideoFrame::wrap_texture(
            &short,
            texture.clone(),
            VideoColour::BT709_LIMITED,
            at(0),
            at(1)
        ),
        Err(VideoError::Memory(_))
    ));
    let frame =
        VideoFrame::wrap_texture(&governor, texture, VideoColour::BT709_LIMITED, at(0), at(1))
            .unwrap();
    assert_eq!(
        governor.active_bytes_for(MemoryKind::Gpu),
        1920 * 1080 * 3 / 2
    );
    let err = capture_still(&frame, &governor).unwrap_err();
    assert!(err.to_string().contains("readback"), "{err}");

    let pq = VideoColour {
        transfer: TransferCharacteristic::Pq,
        ..VideoColour::BT709_LIMITED
    };
    let hdr = frame8(
        &governor,
        ChromaSubsampling::Yuv444,
        (1, 1),
        pq,
        (100, 128, 128),
    );
    let err = capture_still(&hdr, &governor).unwrap_err();
    assert!(err.to_string().contains("HDR transfer"), "{err}");

    // A capture the budget cannot hold allocates nothing and leaves the
    // frame as it was.
    let tiny = MemoryGovernor::new(16).unwrap();
    let small = frame8(
        &tiny,
        ChromaSubsampling::Yuv444,
        (1, 1),
        VideoColour::BT709_LIMITED,
        (100, 128, 128),
    );
    assert!(matches!(
        capture_still(&small, &tiny),
        Err(VideoError::Memory(_))
    ));
    assert_eq!(tiny.active_bytes_for(MemoryKind::CpuPixels), 0);
    drop((frame, hdr, small));
    assert!(settled(&governor) && settled(&tiny));
}

#[test]
fn a_captured_still_renders_through_the_version_2_executor() {
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let frame = frame8(
        &governor,
        ChromaSubsampling::Yuv420,
        (32, 18),
        VideoColour::BT709_LIMITED,
        (150, 110, 160),
    );
    let still = capture_still(&frame, &governor).unwrap();
    drop(frame);
    let record = StackRecord::V2(FloatStack::from_ops(Vec::<Op>::new()).unwrap());
    let mut source = still.tile_source();
    let work = FloatWork {
        record: &record,
        source: &source,
        retained_bytes: still.leased_bytes(),
        interactive: false,
        export: None,
        available_temporary_bytes: u64::MAX,
    };
    let plan = plan_float_work(&work, &governor).unwrap();
    let done = execute_plan(&record, &plan, &mut source, 1, &governor, None).unwrap();
    let Output::Image(rendered) = done.output else {
        panic!("expected a contiguous frame");
    };
    assert_eq!(
        rendered.image().pixels(),
        still.image().pixels(),
        "an empty stack renders the captured still unchanged"
    );
    drop(rendered);
    drop(source);
    drop(still);
    assert!(settled(&governor));
}
