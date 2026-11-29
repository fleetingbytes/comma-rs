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

Athena's upload queue is a priority queue. Lower `priority` number is processed first; the allowed range is 0–99. When priorities are equal the relative order is undefined, which is why higher-numbered segments previously appeared first.

Upload batches are sorted by **route name**, then **segment number**, then **log type**
(log → fcamera → ecamera → dcamera). Sequential priorities (`priority_for_rank`)
are then assigned so the device processes them in that order.

Values stay in 1..=99 so interactive uploads remain ahead of the device's default / firehose priority (99).
Multi-route requests (TUI "upload all listed", CLI `upload recent-routes`) collect all missing
paths first, sort once, and enqueue in a single Athena call.
