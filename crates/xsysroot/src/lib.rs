//! `xsysroot` — Unified cross-platform sysroot manager and facade library.
//!
//! Re-exports all platform sysroot crates (`xdroid`, `xmac`, `xios`, `xlinux`, `xohos`, `xwindows`)
//! alongside shared utilities in `xsysroot-core` and unified target parsing from `xtarget`.
//!
//! # Unified Facade
//!
//! Upper-layer build orchestrators (such as `xforge`) can call [`resolve_sysroot`] directly
//! with any target triple or shorthand accepted by [`xtarget::Target::parse_loose`].
//! Use [`plan_sysroot_provider`] for zero-I/O routing and diagnostics.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub use xdroid;
pub use xios;
pub use xlinux;
pub use xmac;
pub use xohos;
pub use xsysroot_core as core;
pub use xtarget;
pub use xwindows;

use xtarget::{Libc, Target, TargetOs};

/// Returns the current `xsysroot` crate version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Sysroot provider selected by [`plan_sysroot_provider`] for a target triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SysrootProvider {
    /// Linux glibc (Debian) or musl (Alpine) sysroot managed by [`xlinux`].
    Linux,
    /// macOS SDK managed by [`xmac`].
    MacOs,
    /// iOS / iOS Simulator SDK managed by [`xios`].
    Ios,
    /// Android NDK sysroot managed by [`xdroid`].
    Android,
    /// OpenHarmony SDK sysroot managed by [`xohos`].
    Ohos,
    /// Windows MSVC or MinGW/UCRT sysroot managed by [`xwindows`].
    Windows,
    /// Target does not require an external OS sysroot (e.g. WebAssembly, bare-metal, UEFI, GPU).
    None,
}

impl SysrootProvider {
    /// Short lowercase identifier for display and diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "xlinux",
            Self::MacOs => "xmac",
            Self::Ios => "xios",
            Self::Android => "xdroid",
            Self::Ohos => "xohos",
            Self::Windows => "xwindows",
            Self::None => "none",
        }
    }
}

/// Options controlling [`resolve_sysroot`].
#[derive(Debug, Clone, Default)]
pub struct ResolveOptions {
    /// Explicit LLVM `clang` binary path used when generating compiler wrappers
    /// (auto-discovered via [`xsysroot_core::resolve_clang`] if `None`).
    pub clang_bin: Option<PathBuf>,
    /// Optional cache root override (defaults to each platform crate's `~/.cache/x<platform>`).
    pub cache_dir: Option<PathBuf>,
    /// Optional output directory override for splatted sysroots and `bin/` wrappers.
    pub output_dir: Option<PathBuf>,
    /// Custom macOS/iOS SDK directory, `Xcode.app`, `CommandLineTools`, or `Xcode.xip` path.
    pub apple_sdk: Option<PathBuf>,
    /// Custom local Windows MSVC sysroot directory override (`crt/`+`sdk/` or `/winsysroot`).
    pub msvc_sdk: Option<PathBuf>,
    /// Custom local Android NDK directory (`$ANDROID_NDK_HOME`) or NDK `.zip` archive override.
    pub android_ndk: Option<PathBuf>,
    /// Custom local OpenHarmony SDK archive (`native-*.zip` or `ohos-sdk-*.tar.gz`) override.
    pub ohos_sdk: Option<PathBuf>,
    /// Generic custom sysroot directory override (primarily for Linux targets).
    pub sysroot: Option<PathBuf>,
    /// Accept Microsoft's Windows SDK / MSVC license without interactive prompt.
    pub accept_ms_license: bool,
    /// Accept Apple's Software License Agreement without interactive prompt.
    pub accept_apple_license: bool,
    /// Accept Google's Android SDK License Agreement without interactive prompt.
    pub accept_android_license: bool,
    /// Emit verbose diagnostic output to stderr.
    pub verbose: bool,
}

/// A resolved target sysroot and its ready-to-invoke compiler/linker wrappers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSysroot {
    /// Normalized target parsed via [`xtarget::Target::parse_loose`].
    pub target: Target,
    /// Root directory of the target sysroot or SDK (e.g. `.../sysroot` or `.../MacOSX.sdk`).
    pub sysroot_dir: PathBuf,
    /// Directory containing generated compiler/linker wrapper scripts (`.../bin`).
    pub bin_dir: PathBuf,
    /// Primary C compiler wrapper (or `clang-cl` wrapper for Windows MSVC).
    pub cc: PathBuf,
    /// Primary C++ compiler wrapper (`clang++` or `clang-cl`), if available.
    pub cxx: Option<PathBuf>,
    /// Primary linker wrapper (e.g. `lld-link` wrapper for Windows MSVC, or `cc` wrapper elsewhere).
    pub linker: Option<PathBuf>,
    /// Apple `SDKROOT` path (`MacOSX.sdk`, `iPhoneOS.sdk`, `iPhoneSimulator.sdk`), when applicable.
    pub sdkroot: Option<PathBuf>,
    /// Human-readable one-line summary of the resolved sysroot.
    pub summary: String,
}

/// Pure, zero-I/O planning function: parses `target` via [`xtarget::Target::parse_loose`] and
/// selects the backing [`SysrootProvider`] without touching disk or network.
///
/// # Freestanding / bare-metal convention
///
/// Targets that do not require an external OS sysroot (`WasmFreestanding`, `Wasi`,
/// `Emscripten`, `BareMetal`, `Uefi`, `Gpu`) return `Ok((parsed, SysrootProvider::None))`.
/// Callers such as `xforge` can inspect this variant to skip [`resolve_sysroot`] and invoke
/// the host compiler directly.
///
/// Targets whose OS has no managed sysroot provider (such as BSDs or niche RTOSes) return `Err`.
pub fn plan_sysroot_provider(target: &str) -> Result<(Target, SysrootProvider), String> {
    let parsed = Target::parse_loose(target).map_err(|e| e.to_string())?;
    let provider = match (parsed.os(), parsed.libc()) {
        (TargetOs::Linux, Libc::Glibc | Libc::Musl) => SysrootProvider::Linux,
        (TargetOs::Linux, _) => {
            return Err(format!(
                "unsupported Linux libc for `{parsed}` (xsysroot supports glibc and musl)"
            ));
        }
        (TargetOs::MacOs, _) => SysrootProvider::MacOs,
        (TargetOs::Ios, _) => SysrootProvider::Ios,
        (TargetOs::Android, _) => SysrootProvider::Android,
        (TargetOs::Ohos, _) => SysrootProvider::Ohos,
        (TargetOs::Windows, _) => SysrootProvider::Windows,
        (
            TargetOs::WasmFreestanding
            | TargetOs::Wasi
            | TargetOs::Emscripten
            | TargetOs::BareMetal
            | TargetOs::Uefi
            | TargetOs::Gpu,
            _,
        ) => SysrootProvider::None,
        (other, _) => {
            return Err(format!(
                "no managed sysroot provider for target `{parsed}` (os: {})",
                other.as_str()
            ));
        }
    };
    Ok((parsed, provider))
}

/// Resolves, caches/splats (when missing), and returns a [`ResolvedSysroot`] for `target`.
///
/// # Routing & caching
///
/// 1. Parses `target` via [`plan_sysroot_provider`] (`xtarget::Target::parse_loose`) and
///    dispatches to `xlinux`, `xmac`, `xios`, `xdroid`, `xohos`, or `xwindows`.
/// 2. If the target sysroot and its compiler wrapper already exist in the resolved output
///    directory, reuses them immediately without downloading or re-splatting.
/// 3. If a local SDK / NDK override (`apple_sdk`, `msvc_sdk`, `android_ndk`, `ohos_sdk`,
///    `sysroot`) is provided (or `ANDROID_NDK_HOME` / `ANDROID_NDK_ROOT` is set for Android),
///    reuses it directly and only generates missing wrappers, skipping remote downloads and
///    vendor license prompts.
///
/// # Targets without an external OS sysroot
///
/// Targets mapped to [`SysrootProvider::None`] (such as `wasm32-unknown-unknown`,
/// `wasm32-wasip1`, `thumbv7em-none-eabihf`, `x86_64-unknown-uefi`, or GPU targets) return
/// `Err(...)` explaining that no external OS sysroot is required. Call [`plan_sysroot_provider`]
/// first if you want to branch without treating `SysrootProvider::None` as an error.
pub fn resolve_sysroot(target: &str, opts: &ResolveOptions) -> Result<ResolvedSysroot, String> {
    let (parsed, provider) = plan_sysroot_provider(target)?;
    match provider {
        SysrootProvider::Linux => resolve_linux(parsed, opts),
        SysrootProvider::MacOs => resolve_macos(parsed, opts),
        SysrootProvider::Ios => resolve_ios(parsed, opts),
        SysrootProvider::Android => resolve_android(parsed, opts),
        SysrootProvider::Ohos => resolve_ohos(parsed, opts),
        SysrootProvider::Windows => resolve_windows(parsed, opts),
        SysrootProvider::None => Err(format!(
            "target `{parsed}` ({}) does not require an external OS sysroot \
             (use the host compiler directly or check `plan_sysroot_provider` first)",
            parsed.os().as_str()
        )),
    }
}

fn find_wrapper(bin_dir: &Path, name: &str) -> Option<PathBuf> {
    let primary = xsysroot_core::wrapper_path(bin_dir, name);
    if primary.is_file() {
        return Some(primary);
    }
    let plain = bin_dir.join(name);
    if plain.is_file() {
        return Some(plain);
    }
    None
}

fn resolve_clang_pair(clang: &Path) -> (String, String) {
    let clang_dir = clang.parent().unwrap_or_else(|| Path::new(""));
    let clangxx = clang_dir.join(if cfg!(windows) {
        "clang++.exe"
    } else {
        "clang++"
    });
    let clang_str = clang.display().to_string();
    let clangxx_str = if clangxx.is_file() {
        clangxx.display().to_string()
    } else {
        clang_str.clone()
    };
    (clang_str, clangxx_str)
}

fn resolve_linux(parsed: Target, opts: &ResolveOptions) -> Result<ResolvedSysroot, String> {
    if let Some(custom_sysroot) = &opts.sysroot {
        if !custom_sysroot.is_dir() {
            return Err(format!(
                "custom sysroot directory does not exist: {}",
                custom_sysroot.display()
            ));
        }
        let cache_dir = opts
            .cache_dir
            .clone()
            .unwrap_or_else(xlinux::splat::default_cache_dir);
        let output_dir = opts
            .output_dir
            .clone()
            .unwrap_or_else(|| cache_dir.join("custom").join(parsed.as_str()));
        let bin_dir = output_dir.join("bin");
        let cc_name = format!("{}-clang", parsed.as_str());
        let cxx_name = format!("{}-clang++", parsed.as_str());

        let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
        fs::create_dir_all(&bin_dir)
            .map_err(|e| format!("failed creating {}: {e}", bin_dir.display()))?;
        let (clang_str, clangxx_str) = resolve_clang_pair(&clang);
        let sysroot_str = custom_sysroot.display().to_string();
        let args = format!(
            "--target={} --sysroot=\"{sysroot_str}\" -fuse-ld=lld",
            parsed.as_str()
        );
        xsysroot_core::write_clang_wrapper(&bin_dir, &cc_name, &clang_str, &args)?;
        xsysroot_core::write_clang_wrapper(&bin_dir, &cxx_name, &clangxx_str, &args)?;

        let cc = find_wrapper(&bin_dir, &cc_name)
            .ok_or_else(|| format!("missing wrapper `{cc_name}` in {}", bin_dir.display()))?;
        let cxx = find_wrapper(&bin_dir, &cxx_name);
        let summary = format!("xlinux custom sysroot ({})", custom_sysroot.display());
        return Ok(ResolvedSysroot {
            target: parsed,
            sysroot_dir: custom_sysroot.clone(),
            bin_dir,
            linker: Some(cc.clone()),
            cc,
            cxx,
            sdkroot: None,
            summary,
        });
    }

    let linux_target = xlinux::target::LinuxTarget::from_xtarget(&parsed)?;
    let glibc = parsed
        .qualifier()
        .and_then(|q| q.glibc.clone())
        .unwrap_or_else(|| xlinux::target::DEFAULT_GLIBC.to_string());
    let cache_dir = opts
        .cache_dir
        .clone()
        .unwrap_or_else(xlinux::splat::default_cache_dir);
    let output_dir = opts
        .output_dir
        .clone()
        .unwrap_or_else(|| xlinux::splat::default_splat_dir(&cache_dir, &linux_target, &glibc));
    let sysroot_dir = output_dir.join("sysroot");
    let bin_dir = output_dir.join("bin");
    let cc_name = format!("{}-clang", linux_target.triple);
    let cxx_name = format!("{}-clang++", linux_target.triple);

    if find_wrapper(&bin_dir, &cc_name).is_none() || !sysroot_dir.is_dir() {
        if sysroot_dir.is_dir() {
            let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
            xlinux::splat::generate_wrappers(&bin_dir, &sysroot_dir, &linux_target, &clang)?;
        } else {
            xlinux::splat::run_splat(&xlinux::splat::SplatOptions {
                target: linux_target.clone(),
                glibc: glibc.clone(),
                output_dir: output_dir.clone(),
                cache_dir,
                clang_bin: opts.clang_bin.clone(),
                verbose: opts.verbose,
            })?;
        }
    }

    let cc = find_wrapper(&bin_dir, &cc_name).ok_or_else(|| {
        format!(
            "missing xlinux wrapper `{cc_name}` in {}",
            bin_dir.display()
        )
    })?;
    let cxx = find_wrapper(&bin_dir, &cxx_name);
    let abi_note = match linux_target.libc {
        xlinux::target::Libc::Musl => "musl".to_string(),
        xlinux::target::Libc::Gnu => format!("glibc {glibc}"),
    };
    let summary = format!("xlinux ({abi_note}, {})", sysroot_dir.display());
    Ok(ResolvedSysroot {
        target: parsed,
        sysroot_dir,
        bin_dir,
        linker: Some(cc.clone()),
        cc,
        cxx,
        sdkroot: None,
        summary,
    })
}

fn resolve_macos(parsed: Target, opts: &ResolveOptions) -> Result<ResolvedSysroot, String> {
    let cache_dir = opts
        .cache_dir
        .clone()
        .unwrap_or_else(xmac::splat::default_cache_dir);
    let output_dir = opts
        .output_dir
        .clone()
        .unwrap_or_else(|| xmac::splat::default_splat_dir(&cache_dir));
    let bin_dir = output_dir.join("bin");
    let cc_name = format!("{}-clang", parsed.as_str());
    let cxx_name = format!("{}-clang++", parsed.as_str());

    let sdk_dir = if let Some(custom_sdk) = &opts.apple_sdk {
        let resolved_sdk = xmac::splat::resolve_local_macos_sdk(custom_sdk)?;
        let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
        xmac::splat::generate_wrappers(&bin_dir, &resolved_sdk, &clang)?;
        resolved_sdk
    } else {
        let managed_sdk = output_dir.join("MacOSX.sdk");
        if find_wrapper(&bin_dir, &cc_name).is_none() || !managed_sdk.is_dir() {
            if managed_sdk.is_dir() {
                let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
                xmac::splat::generate_wrappers(&bin_dir, &managed_sdk, &clang)?;
            } else {
                xmac::splat::run_splat(&xmac::splat::SplatOptions {
                    product_id: None,
                    from: None,
                    output_dir: output_dir.clone(),
                    cache_dir,
                    clang_bin: opts.clang_bin.clone(),
                    accept_license: opts.accept_apple_license
                        || env::var("XMAC_ACCEPT_LICENSE").is_ok(),
                    verbose: opts.verbose,
                })?;
            }
        }
        managed_sdk
    };

    let cc = find_wrapper(&bin_dir, &cc_name)
        .ok_or_else(|| format!("missing xmac wrapper `{cc_name}` in {}", bin_dir.display()))?;
    let cxx = find_wrapper(&bin_dir, &cxx_name);
    let summary = format!("xmac ({})", sdk_dir.display());
    Ok(ResolvedSysroot {
        target: parsed,
        sysroot_dir: sdk_dir.clone(),
        bin_dir,
        linker: Some(cc.clone()),
        cc,
        cxx,
        sdkroot: Some(sdk_dir),
        summary,
    })
}

fn resolve_ios(parsed: Target, opts: &ResolveOptions) -> Result<ResolvedSysroot, String> {
    let cache_dir = opts
        .cache_dir
        .clone()
        .unwrap_or_else(xios::splat::default_cache_dir);
    let output_dir = opts
        .output_dir
        .clone()
        .unwrap_or_else(|| xios::splat::default_splat_dir(&cache_dir));
    let bin_dir = output_dir.join("bin");
    let is_sim = parsed.is_apple_simulator() || parsed.as_str() == "x86_64-apple-ios";
    let sdk_name = if is_sim {
        "iPhoneSimulator.sdk"
    } else {
        "iPhoneOS.sdk"
    };
    let sdk_dir = output_dir.join(sdk_name);
    let cc_name = format!("{}-clang", parsed.as_str());
    let cxx_name = format!("{}-clang++", parsed.as_str());
    let min_ios = parsed
        .qualifier()
        .and_then(|q| q.min_os_version.clone())
        .unwrap_or_else(|| xios::splat::DEFAULT_MIN_IOS.to_string());

    if find_wrapper(&bin_dir, &cc_name).is_none() || !sdk_dir.is_dir() {
        let device_sdk = output_dir.join("iPhoneOS.sdk");
        let sim_sdk = output_dir.join("iPhoneSimulator.sdk");
        if sdk_dir.is_dir() && device_sdk.is_dir() {
            let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
            xios::splat::generate_wrappers(
                &bin_dir,
                &device_sdk,
                is_sim.then_some(sim_sdk.as_path()),
                &clang,
                &min_ios,
            )?;
        } else {
            xios::splat::run_splat(&xios::splat::SplatOptions {
                from: opts.apple_sdk.clone(),
                output_dir: output_dir.clone(),
                min_ios,
                include_simulator: is_sim,
                clang_bin: opts.clang_bin.clone(),
                verbose: opts.verbose,
            })?;
        }
    }

    let cc = find_wrapper(&bin_dir, &cc_name)
        .ok_or_else(|| format!("missing xios wrapper `{cc_name}` in {}", bin_dir.display()))?;
    let cxx = find_wrapper(&bin_dir, &cxx_name);
    let summary = format!("xios ({sdk_name}, {})", sdk_dir.display());
    Ok(ResolvedSysroot {
        target: parsed,
        sysroot_dir: sdk_dir.clone(),
        bin_dir,
        linker: Some(cc.clone()),
        cc,
        cxx,
        sdkroot: Some(sdk_dir),
        summary,
    })
}

fn resolve_android(parsed: Target, opts: &ResolveOptions) -> Result<ResolvedSysroot, String> {
    let api_level = parsed
        .qualifier()
        .and_then(|q| q.android_api)
        .unwrap_or(xdroid::ndk::DEFAULT_API_LEVEL);
    let cache_dir = opts
        .cache_dir
        .clone()
        .unwrap_or_else(xdroid::splat::default_cache_dir);
    let output_dir = opts
        .output_dir
        .clone()
        .unwrap_or_else(|| xdroid::splat::default_splat_dir(&cache_dir));
    let bin_dir = output_dir.join("bin");
    let clang_prefix = if parsed.as_str() == "armv7-linux-androideabi" {
        "armv7a-linux-androideabi"
    } else {
        parsed.as_str()
    };
    let cc_name = format!("{clang_prefix}{api_level}-clang");
    let cxx_name = format!("{clang_prefix}{api_level}-clang++");

    let local_source = opts
        .android_ndk
        .clone()
        .or_else(xdroid::splat::detect_local_ndk);

    let sysroot_dir = if let Some(from_path) = &local_source {
        if from_path.is_dir() {
            let local_sysroot = xdroid::splat::resolve_local_ndk_sysroot(from_path)?;
            let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
            xdroid::splat::generate_wrappers(&bin_dir, &local_sysroot, &clang, api_level)?;
            local_sysroot
        } else {
            let managed_sysroot = output_dir.join("sysroot");
            if find_wrapper(&bin_dir, &cc_name).is_none() || !managed_sysroot.is_dir() {
                if managed_sysroot.is_dir() {
                    let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
                    xdroid::splat::generate_wrappers(
                        &bin_dir,
                        &managed_sysroot,
                        &clang,
                        api_level,
                    )?;
                } else {
                    xdroid::splat::run_splat(&xdroid::splat::SplatOptions {
                        ndk_version: xdroid::ndk::DEFAULT_NDK_VERSION.to_string(),
                        api_level,
                        from: Some(from_path.clone()),
                        output_dir: output_dir.clone(),
                        cache_dir,
                        clang_bin: opts.clang_bin.clone(),
                        accept_license: opts.accept_android_license
                            || env::var("XDROID_ACCEPT_LICENSE").is_ok(),
                        verbose: opts.verbose,
                    })?;
                }
            }
            managed_sysroot
        }
    } else {
        let managed_sysroot = output_dir.join("sysroot");
        if find_wrapper(&bin_dir, &cc_name).is_none() || !managed_sysroot.is_dir() {
            if managed_sysroot.is_dir() {
                let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
                xdroid::splat::generate_wrappers(&bin_dir, &managed_sysroot, &clang, api_level)?;
            } else {
                xdroid::splat::run_splat(&xdroid::splat::SplatOptions {
                    ndk_version: xdroid::ndk::DEFAULT_NDK_VERSION.to_string(),
                    api_level,
                    from: None,
                    output_dir: output_dir.clone(),
                    cache_dir,
                    clang_bin: opts.clang_bin.clone(),
                    accept_license: opts.accept_android_license
                        || env::var("XDROID_ACCEPT_LICENSE").is_ok(),
                    verbose: opts.verbose,
                })?;
            }
        }
        managed_sysroot
    };

    let cc = find_wrapper(&bin_dir, &cc_name).ok_or_else(|| {
        format!(
            "missing xdroid wrapper `{cc_name}` in {}",
            bin_dir.display()
        )
    })?;
    let cxx = find_wrapper(&bin_dir, &cxx_name);
    let summary = format!("xdroid (API {api_level}, {})", sysroot_dir.display());
    Ok(ResolvedSysroot {
        target: parsed,
        sysroot_dir,
        bin_dir,
        linker: Some(cc.clone()),
        cc,
        cxx,
        sdkroot: None,
        summary,
    })
}

fn resolve_ohos(parsed: Target, opts: &ResolveOptions) -> Result<ResolvedSysroot, String> {
    let cache_dir = opts
        .cache_dir
        .clone()
        .unwrap_or_else(xohos::splat::default_cache_dir);
    let output_dir = opts
        .output_dir
        .clone()
        .unwrap_or_else(|| xohos::splat::default_splat_dir(&cache_dir));
    let sysroot_dir = output_dir.join("sysroot");
    let resource_dir = output_dir.join("resource-dir");
    let bin_dir = output_dir.join("bin");
    let cc_name = format!("{}-clang", parsed.as_str());
    let cxx_name = format!("{}-clang++", parsed.as_str());

    if find_wrapper(&bin_dir, &cc_name).is_none() || !sysroot_dir.is_dir() {
        if sysroot_dir.is_dir() {
            let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
            xohos::splat::generate_wrappers(&bin_dir, &sysroot_dir, &resource_dir, &clang)?;
        } else {
            xohos::splat::run_splat(&xohos::splat::SplatOptions {
                version: xohos::sdk::DEFAULT_OHOS_VERSION.to_string(),
                from: opts.ohos_sdk.clone(),
                output_dir: output_dir.clone(),
                cache_dir,
                clang_bin: opts.clang_bin.clone(),
                verbose: opts.verbose,
            })?;
        }
    }

    let cc = find_wrapper(&bin_dir, &cc_name)
        .ok_or_else(|| format!("missing xohos wrapper `{cc_name}` in {}", bin_dir.display()))?;
    let cxx = find_wrapper(&bin_dir, &cxx_name);
    let summary = format!(
        "xohos ({}, {})",
        xohos::sdk::DEFAULT_OHOS_VERSION,
        sysroot_dir.display()
    );
    Ok(ResolvedSysroot {
        target: parsed,
        sysroot_dir,
        bin_dir,
        linker: Some(cc.clone()),
        cc,
        cxx,
        sdkroot: None,
        summary,
    })
}

fn resolve_windows(parsed: Target, opts: &ResolveOptions) -> Result<ResolvedSysroot, String> {
    let win_target = xwindows::target::WindowsTarget::from_xtarget(&parsed)?;
    let cache_dir = opts
        .cache_dir
        .clone()
        .unwrap_or_else(xwindows::splat::default_cache_dir);
    let triple = win_target.triple();

    if win_target.abi == xwindows::target::WindowsAbi::Msvc {
        let primary_wrapper = format!("{triple}-clang-cl");
        let linker_wrapper = format!("{triple}-lld-link");

        let (sysroot_dir, bin_dir) = if let Some(custom_msvc) = &opts.msvc_sdk {
            let (preserve_ms_arch, use_winsysroot) =
                xwindows::splat::detect_local_msvc_layout(custom_msvc).ok_or_else(|| {
                    format!(
                        "custom msvc_sdk `{}` does not contain a recognized MSVC layout \
                         (`crt/` + `sdk/` or `VC/` + `Windows Kits/`)",
                        custom_msvc.display()
                    )
                })?;
            let bin_dir = opts
                .output_dir
                .clone()
                .unwrap_or_else(|| custom_msvc.clone())
                .join("bin");
            let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
            xwindows::splat::generate_msvc_wrappers(
                &bin_dir,
                custom_msvc,
                win_target,
                preserve_ms_arch,
                use_winsysroot,
                &clang,
            )?;
            (custom_msvc.clone(), bin_dir)
        } else {
            let output_dir = opts
                .output_dir
                .clone()
                .unwrap_or_else(|| xwindows::splat::default_splat_dir(&cache_dir, win_target));
            let bin_dir = output_dir.join("bin");
            let layout = xwindows::splat::detect_local_msvc_layout(&output_dir);

            if find_wrapper(&bin_dir, &primary_wrapper).is_none() || layout.is_none() {
                if let Some((preserve_ms_arch, use_winsysroot)) = layout {
                    let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
                    xwindows::splat::generate_msvc_wrappers(
                        &bin_dir,
                        &output_dir,
                        win_target,
                        preserve_ms_arch,
                        use_winsysroot,
                        &clang,
                    )?;
                } else {
                    let mut splat_opts = xwindows::splat::SplatOptions::for_target(win_target);
                    splat_opts.cache_dir = cache_dir;
                    splat_opts.output_dir = output_dir.clone();
                    splat_opts.clang_bin = opts.clang_bin.clone();
                    splat_opts.accept_license =
                        opts.accept_ms_license || env::var("XWINDOWS_ACCEPT_LICENSE").is_ok();
                    splat_opts.verbose = opts.verbose;
                    xwindows::splat::run_splat(&splat_opts)?;
                }
            }
            (output_dir, bin_dir)
        };

        let cc = find_wrapper(&bin_dir, &primary_wrapper).ok_or_else(|| {
            format!(
                "missing xwindows wrapper `{primary_wrapper}` in {}",
                bin_dir.display()
            )
        })?;
        let linker = find_wrapper(&bin_dir, &linker_wrapper);
        let summary = format!("xwindows MSVC ({})", sysroot_dir.display());
        return Ok(ResolvedSysroot {
            target: parsed,
            sysroot_dir,
            bin_dir,
            cxx: Some(cc.clone()),
            cc,
            linker,
            sdkroot: None,
            summary,
        });
    }

    // MinGW / UCRT (`*-pc-windows-gnullvm` or `*-pc-windows-gnu`).
    let output_dir = opts
        .output_dir
        .clone()
        .unwrap_or_else(|| xwindows::splat::default_splat_dir(&cache_dir, win_target));
    let sysroot_dir = output_dir.join("sysroot");
    let bin_dir = output_dir.join("bin");
    let cc_name = format!("{triple}-clang");
    let cxx_name = format!("{triple}-clang++");

    if find_wrapper(&bin_dir, &cc_name).is_none() || !sysroot_dir.is_dir() {
        if sysroot_dir.is_dir() {
            let clang = xsysroot_core::resolve_clang(opts.clang_bin.as_deref())?;
            xwindows::splat::generate_mingw_wrappers(&bin_dir, &sysroot_dir, win_target, &clang)?;
        } else {
            let mut splat_opts = xwindows::splat::SplatOptions::for_target(win_target);
            splat_opts.cache_dir = cache_dir;
            splat_opts.output_dir = output_dir.clone();
            splat_opts.clang_bin = opts.clang_bin.clone();
            splat_opts.verbose = opts.verbose;
            xwindows::splat::run_splat(&splat_opts)?;
        }
    }

    let cc = find_wrapper(&bin_dir, &cc_name).ok_or_else(|| {
        format!(
            "missing xwindows wrapper `{cc_name}` in {}",
            bin_dir.display()
        )
    })?;
    let cxx = find_wrapper(&bin_dir, &cxx_name);
    let summary = format!("xwindows MinGW/UCRT ({})", sysroot_dir.display());
    Ok(ResolvedSysroot {
        target: parsed,
        sysroot_dir,
        bin_dir,
        linker: Some(cc.clone()),
        cc,
        cxx,
        sdkroot: None,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_sysroot_providers_across_all_platforms() {
        let cases = [
            // Linux glibc & musl (including glibc version suffix and shorthands)
            ("x86_64-unknown-linux-gnu", SysrootProvider::Linux),
            ("x86_64-unknown-linux-gnu.2.31", SysrootProvider::Linux),
            ("aarch64-unknown-linux-musl", SysrootProvider::Linux),
            ("linux", SysrootProvider::Linux),
            ("musl", SysrootProvider::Linux),
            // macOS
            ("aarch64-apple-darwin", SysrootProvider::MacOs),
            ("x86_64-apple-darwin", SysrootProvider::MacOs),
            ("macos", SysrootProvider::MacOs),
            // iOS & iOS Simulator
            ("aarch64-apple-ios", SysrootProvider::Ios),
            ("aarch64-apple-ios-sim", SysrootProvider::Ios),
            ("aarch64-apple-ios16.0-sim", SysrootProvider::Ios),
            ("x86_64-apple-ios", SysrootProvider::Ios),
            ("ios-sim", SysrootProvider::Ios),
            // Android + API level
            ("aarch64-linux-android", SysrootProvider::Android),
            ("aarch64-linux-android28", SysrootProvider::Android),
            ("armv7-linux-androideabi24", SysrootProvider::Android),
            ("android", SysrootProvider::Android),
            // OpenHarmony
            ("aarch64-unknown-linux-ohos", SysrootProvider::Ohos),
            ("ohos", SysrootProvider::Ohos),
            // Windows MSVC / gnullvm / gnu
            ("x86_64-pc-windows-msvc", SysrootProvider::Windows),
            ("aarch64-pc-windows-msvc", SysrootProvider::Windows),
            ("x86_64-pc-windows-gnullvm", SysrootProvider::Windows),
            ("aarch64-pc-windows-gnullvm", SysrootProvider::Windows),
            ("x86_64-pc-windows-gnu", SysrootProvider::Windows),
            ("msvc", SysrootProvider::Windows),
            ("mingw", SysrootProvider::Windows),
            // No external OS sysroot required
            ("wasm32-unknown-unknown", SysrootProvider::None),
            ("wasm32-wasip1", SysrootProvider::None),
            ("thumbv7em-none-eabihf", SysrootProvider::None),
            ("x86_64-unknown-uefi", SysrootProvider::None),
        ];

        for (raw, expected) in cases {
            let (parsed, provider) = plan_sysroot_provider(raw)
                .unwrap_or_else(|e| panic!("failed planning `{raw}`: {e}"));
            assert_eq!(
                provider, expected,
                "provider mismatch for `{raw}` ({parsed})"
            );
        }

        // Verify qualifiers are preserved on the parsed `xtarget::Target`.
        let (glibc_t, _) = plan_sysroot_provider("x86_64-unknown-linux-gnu.2.31").unwrap();
        assert_eq!(
            glibc_t.qualifier().and_then(|q| q.glibc.as_deref()),
            Some("2.31")
        );

        let (android_t, _) = plan_sysroot_provider("aarch64-linux-android28").unwrap();
        assert_eq!(android_t.qualifier().and_then(|q| q.android_api), Some(28));

        let (ios_t, _) = plan_sysroot_provider("aarch64-apple-ios16.0-sim").unwrap();
        assert!(ios_t.is_apple_simulator());
        assert_eq!(
            ios_t.qualifier().and_then(|q| q.min_os_version.as_deref()),
            Some("16.0")
        );

        // Unsupported OS returns Err.
        assert!(plan_sysroot_provider("x86_64-unknown-freebsd").is_err());
    }

    #[test]
    fn resolve_sysroot_errors_cleanly_for_wasm_and_bare_metal() {
        let opts = ResolveOptions::default();
        let wasm_err = resolve_sysroot("wasm32-unknown-unknown", &opts).unwrap_err();
        assert!(wasm_err.contains("does not require an external OS sysroot"));

        let bare_err = resolve_sysroot("thumbv7em-none-eabihf", &opts).unwrap_err();
        assert!(bare_err.contains("does not require an external OS sysroot"));
    }

    fn make_mock_clang(dir: &Path) -> PathBuf {
        let clang = dir.join(if cfg!(windows) { "clang.exe" } else { "clang" });
        fs::create_dir_all(dir).unwrap();
        fs::write(&clang, "#!/bin/sh\n").unwrap();
        clang
    }

    #[test]
    fn resolve_sysroot_reuses_local_android_ndk_without_download() {
        let tmp = env::temp_dir().join("xsysroot_facade_local_ndk_test");
        let _ = fs::remove_dir_all(&tmp);

        let mock_ndk = tmp.join("android-ndk-r27c");
        let mock_sysroot = mock_ndk
            .join("toolchains")
            .join("llvm")
            .join("prebuilt")
            .join("darwin-x86_64")
            .join("sysroot");
        fs::create_dir_all(mock_sysroot.join("usr").join("include")).unwrap();
        let mock_clang = make_mock_clang(&tmp.join("llvm").join("bin"));
        let out_dir = tmp.join("out");

        let resolved = resolve_sysroot(
            "aarch64-linux-android28",
            &ResolveOptions {
                clang_bin: Some(mock_clang),
                output_dir: Some(out_dir.clone()),
                android_ndk: Some(mock_ndk),
                accept_android_license: false,
                ..ResolveOptions::default()
            },
        )
        .unwrap();

        assert_eq!(resolved.target.as_str(), "aarch64-linux-android");
        assert_eq!(resolved.sysroot_dir, mock_sysroot);
        assert_eq!(resolved.bin_dir, out_dir.join("bin"));
        assert!(resolved.cc.is_file());
        assert!(resolved.cxx.as_ref().is_some_and(|p| p.is_file()));
        let cc_text = fs::read_to_string(&resolved.cc).unwrap();
        assert!(cc_text.contains("--target=aarch64-linux-android28"));
        assert!(cc_text.contains(&mock_sysroot.display().to_string()));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolve_sysroot_reuses_local_macos_sdk_and_generates_wrappers() {
        let tmp = env::temp_dir().join("xsysroot_facade_local_macos_test");
        let _ = fs::remove_dir_all(&tmp);

        let mock_sdk = tmp
            .join("Xcode.app")
            .join("Contents")
            .join("Developer")
            .join("Platforms")
            .join("MacOSX.platform")
            .join("Developer")
            .join("SDKs")
            .join("MacOSX15.2.sdk");
        fs::create_dir_all(mock_sdk.join("usr").join("include")).unwrap();
        fs::write(mock_sdk.join("SDKSettings.json"), "{}").unwrap();
        let mock_clang = make_mock_clang(&tmp.join("llvm").join("bin"));
        let out_dir = tmp.join("out");

        let resolved = resolve_sysroot(
            "aarch64-apple-darwin",
            &ResolveOptions {
                clang_bin: Some(mock_clang),
                output_dir: Some(out_dir.clone()),
                apple_sdk: Some(tmp.join("Xcode.app")),
                accept_apple_license: false,
                ..ResolveOptions::default()
            },
        )
        .unwrap();

        assert_eq!(resolved.sysroot_dir, mock_sdk);
        assert_eq!(resolved.sdkroot.as_deref(), Some(mock_sdk.as_path()));
        assert!(resolved.cc.is_file());
        let cc_text = fs::read_to_string(&resolved.cc).unwrap();
        assert!(cc_text.contains("--target=aarch64-apple-darwin"));
        assert!(cc_text.contains(&mock_sdk.display().to_string()));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolve_sysroot_reuses_local_msvc_sdk_and_generates_wrappers() {
        let tmp = env::temp_dir().join("xsysroot_facade_local_msvc_test");
        let _ = fs::remove_dir_all(&tmp);

        let mock_msvc = tmp.join("xwin-local");
        fs::create_dir_all(mock_msvc.join("crt/include")).unwrap();
        fs::create_dir_all(mock_msvc.join("crt/lib/x86_64")).unwrap();
        fs::create_dir_all(mock_msvc.join("sdk/include/ucrt")).unwrap();
        let mock_clang = make_mock_clang(&tmp.join("llvm/bin"));

        let resolved = resolve_sysroot(
            "x86_64-pc-windows-msvc",
            &ResolveOptions {
                clang_bin: Some(mock_clang),
                msvc_sdk: Some(mock_msvc.clone()),
                accept_ms_license: false,
                ..ResolveOptions::default()
            },
        )
        .unwrap();

        assert_eq!(resolved.sysroot_dir, mock_msvc);
        assert!(resolved.cc.is_file());
        assert!(resolved.linker.as_ref().is_some_and(|p| p.is_file()));
        let cc_text = fs::read_to_string(&resolved.cc).unwrap();
        assert!(cc_text.contains("--target=x86_64-pc-windows-msvc"));
        assert!(cc_text.contains(&mock_msvc.display().to_string()));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolve_sysroot_reuses_cached_linux_sysroot_without_download() {
        let tmp = env::temp_dir().join("xsysroot_facade_cached_linux_test");
        let _ = fs::remove_dir_all(&tmp);

        let out_dir = tmp.join("splat");
        let sysroot_dir = out_dir.join("sysroot");
        let bin_dir = out_dir.join("bin");
        fs::create_dir_all(sysroot_dir.join("usr/include")).unwrap();
        let mock_clang = make_mock_clang(&tmp.join("llvm/bin"));

        // Cached sysroot with no wrappers yet -> generates wrappers without downloading.
        let resolved = resolve_sysroot(
            "x86_64-unknown-linux-gnu.2.31",
            &ResolveOptions {
                clang_bin: Some(mock_clang),
                output_dir: Some(out_dir.clone()),
                ..ResolveOptions::default()
            },
        )
        .unwrap();

        assert_eq!(resolved.target.as_str(), "x86_64-unknown-linux-gnu");
        assert_eq!(resolved.sysroot_dir, sysroot_dir);
        assert_eq!(resolved.bin_dir, bin_dir);
        assert!(resolved.cc.is_file());
        assert!(resolved.cxx.as_ref().is_some_and(|p| p.is_file()));

        // Second call hits wrapper + sysroot cache directly even without `clang_bin`.
        let cached = resolve_sysroot(
            "x86_64-unknown-linux-gnu.2.31",
            &ResolveOptions {
                output_dir: Some(out_dir),
                ..ResolveOptions::default()
            },
        )
        .unwrap();
        assert_eq!(cached.cc, resolved.cc);
        assert_eq!(cached.sysroot_dir, resolved.sysroot_dir);

        let _ = fs::remove_dir_all(&tmp);
    }
}
