# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0](https://github.com/fleetingbytes/comma-rs/compare/comma-common-v0.1.2...comma-common-v0.2.0) - 2026-11-30

### Fixed

- detect uploaded segments by path presence, not array length
- queue whole routes before the next (per-route Athena priority)

### Other

- remove unused priority helpers

## [0.1.2](https://github.com/fleetingbytes/comma-rs/compare/comma-common-v0.1.1...comma-common-v0.1.2) - 2026-11-29

### Added

- order uploads by segment then log type; fix Queue column alignment

### Fixed

- order upload requests by route, then segment, then log type

## [0.1.1](https://github.com/fleetingbytes/comma-rs/compare/comma-common-v0.1.0...comma-common-v0.1.1) - 2026-11-22

### Fixed

- address remaining clippy lints and bump comma-connect-api to 0.2.0
- elide needless lifetime in FileKind::uploaded

### Other

- apply cargo fmt to satisfy CI check
