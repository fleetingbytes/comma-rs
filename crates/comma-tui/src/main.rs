//! comma — terminal UI for comma devices.

mod app;
mod config;
mod data;
mod keys;
mod status;
mod ui;

use anyhow::Result;
use clap::Parser;
use comma_common::state_dir;
use comma_connect_api::Client;
use crossterm::{
    event::{self, Event, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::fs::{self, OpenOptions};
use std::io;
use std::time::{Duration, Instant};
use tracing::{debug, info};
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};

use crate::app::App;
use crate::config::Config;
use crate::data::{Loader, channel};
use crate::keys::action_for;

#[derive(Parser)]
#[command(name = "comma", version, about = "Terminal UI for comma devices")]
struct Cli {
    /// Reserved for future use. Live log output is disabled while the TUI runs;
    /// all logs go to the log file only.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    #[allow(dead_code)]
    verbose: u8,

    /// Override the active dongle ID
    #[arg(short, long)]
    dongle: Option<String>,

    /// Override the JWT token
    #[arg(long)]
    token: Option<String>,
}

fn init_tracing() -> Result<std::path::PathBuf> {
    // All TUI logs go to the file only. No live stderr output while the TUI runs
    // (it would corrupt the alternate screen). The -v flag is currently unused.
    let dir = state_dir();
    fs::create_dir_all(&dir)?;
    let log_path = dir.join("comma-tui.log");

    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;

    let file_layer = tracing_subscriber::fmt::layer()
        .with_timer(tracing_subscriber::fmt::time::SystemTime)
        .with_target(true)
        .with_ansi(false)
        .with_writer(file)
        .with_filter(EnvFilter::new("trace"));

    tracing_subscriber::registry().with(file_layer).init();

    debug!(log_file = %log_path.display(), "tracing initialized (file only)");
    Ok(log_path)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let _log_path = init_tracing()?;

    let config = Config::load()?;
    let token = config.resolve_token(cli.token.as_deref()).map_err(|e| {
        eprintln!("{e}");
        e
    })?;

    info!("starting comma TUI");
    let mut app = App::new(config, cli.dongle.as_deref());

    let rt = tokio::runtime::Runtime::new()?;
    let (tx, rx) = channel();
    let client = Client::new(token);
    let loader = Loader::new(client, tx, rt.handle().clone());

    // Initial loads
    loader.load_devices();
    if let Some(id) = app.active_dongle.clone() {
        loader.load_for_dongle(&id, app.fully_uploaded.clone());
    }

    let mut last_dongle = app.active_dongle.clone();
    run_tui(&mut app, &loader, &rx, &mut last_dongle)
}

fn run_tui(
    app: &mut App,
    loader: &Loader,
    rx: &std::sync::mpsc::Receiver<crate::data::DataMsg>,
    last_dongle: &mut Option<String>,
) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = loop_tui(&mut terminal, app, loader, rx, last_dongle);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

fn loop_tui(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    loader: &Loader,
    rx: &std::sync::mpsc::Receiver<crate::data::DataMsg>,
    last_dongle: &mut Option<String>,
) -> Result<()> {
    let mut last_tab = app.tab;
    // Start in the past so the first time we enter the Queue tab we poll immediately.
    let mut last_queue_poll = Instant::now() - Duration::from_secs(60);

    loop {
        // Drain any completed fetches
        while let Ok(msg) = rx.try_recv() {
            app.apply_msg(msg);
        }
        // After the upload queue becomes empty, refresh route files so the
        // Routes tab status indicators reflect the newly uploaded segments.
        if app.refresh_all_files {
            app.refresh_all_files = false;
            let names: Vec<_> = app.routes.iter().map(|r| r.fullname.clone()).collect();
            info!(
                count = names.len(),
                "refreshing route files after queue emptied"
            );
            for name in names {
                loader.load_route_files(name);
            }
        }

        // If the user switched dongle, reload its data
        if app.active_dongle != *last_dongle {
            *last_dongle = app.active_dongle.clone();
            if let Some(id) = last_dongle.clone() {
                app.routes_status = "loading…".into();
                app.queue_status = "loading…".into();
                app.device_status = "loading…".into();
                app.online = None;
                app.routes.clear();
                app.route_files.clear();
                app.queue.clear();
                app.device_detail = None;
                loader.load_for_dongle(&id, app.fully_uploaded.clone());
            }
        }

        // Continuous / on-entry polling of the upload queue (see TDR-007).
        // - On entry to Queue tab: one immediate poll (unless known offline).
        // - While on Queue tab and queue is non-empty: poll every 1s.
        // - Empty queue or known offline: no continuous polling.
        if app.tab != last_tab {
            if app.tab == crate::app::Tab::Queue
                && app.online != Some(false)
                && let Some(id) = app.active_dongle.clone()
            {
                loader.load_queue(id);
                last_queue_poll = Instant::now();
            }
            last_tab = app.tab;
        }
        if app.tab == crate::app::Tab::Queue
            && !app.queue.is_empty()
            && app.online != Some(false)
            && last_queue_poll.elapsed() >= Duration::from_secs(1)
            && let Some(id) = app.active_dongle.clone()
        {
            loader.load_queue(id);
            last_queue_poll = Instant::now();
        }

        terminal.draw(|f| ui::draw(f, app))?;
        if event::poll(std::time::Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
        {
            // Always log the raw key event so we can see exactly what the
            // terminal delivered (helps debug modifier / control-char issues).
            debug!(
                code = ?key.code,
                modifiers = ?key.modifiers,
                kind = ?key.kind,
                "key event"
            );
            if key.kind == KeyEventKind::Press {
                if let Some(action) = action_for(&key) {
                    debug!(action = ?action, "key mapped to action");
                    app.on_action(action);
                    app.clamp_selection();
                    if let Some(name) = app.refresh_requested.take() {
                        info!(route = %name, "refresh upload status requested");
                        loader.load_route_files(name);
                    }
                    if let Some(op) = app.pending_op.take()
                        && let Some(dongle) = app.active_dongle.clone()
                    {
                        use crate::app::PendingOp;
                        match op {
                            PendingOp::UploadKind { route, kind } => {
                                info!(route = %route, kind = kind.display(), "requesting kind upload");
                                loader.request_upload_kind(dongle.clone(), route, kind);
                            }
                            PendingOp::UploadRoute { route } => {
                                info!(route = %route, "requesting whole-route upload");
                                loader.request_upload_route(dongle.clone(), route);
                            }
                            PendingOp::UploadAllListed => {
                                let names: Vec<_> =
                                    app.routes.iter().map(|r| r.fullname.clone()).collect();
                                info!(
                                    count = names.len(),
                                    "requesting upload of all listed routes"
                                );
                                loader.request_upload_all(dongle.clone(), names);
                            }
                            PendingOp::CancelSelected { id } => {
                                info!(item_id = %id, "cancelling selected upload");
                                loader.cancel_selected(dongle.clone(), id);
                            }
                            PendingOp::CancelPending => {
                                info!("cancelling all pending uploads");
                                loader.cancel_pending(dongle.clone());
                            }
                        }
                    }
                } else {
                    debug!("key not bound to any action");
                }
            }
        }
        // Graceful quit: wait until in-flight Athena uploads finish.
        if app.graceful_quit_requested && !app.should_quit {
            let n = loader.inflight_uploads();
            if n == 0 {
                info!("graceful quit: no in-flight uploads, exiting");
                app.should_quit = true;
            } else {
                // Status bar already shows the wait; keep the event loop alive.
                let _ = n;
            }
        }
        if app.should_quit {
            break;
        }
    }
    Ok(())
}
