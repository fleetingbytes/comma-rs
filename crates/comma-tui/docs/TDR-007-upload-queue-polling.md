# TDR-007: Continuous upload queue progress

## Context

The Queue tab previously loaded the upload queue only once (on dongle selection
or after certain actions). Progress bars therefore stayed stale unless the user
manually left and re-entered the tab or triggered another operation.

The Athena API exposes `listUploadQueue` as a normal JSON-RPC call. There is no
client-facing websocket, Server-Sent Events, or subscription endpoint for upload
progress. Comma’s own web UI polls the same method periodically while items are
present.

An additional problem: after requesting an upload we previously called
`listUploadQueue` immediately. That call raced with the still-in-flight
`uploadFilesToUrls` Athena round-trip, so a user who switched to the Queue tab
quickly could see an empty queue for a request that had not yet been registered
on the device.

## Decision

Polling policy (only while the Queue tab is active and a dongle is selected):

- **Non-empty queue**: poll every 1 second.
- **Empty queue**: no continuous polling. A single poll is performed when the
  user enters the Queue tab, and after every upload or cancel operation
  completes.
- **Device known offline** (`online == Some(false)`): no polling; the status
  line already shows “device offline”.

After an upload or cancel request the queue is refreshed only once the
corresponding Athena round-trip has finished. This guarantees that newly
queued items are visible.

## Consequences

- Progress bars update smoothly while the user is idle on the Queue tab.
- No wasted calls when the queue is empty or the device is offline.
- The race that could hide a just-requested upload is eliminated.
- Matches the polling approach used by Comma Connect, without introducing
  new dependencies or a push channel.

## Status

Accepted (2026-11-29)

## Upload request ordering

Athena's upload queue is a priority queue. Lower `priority` number is processed first; the allowed range is 0–99. When priorities are equal, items are ordered by `created_at` (insertion time).

Upload batches are sorted by **route name**, then **segment number**, then **log type**
(log → fcamera → ecamera → dcamera). Priorities are then assigned **per route**:
every file of the first route receives priority 1, every file of the second route
receives priority 2, and so on (clamped to 99).

Because all files of a route share the same priority, Athena finishes an entire
route before starting the next one, even when a route contains more files than
the 99-level limit. Within a route the sorted insertion order is preserved via
`created_at`.

Values stay in 1..=99 so interactive uploads remain ahead of the device's default / firehose priority (99).
Multi-route requests (TUI "upload all listed", CLI `upload recent-routes`) collect all missing
paths first, sort once, and enqueue in a single Athena call.

**Note:** uploading routes one-by-one (TUI `u` / CLI per-route) still assigns priorities starting at 1 for each batch. To obtain strict route-then-segment order across many routes, use the all-listed / recent-routes commands.

## Upload status detection (lcLFWD)

Route file arrays from `/v1/route/{name}/files` are lists of signed URLs that contain the storage key, not dense prefix lengths. Presence is detected the same way comma Connect does:

```
{route_ts}/{segment}/{filename}
```

appears in any returned path. Length-based checks (`n < array.len()`) are incorrect when there are gaps and cause already-uploaded segments to be re-queued and status indicators to stay partial.

When the Athena queue transitions from non-empty to empty, the TUI automatically re-fetches route files so the Routes tab indicators update without a manual Ctrl-r.
