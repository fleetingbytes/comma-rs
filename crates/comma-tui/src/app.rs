//! Application state for the comma TUI.

use crate::config::{Config, resolve_active_dongle, store_last_dongle};
use crate::data::DataMsg;
use crate::keys::Action;
use comma_common::{load_fully_uploaded, store_fully_uploaded};
use comma_connect_api::{Device, Route, RouteFiles, UploadQueueItem};
use std::collections::{HashMap, HashSet};

/// A user-requested operation that the main loop should execute.
#[derive(Debug, Clone)]
pub enum PendingOp {
    UploadKind {
        route: String,
        kind: comma_common::FileKind,
    },
    UploadRoute {
        route: String,
    },
    UploadAllListed,
    CancelSelected {
        id: String,
    },
    CancelPending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Routes,
    Queue,
    Device,
    Devices,
    Help,
}

impl Tab {
    pub const ALL: &[Tab] = &[
        Tab::Routes,
        Tab::Queue,
        Tab::Device,
        Tab::Devices,
        Tab::Help,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Routes => "Routes",
            Tab::Queue => "Queue",
            Tab::Device => "Device",
            Tab::Devices => "Devices",
            Tab::Help => "Help",
        }
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let i = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(i + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

pub struct App {
    pub tab: Tab,
    pub selected: usize,
    pub active_dongle: Option<String>,
    /// None = unknown, Some(true) = online, Some(false) = offline.
    pub online: Option<bool>,
    pub routes: Vec<Route>,
    pub route_files: HashMap<String, RouteFiles>,
    /// Fullnames of routes known to be fully uploaded (persisted).
    pub fully_uploaded: HashSet<String>,
    /// When set, the main loop should trigger a fresh files query for this route.
    pub refresh_requested: Option<String>,
    /// When true, the main loop should refresh files for all currently listed routes
    /// (used after the upload queue becomes empty so status indicators update).
    pub refresh_all_files: bool,
    /// When set, the main loop should perform this upload/cancel operation.
    pub pending_op: Option<PendingOp>,
    pub queue: Vec<UploadQueueItem>,
    pub devices: Vec<Device>,
    pub device_detail: Option<Device>,
    pub routes_status: String,
    pub queue_status: String,
    pub devices_status: String,
    pub device_status: String,
    pub should_quit: bool,
    /// When true, quit only after in-flight Athena uploads finish.
    pub graceful_quit_requested: bool,
}

impl App {
    pub fn new(config: Config, cli_dongle: Option<&str>) -> Self {
        let active_dongle = resolve_active_dongle(&config, cli_dongle);
        let tab = if active_dongle.is_none() {
            Tab::Devices
        } else {
            Tab::Routes
        };
        Self {
            tab,
            selected: 0,
            active_dongle,
            online: None,
            routes: Vec::new(),
            route_files: HashMap::new(),
            fully_uploaded: load_fully_uploaded(),
            refresh_requested: None,
            refresh_all_files: false,
            pending_op: None,
            queue: Vec::new(),
            devices: Vec::new(),
            device_detail: None,
            routes_status: "loading…".into(),
            queue_status: "loading…".into(),
            devices_status: "loading…".into(),
            device_status: "loading…".into(),
            should_quit: false,
            graceful_quit_requested: false,
        }
    }

    pub fn on_action(&mut self, action: Action) {
        match action {
            Action::Quit => self.graceful_quit_requested = true,
            Action::ForceQuit => self.should_quit = true,
            Action::Help => self.tab = Tab::Help,
            Action::NextTab => {
                self.tab = self.tab.next();
                self.selected = 0;
            }
            Action::PrevTab => {
                self.tab = self.tab.prev();
                self.selected = 0;
            }
            Action::MoveDown => self.selected = self.selected.saturating_add(1),
            Action::MoveUp => self.selected = self.selected.saturating_sub(1),
            Action::Select => {
                if self.tab == Tab::Devices
                    && let Some(d) = self.devices.get(self.selected)
                {
                    let id = d.dongle_id.clone();
                    self.active_dongle = Some(id.clone());
                    let _ = store_last_dongle(&id);
                    // Caller (main loop) will see the change and trigger a reload.
                }
            }
            Action::PageDown => self.selected = self.selected.saturating_add(10),
            Action::PageUp => self.selected = self.selected.saturating_sub(10),
            Action::RefreshUploadStatus => {
                if self.tab == Tab::Routes
                    && let Some(r) = self.routes.get(self.selected)
                {
                    self.refresh_requested = Some(r.fullname.clone());
                }
            }
            Action::UploadLog => self.request_upload_kind(comma_common::FileKind::Log),
            Action::UploadFCamera => self.request_upload_kind(comma_common::FileKind::Road),
            Action::UploadECamera => self.request_upload_kind(comma_common::FileKind::WideRoad),
            Action::UploadDCamera => self.request_upload_kind(comma_common::FileKind::Driver),
            Action::UploadRoute => {
                if self.tab == Tab::Routes
                    && let Some(r) = self.routes.get(self.selected)
                {
                    self.pending_op = Some(PendingOp::UploadRoute {
                        route: r.fullname.clone(),
                    });
                }
            }
            Action::UploadAllListed => {
                if self.tab == Tab::Routes && !self.routes.is_empty() {
                    self.pending_op = Some(PendingOp::UploadAllListed);
                }
            }
            Action::CancelSelected => {
                if self.tab == Tab::Queue
                    && let Some(item) = self.queue.get(self.selected)
                    && let Some(id) = item.id.clone()
                {
                    self.pending_op = Some(PendingOp::CancelSelected { id });
                }
            }
            Action::CancelPending => {
                if self.tab == Tab::Queue {
                    self.pending_op = Some(PendingOp::CancelPending);
                }
            }
        }
    }

    fn request_upload_kind(&mut self, kind: comma_common::FileKind) {
        if self.tab == Tab::Routes
            && let Some(r) = self.routes.get(self.selected)
        {
            self.pending_op = Some(PendingOp::UploadKind {
                route: r.fullname.clone(),
                kind,
            });
        }
    }

    pub fn apply_msg(&mut self, msg: DataMsg) {
        match msg {
            DataMsg::Devices(Ok(devs)) => {
                self.devices = devs;
                self.devices_status = if self.devices.is_empty() {
                    "no devices".into()
                } else {
                    String::new()
                };
            }
            DataMsg::Devices(Err(e)) => {
                self.devices_status = format!("error: {e}");
            }
            DataMsg::Routes(Ok(routes)) => {
                self.routes = routes;
                self.routes_status = if self.routes.is_empty() {
                    "no routes".into()
                } else {
                    String::new()
                };
                self.clamp_selection();
            }
            DataMsg::Routes(Err(e)) => {
                self.routes_status = format!("error: {e}");
            }
            DataMsg::RouteFiles(name, Ok(files)) => {
                // Determine if fully uploaded (all kinds >= segment count).
                // We need the route's maxqlog; look it up.
                let segs = self
                    .routes
                    .iter()
                    .find(|r| r.fullname == name)
                    .and_then(|r| r.maxqlog)
                    .map(|m| m + 1)
                    .unwrap_or(0);
                let route_ts = name
                    .split_once('|')
                    .map(|(_, ts)| ts)
                    .unwrap_or(name.as_str());
                let present = |uploaded: &[String], filename: &str| -> i32 {
                    if segs <= 0 {
                        return 0;
                    }
                    (0..segs)
                        .filter(|&n| {
                            let needle = format!("{route_ts}/{n}/{filename}");
                            uploaded.iter().any(|p| p.contains(&needle))
                        })
                        .count() as i32
                };
                let fully = segs > 0
                    && present(&files.qlogs, "qlog.zst") >= segs
                    && present(&files.qcameras, "qcamera.ts") >= segs
                    && present(&files.logs, "rlog.zst") >= segs
                    && present(&files.cameras, "fcamera.hevc") >= segs
                    && present(&files.ecameras, "ecamera.hevc") >= segs
                    && present(&files.dcameras, "dcamera.hevc") >= segs;
                if fully {
                    if self.fully_uploaded.insert(name.clone()) {
                        let _ = store_fully_uploaded(&self.fully_uploaded);
                    }
                } else {
                    // If it was previously cached as full but is no longer, remove it.
                    if self.fully_uploaded.remove(&name) {
                        let _ = store_fully_uploaded(&self.fully_uploaded);
                    }
                }
                self.route_files.insert(name, files);
            }
            DataMsg::RouteFiles(_, Err(_)) => {
                // ignore individual file fetch errors for now
            }
            DataMsg::Queue(Ok(q)) => {
                let was_nonempty = !self.queue.is_empty();
                self.queue = q;
                self.online = Some(true);
                self.queue_status = if self.queue.is_empty() {
                    "queue empty".into()
                } else {
                    String::new()
                };
                // After uploads finish (queue goes empty), refresh route files so
                // the Routes tab status indicators update without a manual Ctrl-r.
                if was_nonempty && self.queue.is_empty() && !self.routes.is_empty() {
                    self.refresh_all_files = true;
                }
                self.clamp_selection();
            }
            DataMsg::Queue(Err(e)) => {
                let msg = e.to_string();
                if msg.contains("device offline") || msg.contains("not registered") {
                    self.online = Some(false);
                    self.queue.clear();
                    self.queue_status = "device offline".into();
                } else {
                    self.queue_status = format!("error: {e}");
                }
            }
            DataMsg::DeviceDetail(Ok(d)) => {
                self.device_detail = Some(d);
                self.device_status = String::new();
            }
            DataMsg::DeviceDetail(Err(e)) => {
                self.device_status = format!("error: {e}");
            }
        }
    }

    pub fn current_len(&self) -> usize {
        match self.tab {
            Tab::Routes => self.routes.len(),
            Tab::Queue => self.queue.len(),
            Tab::Devices => self.devices.len(),
            Tab::Device | Tab::Help => 1,
        }
    }

    pub fn clamp_selection(&mut self) {
        let len = self.current_len();
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }

    /// Alias for the active dongle, if known from the devices list.
    pub fn active_alias(&self) -> Option<&str> {
        let id = self.active_dongle.as_deref()?;
        self.devices
            .iter()
            .find(|d| d.dongle_id == id)
            .and_then(|d| d.alias.as_deref())
            .filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_cycle() {
        assert_eq!(Tab::Routes.next(), Tab::Queue);
        assert_eq!(Tab::Help.next(), Tab::Routes);
        assert_eq!(Tab::Routes.prev(), Tab::Help);
    }

    #[test]
    fn select_on_devices_updates_active() {
        let mut app = App::new(Config::default(), None);
        app.tab = Tab::Devices;
        app.devices = vec![
            Device {
                dongle_id: "aaa".into(),
                alias: None,
                serial: None,
                device_type: None,
                is_owner: true,
                is_paired: true,
                prime: false,
                prime_type: None,
                openpilot_version: None,
                last_gps_lat: None,
                last_gps_lng: None,
                last_gps_time: None,
                extra: serde_json::Value::Null,
            },
            Device {
                dongle_id: "bbb".into(),
                alias: Some("my car".into()),
                serial: None,
                device_type: None,
                is_owner: true,
                is_paired: true,
                prime: false,
                prime_type: None,
                openpilot_version: None,
                last_gps_lat: None,
                last_gps_lng: None,
                last_gps_time: None,
                extra: serde_json::Value::Null,
            },
        ];
        app.selected = 1;
        app.on_action(Action::Select);
        assert_eq!(app.active_dongle.as_deref(), Some("bbb"));
        assert_eq!(app.active_alias(), Some("my car"));
    }
}
