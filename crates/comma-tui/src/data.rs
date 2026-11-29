//! Async data loading for the TUI.
//!
//! Fetches are spawned on a tokio runtime and results are sent back via a channel
//! so the UI loop stays responsive.

use anyhow::Result;
use comma_common::{
    FileKind, kind_from_path, missing_route_paths, segment_from_path, upload_priority,
};
use comma_connect_api::{Client, Device, Route, RouteFiles, UploadFileRequest, UploadQueueItem};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
use tokio::runtime::Handle;

pub enum DataMsg {
    Devices(Result<Vec<Device>>),
    Routes(Result<Vec<Route>>),
    RouteFiles(String, Result<RouteFiles>),
    Queue(Result<Vec<UploadQueueItem>>),
    DeviceDetail(Result<Device>),
}

pub struct Loader {
    client: Client,
    tx: Sender<DataMsg>,
    handle: Handle,
    /// Number of in-flight multi-step upload tasks (Athena round-trips).
    inflight_uploads: Arc<AtomicUsize>,
}

impl Loader {
    pub fn new(client: Client, tx: Sender<DataMsg>, handle: Handle) -> Self {
        Self {
            client,
            tx,
            handle,
            inflight_uploads: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Number of upload tasks that have not yet finished their Athena calls.
    pub fn inflight_uploads(&self) -> usize {
        self.inflight_uploads.load(Ordering::Relaxed)
    }

    pub fn load_devices(&self) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let res = client.get_devices().await.map_err(|e| anyhow::anyhow!(e));
            let _ = tx.send(DataMsg::Devices(res));
        });
    }

    pub fn load_routes(
        &self,
        dongle_id: String,
        limit: u32,
        fully_uploaded: std::collections::HashSet<String>,
    ) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let res = client
                .get_routes(&dongle_id, Some(limit), None)
                .await
                .map_err(|e| anyhow::anyhow!(e));
            if let Ok(routes) = &res {
                for r in routes {
                    if fully_uploaded.contains(&r.fullname) {
                        continue; // already known fully uploaded; skip API query
                    }
                    let c = client.clone();
                    let t = tx.clone();
                    let name = r.fullname.clone();
                    tokio::spawn(async move {
                        let files = c
                            .get_route_files(&name)
                            .await
                            .map_err(|e| anyhow::anyhow!(e));
                        let _ = t.send(DataMsg::RouteFiles(name, files));
                    });
                }
            }
            let _ = tx.send(DataMsg::Routes(res));
        });
    }

    /// Force a fresh files query for one route (used by Ctrl-r refresh).
    pub fn load_route_files(&self, route_name: String) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let files = client
                .get_route_files(&route_name)
                .await
                .map_err(|e| anyhow::anyhow!(e));
            let _ = tx.send(DataMsg::RouteFiles(route_name, files));
        });
    }

    pub fn load_queue(&self, dongle_id: String) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let res = client
                .list_upload_queue(&dongle_id)
                .await
                .map_err(|e| anyhow::anyhow!(e));
            let _ = tx.send(DataMsg::Queue(res));
        });
    }

    pub fn load_device_detail(&self, dongle_id: String) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let res = client
                .get_device(&dongle_id)
                .await
                .map_err(|e| anyhow::anyhow!(e));
            let _ = tx.send(DataMsg::DeviceDetail(res));
        });
    }

    /// Load all data for a given dongle (routes + queue + detail).
    pub fn load_for_dongle(
        &self,
        dongle_id: &str,
        fully_uploaded: std::collections::HashSet<String>,
    ) {
        self.load_routes(dongle_id.to_string(), 20, fully_uploaded);
        self.load_queue(dongle_id.to_string());
        self.load_device_detail(dongle_id.to_string());
    }

    /// Request upload of one file kind for a single route (missing segments only).
    pub fn request_upload_kind(&self, dongle_id: String, route_name: String, kind: FileKind) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        let inflight = self.inflight_uploads.clone();
        inflight.fetch_add(1, Ordering::Relaxed);
        self.handle.spawn(async move {
            let _guard = InflightGuard(inflight);
            let _ = do_upload_kind(&client, &dongle_id, &route_name, kind).await;
            // Refresh only after the Athena round-trip completes so new items appear.
            refresh_queue(&client, &dongle_id, &tx).await;
        });
    }

    /// Request upload of all missing file kinds for one route.
    pub fn request_upload_route(&self, dongle_id: String, route_name: String) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        let inflight = self.inflight_uploads.clone();
        inflight.fetch_add(1, Ordering::Relaxed);
        self.handle.spawn(async move {
            let _guard = InflightGuard(inflight);
            let _ = do_upload_route(&client, &dongle_id, &route_name).await;
            refresh_queue(&client, &dongle_id, &tx).await;
        });
    }

    /// Request upload of all missing files for every given route.
    ///
    /// Spawns an independent task per route so the requests run concurrently.
    /// Each task is tracked in `inflight_uploads` so graceful quit can wait
    /// for every Athena round-trip to finish.
    pub fn request_upload_all(&self, dongle_id: String, routes: Vec<String>) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        for name in routes {
            let client = client.clone();
            let dongle = dongle_id.clone();
            let tx = tx.clone();
            let inflight = self.inflight_uploads.clone();
            inflight.fetch_add(1, Ordering::Relaxed);
            self.handle.spawn(async move {
                let _guard = InflightGuard(inflight);
                let _ = do_upload_route(&client, &dongle, &name).await;
                refresh_queue(&client, &dongle, &tx).await;
            });
        }
    }

    /// Cancel one queue item by id.
    ///
    /// Tracked in `inflight_uploads` so graceful quit waits for the Athena call.
    pub fn cancel_selected(&self, dongle_id: String, item_id: String) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        let inflight = self.inflight_uploads.clone();
        inflight.fetch_add(1, Ordering::Relaxed);
        self.handle.spawn(async move {
            let _guard = InflightGuard(inflight);
            let _ = client
                .cancel_upload(&dongle_id, std::slice::from_ref(&item_id))
                .await;
            refresh_queue(&client, &dongle_id, &tx).await;
        });
    }

    /// Cancel all pending (non-current) uploads.
    ///
    /// Tracked in `inflight_uploads` so graceful quit waits for the
    /// listUploadQueue + cancelUpload Athena round-trips.
    pub fn cancel_pending(&self, dongle_id: String) {
        let client = self.client.clone();
        let tx = self.tx.clone();
        let inflight = self.inflight_uploads.clone();
        inflight.fetch_add(1, Ordering::Relaxed);
        self.handle.spawn(async move {
            let _guard = InflightGuard(inflight);
            let _ = client.cancel_pending_uploads(&dongle_id).await;
            refresh_queue(&client, &dongle_id, &tx).await;
        });
    }
}

/// Refresh the upload queue and send the result back to the UI.
/// Called after upload/cancel round-trips complete so the new state is visible.
async fn refresh_queue(client: &Client, dongle_id: &str, tx: &Sender<DataMsg>) {
    let res = client
        .list_upload_queue(dongle_id)
        .await
        .map_err(|e| anyhow::anyhow!(e));
    let _ = tx.send(DataMsg::Queue(res));
}

async fn do_upload_kind(
    client: &Client,
    dongle_id: &str,
    route_name: &str,
    kind: FileKind,
) -> anyhow::Result<()> {
    let route = client
        .get_route(route_name)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let segment_count = route.maxqlog.map(|m| m + 1).unwrap_or(0);
    if segment_count <= 0 {
        return Ok(());
    }
    let files = client
        .get_route_files(route_name)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let already = kind.uploaded(&files);
    let route_ts = route_name.split('|').nth(1).unwrap_or(route_name);
    let mut paths = Vec::new();
    for n in 0..segment_count {
        if (n as usize) < already.len() {
            continue;
        }
        paths.push(format!("{route_ts}--{n}/{}", kind.filename()));
    }
    if paths.is_empty() {
        return Ok(());
    }
    let urls = client
        .get_upload_urls(dongle_id, &paths, Some(7))
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    if urls.len() != paths.len() {
        return Err(anyhow::anyhow!("url count mismatch"));
    }
    let requests: Vec<UploadFileRequest> = paths
        .into_iter()
        .zip(urls)
        .map(|(fn_, u)| {
            let seg = segment_from_path(&fn_);
            UploadFileRequest {
                file_name: fn_,
                url: u.url,
                headers: u.headers.unwrap_or_default(),
                allow_cellular: false,
                priority: upload_priority(seg, kind),
            }
        })
        .collect();
    client
        .upload_files_to_urls(dongle_id, &requests, None)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    Ok(())
}

async fn do_upload_route(client: &Client, dongle_id: &str, route_name: &str) -> anyhow::Result<()> {
    let route = client
        .get_route(route_name)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let segment_count = route.maxqlog.map(|m| m + 1).unwrap_or(0);
    if segment_count <= 0 {
        return Ok(());
    }
    let files = client
        .get_route_files(route_name)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let route_ts = route_name.split('|').nth(1).unwrap_or(route_name);
    let paths = missing_route_paths(route_ts, segment_count, &files, None);
    if paths.is_empty() {
        return Ok(());
    }
    let urls = client
        .get_upload_urls(dongle_id, &paths, Some(7))
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    if urls.len() != paths.len() {
        return Err(anyhow::anyhow!("url count mismatch"));
    }
    let requests: Vec<UploadFileRequest> = paths
        .into_iter()
        .zip(urls)
        .map(|(fn_, u)| {
            let seg = segment_from_path(&fn_);
            let kind = kind_from_path(&fn_);
            UploadFileRequest {
                file_name: fn_,
                url: u.url,
                headers: u.headers.unwrap_or_default(),
                allow_cellular: false,
                priority: upload_priority(seg, kind),
            }
        })
        .collect();
    client
        .upload_files_to_urls(dongle_id, &requests, None)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    Ok(())
}

/// Decrements the in-flight counter when the upload task ends (success or error).
struct InflightGuard(Arc<AtomicUsize>);
impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn channel() -> (Sender<DataMsg>, Receiver<DataMsg>) {
    mpsc::channel()
}
