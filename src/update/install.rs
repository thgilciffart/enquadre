//! Install-method detection for Enquadre across Linux, macOS, and Windows.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// How this copy of Enquadre was installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallMethod {
    /// Direct download: Windows Setup/portable zip, macOS DMG, Linux tarball, or a local build.
    Direct,
    /// Linux AppImage (`APPIMAGE` environment variable set).
    AppImage,
    /// Homebrew Cask (`/Applications/Enquadre.app` managed by `brew install --cask`).
    HomebrewCask,
    /// Homebrew Formula (macOS Cellar or Linuxbrew).
    HomebrewFormula,
    /// Windows Scoop package.
    Scoop,
    /// Linux Flatpak sandbox (`FLATPAK_ID` or `/.flatpak-info`).
    Flatpak,
    /// Linux Snap package (`SNAP`).
    Snap,
    /// System package manager (APT, DNF, Pacman, Nix, MacPorts, etc.).
    DistroPackage,
}

impl InstallMethod {
    /// Managed installs defer updates to their package manager and never run update checks.
    pub fn is_managed(self) -> bool {
        !matches!(self, Self::Direct | Self::AppImage)
    }

    /// Display name of the package manager for managed installs.
    pub fn manager_name(self) -> Option<&'static str> {
        match self {
            Self::HomebrewCask | Self::HomebrewFormula => Some("Homebrew"),
            Self::Scoop => Some("Scoop"),
            Self::Flatpak => Some("Flatpak"),
            Self::Snap => Some("Snap"),
            Self::DistroPackage => Some("your system package manager"),
            Self::Direct | Self::AppImage => None,
        }
    }

    /// Upgrade command shown in Settings for package managers with a single known command.
    pub fn upgrade_command(self) -> Option<&'static str> {
        match self {
            Self::HomebrewCask => Some("brew upgrade --cask enquadre"),
            Self::HomebrewFormula => Some("brew upgrade enquadre"),
            Self::Scoop => Some("scoop update enquadre"),
            Self::Flatpak => Some("flatpak update dev.micr.enquadre"),
            Self::Snap => Some("snap refresh enquadre"),
            Self::DistroPackage | Self::Direct | Self::AppImage => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

/// Inputs read from the environment and filesystem for install-method detection.
#[derive(Default, Clone, Debug)]
pub struct InstallContext {
    pub flatpak_id: Option<String>,
    pub flatpak_info_exists: bool,
    pub snap: Option<String>,
    pub appimage: Option<String>,
    pub scoop: Option<String>,
    pub scoop_global: Option<String>,
    pub home: Option<PathBuf>,
    /// True when a Homebrew `Caskroom/enquadre/<current_version>` directory exists for the
    /// running version with `Enquadre.app` moved out into Applications.
    pub homebrew_cask_present: bool,
}

/// Returns the cached install method for the running executable.
pub fn install_method() -> InstallMethod {
    static METHOD: OnceLock<InstallMethod> = OnceLock::new();
    *METHOD.get_or_init(|| {
        let exe = std::env::current_exe()
            .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
            .unwrap_or_default();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let homebrew_cask_present = if cfg!(target_os = "macos") {
            let mut roots = Vec::with_capacity(3);
            if let Some(prefix) = std::env::var_os("HOMEBREW_PREFIX") {
                roots.push(PathBuf::from(prefix));
            }
            roots.push(PathBuf::from("/opt/homebrew"));
            roots.push(PathBuf::from("/usr/local"));
            has_homebrew_cask_version(&roots, env!("CARGO_PKG_VERSION"))
        } else {
            false
        };
        let ctx = InstallContext {
            flatpak_id: env_non_empty("FLATPAK_ID"),
            flatpak_info_exists: cfg!(target_os = "linux") && Path::new("/.flatpak-info").exists(),
            snap: env_non_empty("SNAP"),
            appimage: env_non_empty("APPIMAGE"),
            scoop: env_non_empty("SCOOP"),
            scoop_global: env_non_empty("SCOOP_GLOBAL"),
            home,
            homebrew_cask_present,
        };
        detect_install_method(Platform::current(), &exe, &ctx)
    })
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Checks whether any Homebrew prefix holds a `Caskroom/enquadre/<version>` entry whose
/// `Enquadre.app` bundle was moved out into Applications (not a stale different-version dir or an
/// unmoved archive).
pub fn has_homebrew_cask_version(roots: &[PathBuf], version: &str) -> bool {
    roots.iter().any(|root| {
        let version_dir = root.join("Caskroom").join("enquadre").join(version);
        version_dir.is_dir() && !version_dir.join("Enquadre.app").exists()
    })
}

fn normalize_path(path: &Path) -> String {
    let norm = path.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = norm.strip_prefix("//?/UNC/").or_else(|| norm.strip_prefix("//?/unc/")) {
        format!("//{stripped}")
    } else if let Some(stripped) = norm.strip_prefix("//?/") {
        stripped.to_owned()
    } else {
        norm
    }
}

fn is_macos_app_bundle_install(norm_exe: &str, home: Option<&Path>) -> bool {
    if norm_exe.starts_with("/Applications/Enquadre.app/") {
        return true;
    }
    if let Some(home) = home {
        let home_norm = normalize_path(home);
        let user_app = format!("{}/Applications/Enquadre.app/", home_norm.trim_end_matches('/'));
        if norm_exe.starts_with(&user_app) {
            return true;
        }
    }
    false
}

/// Pure install-method classification from platform, executable path, and environment context.
pub fn detect_install_method(platform: Platform, exe: &Path, ctx: &InstallContext) -> InstallMethod {
    let norm = normalize_path(exe);
    match platform {
        Platform::Linux => {
            if ctx.flatpak_id.as_deref().is_some_and(|s| !s.is_empty())
                || ctx.flatpak_info_exists
                || norm.starts_with("/app/")
            {
                return InstallMethod::Flatpak;
            }
            if ctx.snap.as_deref().is_some_and(|s| !s.is_empty()) || norm.starts_with("/snap/") {
                return InstallMethod::Snap;
            }
            if ctx.appimage.as_deref().is_some_and(|s| !s.is_empty()) {
                return InstallMethod::AppImage;
            }
            if norm.contains("/linuxbrew/") || norm.contains("/Cellar/") {
                return InstallMethod::HomebrewFormula;
            }
            if (norm.starts_with("/usr/") && !norm.starts_with("/usr/local/"))
                || norm.starts_with("/bin/")
                || norm.starts_with("/sbin/")
                || norm.starts_with("/nix/store/")
                || norm.starts_with("/gnu/store/")
                || norm.starts_with("/run/current-system/")
            {
                return InstallMethod::DistroPackage;
            }
            InstallMethod::Direct
        }
        Platform::MacOs => {
            if norm.contains("/Cellar/") {
                return InstallMethod::HomebrewFormula;
            }
            if norm.contains("/Caskroom/") {
                return InstallMethod::HomebrewCask;
            }
            if ctx.homebrew_cask_present && is_macos_app_bundle_install(&norm, ctx.home.as_deref()) {
                return InstallMethod::HomebrewCask;
            }
            if norm.starts_with("/nix/store/") || norm.starts_with("/opt/local/") {
                return InstallMethod::DistroPackage;
            }
            InstallMethod::Direct
        }
        Platform::Windows => {
            let lower = norm.to_ascii_lowercase();
            for root in [ctx.scoop.as_deref(), ctx.scoop_global.as_deref()].into_iter().flatten() {
                let base = root.replace('\\', "/").to_ascii_lowercase();
                let base = base.trim_end_matches('/');
                if !base.is_empty()
                    && (lower.starts_with(&format!("{base}/apps/")) || lower.starts_with(&format!("{base}/shims/")))
                {
                    return InstallMethod::Scoop;
                }
            }
            if lower.contains("/scoop/apps/enquadre/") || lower.contains("/scoop/shims/") {
                return InstallMethod::Scoop;
            }
            InstallMethod::Direct
        }
    }
}

/// Release package format eligible for in-place updates on direct installs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePackage {
    WindowsInstaller { arch: &'static str },
    WindowsPortable { arch: &'static str },
    MacOsDmg { arch: &'static str },
    LinuxAppImage { arch: &'static str },
    LinuxTarball { arch: &'static str },
}

impl UpdatePackage {
    /// Exact release asset filename produced by `.github/workflows/release.yml`.
    pub fn asset_name(self, version: &super::Version) -> String {
        match self {
            Self::WindowsInstaller { arch } => format!("enquadre-{version}-windows-{arch}-Setup.exe"),
            Self::WindowsPortable { arch } => format!("enquadre-{version}-windows-{arch}-portable.zip"),
            Self::MacOsDmg { arch } => format!("enquadre-{version}-macos-{arch}.dmg"),
            Self::LinuxAppImage { arch } => format!("enquadre-{version}-linux-{arch}.AppImage"),
            Self::LinuxTarball { arch } => format!("enquadre-{version}-linux-{arch}.tar.xz"),
        }
    }
}

/// Returns the enclosing `*.app` bundle for `.../Foo.app/Contents/MacOS/Foo`.
pub fn macos_app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let bundle = contents_dir.parent()?;
    if bundle.extension().and_then(|ext| ext.to_str()) != Some("app") {
        return None;
    }
    Some(bundle.to_path_buf())
}

/// True when macOS launched the bundle from a read-only App Translocation mount.
pub fn is_app_translocated(path: &Path) -> bool {
    normalize_path(path).contains("/AppTranslocation/")
}

/// Pure selection of the matching release package for an in-place update.
pub fn detect_update_package(
    platform: Platform,
    rust_arch: &str,
    method: InstallMethod,
    exe: &Path,
    has_windows_uninstaller: bool,
) -> Option<UpdatePackage> {
    if method.is_managed() {
        return None;
    }
    match platform {
        Platform::Windows => {
            let arch = match rust_arch {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                _ => return None,
            };
            Some(if has_windows_uninstaller {
                UpdatePackage::WindowsInstaller { arch }
            } else {
                UpdatePackage::WindowsPortable { arch }
            })
        }
        Platform::MacOs => {
            let arch = match rust_arch {
                "aarch64" => "arm64",
                "x86_64" => "x64",
                _ => return None,
            };
            let bundle = macos_app_bundle(exe)?;
            if is_app_translocated(&bundle) {
                return None;
            }
            Some(UpdatePackage::MacOsDmg { arch })
        }
        Platform::Linux => {
            let arch = match rust_arch {
                "x86_64" => "amd64",
                "aarch64" => "arm64",
                _ => return None,
            };
            Some(if method == InstallMethod::AppImage {
                UpdatePackage::LinuxAppImage { arch }
            } else {
                UpdatePackage::LinuxTarball { arch }
            })
        }
    }
}

/// Detects the release package matching this running installation, or `None` for managed builds,
/// unsupported architectures, or macOS copies outside a writable app bundle.
pub fn update_package() -> Option<UpdatePackage> {
    let exe = std::env::current_exe().ok()?;
    let has_uninstaller = exe.parent().is_some_and(|dir| dir.join("Uninstall.exe").is_file());
    detect_update_package(
        Platform::current(),
        std::env::consts::ARCH,
        install_method(),
        &exe,
        has_uninstaller,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn detects_linux_install_methods() {
        let plain = InstallContext::default();
        assert_eq!(
            detect_install_method(Platform::Linux, Path::new("/home/me/.local/bin/Enquadre"), &plain),
            InstallMethod::Direct
        );
        assert_eq!(
            detect_install_method(Platform::Linux, Path::new("/usr/local/bin/Enquadre"), &plain),
            InstallMethod::Direct
        );
        assert_eq!(
            detect_install_method(Platform::Linux, Path::new("/usr/bin/Enquadre"), &plain),
            InstallMethod::DistroPackage
        );
        assert_eq!(
            detect_install_method(Platform::Linux, Path::new("/nix/store/abc-enquadre/bin/Enquadre"), &plain),
            InstallMethod::DistroPackage
        );
        assert_eq!(
            detect_install_method(Platform::Linux, Path::new("/app/bin/Enquadre"), &plain),
            InstallMethod::Flatpak
        );

        let flatpak_env = InstallContext { flatpak_id: Some("dev.micr.enquadre".into()), ..Default::default() };
        assert_eq!(
            detect_install_method(Platform::Linux, Path::new("/tmp/Enquadre"), &flatpak_env),
            InstallMethod::Flatpak
        );

        let flatpak_file = InstallContext { flatpak_info_exists: true, ..Default::default() };
        assert_eq!(
            detect_install_method(Platform::Linux, Path::new("/tmp/Enquadre"), &flatpak_file),
            InstallMethod::Flatpak
        );

        let snap_env = InstallContext { snap: Some("/snap/enquadre/1".into()), ..Default::default() };
        assert_eq!(
            detect_install_method(Platform::Linux, Path::new("/tmp/Enquadre"), &snap_env),
            InstallMethod::Snap
        );

        let appimage_env = InstallContext {
            appimage: Some("/home/me/Applications/Enquadre.AppImage".into()),
            ..Default::default()
        };
        assert_eq!(
            detect_install_method(Platform::Linux, Path::new("/tmp/.mount_Enquadre/Enquadre"), &appimage_env),
            InstallMethod::AppImage
        );
        assert!(!InstallMethod::AppImage.is_managed());
        assert!(InstallMethod::Flatpak.is_managed());
        assert!(InstallMethod::DistroPackage.is_managed());
    }

    #[test]
    fn detects_macos_install_methods_with_real_caskroom_dir() {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let temp_prefix = std::env::temp_dir().join(format!("enquadre-brew-{}-{nonce}", std::process::id()));
        let old_cask_dir = temp_prefix.join("Caskroom").join("enquadre").join("0.1.1");
        std::fs::create_dir_all(&old_cask_dir).unwrap();

        // A stale Caskroom directory for an older version must not claim the running 0.1.2 copy.
        assert!(!has_homebrew_cask_version(std::slice::from_ref(&temp_prefix), "0.1.2"));

        // Matching version directory with Enquadre.app still unmoved inside Caskroom does not claim /Applications.
        let matching_dir = temp_prefix.join("Caskroom").join("enquadre").join("0.1.2");
        let unmoved_app = matching_dir.join("Enquadre.app");
        std::fs::create_dir_all(&unmoved_app).unwrap();
        assert!(!has_homebrew_cask_version(std::slice::from_ref(&temp_prefix), "0.1.2"));

        // Once Homebrew moves Enquadre.app out into /Applications, the version dir matches.
        std::fs::remove_dir_all(&unmoved_app).unwrap();
        assert!(has_homebrew_cask_version(std::slice::from_ref(&temp_prefix), "0.1.2"));

        let brew_ctx = InstallContext {
            home: Some(PathBuf::from("/Users/alice")),
            homebrew_cask_present: has_homebrew_cask_version(std::slice::from_ref(&temp_prefix), "0.1.2"),
            ..Default::default()
        };
        assert_eq!(
            detect_install_method(
                Platform::MacOs,
                Path::new("/Applications/Enquadre.app/Contents/MacOS/Enquadre"),
                &brew_ctx,
            ),
            InstallMethod::HomebrewCask
        );
        assert_eq!(InstallMethod::HomebrewCask.upgrade_command(), Some("brew upgrade --cask enquadre"));
        // A local dev binary on a machine that also has Homebrew Cask installed stays Direct.
        assert_eq!(
            detect_install_method(
                Platform::MacOs,
                Path::new("/Users/alice/src/enquadre/target/debug/Enquadre"),
                &brew_ctx,
            ),
            InstallMethod::Direct
        );

        std::fs::remove_dir_all(&temp_prefix).unwrap();
        assert!(!has_homebrew_cask_version(&[temp_prefix], "0.1.2"));

        // Plain DMG drag-install to /Applications with no Caskroom entry is Direct.
        let dmg_ctx = InstallContext {
            home: Some(PathBuf::from("/Users/alice")),
            homebrew_cask_present: false,
            ..Default::default()
        };
        assert_eq!(
            detect_install_method(
                Platform::MacOs,
                Path::new("/Applications/Enquadre.app/Contents/MacOS/Enquadre"),
                &dmg_ctx,
            ),
            InstallMethod::Direct
        );
        // Caskroom executable is HomebrewCask; Cellar executable is HomebrewFormula.
        assert_eq!(
            detect_install_method(
                Platform::MacOs,
                Path::new("/opt/homebrew/Caskroom/enquadre/0.1.2/Enquadre.app/Contents/MacOS/Enquadre"),
                &dmg_ctx,
            ),
            InstallMethod::HomebrewCask
        );
        assert_eq!(
            detect_install_method(
                Platform::MacOs,
                Path::new("/opt/homebrew/Cellar/enquadre/0.1.2/bin/Enquadre"),
                &dmg_ctx,
            ),
            InstallMethod::HomebrewFormula
        );
        assert_eq!(InstallMethod::HomebrewFormula.upgrade_command(), Some("brew upgrade enquadre"));
    }

    #[test]
    fn detects_windows_install_methods() {
        let plain = InstallContext::default();
        assert_eq!(
            detect_install_method(
                Platform::Windows,
                Path::new(r"C:\Users\me\AppData\Local\Programs\Enquadre\Enquadre.exe"),
                &plain,
            ),
            InstallMethod::Direct
        );
        assert_eq!(
            detect_install_method(Platform::Windows, Path::new(r"D:\Portable\Enquadre\Enquadre.exe"), &plain),
            InstallMethod::Direct
        );
        // Default Scoop location without SCOOP env var set.
        assert_eq!(
            detect_install_method(
                Platform::Windows,
                Path::new(r"C:\Users\me\scoop\apps\enquadre\0.1.2\Enquadre.exe"),
                &plain,
            ),
            InstallMethod::Scoop
        );
        // Custom SCOOP root via env var, including Windows verbatim \\?\ paths from canonicalize().
        let custom_scoop = InstallContext { scoop: Some(r"D:\Tools\MyScoop".into()), ..Default::default() };
        assert_eq!(
            detect_install_method(
                Platform::Windows,
                Path::new(r"d:\tools\myscoop\apps\enquadre\current\Enquadre.exe"),
                &custom_scoop,
            ),
            InstallMethod::Scoop
        );
        assert_eq!(
            detect_install_method(
                Platform::Windows,
                Path::new(r"\\?\D:\Tools\MyScoop\apps\enquadre\0.1.2\Enquadre.exe"),
                &custom_scoop,
            ),
            InstallMethod::Scoop
        );
        assert!(InstallMethod::Scoop.is_managed());
    }

}
