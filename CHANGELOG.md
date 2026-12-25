# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.1](https://github.com/cross-toolchains/xsysroot/compare/v0.1.0...v0.1.1) - 2026-12-22

### Added

- *(xsysroot)* add xtarget integration, resolve_sysroot facade, and local SDK/NDK reuse
- gate CLI behind default cli feature and document library usage
- *(xwindows)* add Windows MSVC (xwin) and MinGW/UCRT sysroot crate
- consolidate xdroid, xmac, xios, xlinux, xohos into xsysroot monorepo with cli-table and cargo-binstall

### Fixed

- *(xsysroot)* use native path joins in xmac local SDK resolver and facade tests
