//! `xsysroot` unified CLI entry point.
//!
//! Dispatches `xsysroot <platform> ...` across `android` (`xdroid`), `macos` (`xmac`),
//! `ios` (`xios`), `linux` (`xlinux`), `ohos` (`xohos`), and `windows` (`xwindows`).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Unified cross-platform sysroot manager.
#[derive(Debug, Parser)]
#[command(name = "xsysroot", version, about, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Splat a target sysroot by platform (`android`, `macos`, `ios`, `linux`, `ohos`, `windows`).
    Splat {
        /// Target platform (`android`, `macos`, `ios`, `linux`, `ohos`, `windows`).
        platform: String,
        /// Accept upstream vendor license agreement (Android / Apple / Microsoft).
        #[arg(long)]
        accept_license: bool,
        /// Optional target triple (used for `linux` and `windows`, e.g. `x86_64-pc-windows-gnullvm`).
        #[arg(short, long)]
        target: Option<String>,
        /// Optional output directory override.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Optional local archive path (`Xcode.xip` for `ios`, `native-*.zip` for `ohos`).
        #[arg(long)]
        from: Option<PathBuf>,
        /// Verbose output.
        #[arg(short, long)]
        verbose: bool,
    },
    /// Resolve (or splat if not cached) the sysroot and compiler wrappers for any target triple.
    Resolve {
        /// Target triple or shorthand (e.g. `aarch64-unknown-linux-gnu.2.31`, `aarch64-linux-android28`, `msvc`).
        target: String,
        /// Explicit LLVM `clang` binary path (auto-discovered if omitted).
        #[arg(long)]
        clang: Option<PathBuf>,
        /// Optional cache root override.
        #[arg(long)]
        cache_dir: Option<PathBuf>,
        /// Optional output directory override.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Custom macOS/iOS SDK, `Xcode.app`, or `Xcode.xip` path.
        #[arg(long)]
        apple_sdk: Option<PathBuf>,
        /// Custom local Windows MSVC sysroot path.
        #[arg(long)]
        msvc_sdk: Option<PathBuf>,
        /// Custom local Android NDK directory or `.zip` path.
        #[arg(long)]
        android_ndk: Option<PathBuf>,
        /// Custom local OpenHarmony SDK archive path.
        #[arg(long)]
        ohos_sdk: Option<PathBuf>,
        /// Generic custom sysroot directory override.
        #[arg(long)]
        sysroot: Option<PathBuf>,
        /// Accept upstream vendor license agreement (Android / Apple / Microsoft).
        #[arg(long)]
        accept_license: bool,
        /// Verbose output.
        #[arg(short, long)]
        verbose: bool,
    },
    /// Show available platforms and their backing crates.
    List,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Commands::List => {
            xsysroot_core::print_table(
                &["PLATFORM", "CRATE", "UPSTREAM SOURCE"],
                vec![
                    vec![
                        "android".into(),
                        "xdroid".into(),
                        "Google Android NDK (HTTP Range ~47 MiB)".into(),
                    ],
                    vec![
                        "macos".into(),
                        "xmac".into(),
                        "Apple public CLT CDN (~56 MiB)".into(),
                    ],
                    vec![
                        "ios".into(),
                        "xios".into(),
                        "User-supplied Xcode.xip / Xcode.app".into(),
                    ],
                    vec![
                        "linux".into(),
                        "xlinux".into(),
                        "Debian (glibc) / Alpine (musl) (~9–11 MiB)".into(),
                    ],
                    vec![
                        "ohos".into(),
                        "xohos".into(),
                        "OpenHarmony public SDK mirror".into(),
                    ],
                    vec![
                        "windows".into(),
                        "xwindows".into(),
                        "Microsoft VS Build Tools (MSVC) / llvm-mingw (UCRT)".into(),
                    ],
                ],
            );
            ExitCode::SUCCESS
        }
        Commands::Resolve {
            target,
            clang,
            cache_dir,
            output,
            apple_sdk,
            msvc_sdk,
            android_ndk,
            ohos_sdk,
            sysroot,
            accept_license,
            verbose,
        } => {
            let opts = xsysroot::ResolveOptions {
                clang_bin: clang,
                cache_dir,
                output_dir: output,
                apple_sdk,
                msvc_sdk,
                android_ndk,
                ohos_sdk,
                sysroot,
                accept_ms_license: accept_license,
                accept_apple_license: accept_license,
                accept_android_license: accept_license,
                verbose,
            };
            match xsysroot::resolve_sysroot(&target, &opts) {
                Ok(resolved) => {
                    println!("target:  {}", resolved.target);
                    println!("sysroot: {}", resolved.sysroot_dir.display());
                    println!("bin_dir: {}", resolved.bin_dir.display());
                    println!("cc:      {}", resolved.cc.display());
                    if let Some(cxx) = &resolved.cxx {
                        println!("cxx:     {}", cxx.display());
                    }
                    if let Some(linker) = &resolved.linker {
                        println!("linker:  {}", linker.display());
                    }
                    if let Some(sdkroot) = &resolved.sdkroot {
                        println!("sdkroot: {}", sdkroot.display());
                    }
                    println!("summary: {}", resolved.summary);
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("[xsysroot] error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::Splat {
            platform,
            accept_license,
            target,
            output,
            from,
            verbose,
        } => {
            let res = match platform.as_str() {
                "android" | "droid" => {
                    let cache_dir = xdroid::splat::default_cache_dir();
                    let output_dir =
                        output.unwrap_or_else(|| xdroid::splat::default_splat_dir(&cache_dir));
                    xdroid::splat::run_splat(&xdroid::splat::SplatOptions {
                        ndk_version: xdroid::ndk::DEFAULT_NDK_VERSION.to_string(),
                        api_level: xdroid::ndk::DEFAULT_API_LEVEL,
                        from,
                        output_dir,
                        cache_dir,
                        clang_bin: None,
                        accept_license,
                        verbose,
                    })
                }
                "macos" | "mac" | "darwin" => {
                    let cache_dir = xmac::splat::default_cache_dir();
                    let output_dir =
                        output.unwrap_or_else(|| xmac::splat::default_splat_dir(&cache_dir));
                    xmac::splat::run_splat(&xmac::splat::SplatOptions {
                        product_id: None,
                        from,
                        output_dir,
                        cache_dir,
                        clang_bin: None,
                        accept_license,
                        verbose,
                    })
                }
                "ios" => {
                    let output_dir = output.unwrap_or_else(|| {
                        xios::splat::default_splat_dir(&xios::splat::default_cache_dir())
                    });
                    xios::splat::run_splat(&xios::splat::SplatOptions {
                        from,
                        output_dir,
                        min_ios: xios::splat::DEFAULT_MIN_IOS.to_string(),
                        include_simulator: false,
                        clang_bin: None,
                        verbose,
                    })
                }
                "linux" => {
                    let raw = target.as_deref().unwrap_or(xlinux::target::DEFAULT_TARGET);
                    match xlinux::target::LinuxTarget::parse(raw) {
                        Ok((parsed, suffix)) => {
                            let glibc =
                                suffix.unwrap_or_else(|| xlinux::target::DEFAULT_GLIBC.to_string());
                            let cache_dir = xlinux::splat::default_cache_dir();
                            let output_dir = output.unwrap_or_else(|| {
                                xlinux::splat::default_splat_dir(&cache_dir, &parsed, &glibc)
                            });
                            xlinux::splat::run_splat(&xlinux::splat::SplatOptions {
                                target: parsed,
                                glibc,
                                output_dir,
                                cache_dir,
                                clang_bin: None,
                                verbose,
                            })
                        }
                        Err(e) => Err(e),
                    }
                }
                "ohos" | "harmony" | "openharmony" => {
                    let cache_dir = xohos::splat::default_cache_dir();
                    let output_dir =
                        output.unwrap_or_else(|| xohos::splat::default_splat_dir(&cache_dir));
                    xohos::splat::run_splat(&xohos::splat::SplatOptions {
                        version: xohos::sdk::DEFAULT_OHOS_VERSION.to_string(),
                        from,
                        output_dir,
                        cache_dir,
                        clang_bin: None,
                        verbose,
                    })
                }
                "windows" | "win" => {
                    let raw = target
                        .as_deref()
                        .unwrap_or(xwindows::target::DEFAULT_TARGET);
                    match xwindows::target::WindowsTarget::parse(raw) {
                        Ok(parsed) => {
                            let mut opts = xwindows::splat::SplatOptions::for_target(parsed);
                            if let Some(out) = output {
                                opts.output_dir = out;
                            }
                            opts.accept_license = accept_license;
                            opts.verbose = verbose;
                            xwindows::splat::run_splat(&opts)
                        }
                        Err(e) => Err(e),
                    }
                }
                other => Err(format!(
                    "unknown platform `{other}` (supported: android, macos, ios, linux, ohos, windows)"
                )),
            };
            match res {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("[xsysroot] error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_resolve_subcommand() {
        let cli = Cli::try_parse_from([
            "xsysroot",
            "resolve",
            "aarch64-linux-android28",
            "--android-ndk",
            "/opt/ndk",
            "--accept-license",
        ])
        .unwrap();
        match cli.command {
            Commands::Resolve {
                target,
                android_ndk,
                accept_license,
                ..
            } => {
                assert_eq!(target, "aarch64-linux-android28");
                assert_eq!(android_ndk, Some(PathBuf::from("/opt/ndk")));
                assert!(accept_license);
            }
            _ => panic!("expected resolve subcommand"),
        }
    }
}
