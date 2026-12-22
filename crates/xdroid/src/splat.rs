//! Downloads official Android NDK archives via HTTP Range, extracts only
//! `sysroot/` using `zip`, and generates cross-compilation `clang` / `clang++` shims.

use std::env;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};

use indicatif::ProgressBar;
use zip::ZipArchive;

use crate::ndk::{ANDROID_TRIPLES, host_ndk_os, ndk_download_url};
use crate::remote_zip::{fetch_partial_zip, format_status, local_zip_cd_size, make_bytes_bar};

const ANDROID_LICENSE_URL: &str = "https://developer.android.com/studio/terms";

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub ndk_version: String,
    pub cache_dir: PathBuf,
    pub accept_license: bool,
}

#[derive(Debug, Clone)]
pub struct SplatOptions {
    pub ndk_version: String,
    pub api_level: u32,
    /// Optional local Android NDK directory (e.g. `$ANDROID_NDK_HOME`), prebuilt `sysroot/`
    /// directory, or local NDK `.zip` archive. When provided (or when `ANDROID_NDK_HOME` /
    /// `ANDROID_NDK_ROOT` is set), remote download and license prompts are skipped.
    pub from: Option<PathBuf>,
    pub output_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub clang_bin: Option<PathBuf>,
    pub accept_license: bool,
    pub verbose: bool,
}

pub fn default_cache_dir() -> PathBuf {
    let home = env::var("HOME")
        .or_else(|_| env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".cache").join("xdroid")
}

pub fn default_splat_dir(cache_dir: &Path) -> PathBuf {
    cache_dir.join("splat")
}

pub fn run_download(opts: &DownloadOptions) -> Result<(), String> {
    ensure_license_accepted(opts.accept_license)?;

    let host_os = host_ndk_os()?;
    let url = ndk_download_url(&opts.ndk_version, host_os);
    let dl_dir = opts.cache_dir.join("dl");
    fs::create_dir_all(&dl_dir).map_err(|e| {
        format!(
            "failed to create download cache dir {}: {e}",
            dl_dir.display()
        )
    })?;

    let archive_name = format!("android-ndk-{}-{host_os}-sysroot-rt.zip", opts.ndk_version);
    let archive_path = dl_dir.join(&archive_name);

    if !archive_path.is_file() {
        let sysroot_pb = fetch_partial_zip(&url, &archive_path, is_wanted_ndk_entry)?;
        sysroot_pb.finish_with_message(format_status("📥", "downloaded"));
    } else {
        let cd_len = local_zip_cd_size(&archive_path);
        let index_pb = make_bytes_bar("Index", cd_len, "📥", "cached");
        index_pb.set_position(cd_len);
        index_pb.finish_with_message(format_status("📥", "cached"));

        let cached_len = fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0);
        let sysroot_pb = make_bytes_bar("Sysroot", cached_len, "📥", "cached");
        sysroot_pb.set_position(cached_len);
        sysroot_pb.finish_with_message(format_status("📥", "cached"));
    }

    Ok(())
}

/// Auto-detects a local Android NDK installation from `ANDROID_NDK_HOME` or `ANDROID_NDK_ROOT`.
pub fn detect_local_ndk() -> Option<PathBuf> {
    for var in ["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT"] {
        if let Ok(val) = env::var(var) {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                continue;
            }
            let p = PathBuf::from(trimmed);
            if resolve_local_ndk_sysroot(&p).is_ok() {
                return Some(p);
            }
        }
    }
    None
}

fn is_ndk_sysroot_dir(dir: &Path) -> bool {
    dir.is_dir()
        && (dir.join("usr").join("include").is_dir() || dir.join("usr").join("lib").is_dir())
}

/// Resolves the LLVM `sysroot/` directory from a local Android NDK root
/// (`$ANDROID_NDK_HOME`), a `toolchains/llvm/prebuilt/<host>` directory, or a direct
/// `sysroot/` directory.
pub fn resolve_local_ndk_sysroot(path: &Path) -> Result<PathBuf, String> {
    if !path.is_dir() {
        return Err(format!(
            "local Android NDK path is not a directory: {}",
            path.display()
        ));
    }
    if is_ndk_sysroot_dir(path) {
        return Ok(path.to_path_buf());
    }
    let direct_sysroot = path.join("sysroot");
    if is_ndk_sysroot_dir(&direct_sysroot) {
        return Ok(direct_sysroot);
    }
    let prebuilt_root = path.join("toolchains").join("llvm").join("prebuilt");
    if prebuilt_root.is_dir() {
        let mut hosts: Vec<PathBuf> = fs::read_dir(&prebuilt_root)
            .map_err(|e| format!("failed reading {}: {e}", prebuilt_root.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        hosts.sort();
        for host_dir in hosts {
            let candidate = host_dir.join("sysroot");
            if is_ndk_sysroot_dir(&candidate) {
                return Ok(candidate);
            }
        }
    }
    Err(format!(
        "could not locate Android NDK `sysroot/` under `{}` \
         (expected `usr/include`, `sysroot/usr/include`, or `toolchains/llvm/prebuilt/<host>/sysroot`)",
        path.display()
    ))
}

pub fn run_splat(opts: &SplatOptions) -> Result<(), String> {
    let local_source = opts.from.clone().or_else(detect_local_ndk);
    if let Some(from_path) = local_source {
        if from_path.is_dir() {
            let sysroot_dir = resolve_local_ndk_sysroot(&from_path)?;
            let rt_root = if let Some(ndk_rt_dir) = find_local_ndk_rt_dir(&sysroot_dir) {
                let dir = opts.output_dir.join("rt");
                write_local_ndk_libgcc_scripts(&ndk_rt_dir, &dir)?;
                Some(dir)
            } else {
                None
            };
            let clang = resolve_clang(opts.clang_bin.as_deref())?;
            let bin_dir = opts.output_dir.join("bin");
            generate_wrappers_with_rt(
                &bin_dir,
                &sysroot_dir,
                rt_root.as_deref(),
                &clang,
                opts.api_level,
            )?;
            if opts.verbose {
                eprintln!(
                    "[xdroid] ready (local NDK): sysroot at {}, wrappers at {}",
                    sysroot_dir.display(),
                    bin_dir.display()
                );
            }
            return Ok(());
        }
        if from_path.is_file() {
            let dest_sysroot = opts.output_dir.join("sysroot");
            if dest_sysroot.exists() {
                fs::remove_dir_all(&dest_sysroot)
                    .map_err(|e| format!("failed to clean {}: {e}", dest_sysroot.display()))?;
            }
            fs::create_dir_all(&dest_sysroot)
                .map_err(|e| format!("failed to create {}: {e}", dest_sysroot.display()))?;
            let sysroot_pb = make_bytes_bar("Sysroot", 0, "📦", "unpacking");
            extract_sysroot_zip(&from_path, &dest_sysroot, &sysroot_pb)?;

            let clang = resolve_clang(opts.clang_bin.as_deref())?;
            let bin_dir = opts.output_dir.join("bin");
            generate_wrappers(&bin_dir, &dest_sysroot, &clang, opts.api_level)?;
            if opts.verbose {
                eprintln!(
                    "[xdroid] ready (local zip): sysroot at {}, wrappers at {}",
                    dest_sysroot.display(),
                    bin_dir.display()
                );
            }
            return Ok(());
        }
        return Err(format!(
            "specified --from path does not exist: {}",
            from_path.display()
        ));
    }

    ensure_license_accepted(opts.accept_license)?;

    let host_os = host_ndk_os()?;
    let url = ndk_download_url(&opts.ndk_version, host_os);
    let dl_dir = opts.cache_dir.join("dl");
    fs::create_dir_all(&dl_dir).map_err(|e| {
        format!(
            "failed to create download cache dir {}: {e}",
            dl_dir.display()
        )
    })?;

    let archive_name = format!("android-ndk-{}-{host_os}-sysroot-rt.zip", opts.ndk_version);
    let archive_path = dl_dir.join(&archive_name);

    let sysroot_pb = if !archive_path.is_file() {
        fetch_partial_zip(&url, &archive_path, is_wanted_ndk_entry)?
    } else {
        let cd_len = local_zip_cd_size(&archive_path);
        let index_pb = make_bytes_bar("Index", cd_len, "📥", "cached");
        index_pb.set_position(cd_len);
        index_pb.finish_with_message(format_status("📥", "cached"));
        make_bytes_bar("Sysroot", 0, "📦", "unpacking")
    };

    let dest_sysroot = opts.output_dir.join("sysroot");
    if dest_sysroot.exists() {
        fs::remove_dir_all(&dest_sysroot)
            .map_err(|e| format!("failed to clean {}: {e}", dest_sysroot.display()))?;
    }
    fs::create_dir_all(&dest_sysroot)
        .map_err(|e| format!("failed to create {}: {e}", dest_sysroot.display()))?;

    extract_sysroot_zip(&archive_path, &dest_sysroot, &sysroot_pb)?;

    let clang = resolve_clang(opts.clang_bin.as_deref())?;
    let bin_dir = opts.output_dir.join("bin");
    generate_wrappers(&bin_dir, &dest_sysroot, &clang, opts.api_level)?;

    if opts.verbose {
        eprintln!(
            "[xdroid] ready: sysroot at {}, wrappers at {}",
            dest_sysroot.display(),
            bin_dir.display()
        );
    }
    Ok(())
}

fn ensure_license_accepted(flag_accepted: bool) -> Result<(), String> {
    let accepted = flag_accepted
        || matches!(
            env::var("XDROID_ACCEPT_LICENSE").as_deref(),
            Ok("1") | Ok("true") | Ok("yes")
        );
    if accepted {
        return Ok(());
    }

    if !io::stdin().is_terminal() {
        return Err(format!(
            "Android NDK download requires accepting the Android SDK License Agreement ({ANDROID_LICENSE_URL}).\n  \
             Re-run with `--accept-license` or set `XDROID_ACCEPT_LICENSE=1`."
        ));
    }

    eprintln!("Do you accept the license at {ANDROID_LICENSE_URL} (yes | no)?");
    let _ = io::stderr().flush();

    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|e| format!("failed to read license confirmation: {e}"))?;
    if is_affirmative(&answer) {
        eprintln!("license accepted!");
        Ok(())
    } else {
        Err("Android SDK License Agreement was not accepted.".to_string())
    }
}

fn is_affirmative(input: &str) -> bool {
    matches!(input.trim().to_ascii_lowercase().as_str(), "yes" | "y")
}

/// Returns true if an NDK ZIP entry belongs to `sysroot/` or the small per-ABI
/// LLVM runtime libraries (`libclang_rt.builtins-*-android.a`, `libunwind.a`)
/// required to link full C/C++/Rust binaries with a generic host LLVM `clang`.
pub fn is_wanted_ndk_entry(name: &str) -> bool {
    if !name.contains("/toolchains/llvm/prebuilt/") {
        return false;
    }
    if name.contains("/sysroot/") {
        return true;
    }
    ndk_runtime_dest_rel(name).is_some()
}

/// Maps an NDK LLVM runtime archive entry (`libclang_rt.builtins-*-android.a` or
/// `libunwind.a`) into `usr/lib/<abi-triple>/<filename>` inside `sysroot/`.
pub fn ndk_runtime_dest_rel(name: &str) -> Option<String> {
    let (_, after) = name.split_once("/lib/clang/")?;
    let (_, rest) = after.split_once("/lib/linux/")?;
    match rest {
        "libclang_rt.builtins-aarch64-android.a" => {
            Some("usr/lib/aarch64-linux-android/libclang_rt.builtins-aarch64-android.a".to_string())
        }
        "libclang_rt.builtins-arm-android.a" => {
            Some("usr/lib/arm-linux-androideabi/libclang_rt.builtins-arm-android.a".to_string())
        }
        "libclang_rt.builtins-x86_64-android.a" => {
            Some("usr/lib/x86_64-linux-android/libclang_rt.builtins-x86_64-android.a".to_string())
        }
        "libclang_rt.builtins-i686-android.a" => {
            Some("usr/lib/i686-linux-android/libclang_rt.builtins-i686-android.a".to_string())
        }
        "aarch64/libunwind.a" => Some("usr/lib/aarch64-linux-android/libunwind.a".to_string()),
        "arm/libunwind.a" => Some("usr/lib/arm-linux-androideabi/libunwind.a".to_string()),
        "x86_64/libunwind.a" => Some("usr/lib/x86_64-linux-android/libunwind.a".to_string()),
        "i386/libunwind.a" => Some("usr/lib/i686-linux-android/libunwind.a".to_string()),
        _ => None,
    }
}

fn write_android_libgcc_scripts(dest_sysroot: &Path) -> Result<(), String> {
    const ABIS: &[(&str, &str)] = &[
        (
            "aarch64-linux-android",
            "libclang_rt.builtins-aarch64-android.a",
        ),
        (
            "arm-linux-androideabi",
            "libclang_rt.builtins-arm-android.a",
        ),
        (
            "x86_64-linux-android",
            "libclang_rt.builtins-x86_64-android.a",
        ),
        ("i686-linux-android", "libclang_rt.builtins-i686-android.a"),
    ];
    for &(abi, builtins) in ABIS {
        let dir = dest_sysroot.join("usr/lib").join(abi);
        if dir.join(builtins).is_file() && dir.join("libunwind.a").is_file() {
            let script = format!("INPUT({builtins} libunwind.a)\n");
            fs::write(dir.join("libgcc.a"), script)
                .map_err(|e| format!("failed writing {}/libgcc.a: {e}", dir.display()))?;
        }
    }
    Ok(())
}

fn extract_sysroot_zip(
    archive_path: &Path,
    dest_sysroot: &Path,
    pb: &ProgressBar,
) -> Result<(), String> {
    let file = File::open(archive_path)
        .map_err(|e| format!("failed to open {}: {e}", archive_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| format!("failed to read zip {}: {e}", archive_path.display()))?;

    let total_entries = archive.len();
    let mut total_uncompressed: u64 = 0;
    for i in 0..total_entries {
        if let Ok(entry) = archive.by_index_raw(i)
            && (entry.name().contains("/sysroot/") || ndk_runtime_dest_rel(entry.name()).is_some())
        {
            total_uncompressed = total_uncompressed.saturating_add(entry.size());
        }
    }

    pb.reset();
    pb.set_length(total_uncompressed);
    pb.set_message(format_status("📦", "unpacking"));

    let mut extracted = 0usize;
    let mut symlinks = xsysroot_core::SymlinkQueue::new();
    for i in 0..total_entries {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("failed reading zip entry #{i}: {e}"))?;
        let rel_owned: String = if let Some((_, rel_str)) = entry.name().split_once("/sysroot/") {
            rel_str.to_string()
        } else if let Some(rt_rel) = ndk_runtime_dest_rel(entry.name()) {
            rt_rel
        } else {
            continue;
        };
        if rel_owned.is_empty() {
            continue;
        }
        let rel_path = sanitize_relative_path(&rel_owned)?;
        let out_path = dest_sysroot.join(&rel_path);

        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("failed to create dir {}: {e}", out_path.display()))?;
            continue;
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create dir {}: {e}", parent.display()))?;
        }

        if entry.is_symlink() {
            let entry_size = entry.size();
            let target = io::read_to_string(&mut entry).map_err(|e| {
                format!(
                    "failed reading symlink target for {}: {e}",
                    rel_path.display()
                )
            })?;
            symlinks.add(&target, &out_path)?;
            pb.inc(entry_size);
            extracted += 1;
            continue;
        }

        let mut out_file = File::create(&out_path)
            .map_err(|e| format!("failed to create {}: {e}", out_path.display()))?;
        let written = io::copy(&mut entry, &mut out_file)
            .map_err(|e| format!("failed extracting {}: {e}", out_path.display()))?;
        pb.inc(written);

        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode & 0o777));
        }

        extracted += 1;
    }
    symlinks.finish()?;
    write_android_libgcc_scripts(dest_sysroot)?;
    pb.finish_with_message(format_status("📦", "splatted"));

    if extracted == 0 {
        return Err(format!(
            "no sysroot/ entries extracted from {}",
            archive_path.display()
        ));
    }
    Ok(())
}

fn sanitize_relative_path(rel: &str) -> Result<PathBuf, String> {
    let mut clean = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => return Err(format!("unsafe archive entry path: `{rel}`")),
        }
    }
    Ok(clean)
}

fn resolve_clang(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Ok(p.to_path_buf());
        }
        return Err(format!("specified --clang does not exist: {}", p.display()));
    }
    let exe = if cfg!(windows) { "clang.exe" } else { "clang" };
    let mut dirs = vec![
        PathBuf::from("/opt/homebrew/opt/llvm/bin"),
        PathBuf::from("/usr/local/opt/llvm/bin"),
    ];
    if let Some(path_var) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path_var));
    }
    for dir in dirs {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err("clang not found in PATH or Homebrew LLVM (pass --clang <PATH>)".to_string())
}

fn find_local_ndk_rt_dir(sysroot_dir: &Path) -> Option<PathBuf> {
    let prebuilt = sysroot_dir.parent()?;
    for lib_dir in ["lib", "lib64"] {
        let clang_root = prebuilt.join(lib_dir).join("clang");
        if !clang_root.is_dir() {
            continue;
        }
        let mut versions: Vec<PathBuf> = fs::read_dir(&clang_root)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for ver_dir in versions.into_iter().rev() {
            let linux_rt = ver_dir.join("lib").join("linux");
            if linux_rt.is_dir() {
                return Some(linux_rt);
            }
        }
    }
    None
}

fn linker_script_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn write_local_ndk_libgcc_scripts(ndk_rt_dir: &Path, rt_root: &Path) -> Result<(), String> {
    const ABIS: &[(&str, &str, &str)] = &[
        (
            "aarch64-linux-android",
            "libclang_rt.builtins-aarch64-android.a",
            "aarch64",
        ),
        (
            "arm-linux-androideabi",
            "libclang_rt.builtins-arm-android.a",
            "arm",
        ),
        (
            "x86_64-linux-android",
            "libclang_rt.builtins-x86_64-android.a",
            "x86_64",
        ),
        (
            "i686-linux-android",
            "libclang_rt.builtins-i686-android.a",
            "i386",
        ),
    ];
    for &(abi, builtins_name, unwind_arch) in ABIS {
        let builtins = ndk_rt_dir.join(builtins_name);
        let unwind = ndk_rt_dir.join(unwind_arch).join("libunwind.a");
        if builtins.is_file() && unwind.is_file() {
            let abi_dir = rt_root.join(abi);
            fs::create_dir_all(&abi_dir)
                .map_err(|e| format!("failed to create {}: {e}", abi_dir.display()))?;
            let script = format!(
                "INPUT(\"{}\" \"{}\")\n",
                linker_script_path(&builtins),
                linker_script_path(&unwind)
            );
            fs::write(abi_dir.join("libgcc.a"), script)
                .map_err(|e| format!("failed writing {}/libgcc.a: {e}", abi_dir.display()))?;
            let unwind_script = format!("INPUT(\"{}\")\n", linker_script_path(&unwind));
            fs::write(abi_dir.join("libunwind.a"), unwind_script)
                .map_err(|e| format!("failed writing {}/libunwind.a: {e}", abi_dir.display()))?;
        }
    }
    Ok(())
}

fn android_sysroot_abi(triple: &str) -> &str {
    match triple {
        "armv7a-linux-androideabi" => "arm-linux-androideabi",
        other => other,
    }
}

pub fn generate_wrappers(
    bin_dir: &Path,
    sysroot: &Path,
    clang: &Path,
    api_level: u32,
) -> Result<(), String> {
    generate_wrappers_with_rt(bin_dir, sysroot, None, clang, api_level)
}

fn generate_wrappers_with_rt(
    bin_dir: &Path,
    sysroot: &Path,
    rt_root: Option<&Path>,
    clang: &Path,
    api_level: u32,
) -> Result<(), String> {
    fs::create_dir_all(bin_dir)
        .map_err(|e| format!("failed to create {}: {e}", bin_dir.display()))?;

    let clang_dir = clang.parent().unwrap_or_else(|| Path::new(""));
    let clangxx = clang_dir.join(if cfg!(windows) {
        "clang++.exe"
    } else {
        "clang++"
    });
    let clangxx_str = if clangxx.is_file() {
        clangxx.display().to_string()
    } else {
        clang.display().to_string()
    };
    let clang_str = clang.display().to_string();
    let sysroot_str = sysroot.display().to_string();

    for triple in ANDROID_TRIPLES {
        let target_arg = format!("{triple}{api_level}");
        let mut args = format!(
            "--target={target_arg} --sysroot=\"{sysroot_str}\" --rtlib=libgcc -fuse-ld=lld"
        );
        if let Some(root) = rt_root {
            let abi_dir = root.join(android_sysroot_abi(triple));
            if abi_dir.join("libgcc.a").is_file() {
                args.push_str(&format!(" \"-Wl,-L{}\"", abi_dir.display()));
            }
        }
        xsysroot_core::write_clang_wrapper(
            bin_dir,
            &format!("{target_arg}-clang"),
            &clang_str,
            &args,
        )?;
        xsysroot_core::write_clang_wrapper(
            bin_dir,
            &format!("{target_arg}-clang++"),
            &clangxx_str,
            &args,
        )?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_license_confirmation_answers() {
        assert!(is_affirmative("yes\n"));
        assert!(is_affirmative("  YES \r\n"));
        assert!(is_affirmative("y"));
        assert!(!is_affirmative("no"));
        assert!(!is_affirmative(""));
    }

    #[test]
    fn generates_android_shims_for_all_abis() {
        let tmp = std::env::temp_dir().join("xdroid_shim_test");
        let _ = fs::remove_dir_all(&tmp);
        let bin_dir = tmp.join("bin");
        let sysroot = tmp.join("sysroot");
        fs::create_dir_all(&sysroot).unwrap();

        generate_wrappers(&bin_dir, &sysroot, Path::new("/usr/bin/clang"), 24).unwrap();
        let aarch64_cc = xsysroot_core::wrapper_path(&bin_dir, "aarch64-linux-android24-clang");
        assert!(aarch64_cc.is_file());
        let text = fs::read_to_string(&aarch64_cc).unwrap();
        assert!(text.contains("--target=aarch64-linux-android24"));
        assert!(text.contains("--sysroot="));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolves_local_ndk_sysroot_layouts_and_splats_without_download() {
        let tmp = std::env::temp_dir().join("xdroid_local_ndk_test");
        let _ = fs::remove_dir_all(&tmp);

        let ndk_root = tmp.join("android-ndk-r27c");
        let prebuilt = ndk_root
            .join("toolchains")
            .join("llvm")
            .join("prebuilt")
            .join("linux-x86_64");
        let sysroot = prebuilt.join("sysroot");
        fs::create_dir_all(sysroot.join("usr").join("include")).unwrap();
        fs::create_dir_all(
            sysroot
                .join("usr")
                .join("lib")
                .join("aarch64-linux-android"),
        )
        .unwrap();
        let ndk_rt = prebuilt
            .join("lib")
            .join("clang")
            .join("18")
            .join("lib")
            .join("linux");
        fs::create_dir_all(ndk_rt.join("aarch64")).unwrap();
        fs::write(ndk_rt.join("libclang_rt.builtins-aarch64-android.a"), b"").unwrap();
        fs::write(ndk_rt.join("aarch64").join("libunwind.a"), b"").unwrap();

        assert_eq!(resolve_local_ndk_sysroot(&ndk_root).unwrap(), sysroot);
        assert_eq!(resolve_local_ndk_sysroot(&prebuilt).unwrap(), sysroot);
        assert_eq!(resolve_local_ndk_sysroot(&sysroot).unwrap(), sysroot);

        let mock_clang =
            tmp.join("llvm/bin")
                .join(if cfg!(windows) { "clang.exe" } else { "clang" });
        fs::create_dir_all(mock_clang.parent().unwrap()).unwrap();
        fs::write(&mock_clang, "#!/bin/sh\n").unwrap();

        let out_dir = tmp.join("out");
        run_splat(&SplatOptions {
            ndk_version: crate::ndk::DEFAULT_NDK_VERSION.to_string(),
            api_level: 28,
            from: Some(ndk_root),
            output_dir: out_dir.clone(),
            cache_dir: tmp.join("cache"),
            clang_bin: Some(mock_clang),
            // Must succeed without accepting license when using local NDK.
            accept_license: false,
            verbose: false,
        })
        .unwrap();

        let cc = xsysroot_core::wrapper_path(&out_dir.join("bin"), "aarch64-linux-android28-clang");
        assert!(cc.is_file());
        let text = fs::read_to_string(&cc).unwrap();
        assert!(text.contains("--target=aarch64-linux-android28"));
        assert!(text.contains(&sysroot.display().to_string()));
        let rt_abi_dir = out_dir.join("rt").join("aarch64-linux-android");
        assert!(rt_abi_dir.join("libgcc.a").is_file());
        assert!(rt_abi_dir.join("libunwind.a").is_file());
        assert!(text.contains(&format!("-Wl,-L{}", rt_abi_dir.display())));

        let _ = fs::remove_dir_all(&tmp);
    }
}
