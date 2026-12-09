//! Live session traffic: the event stream (Server-Sent Events) and, later,
//! the actions that drive a running `claude` process.
//!
//! SSE instead of WebSockets (decision D24): it is plain HTTP, so it goes
//! through the web app's `/api` proxy and Cloudflare unchanged, carries the
//! same cookie/CSRF/RBAC checks as every other route, and browsers reconnect
//! by themselves with `Last-Event-ID`.

use crate::{
    error::{ApiResult, PathParams, QueryParams},
    live::{EventBody, LiveEvent, LiveSession, StateView, Subscription},
    routes::{sessions::session_access, workspaces::Action},
    session::Authed,
    state::AppState,
};
use axum::{
    extract::State,
    http::{HeaderMap, HeaderValue, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures_util::{Stream, StreamExt, stream};
use serde::Deserialize;
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio_stream::wrappers::{BroadcastStream, errors::BroadcastStreamRecvError};

#[derive(Deserialize)]
pub struct EventsParams {
    /// `<generation>:<seq>` of the last event seen (same as `Last-Event-ID`).
    since: Option<String>,
}

/// Where a client wants to resume.
#[derive(Debug, PartialEq, Eq)]
enum Cursor {
    /// First connection: state + the turn in progress.
    Fresh,
    /// Same process: events after `seq`.
    After(u64),
    /// A previous process: the client missed things and must reload.
    Stale,
}

fn cursor(raw: Option<&str>, generation: &str) -> Cursor {
    let Some(raw) = raw.filter(|r| !r.is_empty()) else {
        return Cursor::Fresh;
    };
    match raw.split_once(':') {
        Some((g, seq)) if g == generation => seq.parse().map_or(Cursor::Stale, Cursor::After),
        _ => Cursor::Stale,
    }
}

fn sse_event(name: &str, id: Option<String>, data: &impl serde::Serialize) -> Event {
    let ev = Event::default()
        .event(name)
        .data(serde_json::to_string(data).unwrap_or_else(|_| "null".into()));
    match id {
        Some(id) => ev.id(id),
        None => ev,
    }
}

fn live_event(generation: &str, e: &LiveEvent) -> Event {
    sse_event("live", Some(format!("{generation}:{}", e.seq)), e)
}

/// `GET /api/sessions/{sid}/events?since=`: `state` (snapshot), then `live`
/// events. `reset` means events were missed: reload the history, then go on.
/// The stream ends when the process does; the client reconnects (`retry`).
pub async fn events(
    State(state): State<AppState>,
    a: Authed,
    PathParams(sid): PathParams<String>,
    QueryParams(q): QueryParams<EventsParams>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let s = session_access(&state, &a, &sid).await?;
    s.require(Action::View)?;
    let last_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or(q.since);

    let body: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
        match state.live.get(&sid) {
            Some(live) => Box::pin(live_stream(&live, last_id.as_deref())),
            None => {
                let offline = serde_json::json!({"session_id": sid, "alive": false, "busy": false,
                    "pending_permissions": []});
                Box::pin(stream::iter([Ok(sse_event("state", None, &offline))]))
            }
        };
    let sse = Sse::new(body.chain(stream::iter([Ok(
        Event::default().retry(Duration::from_secs(3)),
    )])))
    .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)));
    let mut res = sse.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store"),
    );
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(res)
}

fn live_stream(
    live: &Arc<LiveSession>,
    last_id: Option<&str>,
) -> impl Stream<Item = Result<Event, Infallible>> + Send + use<> {
    let generation = live.generation.clone();
    let (sub, reset): (Subscription, bool) = match cursor(last_id, &generation) {
        Cursor::After(seq) => {
            let sub = live.subscribe(Some(seq));
            let reset = !sub.complete;
            (sub, reset)
        }
        Cursor::Stale => (live.subscribe_current_turn(), true),
        Cursor::Fresh => (live.subscribe_current_turn(), false),
    };
    let snapshot: StateView = live.view();
    let mut head = vec![sse_event(
        "state",
        Some(format!("{generation}:{}", snapshot.last_seq)),
        &snapshot,
    )];
    if reset {
        head.insert(0, sse_event("reset", None, &serde_json::json!({})));
    }
    // Events already in the snapshot's past are skipped by the client by seq.
    let backlog: Vec<Event> = sub
        .backlog
        .iter()
        .map(|e| live_event(&generation, e))
        .collect();
    let g = generation.clone();
    let tail = BroadcastStream::new(sub.rx)
        .map(move |r| match r {
            Ok(e) => (
                live_event(&g, &e),
                matches!(&e.body, EventBody::State { state } if !state.alive),
            ),
            // Too slow: events were dropped. Tell the client and end the stream.
            Err(BroadcastStreamRecvError::Lagged(_)) => {
                (sse_event("reset", None, &serde_json::json!({})), true)
            }
        })
        // Stop after the process ended or after a reset (inclusive).
        .scan(false, |done, (ev, last)| {
            if *done {
                return std::future::ready(None);
            }
            *done = last;
            std::future::ready(Some(ev))
        });
    stream::iter(head.into_iter().chain(backlog).map(Ok)).chain(tail.map(Ok))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors() {
        assert_eq!(cursor(None, "g1"), Cursor::Fresh);
        assert_eq!(cursor(Some(""), "g1"), Cursor::Fresh);
        assert_eq!(cursor(Some("g1:41"), "g1"), Cursor::After(41));
        assert_eq!(cursor(Some("g0:41"), "g1"), Cursor::Stale);
        assert_eq!(cursor(Some("g1:x"), "g1"), Cursor::Stale);
        assert_eq!(cursor(Some("junk"), "g1"), Cursor::Stale);
    }
}
