//! Picks the CPU renderer before iced starts when the only graphics adapter is
//! a software one.
//!
//! iced 0.14 falls back from wgpu to tiny-skia only when the wgpu compositor
//! returns an error. On a host whose adapter is Mesa llvmpipe, wgpu 27 instead
//! panics on a shader validation error, so the fallback never runs. This probe
//! asks wgpu for the adapter iced would pick and, when that adapter is a
//! software rasterizer, sets `ICED_BACKEND=tiny-skia` for this process and any
//! child it spawns.

/// Name fragments (lower case) of known software rasterizers.
// Live on Linux and Windows, where probe() runs; macOS skips the probe.
#[cfg_attr(target_os = "macos", allow(dead_code))]
const SOFTWARE_NAMES: [&str; 5] = [
    "llvmpipe",
    "lavapipe",
    "softpipe",
    "swiftshader",
    "microsoft basic render",
];

/// True when the adapter renders on the CPU: wgpu reports it as `Cpu`, or its
/// name names a known software rasterizer.
// Live on Linux and Windows, where probe() runs; macOS skips the probe.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn is_software_adapter(device_type: wgpu::DeviceType, name: &str) -> bool {
    if device_type == wgpu::DeviceType::Cpu {
        return true;
    }
    let name = name.to_lowercase();
    SOFTWARE_NAMES.iter().any(|s| name.contains(s))
}

/// What the probe decided.
// Live on Linux and Windows, where probe() runs; macOS skips the probe.
#[cfg_attr(target_os = "macos", allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// `ICED_BACKEND` was already set; the probe did not run.
    AlreadySet,
    /// The probe did not run on this platform.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Skipped,
    /// No adapter was found; iced reports its own error.
    ProbeFailed,
    /// A hardware adapter was found; iced picks its backend as usual.
    Hardware(String),
    /// A software adapter was found; `ICED_BACKEND=tiny-skia` was set.
    TinySkia(String),
}

/// The pure decision: an existing non-empty `ICED_BACKEND` always wins.
/// `adapter` is `None` when the probe found no adapter.
// Live on Linux and Windows, where probe() runs; macOS skips the probe.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn decide(existing: Option<&str>, adapter: Option<(wgpu::DeviceType, &str)>) -> Decision {
    if existing.is_some_and(|v| !v.is_empty()) {
        return Decision::AlreadySet;
    }
    match adapter {
        None => Decision::ProbeFailed,
        Some((ty, name)) if is_software_adapter(ty, name) => Decision::TinySkia(name.to_owned()),
        Some((_, name)) => Decision::Hardware(name.to_owned()),
    }
}

/// Run the probe and apply its decision to the process environment.
///
/// Call it before any thread starts: it may call `std::env::set_var`.
#[cfg(not(target_os = "macos"))]
pub fn probe() -> Decision {
    let existing = std::env::var("ICED_BACKEND").ok();
    if existing.as_deref().is_some_and(|v| !v.is_empty()) {
        return decide(existing.as_deref(), None);
    }
    let info = std::panic::catch_unwind(request_adapter_info)
        .ok()
        .flatten();
    let decision = decide(
        existing.as_deref(),
        info.as_ref().map(|i| (i.device_type, i.name.as_str())),
    );
    if let Decision::TinySkia(name) = &decision {
        std::env::set_var("ICED_BACKEND", "tiny-skia");
        eprintln!(
            "fotella: software graphics adapter \"{name}\" detected, using the tiny-skia CPU renderer"
        );
    }
    decision
}

/// Metal never yields a software adapter, so macOS skips the probe.
#[cfg(target_os = "macos")]
pub fn probe() -> Decision {
    Decision::Skipped
}

/// The adapter iced 0.14's wgpu compositor would request: all backends unless
/// `WGPU_BACKEND` narrows them, `WGPU_POWER_PREF` or high performance, no
/// forced fallback. No surface is passed, so the pick can differ from iced's
/// only on multi-adapter hosts.
#[cfg(not(target_os = "macos"))]
fn request_adapter_info() -> Option<wgpu::AdapterInfo> {
    let backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all());
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends,
        flags: wgpu::InstanceFlags::empty(),
        ..Default::default()
    });
    let options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::from_env()
            .unwrap_or(wgpu::PowerPreference::HighPerformance),
        compatible_surface: None,
        force_fallback_adapter: false,
    };
    futures_executor::block_on(instance.request_adapter(&options))
        .ok()
        .map(|a| a.get_info())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::DeviceType;

    #[test]
    fn classifies_adapters() {
        let table = [
            (DeviceType::Cpu, "llvmpipe (LLVM 20.1.2, 128 bits)", true),
            (DeviceType::DiscreteGpu, "NVIDIA GeForce RTX 4080", false),
            (DeviceType::IntegratedGpu, "llvmpipe", true),
            (DeviceType::Other, "SwiftShader Device", true),
            (DeviceType::IntegratedGpu, "", false),
            (DeviceType::VirtualGpu, "virgl", false),
            (DeviceType::Cpu, "", true),
        ];
        for (ty, name, want) in table {
            assert_eq!(is_software_adapter(ty, name), want, "{ty:?} {name:?}");
        }
    }

    #[test]
    fn existing_backend_is_never_overridden() {
        let sw = Some((DeviceType::Cpu, "llvmpipe"));
        assert_eq!(decide(Some("wgpu"), sw), Decision::AlreadySet);
        assert_eq!(decide(Some("tiny-skia"), None), Decision::AlreadySet);
        assert_eq!(decide(Some(""), sw), Decision::TinySkia("llvmpipe".into()));
        assert_eq!(decide(None, sw), Decision::TinySkia("llvmpipe".into()));
        assert_eq!(
            decide(None, Some((DeviceType::DiscreteGpu, "RTX"))),
            Decision::Hardware("RTX".into())
        );
        assert_eq!(decide(None, None), Decision::ProbeFailed);
    }

    #[test]
    fn decide_covers_four_branches() {
        let sw = Some((DeviceType::Cpu, "llvmpipe"));
        let hw = Some((DeviceType::DiscreteGpu, "RTX"));
        assert_eq!(decide(Some("wgpu"), sw), Decision::AlreadySet);
        assert_eq!(decide(None, sw), Decision::TinySkia("llvmpipe".into()));
        assert_eq!(decide(None, hw), Decision::Hardware("RTX".into()));
        assert_eq!(decide(None, None), Decision::ProbeFailed);
    }
}
