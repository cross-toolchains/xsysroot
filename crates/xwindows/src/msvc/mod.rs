//! MSVC CRT and Windows SDK fetcher and platter, adapted from `Jake-Shadle/xwin`
//! (dual-licensed under Apache-2.0 OR MIT).

#![allow(clippy::all)]

use anyhow::{Context as _, Error};
pub use camino::{Utf8Path as Path, Utf8PathBuf as PathBuf};
use manifest::{Chip, ManifestItem};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Debug},
};

mod ctx;
mod download;
pub mod manifest;
mod minimize;
mod splat;
mod unpack;
pub mod util;

pub use ctx::Ctx;
pub use minimize::MinimizeConfig;
pub use splat::SplatConfig;
pub use ureq;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Arch {
    X86 = 0x1,
    X86_64 = 0x2,
    Aarch = 0x4,
    Aarch64 = 0x8,
}

impl std::str::FromStr for Arch {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "x86" => Self::X86,
            "x86_64" => Self::X86_64,
            "aarch" => Self::Aarch,
            "aarch64" => Self::Aarch64,
            o => anyhow::bail!("unknown architecture '{o}'"),
        })
    }
}

impl fmt::Display for Arch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Arch {
    #[inline]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::X86 => "x86",
            Self::X86_64 => "x86_64",
            Self::Aarch => "aarch",
            Self::Aarch64 => "aarch64",
        }
    }

    #[inline]
    pub fn as_ms_str(&self) -> &'static str {
        match self {
            Self::X86 => "x86",
            Self::X86_64 => "x64",
            Self::Aarch => "arm",
            Self::Aarch64 => "arm64",
        }
    }

    pub fn iter(val: u32) -> impl Iterator<Item = Self> {
        [Self::X86, Self::X86_64, Self::Aarch, Self::Aarch64]
            .iter()
            .filter_map(move |arch| {
                if *arch as u32 & val != 0 {
                    Some(*arch)
                } else {
                    None
                }
            })
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Variant {
    Desktop = 0x1,
    OneCore = 0x2,
    Store = 0x4,
    /// All of the variants come in a spectre-safe form as well
    Spectre = 0x8,
}

impl fmt::Display for Variant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Variant {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "desktop" => Self::Desktop,
            "onecore" => Self::OneCore,
            //"store" => Self::Store,
            "spectre" => Self::Spectre,
            o => anyhow::bail!("unknown variant '{o}'"),
        })
    }
}

impl Variant {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::OneCore => "onecore",
            Self::Store => "store",
            Self::Spectre => "spectre",
        }
    }

    pub fn iter(val: u32) -> impl Iterator<Item = &'static str> {
        [Self::Desktop, Self::OneCore, Self::Store]
            .iter()
            .filter_map(move |var| {
                if *var as u32 & val != 0 {
                    Some(match *var {
                        Self::Desktop => "Desktop",
                        Self::OneCore => "OneCore.Desktop",
                        Self::Store => "Store",
                        Self::Spectre => unreachable!(),
                    })
                } else {
                    None
                }
            })
    }
}

pub enum Ops {
    Download,
    Unpack,
    Splat(SplatConfig),
    Minimize(MinimizeConfig),
}

#[derive(Clone)]
pub struct WorkItem {
    pub progress: indicatif::ProgressBar,
    pub payload: std::sync::Arc<Payload>,
}

#[derive(Clone, Debug)]
pub struct Payload {
    /// The "suggested" filename for the payload when stored on disk
    pub filename: PathBuf,
    /// The sha-256 checksum of the payload
    pub sha256: util::Sha256,
    /// The url from which to acquire the payload
    pub url: String,
    /// The total download size
    pub size: u64,
    /// If a package has a single payload, this will be set to the actual
    /// size it will be on disk when decompressed
    pub install_size: Option<u64>,
    /// The kind of the payload, which determines how we un/pack it
    pub kind: PayloadKind,
    /// Specific architecture this payload targets
    pub target_arch: Option<Arch>,
    /// Specific variant this payload targets
    pub variant: Option<Variant>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PayloadKind {
    AtlHeaders,
    AtlLibs,
    CrtHeaders,
    CrtLibs,
    SdkHeaders,
    SdkLibs,
    SdkStoreLibs,
    Ucrt,
    VcrDebug,
}

pub struct PrunedPackageList {
    pub crt_version: String,
    pub sdk_version: String,
    pub vcr_version: Option<String>,
    pub payloads: Vec<Payload>,
}

/// Returns the list of packages that are actually needed for cross compilation
#[allow(clippy::too_many_arguments)]
pub fn prune_pkg_list(
    pkg_manifest: &manifest::PackageManifest,
    arches: u32,
    variants: u32,
    include_atl: bool,
    include_debug_libs: bool,
    include_debug_runtime: bool,
    sdk_version: Option<String>,
    crt_version: Option<String>,
) -> Result<PrunedPackageList, Error> {
    // We only really need 2 core pieces from the manifest, the CRT (headers + libs)
    // and the Windows SDK
    let pkgs = &pkg_manifest.packages;
    let mut payloads = Vec::new();

    let crt_version = get_crt(
        pkgs,
        arches,
        variants,
        &mut payloads,
        include_atl,
        include_debug_libs,
        crt_version,
    )?;
    let sdk_version = get_sdk(pkgs, arches, sdk_version, &mut payloads)?;

    let vcr_version = include_debug_runtime
        .then(|| get_vcrd(pkgs, arches, &mut payloads).ok())
        .flatten();

    Ok(PrunedPackageList {
        crt_version,
        sdk_version,
        vcr_version,
        payloads,
    })
}

fn get_vcrd(
    pkgs: &BTreeMap<String, manifest::ManifestItem>,
    arches: u32,
    pruned: &mut Vec<Payload>,
) -> Result<String, Error> {
    let mut vcrd_version: Option<String> = None;

    // determine target architecture for the vcrd package
    fn determine_vcrd_arch(
        manifest_item: &ManifestItem,
        payload: &manifest::Payload,
    ) -> Option<Arch> {
        if payload.file_name.contains("arm64") {
            Some(Arch::Aarch64)
        } else if payload.file_name.contains("arm") {
            Some(Arch::Aarch)
        } else {
            [(Chip::X64, Arch::X86_64), (Chip::X86, Arch::X86)]
                .iter()
                .find_map(|(s, arch)| manifest_item.chip.unwrap().eq(s).then_some(*arch))
        }
    }

    pkgs.iter()
        // get all vc debug runtime items (key is renamed by manifest::get_package_manifest)
        .filter(|(key, _)| {
            key.starts_with("Microsoft.VisualCpp.RuntimeDebug")
                || key.starts_with("Microsoft.Windows.UniversalCRT.Tools.Msi")
        })
        // get the first payload (which contains the MSI)
        .filter_map(|(_, manifest_item)| {
            manifest_item
                .payloads
                .first()
                .map(|payload| (manifest_item, payload))
        })
        .for_each(|(manifest_item, payload)| {
            let target_arch = determine_vcrd_arch(manifest_item, payload);

            // skip if target arch is not requested
            if target_arch
                .is_none_or(|target_arch| !Arch::iter(arches).any(|arch| arch.eq(&target_arch)))
            {
                return;
            }

            let filename_prefix = if manifest_item.id.contains("UniversalCRT") {
                "Microsoft.UCRT.Debug"
            } else {
                // set vcrd_version from manifest item
                vcrd_version = Some(manifest_item.version.clone());
                "Microsoft.VC.Runtime.Debug"
            };

            pruned.push(Payload {
                filename: format_args!(
                    "{}.{}.{}.msi",
                    filename_prefix,
                    manifest_item.version,
                    target_arch.unwrap().as_str()
                )
                .to_string()
                .into(),
                sha256: payload.sha256.clone(),
                url: payload.url.clone(),
                size: payload.size,
                kind: PayloadKind::VcrDebug,
                target_arch,
                variant: Some(Variant::Desktop),
                install_size: (manifest_item.payloads.len() == 1)
                    .then_some(manifest_item)
                    .and_then(|mi| mi.install_sizes.as_ref().and_then(|is| is.target_drive)),
            });
        });

    vcrd_version.with_context(|| "failed to find vcr debug version")
}

fn make_vc_payload(
    mi: &manifest::ManifestItem,
    payload: &manifest::Payload,
    kind: PayloadKind,
    target_arch: Option<Arch>,
    variant: Option<Variant>,
) -> Payload {
    Payload {
        filename: if target_arch == Some(Arch::Aarch64) {
            payload.file_name.replace("ARM", "arm").into()
        } else {
            payload.file_name.clone().into()
        },
        sha256: payload.sha256.clone(),
        url: payload.url.clone(),
        size: payload.size,
        kind,
        target_arch,
        variant,
        install_size: (mi.payloads.len() == 1)
            .then_some(mi)
            .and_then(|mi| mi.install_sizes.as_ref().and_then(|is| is.target_drive)),
    }
}

fn get_crt(
    pkgs: &BTreeMap<String, manifest::ManifestItem>,
    arches: u32,
    variants: u32,
    pruned: &mut Vec<Payload>,
    include_atl: bool,
    include_debug_libs: bool,
    crt_version: Option<String>,
) -> Result<String, Error> {
    let build_tools = pkgs
        .get("Microsoft.VisualStudio.Product.BuildTools")
        .context("unable to find root BuildTools item")?;

    let crt_version = if let Some(user) = crt_version {
        // Ensure it is a valid version and that it actually exists in the manifest
        versions::Version::new(&user)
            .with_context(|| format!("invalid CRT version '{user}' specified"))?;

        build_tools
            .dependencies
            .get(&format!(
                "Microsoft.VisualStudio.Component.VC.{user}.x86.x64"
            ))
            .with_context(|| format!("CRT version '{user}' does not exist in the manifest"))?;

        user
    } else {
        let crt_version_rs_versions = build_tools
            .dependencies
            .keys()
            .filter_map(|key| {
                key.strip_prefix("Microsoft.VisualStudio.Component.VC.")
                    .and_then(|s| s.strip_suffix(".x86.x64"))
                    .and_then(versions::Version::new)
            })
            .max()
            .context("unable to find latest CRT version")?;

        crt_version_rs_versions.to_string()
    };

    // The CRT headers are in the "base" package
    // `Microsoft.VC.<ridiculous_version_numbers>.CRT.Headers.base`
    {
        let header_key = format!("Microsoft.VC.{crt_version}.CRT.Headers.base");

        let crt_headers = pkgs
            .get(&header_key)
            .with_context(|| format!("unable to find CRT headers item '{header_key}'"))?;

        pruned.push(make_vc_payload(
            crt_headers,
            &crt_headers.payloads[0],
            PayloadKind::CrtHeaders,
            None,
            None,
        ));
    }

    {
        // The CRT libs are each in a separate arch + variant specific package.
        // The spectre versions include both the regular and spectre version of every lib
        let spectre = (variants & Variant::Spectre as u32) != 0;

        // We need to force include the Store version as well, as they
        // include some libraries that are often linked by default, eg oldnames.lib
        let variants = variants | Variant::Store as u32;

        let selected_variants = [
            (Variant::Desktop, "Desktop"),
            (Variant::OneCore, "OneCore.Desktop"),
            (Variant::Store, "Store"),
        ];

        for arch in Arch::iter(arches) {
            // In keeping with MS's arbitrary casing all across the VS
            // suite, arm64 is uppercased, but only in the ids of the
            // CRT libs because...?
            let arch_id = if arch == Arch::Aarch64 {
                "ARM64"
            } else {
                arch.as_ms_str()
            };

            for (variant, variant_id) in selected_variants
                .iter()
                .copied()
                .filter(|(v, _)| *v as u32 & variants != 0)
            {
                // The Store variant doesn't have a spectre version
                let spectre_suffix = if spectre && variant != Variant::Store {
                    ".spectre"
                } else {
                    ""
                };
                let crt_lib_id = format!(
                    "Microsoft.VC.{crt_version}.CRT.{arch_id}.{variant_id}{spectre_suffix}"
                );

                match pkgs.get(&format!("{crt_lib_id}.base")) {
                    Some(crt_libs) => {
                        pruned.push(make_vc_payload(
                            crt_libs,
                            &crt_libs.payloads[0],
                            PayloadKind::CrtLibs,
                            Some(arch),
                            Some(variant),
                        ));
                    }
                    None => {
                        tracing::warn!("Unable to locate '{crt_lib_id}.base'");
                    }
                }

                // Some arches (currently ARM64) ship the static debug CRT, such as
                // libcmtd.lib, in a separate package with the same layout
                // (Jake-Shadle/xwin#150)
                if include_debug_libs
                    && let Some(debug_libs) = pkgs.get(&format!("{crt_lib_id}.debug.base"))
                {
                    pruned.push(make_vc_payload(
                        debug_libs,
                        &debug_libs.payloads[0],
                        PayloadKind::CrtLibs,
                        Some(arch),
                        Some(variant),
                    ));
                }
            }
        }
        if include_atl {
            get_atl(pkgs, arches, spectre, pruned, &crt_version)?;
        }
    }

    Ok(crt_version)
}

fn get_atl(
    pkgs: &BTreeMap<String, manifest::ManifestItem>,
    arches: u32,
    spectre: bool,
    pruned: &mut Vec<Payload>,
    crt_version: &str,
) -> Result<(), Error> {
    // The ATL headers are in the "base" package
    // `Microsoft.VC.<ridiculous_version_numbers>.ATL.Headers.base`
    {
        let header_key = format!("Microsoft.VC.{crt_version}.ATL.Headers.base");

        let atl_headers = pkgs
            .get(&header_key)
            .with_context(|| format!("unable to find ATL headers item '{header_key}'"))?;

        pruned.push(make_vc_payload(
            atl_headers,
            &atl_headers.payloads[0],
            PayloadKind::AtlHeaders,
            None,
            None,
        ));
    }

    {
        // Unlike the CRT libs, the ATL spectre package IDs use `.Spectre`. Spectre
        // payloads are tagged so splat knows they live under `lib/spectre`.
        let spectre_suffixes: &[(&str, Option<Variant>)] = if spectre {
            &[("", None), (".Spectre", Some(Variant::Spectre))]
        } else {
            &[("", None)]
        };

        for &(suffix, variant) in spectre_suffixes {
            for arch in Arch::iter(arches) {
                let arch_id = arch.as_ms_str().to_ascii_uppercase();
                let atl_lib_id = format!("Microsoft.VC.{crt_version}.ATL.{arch_id}{suffix}.base");

                match pkgs.get(&atl_lib_id) {
                    Some(atl_libs) => {
                        pruned.push(make_vc_payload(
                            atl_libs,
                            &atl_libs.payloads[0],
                            PayloadKind::AtlLibs,
                            Some(arch),
                            variant,
                        ));
                    }
                    None => {
                        tracing::warn!("Unable to locate '{atl_lib_id}'");
                    }
                }
            }
        }
    }

    Ok(())
}

fn get_latest_sdk_version<'keys>(
    keys: impl Iterator<Item = &'keys String>,
) -> Option<(String, versions::Version)> {
    // Normally I would consider regex overkill for this, but we already use
    // it for include scanning so...meh, this is only called once so there is
    // no need to do one time initialization or the like (except in tests where it doesn't matter)
    let regex = regex::Regex::new(r"^Win(\d+)SDK_(.+)").ok()?;
    let (major, full) = keys
        .filter_map(|key| {
            let caps = regex.captures(key)?;
            // So the SDK versions are, as usual for Microsoft, fucking stupid.
            // A Win11 SDK still (currently) have a 10.* version...so we can't just
            // assume that they will actually be ordered above a Win10 SDK? (though
            // probably...but better to NOT assume, never trust Microsoft versions numbers)
            let sdk_major: u8 = caps[1].parse().ok()?;
            let version = versions::Version::new(&caps[2])?;
            Some((sdk_major, version))
        })
        .max()?;

    Some((format!("Win{major}SDK_{full}"), full))
}

#[inline]
fn stupid_naming(fname: &str, arch: Arch, which: &'static str) -> bool {
    let Some(installers) = fname.strip_prefix("Installers") else {
        return false;
    };
    if !matches!(&installers[..1], "\\" | "/") {
        return false;
    }

    let Some(maybe_desktop) = installers.strip_suffix("-x86_en-us.msi") else {
        return false;
    };
    let Some(desktop) = maybe_desktop[1..].strip_prefix("Windows SDK Desktop ") else {
        return false;
    };
    let Some(only_arch) = desktop.strip_prefix(which) else {
        return false;
    };

    arch.as_ms_str() == &only_arch[1..]
}

fn get_sdk(
    pkgs: &BTreeMap<String, manifest::ManifestItem>,
    arches: u32,
    sdk_version: Option<String>,
    pruned: &mut Vec<Payload>,
) -> Result<String, Error> {
    let (sdk, sdk_version) = if let Some(sdk_version) = sdk_version {
        let sv = versions::Version::new(&sdk_version)
            .with_context(|| format!("invalid SDK version '{sdk_version}'"))?;

        let (_, mi) = pkgs
            .iter()
            .find(|(key, _)| key.ends_with(&sdk_version))
            .with_context(|| format!("unable to locate SDK '{sdk_version}'"))?;

        (mi, sv)
    } else {
        let (full, sdk_version) =
            get_latest_sdk_version(pkgs.keys()).context("unable to find latest WinSDK version")?;

        let sdk = pkgs
            .get(&full)
            .with_context(|| format!("unable to locate SDK {sdk_version}"))?;

        (sdk, sdk_version)
    };

    // So. There are multiple SDK Desktop Headers, one per architecture. However,
    // all of the non-x86 ones include either 0 or few files, with x86 containing
    // the vast majority of the actual needed headers. However, it also doesn't
    // have all of them, as there are even more required headers in the completely
    // separate `Windows Store Apps Headers-x86` package as well. Incredibly annoying.
    {
        let header_payload = sdk
            .payloads
            .iter()
            .find(|payload| {
                payload
                    .file_name
                    .ends_with("Windows SDK Desktop Headers x86-x86_en-us.msi")
            })
            .with_context(|| format!("unable to find headers for {}", sdk.id))?;

        pruned.push(Payload {
            filename: format!("{}_headers.msi", sdk.id).into(),
            sha256: header_payload.sha256.clone(),
            url: header_payload.url.clone(),
            size: header_payload.size,
            install_size: None,
            kind: PayloadKind::SdkHeaders,
            variant: None,
            target_arch: None,
        });

        // https://github.com/Jake-Shadle/xwin/pull/134
        // This was previously just part of the regular SDK headers
        let header_payload = sdk.payloads.iter().find(|payload| {
            payload
                .file_name
                .ends_with("Windows SDK OnecoreUap Headers x86-x86_en-us.msi")
        });

        if let Some(header_payload) = header_payload {
            pruned.push(Payload {
                filename: format!("{}_uap_headers.msi", sdk.id).into(),
                sha256: header_payload.sha256.clone(),
                url: header_payload.url.clone(),
                size: header_payload.size,
                install_size: None,
                kind: PayloadKind::SdkHeaders,
                variant: None,
                target_arch: None,
            });
        }

        let header_payload = sdk
            .payloads
            .iter()
            .find(|payload| {
                payload
                    .file_name
                    .ends_with("Windows SDK for Windows Store Apps Headers-x86_en-us.msi")
            })
            .with_context(|| format!("unable to find Windows SDK for Windows Store Apps Headers-x86_en-us.msi for {}", sdk.id))?;

        pruned.push(Payload {
            filename: format!("{}_store_headers.msi", sdk.id).into(),
            sha256: header_payload.sha256.clone(),
            url: header_payload.url.clone(),
            size: header_payload.size,
            install_size: None,
            kind: PayloadKind::SdkHeaders,
            variant: Some(Variant::Store),
            target_arch: None,
        });

        // https://github.com/Jake-Shadle/xwin/issues/128
        let header_payload = sdk.payloads.iter().find(|payload| {
            payload
                .file_name
                .ends_with("Windows SDK for Windows Store Apps Headers OnecoreUap-x86_en-us.msi")
        });

        if let Some(header_payload) = header_payload {
            pruned.push(Payload {
                filename: format!("{}_store_headers_onecoreuap.msi", sdk.id).into(),
                sha256: header_payload.sha256.clone(),
                url: header_payload.url.clone(),
                size: header_payload.size,
                install_size: None,
                kind: PayloadKind::SdkHeaders,
                variant: Some(Variant::Store),
                target_arch: None,
            });
        }

        for arch in Arch::iter(arches) {
            if arch == Arch::X86 {
                continue;
            }

            let header_payload = sdk
                .payloads
                .iter()
                .find(|payload| stupid_naming(&payload.file_name, arch, "Headers"))
                .with_context(|| format!("unable to find {arch} headers for {}", sdk.id))?;

            pruned.push(Payload {
                filename: format!("{}_{}_headers.msi", sdk.id, arch.as_ms_str()).into(),
                sha256: header_payload.sha256.clone(),
                url: header_payload.url.clone(),
                size: header_payload.size,
                install_size: None,
                kind: PayloadKind::SdkHeaders,
                variant: None,
                target_arch: Some(arch),
            });

            let header_payload = sdk.payloads.iter().find(|payload| {
                payload
                    .file_name
                    .strip_prefix("Installers")
                    .and_then(|fname| fname[1..].strip_prefix("Windows SDK OnecoreUap Headers "))
                    .and_then(|fname| fname.strip_suffix("-x86_en-us.msi"))
                    .is_some_and(|fname| fname == arch.as_ms_str())
            });
            if let Some(header_payload) = header_payload {
                pruned.push(Payload {
                    filename: format!("{}_{}_uap_headers.msi", sdk.id, arch.as_ms_str()).into(),
                    sha256: header_payload.sha256.clone(),
                    url: header_payload.url.clone(),
                    size: header_payload.size,
                    install_size: None,
                    kind: PayloadKind::SdkHeaders,
                    variant: None,
                    target_arch: Some(arch),
                });
            }
        }
    }

    // Each target architecture has its own separate installer. Oh, and we also
    // have to get the Windows Store Apps Libs, which has such libraries as
    // kernel32 etc. :p
    {
        for arch in Arch::iter(arches) {
            let lib = sdk
                .payloads
                .iter()
                .find(|payload| stupid_naming(&payload.file_name, arch, "Libs"))
                .with_context(|| format!("unable to find SDK libs for '{arch}'"))?;

            pruned.push(Payload {
                filename: format!("{}_libs_{}.msi", sdk.id, arch).into(),
                sha256: lib.sha256.clone(),
                url: lib.url.clone(),
                size: lib.size,
                install_size: None,
                kind: PayloadKind::SdkLibs,
                variant: None,
                target_arch: Some(arch),
            });
        }

        let lib_payload = sdk
            .payloads
            .iter()
            .find(|payload| {
                payload
                    .file_name
                    .ends_with("Windows SDK for Windows Store Apps Libs-x86_en-us.msi")
            })
            .with_context(|| {
                format!(
                    "unable to find Windows SDK for Windows Store Apps Libs-x86_en-us.msi for {}",
                    sdk.id
                )
            })?;

        pruned.push(Payload {
            filename: format!("{}_store_libs.msi", sdk.id).into(),
            sha256: lib_payload.sha256.clone(),
            url: lib_payload.url.clone(),
            size: lib_payload.size,
            install_size: None,
            kind: PayloadKind::SdkStoreLibs,
            variant: None,
            target_arch: None,
        });
    }

    // Take the Universal CRT bundled with the selected SDK, as Visual Studio does.
    // The standalone `Microsoft.Windows.UniversalCRT.HeadersLibsSources.Msi`
    // package in the VS 17 manifest is an old UCRT kept for v140/XP toolsets
    // and is missing headers such as `stdalign.h` and `tgmath.h`
    // (Jake-Shadle/xwin#144, #189).
    {
        let msi = sdk
            .payloads
            .iter()
            .find(|payload| {
                payload
                    .file_name
                    .strip_prefix("Installers")
                    .is_some_and(|name| {
                        name.trim_start_matches(['\\', '/'])
                            == "Universal CRT Headers Libraries and Sources-x86_en-us.msi"
                    })
            })
            .with_context(|| format!("unable to find Universal CRT MSI in {}", sdk.id))?;

        pruned.push(Payload {
            filename: "ucrt.msi".into(),
            sha256: msi.sha256.clone(),
            url: msi.url.clone(),
            size: msi.size,
            install_size: None,
            kind: PayloadKind::Ucrt,
            variant: None,
            target_arch: None,
        });
    }

    Ok(sdk_version.to_string())
}

use serde::{Deserialize, Serialize, de};

#[derive(Default)]
pub struct Map {
    pub crt: Block,
    pub sdk: Block,
    pub vcrd: Block,
}

impl<'de> Deserialize<'de> for Map {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        struct V;

        impl<'de> de::Visitor<'de> for V {
            type Value = Map;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("xwin::Map")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: de::MapAccess<'de>,
            {
                let mut crt = None;
                let mut sdk = None;
                let mut vcrd = None;

                while let Some((k, v)) = map.next_entry()? {
                    match k {
                        "crt" => crt = Some(v),
                        "sdk" => sdk = Some(v),
                        "vcrd" => vcrd = Some(v),
                        unknown => {
                            return Err(de::Error::unknown_field(unknown, &["crt", "sdk", "vcrd"]));
                        }
                    }
                }

                Ok(Map {
                    crt: crt.ok_or_else(|| de::Error::missing_field("crt"))?,
                    sdk: sdk.ok_or_else(|| de::Error::missing_field("sdk"))?,
                    vcrd: vcrd.ok_or_else(|| de::Error::missing_field("vcrd"))?,
                })
            }
        }

        deserializer.deserialize_map(V)
    }
}

impl Serialize for Map {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;

        let mut s = serializer.serialize_map(None)?;

        s.serialize_entry("crt", &self.crt)?;
        s.serialize_entry("sdk", &self.sdk)?;
        s.serialize_entry("vcrd", &self.vcrd)?;

        s.end()
    }
}

impl Map {
    fn clear(&mut self) {
        self.crt.clear();
        self.sdk.clear();
        self.vcrd.clear();
    }
}

#[derive(Default)]
pub struct Block {
    pub headers: Section,
    pub libs: Section,
}

impl<'de> Deserialize<'de> for Block {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        struct V;

        impl<'de> de::Visitor<'de> for V {
            type Value = Block;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("xwin::Block")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: de::MapAccess<'de>,
            {
                let mut headers = None;
                let mut libs = None;

                while let Some((k, v)) = map.next_entry()? {
                    match k {
                        "headers" => headers = Some(v),
                        "libs" => libs = Some(v),
                        unknown => {
                            return Err(de::Error::unknown_field(unknown, &["headers", "libs"]));
                        }
                    }
                }

                Ok(Block {
                    headers: headers.ok_or_else(|| de::Error::missing_field("headers"))?,
                    libs: libs.ok_or_else(|| de::Error::missing_field("libs"))?,
                })
            }
        }

        deserializer.deserialize_map(V)
    }
}

impl Serialize for Block {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;

        let mut s = serializer.serialize_map(None)?;

        s.serialize_entry("headers", &self.headers)?;
        s.serialize_entry("libs", &self.libs)?;

        s.end()
    }
}

impl Block {
    fn clear(&mut self) {
        self.headers.clear();
        self.libs.clear();
    }
}

#[derive(Copy, Clone)]
pub enum SectionKind {
    CrtHeader,
    CrtLib,
    SdkHeader,
    SdkLib,
    VcrDebug,
}

#[derive(Default)]
pub struct Section {
    pub filter: BTreeSet<String>,
    pub symlinks: BTreeMap<String, Vec<String>>,
}

impl<'de> Deserialize<'de> for Section {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        struct V;

        impl<'de> de::Visitor<'de> for V {
            type Value = Section;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("xwin::Section")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: de::MapAccess<'de>,
            {
                let mut filter = BTreeSet::default();
                let mut symlinks = BTreeMap::default();

                while let Some(k) = map.next_key()? {
                    match k {
                        "filter" => filter = map.next_value()?,
                        "symlinks" => symlinks = map.next_value()?,
                        unknown => {
                            return Err(de::Error::unknown_field(unknown, &["filter", "symlinks"]));
                        }
                    }
                }

                Ok(Section { filter, symlinks })
            }
        }

        deserializer.deserialize_map(V)
    }
}

impl Serialize for Section {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;

        let mut s = serializer.serialize_map(None)?;

        if !self.filter.is_empty() {
            s.serialize_entry("filter", &self.filter)?;
        }

        if !self.symlinks.is_empty() {
            s.serialize_entry("symlinks", &self.symlinks)?;
        }

        s.end()
    }
}

impl Section {
    fn clear(&mut self) {
        self.filter.clear();
        self.symlinks.clear();
    }
}

#[cfg(unix)]
#[inline]
fn symlink(original: &str, link: &Path) -> Result<(), Error> {
    std::os::unix::fs::symlink(original, link)
        .with_context(|| format!("unable to symlink from {link} to {original}"))
}

#[cfg(windows)]
#[inline]
fn symlink(_original: &str, _link: &Path) -> Result<(), Error> {
    Ok(())
}

#[inline]
fn symlink_on_windows_too(original: &str, link: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    {
        symlink(original, link)
    }

    #[cfg(windows)]
    {
        let full_path = link.parent().unwrap().join(original);
        if full_path.is_dir() {
            std::os::windows::fs::symlink_dir(original, link)
                .with_context(|| format!("unable to symlink from {link} to {original}"))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod test {
    use super::{
        Arch, PayloadKind, Variant, get_atl, get_crt, get_latest_sdk_version as glsv, get_sdk,
        manifest,
    };
    use std::collections::BTreeMap;

    fn vsix_pkgs(ids: &[&str]) -> BTreeMap<String, manifest::ManifestItem> {
        ids.iter()
            .map(|&id| {
                let item = serde_json::from_value(serde_json::json!({
                    "id": id,
                    "version": "14.44.0",
                    "type": "Vsix",
                    "payloads": [{
                        "fileName": format!("{id}.vsix"),
                        "sha256": "00".repeat(32),
                        "size": 1,
                        "url": "https://example.invalid",
                    }],
                }))
                .unwrap();
                (id.to_owned(), item)
            })
            .collect()
    }

    #[test]
    fn sdk_versions() {
        let just_10 = [
            "Win10SDK_10.0.1629".to_owned(),
            "Win10SDK_10.0.17763".to_owned(),
            "Win10SDK_10.0.17134".to_owned(),
        ];

        let (full, vers) = glsv(just_10.iter()).unwrap();

        assert_eq!(just_10[1], full);
        assert_eq!("10.0.17763", vers.to_string());

        let just_11 = [
            "Win11SDK_10.0.22001".to_owned(),
            "Win11SDK_10.0.22000".to_owned(),
        ];

        assert_eq!(just_11[0], glsv(just_11.iter()).unwrap().0);

        assert_eq!(
            just_11[0],
            glsv(just_11.iter().chain(just_10.iter())).unwrap().0
        );
    }

    #[test]
    fn crt_debug_packages_follow_include_debug_libs() {
        let mut pkgs = vsix_pkgs(&[
            "Microsoft.VC.14.44.CRT.Headers.base",
            "Microsoft.VC.14.44.CRT.x64.Desktop.base",
            "Microsoft.VC.14.44.CRT.ARM64.Desktop.base",
            "Microsoft.VC.14.44.CRT.ARM64.Desktop.debug.base",
        ]);
        pkgs.insert(
            "Microsoft.VisualStudio.Product.BuildTools".to_owned(),
            serde_json::from_value(serde_json::json!({
                "id": "Microsoft.VisualStudio.Product.BuildTools",
                "version": "17.14.0",
                "type": "Product",
                "dependencies": { "Microsoft.VisualStudio.Component.VC.14.44.x86.x64": {} },
            }))
            .unwrap(),
        );

        let crt_libs = |include_debug_libs| {
            let mut pruned = Vec::new();
            get_crt(
                &pkgs,
                Arch::X86_64 as u32 | Arch::Aarch64 as u32,
                Variant::Desktop as u32,
                &mut pruned,
                false,
                include_debug_libs,
                None,
            )
            .unwrap();
            pruned
                .into_iter()
                .filter(|p| p.kind == PayloadKind::CrtLibs)
                .map(|p| (p.filename.to_string(), p.target_arch, p.variant))
                .collect::<Vec<_>>()
        };

        let desktop = Some(Variant::Desktop);
        let base = vec![
            (
                "Microsoft.VC.14.44.CRT.x64.Desktop.base.vsix".to_owned(),
                Some(Arch::X86_64),
                desktop,
            ),
            (
                "Microsoft.VC.14.44.CRT.arm64.Desktop.base.vsix".to_owned(),
                Some(Arch::Aarch64),
                desktop,
            ),
        ];
        assert_eq!(crt_libs(false), base);

        let mut with_debug = base;
        with_debug.push((
            "Microsoft.VC.14.44.CRT.arm64.Desktop.debug.base.vsix".to_owned(),
            Some(Arch::Aarch64),
            desktop,
        ));
        assert_eq!(crt_libs(true), with_debug);
    }

    #[test]
    fn atl_spectre_libs_are_selected_and_tagged() {
        let pkgs = vsix_pkgs(&[
            "Microsoft.VC.14.52.ATL.Headers.base",
            "Microsoft.VC.14.52.ATL.X64.base",
            "Microsoft.VC.14.52.ATL.X64.Spectre.base",
        ]);

        let mut pruned = Vec::new();
        get_atl(&pkgs, Arch::X86_64 as u32, true, &mut pruned, "14.52").unwrap();

        let libs: Vec<_> = pruned
            .iter()
            .filter(|p| p.kind == PayloadKind::AtlLibs)
            .map(|p| (p.filename.as_str(), p.variant))
            .collect();
        assert_eq!(
            libs,
            vec![
                ("Microsoft.VC.14.52.ATL.X64.base.vsix", None),
                (
                    "Microsoft.VC.14.52.ATL.X64.Spectre.base.vsix",
                    Some(Variant::Spectre)
                ),
            ]
        );
    }

    #[test]
    fn get_sdk_prefers_sdk_bundled_ucrt_over_standalone() {
        let mut pkgs = BTreeMap::new();
        pkgs.insert(
            "Microsoft.Windows.UniversalCRT.HeadersLibsSources.Msi".to_owned(),
            serde_json::from_value(serde_json::json!({
                "id": "Microsoft.Windows.UniversalCRT.HeadersLibsSources.Msi",
                "version": "10.0.10240",
                "type": "Msi",
                "payloads": [{
                    "fileName": "Universal CRT Headers Libraries and Sources-x86_en-us.msi",
                    "sha256": "11".repeat(32),
                    "size": 1,
                    "url": "https://example.invalid/old-ucrt.msi",
                }],
            }))
            .unwrap(),
        );
        pkgs.insert(
            "Win11SDK_10.0.26100".to_owned(),
            serde_json::from_value(serde_json::json!({
                "id": "Win11SDK_10.0.26100",
                "version": "10.0.26100.1",
                "type": "Msi",
                "payloads": [
                    {
                        "fileName": "Installers\\Windows SDK Desktop Headers x86-x86_en-us.msi",
                        "sha256": "01".repeat(32),
                        "size": 1,
                        "url": "https://example.invalid/h.msi",
                    },
                    {
                        "fileName": "Installers\\Windows SDK for Windows Store Apps Headers-x86_en-us.msi",
                        "sha256": "02".repeat(32),
                        "size": 1,
                        "url": "https://example.invalid/sh.msi",
                    },
                    {
                        "fileName": "Installers\\Windows SDK Desktop Headers x64-x86_en-us.msi",
                        "sha256": "03".repeat(32),
                        "size": 1,
                        "url": "https://example.invalid/h64.msi",
                    },
                    {
                        "fileName": "Installers\\Windows SDK Desktop Libs x64-x86_en-us.msi",
                        "sha256": "04".repeat(32),
                        "size": 1,
                        "url": "https://example.invalid/l64.msi",
                    },
                    {
                        "fileName": "Installers\\Windows SDK for Windows Store Apps Libs-x86_en-us.msi",
                        "sha256": "05".repeat(32),
                        "size": 1,
                        "url": "https://example.invalid/sl.msi",
                    },
                    {
                        "fileName": "Installers\\Universal CRT Headers Libraries and Sources-x86_en-us.msi",
                        "sha256": "22".repeat(32),
                        "size": 1,
                        "url": "https://example.invalid/sdk-ucrt.msi",
                    },
                ],
            }))
            .unwrap(),
        );

        let mut pruned = Vec::new();
        get_sdk(&pkgs, Arch::X86_64 as u32, None, &mut pruned).unwrap();
        let ucrt = pruned
            .iter()
            .find(|p| p.kind == PayloadKind::Ucrt)
            .expect("ucrt payload");
        assert_eq!(ucrt.url, "https://example.invalid/sdk-ucrt.msi");
    }
}
