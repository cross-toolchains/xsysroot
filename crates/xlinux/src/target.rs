//! Linux target triple and glibc/musl baseline definitions.

pub const DEFAULT_TARGET: &str = "x86_64-unknown-linux-gnu";
pub const DEFAULT_GLIBC: &str = "2.31";
pub const DEFAULT_ALPINE_BRANCH: &str = "v3.21";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Libc {
    Gnu,
    Musl,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxTarget {
    pub triple: String,
    pub arch: Arch,
    pub libc: Libc,
}

#[derive(Debug, Clone, Copy)]
pub struct DebianSuite {
    pub glibc: &'static str,
    pub codename: &'static str,
    pub mirror: &'static str,
    pub gcc_major: &'static str,
}

pub const DEBIAN_SUITES: &[DebianSuite] = &[
    DebianSuite {
        glibc: "2.36",
        codename: "bookworm",
        mirror: "https://deb.debian.org/debian",
        gcc_major: "12",
    },
    DebianSuite {
        glibc: "2.31",
        codename: "bullseye",
        mirror: "https://deb.debian.org/debian",
        gcc_major: "10",
    },
    DebianSuite {
        glibc: "2.28",
        codename: "buster",
        mirror: "https://archive.debian.org/debian",
        gcc_major: "8",
    },
];

pub const KNOWN_TARGETS: &[&str] = &[
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-musl",
];

impl LinuxTarget {
    /// Parses a Linux target triple or shorthand alias via [`xtarget::Target::parse_loose`],
    /// returning the normalized [`LinuxTarget`] and any optional `.2.xx` glibc version suffix.
    pub fn parse(raw: &str) -> Result<(Self, Option<String>), String> {
        let parsed = xtarget::Target::parse_loose(raw).map_err(|e| e.to_string())?;
        let glibc_suffix = parsed.qualifier().and_then(|q| q.glibc.clone());
        let target = Self::from_xtarget(&parsed)?;
        Ok((target, glibc_suffix))
    }

    /// Constructs a [`LinuxTarget`] from an already-parsed [`xtarget::Target`].
    pub fn from_xtarget(target: &xtarget::Target) -> Result<Self, String> {
        if target.os() != xtarget::TargetOs::Linux {
            return Err(format!(
                "target `{target}` is not a Linux target (detected os: {})",
                target.os().as_str()
            ));
        }

        let cfg = target.rust_cfg();
        if !cfg.abi.is_empty() {
            return Err(format!(
                "unsupported Linux ABI `{}` in `{target}` (supported: {})",
                cfg.abi,
                KNOWN_TARGETS.join(", ")
            ));
        }

        let arch = match cfg.arch {
            "x86_64" => Arch::X86_64,
            "aarch64" => Arch::Aarch64,
            other => {
                return Err(format!(
                    "unsupported Linux architecture `{other}` in `{target}` (supported: x86_64, aarch64)"
                ));
            }
        };

        let libc = match target.libc() {
            xtarget::Libc::Glibc => Libc::Gnu,
            xtarget::Libc::Musl => Libc::Musl,
            _ => {
                return Err(format!(
                    "unsupported Linux libc in `{target}` (supported: -gnu, -musl)"
                ));
            }
        };

        Ok(Self {
            triple: target.as_str().to_string(),
            arch,
            libc,
        })
    }

    pub fn debian_arch(&self) -> &'static str {
        match self.arch {
            Arch::X86_64 => "amd64",
            Arch::Aarch64 => "arm64",
        }
    }

    pub fn alpine_arch(&self) -> &'static str {
        match self.arch {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
        }
    }

    pub fn multiarch_dir(&self) -> &'static str {
        match self.arch {
            Arch::X86_64 => "x86_64-linux-gnu",
            Arch::Aarch64 => "aarch64-linux-gnu",
        }
    }
}

impl TryFrom<&xtarget::Target> for LinuxTarget {
    type Error = String;

    fn try_from(target: &xtarget::Target) -> Result<Self, Self::Error> {
        Self::from_xtarget(target)
    }
}

pub fn resolve_debian_suite(glibc: &str) -> Result<DebianSuite, String> {
    DEBIAN_SUITES
        .iter()
        .copied()
        .find(|s| s.glibc == glibc)
        .ok_or_else(|| {
            format!(
                "unsupported glibc version `{glibc}` (supported: {})",
                DEBIAN_SUITES
                    .iter()
                    .map(|s| s.glibc)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_targets_with_optional_glibc_suffix() {
        let (t, ver) = LinuxTarget::parse("x86_64-unknown-linux-gnu.2.31").unwrap();
        assert_eq!(t.triple, "x86_64-unknown-linux-gnu");
        assert_eq!(t.arch, Arch::X86_64);
        assert_eq!(t.libc, Libc::Gnu);
        assert_eq!(ver.as_deref(), Some("2.31"));

        let (m, ver2) = LinuxTarget::parse("aarch64-unknown-linux-musl").unwrap();
        assert_eq!(m.arch, Arch::Aarch64);
        assert_eq!(m.libc, Libc::Musl);
        assert_eq!(ver2, None);

        // Shorthand aliases and GNU triples normalized via `xtarget`.
        let (short_gnu, _) = LinuxTarget::parse("linux").unwrap();
        assert_eq!(short_gnu.triple, "x86_64-unknown-linux-gnu");
        assert_eq!(short_gnu.libc, Libc::Gnu);

        let (short_musl, _) = LinuxTarget::parse("musl").unwrap();
        assert_eq!(short_musl.triple, "x86_64-unknown-linux-musl");
        assert_eq!(short_musl.libc, Libc::Musl);

        let (gnu_alias, ver3) = LinuxTarget::parse("aarch64-linux-gnu.2.36").unwrap();
        assert_eq!(gnu_alias.triple, "aarch64-unknown-linux-gnu");
        assert_eq!(gnu_alias.arch, Arch::Aarch64);
        assert_eq!(ver3.as_deref(), Some("2.36"));

        // Direct construction from `&xtarget::Target`.
        let xt = xtarget::Target::parse_loose("aarch64-unknown-linux-musl").unwrap();
        let from_xt = LinuxTarget::try_from(&xt).unwrap();
        assert_eq!(from_xt.arch, Arch::Aarch64);
        assert_eq!(from_xt.libc, Libc::Musl);

        // Non-Linux or unsupported arch is rejected.
        assert!(LinuxTarget::parse("x86_64-pc-windows-msvc").is_err());
        assert!(LinuxTarget::parse("riscv64gc-unknown-linux-gnu").is_err());
    }
}
