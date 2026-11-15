//! Step 26 (WI-15): straighten runs before crop, without changing a saved
//! photo. The gate is `cargo test -p fotella-edit render_order`, so every test
//! here sits in the `render_order` module.

mod render_order {
    use fotella_edit::{
        combines_straighten_and_crop, promote_v1_to_final_crop, render, CropRect, EditStack, Op,
        OpKind, Rendered, StackRecord,
    };

    const SOURCE_ID: u64 = 26;
    const WIDTH: u32 = 120;
    const HEIGHT: u32 = 90;

    /// An opaque gradient with no flat run.
    fn fixture() -> Vec<u8> {
        let mut rgba = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                rgba.extend_from_slice(&[(x * 2) as u8, (y * 2) as u8, ((x + y) % 256) as u8, 255]);
            }
        }
        rgba
    }

    fn crop() -> CropRect {
        CropRect {
            x: 0.05,
            y: 0.05,
            w: 0.9,
            h: 0.9,
        }
    }

    fn both_ops() -> EditStack {
        EditStack::from_ops([Op::Crop(crop()), Op::Straighten(8.0), Op::Exposure(0.25)]).unwrap()
    }

    /// FNV-1a over the bytes.
    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// The golden: the version 1 render of a record that holds both ops,
    /// before WI-15. The version 1 kernels are unchanged since base
    /// `3cb2977`. Version 1 crops first, so the corners that straighten
    /// exposes stay transparent.
    const V1_BOTH_OPS_W: u32 = 119;
    const V1_BOTH_OPS_H: u32 = 96;
    const V1_BOTH_OPS_FNV: u64 = 0x31fe_7c0b_9c33_4076;

    #[test]
    fn existing_v1_both_ops_record_renders_byte_identical() {
        let record = StackRecord::V1(both_ops());
        let Rendered::Byte {
            width,
            height,
            rgba,
        } = render(&record, WIDTH, HEIGHT, &fixture(), SOURCE_ID).unwrap()
        else {
            panic!("a version 1 record renders bytes");
        };
        println!(
            "RENDER_ORDER v1 both ops: {width}x{height} fnv={:#018x} corner_alpha={}",
            fnv(&rgba),
            rgba[3]
        );
        assert_eq!((width, height), (V1_BOTH_OPS_W, V1_BOTH_OPS_H));
        assert_eq!(fnv(&rgba), V1_BOTH_OPS_FNV, "the version 1 render changed");
        assert_eq!(
            rgba[3], 0,
            "version 1 still leaves straighten's corner bare"
        );
    }

    #[test]
    fn crop_after_straighten_trims_transparent_corners() {
        let record = promote_v1_to_final_crop(&both_ops(), WIDTH, HEIGHT).unwrap();
        assert!(matches!(record, StackRecord::V3(_)));
        // The promoted crop is the bounding box of the old crop in the
        // straightened frame, which still reaches the bare corners. A crop the
        // user draws inside the straightened frame trims them.
        let StackRecord::V3(mut stack) = record else {
            unreachable!()
        };
        stack
            .set(Op::Crop(CropRect {
                x: 0.15,
                y: 0.15,
                w: 0.7,
                h: 0.7,
            }))
            .unwrap();
        let image = match render(
            &StackRecord::V3(stack),
            WIDTH,
            HEIGHT,
            &fixture(),
            SOURCE_ID,
        )
        .unwrap()
        {
            Rendered::Float(image) => image,
            Rendered::Byte { .. } => panic!("a version 3 record renders float"),
        };
        let (w, h) = (image.width() as usize, image.height() as usize);
        let corners = [0, w - 1, (h - 1) * w, h * w - 1];
        for at in corners {
            let alpha = (image.pixels()[at][3] * 255.0).round();
            println!("RENDER_ORDER v3 corner {at}: alpha {alpha}");
            assert_eq!(alpha, 255.0, "corner {at} is not opaque after the crop");
        }
    }

    #[test]
    fn adding_second_geometry_op_migrates_once() {
        let cropped = EditStack::from_ops([Op::Crop(crop()), Op::Exposure(0.25)]).unwrap();
        let straightened = EditStack::from_ops([Op::Straighten(8.0)]).unwrap();
        // Only the second geometry op of the pair asks for the move.
        assert!(combines_straighten_and_crop(&cropped, &Op::Straighten(8.0)));
        assert!(combines_straighten_and_crop(
            &straightened,
            &Op::Crop(crop())
        ));
        assert!(!combines_straighten_and_crop(
            &cropped,
            &Op::Straighten(0.0)
        ));
        assert!(!combines_straighten_and_crop(
            &straightened,
            &Op::Crop(CropRect::FULL)
        ));
        assert!(!combines_straighten_and_crop(&cropped, &Op::Exposure(0.5)));
        assert!(!combines_straighten_and_crop(
            &EditStack::new(),
            &Op::Straighten(8.0)
        ));

        let StackRecord::V3(mut v3) = promote_v1_to_final_crop(&cropped, WIDTH, HEIGHT).unwrap()
        else {
            panic!("the move lands on version 3");
        };
        // The other ops keep their values. No straighten yet, so the crop
        // keeps its rectangle too.
        assert_eq!(v3.get(OpKind::Exposure), Some(Op::Exposure(0.25)));
        assert_eq!(v3.get(OpKind::Crop), Some(Op::Crop(crop())));
        assert!(
            v3.journal_is_empty(),
            "version 3 history starts at the move"
        );
        v3.set(Op::Straighten(8.0)).unwrap();
        // Once on version 3, a further edit asks for no second move: the
        // check is for version 1 stacks only, and the record stays version 3.
        let again = StackRecord::V3(v3.clone());
        assert_eq!(
            fotella_edit::migrate_final_crop(&again, WIDTH, HEIGHT).unwrap(),
            again,
            "migrating a version 3 record is a no-op"
        );
        assert_eq!(v3.get(OpKind::Straighten), Some(Op::Straighten(8.0)));

        // A version 1 stack with a Retouch cannot move. It stays version 1.
        let patch = fotella_edit::Patch::new([0.5, 0.5], [0.2, 0.2], 0.05, 0.02, 1.0).unwrap();
        let retouch = Op::Retouch(fotella_edit::RetouchStack::from_patches(vec![patch]).unwrap());
        let held = EditStack::from_ops([Op::Crop(crop()), retouch]).unwrap();
        assert!(promote_v1_to_final_crop(&held, WIDTH, HEIGHT).is_err());
    }
}
