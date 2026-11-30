use comma_connect_api::RouteFiles;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

/// Upload status for one file type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusSymbol {
    pub letter: char,
    pub color: Color,
    pub dim: bool,
}

/// Count how many of the first `segment_count` segments have a file of the
/// given kind present in the RouteFiles arrays.
///
/// Uses the same storage-key presence check as `missing_route_paths`
/// (`{route_ts}/{n}/{filename}` appears in a signed URL).
fn present_segment_count(
    route_ts: &str,
    segment_count: i32,
    filename: &str,
    uploaded: &[String],
) -> i32 {
    if segment_count <= 0 {
        return 0;
    }
    (0..segment_count)
        .filter(|&n| {
            let needle = format!("{route_ts}/{n}/{filename}");
            uploaded.iter().any(|p| p.contains(&needle))
        })
        .count() as i32
}

/// Compute the upload status symbol group for a route.
///
/// `segment_count` is maxqlog + 1 (segments are 0-indexed).
/// Order: l c L F W D
/// Normal color = all segments uploaded, dim = partial, space = none.
///
/// Presence is determined by whether a signed URL containing the segment key
/// exists, not by array length (which is incorrect with gaps).
pub fn upload_status_symbols(
    files: &RouteFiles,
    route_ts: &str,
    segment_count: i32,
) -> Vec<StatusSymbol> {
    let present = |uploaded: &[String], filename: &str| -> i32 {
        present_segment_count(route_ts, segment_count, filename, uploaded)
    };
    let kinds = [
        ('l', Color::DarkGray, present(&files.qlogs, "qlog.zst")),
        ('c', Color::Yellow, present(&files.qcameras, "qcamera.ts")),
        ('L', Color::Green, present(&files.logs, "rlog.zst")),
        ('F', Color::Cyan, present(&files.cameras, "fcamera.hevc")),
        (
            'W',
            Color::Magenta,
            present(&files.ecameras, "ecamera.hevc"),
        ),
        ('D', Color::Red, present(&files.dcameras, "dcamera.hevc")),
    ];
    kinds
        .into_iter()
        .map(|(letter, color, uploaded)| {
            let dim = segment_count > 0 && uploaded < segment_count && uploaded > 0;
            let ch = if uploaded == 0 { ' ' } else { letter };
            StatusSymbol {
                letter: ch,
                color,
                dim,
            }
        })
        .collect()
}

/// Convert status symbols to ratatui Spans for display.
pub fn status_spans(symbols: &[StatusSymbol]) -> Vec<Span<'static>> {
    symbols
        .iter()
        .map(|s| {
            let mut style = Style::default().fg(s.color);
            if s.dim {
                style = style.add_modifier(Modifier::DIM);
            }
            Span::styled(s.letter.to_string(), style)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use comma_connect_api::RouteFiles;
    use ratatui::style::Color;

    fn files_with(
        qlogs: usize,
        qcams: usize,
        logs: usize,
        cams: usize,
        ecams: usize,
        dcams: usize,
    ) -> RouteFiles {
        fn urls(n: usize, filename: &str) -> Vec<String> {
            (0..n)
                .map(|i| format!("https://example/dongle/ts/{i}/{filename}?sig=1"))
                .collect()
        }
        RouteFiles {
            qlogs: urls(qlogs, "qlog.zst"),
            qcameras: urls(qcams, "qcamera.ts"),
            logs: urls(logs, "rlog.zst"),
            cameras: urls(cams, "fcamera.hevc"),
            ecameras: urls(ecams, "ecamera.hevc"),
            dcameras: urls(dcams, "dcamera.hevc"),
            ..Default::default()
        }
    }

    #[test]
    fn full_and_partial_and_none() {
        // maxqlog=2 => 3 segments
        let files = files_with(3, 3, 1, 0, 2, 0);
        let symbols = upload_status_symbols(&files, "ts", 3);
        assert_eq!(symbols.len(), 6);
        // l full normal grey
        assert_eq!(symbols[0].letter, 'l');
        assert_eq!(symbols[0].color, Color::DarkGray);
        assert!(!symbols[0].dim);
        // c full normal yellow
        assert_eq!(symbols[1].letter, 'c');
        assert_eq!(symbols[1].color, Color::Yellow);
        assert!(!symbols[1].dim);
        // L partial dim green
        assert_eq!(symbols[2].letter, 'L');
        assert_eq!(symbols[2].color, Color::Green);
        assert!(symbols[2].dim);
        // F none space
        assert_eq!(symbols[3].letter, ' ');
        // W partial dim magenta
        assert_eq!(symbols[4].letter, 'W');
        assert_eq!(symbols[4].color, Color::Magenta);
        assert!(symbols[4].dim);
        // D none space
        assert_eq!(symbols[5].letter, ' ');
    }

    #[test]
    fn all_full() {
        let files = files_with(2, 2, 2, 2, 2, 2);
        let symbols = upload_status_symbols(&files, "ts", 2);
        assert!(symbols.iter().all(|s| s.letter != ' ' && !s.dim));
        assert_eq!(symbols[0].letter, 'l');
        assert_eq!(symbols[3].letter, 'F');
    }

    #[test]
    fn all_none() {
        let files = files_with(0, 0, 0, 0, 0, 0);
        let symbols = upload_status_symbols(&files, "ts", 5);
        assert!(symbols.iter().all(|s| s.letter == ' '));
    }
}
