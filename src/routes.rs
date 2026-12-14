//! The routes: the page of a streamer, the clip stream, the assets and the
//! health check.

use std::{convert::Infallible, sync::Arc, time::Instant};

use axum::{
    Router,
    body::Body,
    extract::{Path, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use chrono::Utc;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_stream::{StreamExt as _, wrappers::ReceiverStream};

use crate::{
    fetch::{self, Event},
    page::{self, APP, LIB, STYLE, WORKER},
    twitch::Twitch,
};

/// The time when Twitch started clips (May 2016): no clip is older.
pub const CLIPS_EPOCH: i64 = 1_462_060_800;

/// The most time ranges of one request to `/api/clips`.
const MAX_RANGES: usize = 64;

#[derive(Clone)]
pub struct AppState {
    pub twitch: Arc<Twitch>,
    /// The most clips of one request to `/api/clips`.
    pub max_clips: usize,
    /// The base URL of the GoatCounter site, without a trailing `/`. Without
    /// it, the pages have no analytics script.
    pub goatcounter_url: Option<Arc<str>>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/{login}", get(streamer))
        .route("/api/clips/{login}", get(clips))
        .route("/health", get(|| async { "ok" }))
        .merge(STYLE.into_router())
        .merge(LIB.into_router())
        .merge(APP.into_router())
        .merge(WORKER.into_router())
        .with_state(state)
        .layer(middleware::from_fn(log_requests))
}

/// Whether this is a Twitch login (or what the user typed for one, in any
/// case).
fn valid_login(login: &str) -> bool {
    let mut chars = login.chars();
    login.len() <= 25
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[derive(Deserialize)]
struct IndexQuery {
    user: Option<String>,
}

/// The start page. The fetch form sends `?user=`, which goes to the page of
/// that streamer.
async fn index(State(state): State<AppState>, Query(query): Query<IndexQuery>) -> Response {
    let goatcounter = state.goatcounter_url.as_deref();
    let Some(user) = query.user else {
        return page::page(None, None, goatcounter).into_response();
    };
    // also take `@login` and a link to the channel
    let user = user.trim();
    let user = user.trim_start_matches('@');
    let user = user.rsplit('/').find(|s| !s.is_empty()).unwrap_or(user);
    if valid_login(user) {
        Redirect::to(&format!("/{}", user.to_ascii_lowercase())).into_response()
    } else {
        let error = if user.is_empty() {
            "No user specified"
        } else {
            "Invalid username"
        };
        (
            StatusCode::BAD_REQUEST,
            page::page(None, Some(error), goatcounter),
        )
            .into_response()
    }
}

/// The page of a streamer, at its login in lowercase. The client shows its
/// cached clips and fetches the new ones.
async fn streamer(
    State(state): State<AppState>,
    Path(login): Path<String>,
    request: Request,
) -> Response {
    let goatcounter = state.goatcounter_url.as_deref();
    if !valid_login(&login) {
        return (
            StatusCode::NOT_FOUND,
            page::page(None, Some("Invalid username"), goatcounter),
        )
            .into_response();
    }
    let lower = login.to_ascii_lowercase();
    if lower != login {
        let query = request
            .uri()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default();
        return Redirect::permanent(&format!("/{lower}{query}")).into_response();
    }
    page::page(Some(&login), None, goatcounter).into_response()
}

#[derive(Deserialize)]
struct ClipsQuery {
    /// The time ranges, `start-end` in Unix seconds, separated by commas.
    /// Without it, all the time of the streamer.
    ranges: Option<String>,
    /// The most clips to send; at most [`AppState::max_clips`].
    limit: Option<usize>,
}

fn parse_ranges(ranges: &str) -> Option<Vec<(i64, i64)>> {
    ranges
        .split(',')
        .filter(|r| !r.is_empty())
        .map(|r| {
            let (start, end) = r.split_once('-')?;
            Some((start.parse().ok()?, end.parse().ok()?))
        })
        .collect()
}

/// The clips of a streamer, as a stream of [`Event`]s: one JSON object on
/// each line (NDJSON). The stream starts at once, also when the requests
/// to Twitch wait for the rate limit (`waiting` events). The first other
/// event is the streamer, the last is `done` or `error` (`404`: no such
/// streamer). The fetch stops when the client goes away. An error is only
/// a status: a bad request is an HTTP status without a body, and the
/// cause of a failure goes into the log.
async fn clips(
    State(state): State<AppState>,
    Path(login): Path<String>,
    Query(query): Query<ClipsQuery>,
) -> Response {
    if !valid_login(&login) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let ranges = match query.ranges.as_deref().map(parse_ranges) {
        None => vec![(0, i64::MAX)],
        Some(Some(r)) if r.len() <= MAX_RANGES => r,
        Some(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    let limit = query.limit.unwrap_or(state.max_clips).min(state.max_clips);

    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        let twitch = &*state.twitch;
        let Ok(user) = fetch::report_waits(twitch, &tx, twitch.user(&login)).await else {
            return;
        };
        let user = match user {
            Ok(Some(user)) => user,
            Ok(None) => {
                let _ = tx.send(Event::Error(404)).await;
                return;
            }
            Err(e) => {
                tracing::warn!(error = %e, login, "user lookup failed");
                let _ = tx.send(Event::Error(502)).await;
                return;
            }
        };
        let first = user.created_at.timestamp().max(CLIPS_EPOCH);
        let now = Utc::now().timestamp();
        let ranges: Vec<_> = ranges
            .into_iter()
            .map(|(start, end)| (start.max(first), end.min(now)))
            .filter(|(start, end)| start < end)
            .collect();
        let id = user.id.clone();
        if tx.send(Event::User(user)).await.is_ok() {
            let _ = fetch::fetch(twitch, &id, ranges, limit, &tx).await;
        }
    });
    let lines = ReceiverStream::new(rx).map(|event| {
        let mut line = serde_json::to_vec(&event).expect("an event serializes");
        line.push(b'\n');
        Ok::<_, Infallible>(line)
    });
    (
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-store"),
            // nginx must send each line at once
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Body::from_stream(lines),
    )
        .into_response()
}

/// Logs each request: the method, the path, the status and the time until
/// the response headers.
async fn log_requests(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let start = Instant::now();
    let response = next.run(request).await;
    tracing::info!(
        %method,
        path,
        status = response.status().as_u16(),
        duration_ms = start.elapsed().as_millis() as u64,
        "request"
    );
    response
}

#[cfg(test)]
mod tests {
    use axum::http::Request;
    use tower::ServiceExt as _;

    use super::*;

    fn app() -> Router {
        router(AppState {
            twitch: Arc::new(Twitch::new("id".into(), "secret".into()).unwrap()),
            max_clips: 1000,
            goatcounter_url: None,
        })
    }

    async fn get(uri: &str) -> Response {
        app()
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    fn location(response: &Response) -> &str {
        response.headers()[header::LOCATION].to_str().unwrap()
    }

    #[tokio::test]
    async fn the_fetch_form_goes_to_the_streamer_page() {
        for (user, expected) in [
            ("Forsen", "/forsen"),
            ("%40xqc", "/xqc"),
            ("https%3A%2F%2Fwww.twitch.tv%2Fsome_one%2F", "/some_one"),
        ] {
            let response = get(&format!("/?user={user}")).await;
            assert_eq!(response.status(), StatusCode::SEE_OTHER, "{user}");
            assert_eq!(location(&response), expected, "{user}");
        }
    }

    #[tokio::test]
    async fn a_bad_username_is_an_error() {
        assert_eq!(get("/?user=").await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(get("/?user=a%20b").await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(get("/_abc").await.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            get("/api/clips/a%20b").await.status(),
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn the_streamer_page_is_at_the_lowercase_login() {
        assert_eq!(get("/forsen").await.status(), StatusCode::OK);
        let response = get("/Forsen?f=sV").await;
        assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(location(&response), "/forsen?f=sV");
    }

    #[tokio::test]
    async fn the_assets_are_served() {
        for asset in [&STYLE, &LIB, &APP, &WORKER] {
            let response = get(asset.path()).await;
            assert_eq!(response.status(), StatusCode::OK, "{}", asset.path());
        }
    }

    #[tokio::test]
    async fn the_worker_imports_lib_at_its_path() {
        let body = axum::body::to_bytes(get(WORKER.path()).await.into_body(), usize::MAX)
            .await
            .unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(body.contains(&format!(r#"from "{}";"#, LIB.path())));
        assert!(!body.contains(r#"from "lib";"#));
    }

    #[test]
    fn ranges_parse() {
        assert_eq!(parse_ranges("1-2,3-4"), Some(vec![(1, 2), (3, 4)]));
        assert_eq!(parse_ranges(""), Some(vec![]));
        assert_eq!(parse_ranges("1-x"), None);
    }
}
