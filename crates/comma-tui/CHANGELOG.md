# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.3](https://github.com/fleetingbytes/comma-rs/compare/comma-tui-v0.1.2...comma-tui-v0.1.3) - 2026-11-30

### Fixed

- detect uploaded segments by path presence, not array length
- queue whole routes before the next (per-route Athena priority)

## [0.1.2](https://github.com/fleetingbytes/comma-rs/compare/comma-tui-v0.1.1...comma-tui-v0.1.2) - 2026-11-29

### Added

- order uploads by segment then log type; fix Queue column alignment
- *(tui)* Queue tab column labels and sorted order
- *(tui)* continuous upload queue progress via adaptive polling

### Fixed

- replace useless vec! with array in queue sort test
- order upload requests by route, then segment, then log type

## [0.1.1](https://github.com/fleetingbytes/comma-rs/compare/comma-tui-v0.1.0...comma-tui-v0.1.1) - 2026-11-22

### Fixed

- address remaining clippy lints and bump comma-connect-api to 0.2.0

### Other

- apply cargo fmt to satisfy CI check
