//! Shared helper functions used by both `comma-cli` and `comma-tui`.
//!
//! Pure logic that does not depend on a particular UI or CLI framework
//! belongs here so the two front-ends stay consistent.

mod config;
mod state;

pub use config::{CommonConfig, Config, TuiSection};
pub use state::{
    load_fully_uploaded, load_last_dongle, resolve_tui_dongle, state_dir, store_fully_uploaded,
    store_last_dongle,
};

use anyhow::Result;
use comma_connect_api::RouteFiles;

/// Resolve a route name that may be given as a full `dongle|log_id` or
/// as just the log id part.
pub fn resolve_route_name(
    name: &str,
    explicit_dongle: Option<&str>,
    default_dongle: Option<&str>,
) -> Result<String> {
    if name.contains('|') {
        return Ok(name.to_string());
    }
    let dongle = explicit_dongle.or(default_dongle).ok_or_else(|| {
        anyhow::anyhow!(
            "short route name requires a dongle (pass one, set default, or use COMMA_DONGLE)"
        )
    })?;
    Ok(format!("{dongle}|{name}"))
}

/// File kinds that can be requested for upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Road,
    WideRoad,
    Driver,
    Log,
}

impl FileKind {
    pub fn filename(self) -> &'static str {
        match self {
            FileKind::Road => "fcamera.hevc",
            FileKind::WideRoad => "ecamera.hevc",
            FileKind::Driver => "dcamera.hevc",
            FileKind::Log => "rlog.zst",
        }
    }

    pub fn display(self) -> &'static str {
        match self {
            FileKind::Road => "road camera",
            FileKind::WideRoad => "wide road camera",
            FileKind::Driver => "driver camera",
            FileKind::Log => "log",
        }
    }

    pub fn uploaded(self, files: &RouteFiles) -> &[String] {
        match self {
            FileKind::Road => &files.cameras,
            FileKind::WideRoad => &files.ecameras,
            FileKind::Driver => &files.dcameras,
            FileKind::Log => &files.logs,
        }
    }
}

/// Athena upload priority for a segment + kind.
///
/// Lower number = higher priority on the device (range 1..=99).
/// Ordering: segment 0 before 1 before 2 …, and within a segment
/// log → fcamera → ecamera → dcamera.
/// Values stay ≤ 99 so interactive uploads remain ahead of the
/// device's default / firehose priority (99).
pub fn kind_rank(kind: FileKind) -> u8 {
    match kind {
        FileKind::Log => 0,
        FileKind::Road => 1,     // fcamera
        FileKind::WideRoad => 2, // ecamera
        FileKind::Driver => 3,   // dcamera
    }
}

/// Route name extracted from a device path `{route}--{seg}/{filename}`.
pub fn route_from_path(path: &str) -> String {
    path.rsplit_once('/')
        .and_then(|(parent, _)| parent.rsplit_once("--"))
        .map(|(route, _)| route.to_string())
        .unwrap_or_else(|| path.to_string())
}

/// Sort key: route name, then segment number, then log type
/// (log → fcamera → ecamera → dcamera).
pub fn upload_order_key(path: &str) -> (String, i32, u8) {
    (
        route_from_path(path),
        segment_from_path(path),
        kind_rank(kind_from_path(path)),
    )
}

/// Athena priorities for a batch of paths already sorted by `upload_order_key`.
///
/// All files of the same route receive the same priority (the route's rank,
/// starting at 1). Lower number = higher priority. Athena therefore finishes
/// an entire route before starting the next one. Within a route the order of
/// insertion (segment number, then log type) is preserved via created_at.
/// Priorities are clamped to 1..=99.
pub fn priorities_for_sorted_paths(paths: &[String]) -> Vec<i32> {
    let mut priorities = Vec::with_capacity(paths.len());
    let mut current_route = String::new();
    let mut route_rank = 0i32;
    for path in paths {
        let route = route_from_path(path);
        if route != current_route {
            current_route = route;
            route_rank = (route_rank + 1).clamp(1, 99);
        }
        priorities.push(route_rank);
    }
    priorities
}

/// Legacy: sequential priority by rank. Prefer `priorities_for_sorted_paths`
/// so that whole routes stay together.
pub fn priority_for_rank(rank: usize) -> i32 {
    (1 + rank as i32).clamp(1, 99)
}

/// Legacy per-item priority (segment + kind only). Prefer sorting a batch
/// and using `priority_for_rank` when multiple routes are involved.
pub fn upload_priority(segment: i32, kind: FileKind) -> i32 {
    (1 + segment * 4 + kind_rank(kind) as i32).clamp(1, 99)
}

/// Extract the segment number from a device path of the form `{route}--{n}/{filename}`.
pub fn segment_from_path(path: &str) -> i32 {
    path.rsplit_once('/')
        .and_then(|(parent, _)| parent.rsplit_once("--"))
        .and_then(|(_, seg)| seg.parse().ok())
        .unwrap_or(0)
}

/// Infer FileKind from a device path / filename.
pub fn kind_from_path(path: &str) -> FileKind {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    if name.contains("ecamera") {
        FileKind::WideRoad
    } else if name.contains("dcamera") {
        FileKind::Driver
    } else if name.contains("fcamera") {
        FileKind::Road
    } else {
        FileKind::Log
    }
}

/// Compute the list of device paths that still need to be uploaded for a
/// route, optionally limited to the first `limit` segments.
pub fn missing_route_paths(
    route_ts: &str,
    segment_count: i32,
    files: &RouteFiles,
    limit: Option<u32>,
) -> Vec<String> {
    let segments = match limit {
        Some(l) => segment_count.min(l as i32),
        None => segment_count,
    };
    // Preferred order within a segment: log, fcamera, ecamera, dcamera.
    let kinds = [
        FileKind::Log,
        FileKind::Road,
        FileKind::WideRoad,
        FileKind::Driver,
    ];
    let mut paths = Vec::new();
    for n in 0..segments {
        for kind in kinds {
            // Official logic (new-connect generateMissingFilePaths): a segment+kind
            // is uploaded if any returned path contains the storage key
            // `{route_ts}/{n}/{filename}` (signed URLs are of the form
            // .../dongle/{route_ts}/{n}/{filename}?...).
            // Length-based checks are incorrect when there are gaps or the
            // arrays are not dense prefixes from segment 0.
            let needle = format!("{route_ts}/{n}/{}", kind.filename());
            if kind.uploaded(files).iter().any(|p| p.contains(&needle)) {
                continue;
            }
            paths.push(format!("{route_ts}--{n}/{}", kind.filename()));
        }
    }
    paths
}

/// Unix timestamp (seconds) of `days` days before `now_secs`.
pub fn cutoff_secs(now_secs: u64, days: u32) -> i64 {
    (now_secs as i64) - (days as i64) * 24 * 60 * 60
}

#[cfg(test)]
mod tests {
    use super::*;
    use comma_connect_api::RouteFiles;

    #[test]
    fn full_name_is_passed_through() {
        let name = "44379c05b64fd7e3|00000144--e88a1a5266";
        let resolved = resolve_route_name(name, None, None).unwrap();
        assert_eq!(resolved, name);
    }

    #[test]
    fn short_name_uses_explicit_dongle() {
        let resolved =
            resolve_route_name("00000144--e88a1a5266", Some("44379c05b64fd7e3"), None).unwrap();
        assert_eq!(resolved, "44379c05b64fd7e3|00000144--e88a1a5266");
    }

    #[test]
    fn short_name_falls_back_to_default_dongle() {
        let resolved =
            resolve_route_name("00000144--e88a1a5266", None, Some("44379c05b64fd7e3")).unwrap();
        assert_eq!(resolved, "44379c05b64fd7e3|00000144--e88a1a5266");
    }

    #[test]
    fn short_name_without_dongle_errors() {
        let err = resolve_route_name("00000144--e88a1a5266", None, None).unwrap_err();
        assert!(err.to_string().contains("dongle"));
    }

    #[test]
    fn route_paths_are_zipped_by_segment_and_skip_uploaded() {
        // Paths that look like real signed URLs containing the storage key.
        let files = RouteFiles {
            cameras: vec![
                "https://example/dongle/ts/0/fcamera.hevc?sig=1".into(),
                "https://example/dongle/ts/1/fcamera.hevc?sig=2".into(),
            ],
            dcameras: vec!["https://example/dongle/ts/0/dcamera.hevc?sig=3".into()],
            ecameras: vec![],
            logs: vec![
                "https://example/dongle/ts/0/rlog.zst?sig=4".into(),
                "https://example/dongle/ts/1/rlog.zst?sig=5".into(),
            ],
            ..Default::default()
        };
        let paths = missing_route_paths("ts", 2, &files, None);
        assert_eq!(
            paths,
            vec![
                "ts--0/ecamera.hevc".to_string(),
                "ts--1/ecamera.hevc".to_string(),
                "ts--1/dcamera.hevc".to_string(),
            ]
        );
    }

    #[test]
    fn route_paths_respect_segment_limit() {
        let files = RouteFiles::default();
        let paths = missing_route_paths("ts", 5, &files, Some(1));
        assert_eq!(
            paths,
            vec![
                "ts--0/rlog.zst".to_string(),
                "ts--0/fcamera.hevc".to_string(),
                "ts--0/ecamera.hevc".to_string(),
                "ts--0/dcamera.hevc".to_string(),
            ]
        );
    }

    #[test]
    fn cutoff_is_days_ago_in_seconds() {
        let cutoff = cutoff_secs(1792022400, 14);
        assert_eq!(cutoff, 1792022400 - 14 * 24 * 60 * 60);
    }

    #[test]
    fn priorities_group_by_route() {
        let paths = vec![
            "r1--0/rlog.zst".into(),
            "r1--0/fcamera.hevc".into(),
            "r1--1/rlog.zst".into(),
            "r2--0/rlog.zst".into(),
            "r2--0/fcamera.hevc".into(),
            "r3--5/dcamera.hevc".into(),
        ];
        let prio = priorities_for_sorted_paths(&paths);
        assert_eq!(prio, vec![1, 1, 1, 2, 2, 3]);
    }
}
