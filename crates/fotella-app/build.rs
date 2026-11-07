//! Embeds `assets/icon/fotella.ico` as the icon resource of `fotella.exe`.
//!
//! Windows MSVC targets only, and with no build dependency: the resource
//! script is compiled by the Windows SDK's `rc.exe` (the `RC` variable, then
//! `PATH`, then the newest Windows Kits 10 install), and the MSVC linker takes
//! the resulting `.res` file as an input. A missing icon, a missing `rc.exe`
//! or a failed `rc.exe` panics in a release build (fail closed) and only
//! warns in other profiles, which link without the icon. Every other target
//! does nothing here.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let icon = manifest.join("../../assets/icon/fotella.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-env-changed=RC");
    println!("cargo:rerun-if-env-changed=PATH");
    println!("cargo:rerun-if-env-changed=ProgramFiles(x86)");
    println!("cargo:rerun-if-env-changed=HOST");
    println!("cargo:rerun-if-env-changed=PROFILE");

    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" {
        return;
    }
    if env != "msvc" {
        println!("cargo:warning=fotella.exe icon not embedded: only the MSVC target is wired");
        return;
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets it"));
    match compile(&icon, &out) {
        Ok(res) => println!("cargo:rustc-link-arg-bin=fotella={}", res.display()),
        // Fail closed: a release build must never ship without its icon.
        Err(why) if std::env::var("PROFILE").is_ok_and(|p| p == "release") => {
            panic!("fotella.exe icon not embedded in a release build: {why}")
        }
        Err(why) => println!("cargo:warning=fotella.exe icon not embedded: {why}"),
    }
}

/// Write the resource script into `out`, compile it, and return the `.res`.
fn compile(icon: &Path, out: &Path) -> Result<PathBuf, String> {
    let icon = icon
        .canonicalize()
        .map_err(|e| format!("cannot read {}: {e}", icon.display()))?;
    // A resource script string takes doubled backslashes.
    let quoted = icon.to_string_lossy().replace('\\', "\\\\");
    let script = out.join("fotella.rc");
    std::fs::write(&script, format!("1 ICON \"{quoted}\"\n"))
        .map_err(|e| format!("cannot write {}: {e}", script.display()))?;
    let res = out.join("fotella.res");
    let rc = rc_exe().ok_or("no rc.exe in RC, PATH or Windows Kits 10")?;
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res)
        .arg(&script)
        .status()
        .map_err(|e| format!("cannot run {}: {e}", rc.display()))?;
    if !status.success() {
        return Err(format!("{} exited with {status}", rc.display()));
    }
    Ok(res)
}

/// `rc.exe` from `RC`, then `PATH`, then the newest Windows Kits 10 version
/// for the host architecture.
fn rc_exe() -> Option<PathBuf> {
    if let Some(rc) = std::env::var_os("RC").map(PathBuf::from) {
        return Some(rc);
    }
    if let Some(found) = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join("rc.exe"))
            .find(|rc| rc.is_file())
    }) {
        return Some(found);
    }
    // rc.exe is a tool that runs on the build host, so the SDK directory
    // follows the HOST triple. `cfg!(target_arch)` in a build script also
    // describes the host, but reading `HOST` states the intent. The `.res`
    // output does not depend on the target architecture.
    let host = std::env::var("HOST").unwrap_or_default();
    let arch = if host.starts_with("aarch64") {
        "arm64"
    } else if host.starts_with("i686") || host.starts_with("i586") {
        "x86"
    } else {
        "x64"
    };
    let kits = PathBuf::from(
        std::env::var_os("ProgramFiles(x86)").unwrap_or_else(|| "C:\\Program Files (x86)".into()),
    )
    .join("Windows Kits\\10\\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&kits)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path().join(arch).join("rc.exe")))
        .filter(|rc| rc.is_file())
        .collect();
    versions.sort();
    versions.pop()
}
