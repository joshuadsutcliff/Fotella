use std::path::{Path, PathBuf};

const UNINSTALL_ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
/// Uninstall-entry DisplayName the MSI registers (Product Name in fotella.wxs).
pub const MSI_DISPLAY_NAME: &str = "Fotella";
/// Per-user MSI install folder (relative to `%LOCALAPPDATA%`).
const MSI_INSTALL_SUBPATH: &str = r"Programs\Fotella";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    WindowsMsi,
    MacApp { bundle: PathBuf },
    LinuxAppImage { path: PathBuf },
    LinuxManaged,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Windows,
    MacOs,
    Linux,
    Other,
}

impl TargetOs {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone)]
pub struct DetectInput {
    pub os: TargetOs,
    pub exe: PathBuf,
    /// Value of the `APPIMAGE` env var, if set and non-empty.
    pub appimage: Option<String>,
    /// Value of `%LOCALAPPDATA%`, if known.
    pub local_app_data: Option<PathBuf>,
    /// An HKCU uninstall entry with DisplayName `Fotella` exists.
    pub has_msi_registry: bool,
}

/// Case-insensitive, separator-agnostic "is `exe` under `root`" for Windows paths
/// (pure string logic so it also runs in Linux tests).
fn win_path_under(exe: &Path, root: &str) -> bool {
    let norm = |s: &str| s.replace('/', r"\").to_ascii_lowercase();
    let exe = norm(&exe.to_string_lossy());
    let mut root = norm(root);
    if !root.ends_with('\\') {
        root.push('\\');
    }
    exe.starts_with(&root)
}

/// Pure install-kind detection.
pub fn detect(input: DetectInput) -> InstallKind {
    match input.os {
        TargetOs::Windows => {
            let under = input.local_app_data.as_ref().is_some_and(|l| {
                let root = format!(
                    r"{}\{MSI_INSTALL_SUBPATH}",
                    l.to_string_lossy().trim_end_matches(['\\', '/'])
                );
                win_path_under(&input.exe, &root)
            });
            if under && input.has_msi_registry {
                InstallKind::WindowsMsi
            } else {
                InstallKind::Unknown
            }
        }
        TargetOs::MacOs => mac_bundle(&input.exe)
            .map(|bundle| InstallKind::MacApp { bundle })
            .unwrap_or(InstallKind::Unknown),
        TargetOs::Linux => match input.appimage.filter(|s| !s.is_empty()) {
            Some(p) => InstallKind::LinuxAppImage {
                path: PathBuf::from(p),
            },
            None if input.exe.starts_with("/usr/") => InstallKind::LinuxManaged,
            None => InstallKind::Unknown,
        },
        TargetOs::Other => InstallKind::Unknown,
    }
}

/// `X.app/Contents/MacOS/exe` -> `X.app`.
fn mac_bundle(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("app"));
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
        .then(|| bundle.to_path_buf())
}

/// Gather real inputs for this process and detect.
pub fn detect_current() -> InstallKind {
    let exe = std::env::current_exe().unwrap_or_default();
    detect(DetectInput {
        os: TargetOs::current(),
        appimage: std::env::var("APPIMAGE").ok(),
        local_app_data: std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        has_msi_registry: msi_registry_present(),
        exe,
    })
}

/// Pure: does `reg query /s /v DisplayName` output contain a DisplayName value
/// equal to `Fotella`?
pub fn reg_output_has_display_name(out: &str) -> bool {
    out.lines().any(|l| {
        let mut it = l.split_whitespace();
        it.next() == Some("DisplayName")
            && it.next() == Some("REG_SZ")
            && it.collect::<Vec<_>>().join(" ") == MSI_DISPLAY_NAME
    })
}

#[cfg(windows)]
fn msi_registry_present() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("reg")
        .args([
            "query",
            &format!(r"HKCU\{UNINSTALL_ROOT}"),
            "/s",
            "/v",
            "DisplayName",
            "/f",
            MSI_DISPLAY_NAME,
            "/e",
        ])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| reg_output_has_display_name(&String::from_utf8_lossy(&o.stdout)))
}

#[cfg(not(windows))]
fn msi_registry_present() -> bool {
    let _ = UNINSTALL_ROOT;
    false
}

/// Feed asset key for this install. `arch` is `x86_64` or `aarch64`.
/// `None` means no self-update (notice only).
pub fn asset_key(kind: &InstallKind, arch: &str) -> Option<&'static str> {
    let key = match (kind, arch) {
        (InstallKind::WindowsMsi, "x86_64") => "windows-x86_64-installer",
        (InstallKind::MacApp { .. }, "aarch64") => "macos-aarch64-app",
        (InstallKind::LinuxAppImage { .. }, "x86_64") => "linux-x86_64-appimage",
        _ => return None,
    };
    Some(key)
}

/// Asset key for the running process.
pub fn current_asset_key(kind: &InstallKind) -> Option<&'static str> {
    asset_key(kind, std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(os: TargetOs, exe: &str) -> DetectInput {
        DetectInput {
            os,
            exe: exe.into(),
            appimage: None,
            local_app_data: None,
            has_msi_registry: false,
        }
    }

    #[test]
    fn windows_table() {
        let local = r"C:\Users\u\AppData\Local";
        let good = r"C:\Users\u\AppData\Local\Programs\Fotella\fotella.exe";
        let elsewhere = r"D:\Tools\Fotella\fotella.exe";
        let lookalike = r"C:\Users\u\AppData\Local\Programs\FotellaX\fotella.exe";
        for (exe, reg, want) in [
            (good, true, InstallKind::WindowsMsi),
            (good, false, InstallKind::Unknown),
            (elsewhere, true, InstallKind::Unknown),
            (lookalike, true, InstallKind::Unknown),
            (elsewhere, false, InstallKind::Unknown),
        ] {
            let mut i = input(TargetOs::Windows, exe);
            i.local_app_data = Some(local.into());
            i.has_msi_registry = reg;
            assert_eq!(detect(i), want, "exe={exe} reg={reg}");
        }
        let mut no_local = input(TargetOs::Windows, good);
        no_local.has_msi_registry = true;
        assert_eq!(detect(no_local), InstallKind::Unknown);
    }

    #[test]
    fn reg_output_parse() {
        assert!(reg_output_has_display_name(
            "HKEY_CURRENT_USER\\x\\{G}\n    DisplayName    REG_SZ    Fotella\n"
        ));
        assert!(!reg_output_has_display_name(
            "    DisplayName    REG_SZ    Fotella Pro\n"
        ));
        assert!(!reg_output_has_display_name(""));
    }

    #[test]
    fn macos_table() {
        assert_eq!(
            detect(input(
                TargetOs::MacOs,
                "/Applications/Fotella.app/Contents/MacOS/fotella"
            )),
            InstallKind::MacApp {
                bundle: "/Applications/Fotella.app".into()
            }
        );
        assert_eq!(
            detect(input(TargetOs::MacOs, "/usr/local/bin/fotella")),
            InstallKind::Unknown
        );
        assert_eq!(
            detect(input(
                TargetOs::MacOs,
                "/x/Fotella.app/Contents/Resources/fotella"
            )),
            InstallKind::Unknown
        );
    }

    #[test]
    fn linux_table() {
        let mut i = input(TargetOs::Linux, "/tmp/.mount_abc/usr/bin/fotella");
        i.appimage = Some("/home/u/Fotella.AppImage".into());
        assert_eq!(
            detect(i),
            InstallKind::LinuxAppImage {
                path: "/home/u/Fotella.AppImage".into()
            }
        );
        assert_eq!(
            detect(input(TargetOs::Linux, "/usr/bin/fotella")),
            InstallKind::LinuxManaged
        );
        assert_eq!(
            detect(input(TargetOs::Linux, "/opt/fotella/fotella")),
            InstallKind::Unknown
        );
        let mut empty = input(TargetOs::Linux, "/home/u/fotella/fotella");
        empty.appimage = Some(String::new());
        assert_eq!(detect(empty), InstallKind::Unknown);
    }

    #[test]
    fn asset_keys() {
        assert_eq!(
            asset_key(&InstallKind::WindowsMsi, "x86_64"),
            Some("windows-x86_64-installer")
        );
        assert_eq!(asset_key(&InstallKind::WindowsMsi, "aarch64"), None);
        assert_eq!(
            asset_key(
                &InstallKind::MacApp {
                    bundle: "/a.app".into()
                },
                "aarch64"
            ),
            Some("macos-aarch64-app")
        );
        assert_eq!(asset_key(&InstallKind::LinuxManaged, "x86_64"), None);
        assert_eq!(asset_key(&InstallKind::Unknown, "x86_64"), None);
        let ai = InstallKind::LinuxAppImage { path: "/a".into() };
        assert_eq!(asset_key(&ai, "aarch64"), None);
    }
}
