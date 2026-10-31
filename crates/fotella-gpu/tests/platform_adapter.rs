//! The GPU-adapter capability: the live query on this host, the no-adapter
//! path, and the class table fed through wgpu's own `DeviceType` and
//! `Backend` values, so the `Debug` spelling core matches is the one wgpu
//! produces. [claude-code 2026-10-31]

use fotella_core::platform_capability::{AdapterClass, CapabilityStatus, UnavailableReason};
use fotella_gpu::{adapter_report, probe_adapter, probe_adapter_on};
use wgpu::{Backend, DeviceType};

fn class(name: &str, vendor: u32, backend: Backend, device_type: DeviceType) -> AdapterClass {
    match adapter_report(name, vendor, 0, backend, device_type).status {
        CapabilityStatus::Available(a) => a.class,
        CapabilityStatus::Unavailable(u) => panic!("an identity is always available: {u:?}"),
    }
}

#[test]
fn live_adapter_query_reports_a_result() {
    let report = probe_adapter();
    println!("{}", report.ci_line());
    match &report.status {
        CapabilityStatus::Available(adapter) => {
            assert!(!adapter.name.is_empty());
            assert_ne!(adapter.vendor, Some(0), "a zero vendor is reported as None");
            // Metal reports vendor 0 for every adapter; before the name read
            // an Apple M4 classified Unknown. A macOS VM's "Apple Paravirtual
            // device" is Paravirtual, so the check is "classified", not
            // "hardware".
            #[cfg(target_os = "macos")]
            assert_ne!(adapter.class, AdapterClass::Unknown, "{adapter:?}");
        }
        CapabilityStatus::Unavailable(u) => {
            assert_ne!(u.reason, UnavailableReason::NotProbed, "{u:?}")
        }
    }
}

#[test]
fn no_backend_is_a_typed_failure() {
    let report = probe_adapter_on(wgpu::Backends::empty());
    println!("{}", report.ci_line());
    match report.status {
        CapabilityStatus::Unavailable(u) => {
            assert_eq!(u.reason, UnavailableReason::Failed);
            assert!(u.detail.contains("no adapter"), "{}", u.detail);
        }
        CapabilityStatus::Available(a) => panic!("an instance with no backend found {a:?}"),
    }
}

#[test]
fn software_adapters() {
    assert_eq!(
        class(
            "llvmpipe (LLVM 17.0.6, 256 bits)",
            0x10005,
            Backend::Vulkan,
            DeviceType::Cpu
        ),
        AdapterClass::Software
    );
    assert_eq!(
        class(
            "llvmpipe (LLVM 17.0.6, 256 bits)",
            0,
            Backend::Gl,
            DeviceType::Other
        ),
        AdapterClass::Software
    );
    assert_eq!(
        class(
            "SwiftShader Device (Subzero)",
            0x1AE0,
            Backend::Vulkan,
            DeviceType::Cpu
        ),
        AdapterClass::Software
    );
    assert_eq!(
        class(
            "Microsoft Basic Render Driver",
            0x1414,
            Backend::Dx12,
            DeviceType::Cpu
        ),
        AdapterClass::Software
    );
    // WARP by name alone, even with a GPU-like device type.
    assert_eq!(
        class(
            "Microsoft Basic Render Driver",
            0x1414,
            Backend::Dx12,
            DeviceType::IntegratedGpu
        ),
        AdapterClass::Software
    );
    // wgpu's Cpu device type alone, on an unknown name and vendor.
    assert_eq!(
        class("Some Rasterizer", 0x9999, Backend::Vulkan, DeviceType::Cpu),
        AdapterClass::Software
    );
}

#[test]
fn paravirtual_adapters() {
    assert_eq!(
        class(
            "SVGA3D; build: RELEASE; LLVM;",
            0x15AD,
            Backend::Vulkan,
            DeviceType::Other
        ),
        AdapterClass::Paravirtual
    );
    assert_eq!(
        class(
            "VMware SVGA 3D",
            0x15AD,
            Backend::Dx12,
            DeviceType::IntegratedGpu
        ),
        AdapterClass::Paravirtual
    );
    assert_eq!(
        class(
            "Virtio-GPU Venus (Intel(R) UHD)",
            0x1AF4,
            Backend::Vulkan,
            DeviceType::VirtualGpu
        ),
        AdapterClass::Paravirtual
    );
    assert_eq!(
        class("virgl (Mesa)", 0, Backend::Gl, DeviceType::Other),
        AdapterClass::Paravirtual
    );
    assert_eq!(
        class(
            "Parallels Display Adapter (WDDM)",
            0x1AB8,
            Backend::Dx12,
            DeviceType::IntegratedGpu
        ),
        AdapterClass::Paravirtual
    );
    assert_eq!(
        class(
            "Apple Paravirtual device",
            0,
            Backend::Metal,
            DeviceType::IntegratedGpu
        ),
        AdapterClass::Paravirtual
    );
    // wgpu's VirtualGpu device type alone.
    assert_eq!(
        class("Unnamed", 0x9999, Backend::Vulkan, DeviceType::VirtualGpu),
        AdapterClass::Paravirtual
    );
}

#[test]
fn hardware_adapters() {
    // Metal reports vendor 0: the class reads the maker from the name, the
    // payload keeps the vendor unreported.
    let r = adapter_report("Apple M4", 0, 0, Backend::Metal, DeviceType::IntegratedGpu);
    match r.status {
        CapabilityStatus::Available(a) => {
            assert_eq!(a.class, AdapterClass::Hardware);
            assert_eq!((a.vendor, a.device), (None, None));
            assert_eq!(a.backend, "Metal");
        }
        CapabilityStatus::Unavailable(u) => panic!("{u:?}"),
    }
    assert_eq!(
        class(
            "AMD Radeon Pro 5500M",
            0,
            Backend::Metal,
            DeviceType::DiscreteGpu
        ),
        AdapterClass::Hardware
    );
    assert_eq!(
        class(
            "Intel(R) UHD Graphics 630",
            0,
            Backend::Metal,
            DeviceType::IntegratedGpu
        ),
        AdapterClass::Hardware
    );
    assert_eq!(
        class(
            "NVIDIA GeForce RTX 4090",
            0x10DE,
            Backend::Vulkan,
            DeviceType::DiscreteGpu
        ),
        AdapterClass::Hardware
    );
    assert_eq!(
        class(
            "AMD Radeon RX 7900 XTX",
            0x1002,
            Backend::Dx12,
            DeviceType::DiscreteGpu
        ),
        AdapterClass::Hardware
    );
}

#[test]
fn unknown_adapters_stay_unknown() {
    // A GPU device type never promotes an unknown maker to Hardware.
    assert_eq!(
        class("Mystery GPU", 0, Backend::Vulkan, DeviceType::DiscreteGpu),
        AdapterClass::Unknown
    );
    assert_eq!(
        class(
            "Mystery GPU",
            0x9999,
            Backend::Vulkan,
            DeviceType::IntegratedGpu
        ),
        AdapterClass::Unknown
    );
}
