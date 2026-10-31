//! The measured overhead constants belong to one device. Any adapter that is
//! not an Apple M4 on Metal is charged the estimate and labelled one, so a
//! device that was never measured can never be reported as measured. The
//! adapters here are built directly, so no device is needed.

use fotella_core::backend::OverheadBasis;
use fotella_gpu::{overhead_model, ESTIMATED_GPU_OVERHEAD, MEASURED_GPU_OVERHEAD};

fn adapter(name: &str, backend: wgpu::Backend) -> wgpu::AdapterInfo {
    wgpu::AdapterInfo {
        name: name.to_string(),
        vendor: 0,
        device: 0,
        device_type: wgpu::DeviceType::IntegratedGpu,
        driver: String::new(),
        driver_info: String::new(),
        backend,
    }
}

#[test]
fn only_the_measured_adapter_is_charged_and_labelled_measured() {
    let measured = overhead_model(&adapter("Apple M4", wgpu::Backend::Metal));
    assert_eq!(measured, MEASURED_GPU_OVERHEAD);
    assert!(
        matches!(measured.basis, OverheadBasis::Measured(_)),
        "{:?}",
        measured.basis
    );
    assert_eq!(
        measured.basis.words(),
        "measured on Apple M4 (Metal), wgpu 27.0.1, 2026-10-25"
    );

    let others = [
        ("Apple M4 Pro", wgpu::Backend::Metal),
        ("Apple M3", wgpu::Backend::Metal),
        ("AMD Radeon Pro 5500M", wgpu::Backend::Metal),
        ("Apple M4", wgpu::Backend::Vulkan),
        ("Apple M4", wgpu::Backend::Gl),
    ];
    for (name, backend) in others {
        let model = overhead_model(&adapter(name, backend));
        assert_eq!(
            model, ESTIMATED_GPU_OVERHEAD,
            "{name} on {backend:?} is charged the estimate"
        );
        assert!(
            matches!(model.basis, OverheadBasis::Estimate(_)),
            "{name} on {backend:?}: {:?}",
            model.basis
        );
        let words = model.basis.words();
        assert!(
            words.starts_with("an estimate: "),
            "{name} on {backend:?} is labelled an estimate: {words}"
        );
        assert!(
            !words.starts_with("measured on"),
            "{name} on {backend:?} never reads as measured: {words}"
        );
    }
}

#[test]
fn the_estimate_charges_at_least_the_measured_figures() {
    let (m, e) = (MEASURED_GPU_OVERHEAD, ESTIMATED_GPU_OVERHEAD);
    assert!(e.granule_bytes >= m.granule_bytes);
    assert!(e.small_chunk_bytes >= 2 * m.small_chunk_bytes);
    assert!(e.texture_tile_texels >= 2 * m.texture_tile_texels);
    assert!(
        e.texture_metadata_divisor * 2 <= m.texture_metadata_divisor,
        "a smaller divisor charges more"
    );
    assert!(e.texture_object_bytes >= 2 * m.texture_object_bytes);
    assert!(e.pipeline_object_bytes >= 2 * m.pipeline_object_bytes);
    assert!(e.bind_group_layout_object_bytes >= 2 * m.bind_group_layout_object_bytes);
    assert!(e.bind_group_object_bytes >= 2 * m.bind_group_object_bytes);
}
