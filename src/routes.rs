//! The routes: the page of a streamer, the clip stream, the assets, the
//! files for the search engines and the health check.

use std::{
    convert::Infallible,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::Body,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use chrono::Utc;
use reqwest::Url;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_stream::{StreamExt as _, wrappers::ReceiverStream};

use crate::{
    fetch::{self, Event},
    page::{self, APP, FAVICON, LIB, STYLE, Site, WORKER},
    preview::{Filters, Names, Preview},
    search::{Search, TopClip},
    twitch::{Twitch, User},
};

/// The time when Twitch started clips (May 2016): no clip is older.
pub const CLIPS_EPOCH: i64 = 1_462_060_800;

/// The most time ranges of one request to `/api/clips`.
const MAX_RANGES: usize = 64;

/// The longest wait of a page for the names and the picture of its link
/// preview. A lookup that takes longer continues, and its names go into
/// the caches for the next requests.
const PREVIEW_WAIT: Duration = Duration::from_secs(1);

/// The longest wait of a page for the names and the clip of its link
/// preview together, when the request is not from a browser (see
/// [`is_browser`]). The search for a clip can take 10 requests to Twitch of
/// about 0.3 s, and a chat app does not wait long for a page. It continues
/// after this time too.
const CLIP_WAIT: Duration = Duration::from_millis(2500);

#[derive(Clone)]
pub struct AppState {
    pub twitch: Arc<Twitch>,
    /// The most clips of one request to `/api/clips`.
    pub max_clips: usize,
    /// The base URL of the GoatCounter site, without a trailing `/`. Without
    /// it, the pages have no analytics script.
    pub goatcounter_url: Option<Arc<str>>,
    /// The URL of the site (see [`Config::public_url`](crate::Config)).
    pub public_url: Option<Arc<Url>>,
}

impl AppState {
    fn site(&self) -> Site<'_> {
        Site {
            public_url: self.public_url.as_deref(),
            goatcounter: self.goatcounter_url.as_deref(),
        }
    }

    fn home(&self) -> Preview {
        Preview::home(self.public_url.as_deref())
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/{login}", get(streamer))
        .route("/api/clips/{login}", get(clips))
        .route("/health", get(|| async { "ok" }))
        .route("/robots.txt", get(robots))
        .route("/sitemap.xml", get(sitemap))
        .route(
            "/favicon.ico",
            get(|| async { Redirect::temporary(FAVICON.path()) }),
        )
        .merge(FAVICON.into_router())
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
    let Some(user) = query.user else {
        return page::page(None, None, &state.home(), state.site()).into_response();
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
            page::page(None, Some(error), &state.home(), state.site()),
        )
            .into_response()
    }
}

#[derive(Deserialize)]
struct StreamerQuery {
    /// The filters (see `encodeFilters` in `lib.js`).
    f: Option<String>,
}

/// The page of a streamer, at its login in lowercase. The client shows its
/// cached clips and fetches the new ones. Its link preview tells the
/// filters of `f`.
async fn streamer(
    State(state): State<AppState>,
    Path(login): Path<String>,
    Query(query): Query<StreamerQuery>,
    request: Request,
) -> Response {
    if !valid_login(&login) {
        return (
            StatusCode::NOT_FOUND,
            page::page(None, Some("Invalid username"), &state.home(), state.site()),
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
    let f = query.f.as_deref();
    let filters = Filters::decode(f.unwrap_or_default());
    let start = tokio::time::Instant::now();
    let (user, names) = preview_lookup(state.twitch.clone(), &login, &filters).await;
    let clip = match (&user, Search::new(&filters)) {
        (Some(user), Some(search)) if !is_browser(request.headers()) => {
            clip_lookup(state.twitch.clone(), user, search, start + CLIP_WAIT).await
        }
        _ => None,
    };
    let preview = Preview::streamer(
        &login,
        f,
        user.as_ref(),
        clip.as_ref(),
        &names,
        state.public_url.as_deref(),
    );
    page::page(Some(&login), None, &preview, state.site()).into_response()
}

/// Whether a browser loads this page for a person, who does not see the
/// link preview: the page must not wait for its clip, nor use the rate
/// limit of Twitch for it. The browsers send `Sec-Fetch-Dest`, the servers
/// that make link previews do not.
fn is_browser(headers: &HeaderMap) -> bool {
    headers.contains_key("sec-fetch-dest")
}

/// The most viewed clip of the search, for the picture of the link
/// preview. After a failure or after the `deadline`, there is none; a
/// slower search continues and goes into the cache.
async fn clip_lookup(
    twitch: Arc<Twitch>,
    user: &User,
    search: Search,
    deadline: tokio::time::Instant,
) -> Option<TopClip> {
    let (id, login) = (user.id.clone(), user.login.clone());
    let lookup =
        tokio::spawn(
            async move { or_default(twitch.top_clip(&id, &search).await, &login, "clip") },
        );
    match tokio::time::timeout_at(deadline, lookup).await {
        Ok(Ok(clip)) => clip,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "preview clip lookup failed");
            None
        }
        Err(_) => None,
    }
}

/// The streamer and the names of the first categories and clippers of the
/// filters, for the link preview, from the caches or from Twitch. It waits
/// at most [`PREVIEW_WAIT`]; after a failure or after that time, the
/// result is empty.
async fn preview_lookup(
    twitch: Arc<Twitch>,
    login: &str,
    filters: &Filters,
) -> (Option<User>, Names) {
    let login = login.to_owned();
    let categories: Vec<String> = filters
        .named_categories()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let clippers: Vec<String> = filters
        .named_clippers()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let lookup = tokio::spawn(async move {
        let categories: Vec<_> = categories.iter().map(String::as_str).collect();
        let clippers: Vec<_> = clippers.iter().map(String::as_str).collect();
        let (user, games, clippers) = tokio::join!(
            twitch.cached_user(&login),
            async {
                if categories.is_empty() {
                    return Ok(Default::default());
                }
                twitch.game_names(&categories).await
            },
            async {
                if clippers.is_empty() {
                    return Ok(Default::default());
                }
                twitch.display_names(&clippers).await
            },
        );
        let names = Names {
            categories: or_default(games, &login, "game"),
            clippers: or_default(clippers, &login, "clipper"),
        };
        (or_default(user, &login, "user"), names)
    });
    match tokio::time::timeout(PREVIEW_WAIT, lookup).await {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "preview lookup failed");
            Default::default()
        }
        Err(_) => Default::default(),
    }
}

/// The value of the result, or the default after a failure (which goes into
/// the log).
fn or_default<T: Default>(result: eyre::Result<T>, login: &str, what: &str) -> T {
    result
        .inspect_err(|e| tracing::warn!(error = %e, login, "preview: the {what} lookup failed"))
        .unwrap_or_default()
}

/// The rules for the crawlers: all the pages, but not the clip stream
/// (a page of a streamer that a crawler renders must not use the rate
/// limit of Twitch).
async fn robots(State(state): State<AppState>) -> Response {
    let mut body = "User-agent: *\nDisallow: /api/\n".to_owned();
    if let Some(url) = state
        .public_url
        .as_deref()
        .and_then(|u| u.join("/sitemap.xml").ok())
    {
        body += &format!("\nSitemap: {url}\n");
    }
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], body).into_response()
}

/// The sitemap: only the home page, which is the only page for the search
/// engines (see [`page::page`]). Without the public URL, there is none.
async fn sitemap(State(state): State<AppState>) -> Response {
    let Some(url) = state.public_url.as_deref().and_then(|u| u.join("/").ok()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let url = maud::html! { (url.as_str()) };
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\
         <url><loc>{}</loc></url></urlset>\n",
        url.into_string()
    );
    ([(header::CONTENT_TYPE, "application/xml")], body).into_response()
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

    fn app(public_url: Option<&str>) -> Router {
        router(AppState {
            twitch: Arc::new(Twitch::offline()),
            max_clips: 1000,
            goatcounter_url: None,
            public_url: public_url.map(|url| Arc::new(Url::parse(url).unwrap())),
        })
    }

    /// The response of the server without a public URL.
    async fn get(uri: &str) -> Response {
        get_from(None, uri).await
    }

    async fn get_from(public_url: Option<&str>, uri: &str) -> Response {
        app(public_url)
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn text(response: Response) -> String {
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(body.to_vec()).unwrap()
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
    async fn the_streamer_page_does_not_need_twitch() {
        // the lookup of the preview fails at once (offline)
        let response = get("/forsen?f=g1,2c3sV~funny").await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn the_crawlers_do_not_get_the_clip_stream() {
        let response = get_from(Some("https://clips.example.com"), "/robots.txt").await;
        assert_eq!(response.status(), StatusCode::OK);
        let robots = text(response).await;
        let rules: Vec<_> = robots.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(
            rules,
            [
                "User-agent: *",
                "Disallow: /api/",
                "Sitemap: https://clips.example.com/sitemap.xml",
            ]
        );
        // without the public URL, there is no sitemap
        assert!(!text(get("/robots.txt").await).await.contains("Sitemap"));
    }

    #[tokio::test]
    async fn the_sitemap_has_only_the_home_page() {
        assert_eq!(get("/sitemap.xml").await.status(), StatusCode::NOT_FOUND);
        let response = get_from(Some("https://clips.example.com/"), "/sitemap.xml").await;
        assert_eq!(response.status(), StatusCode::OK);
        let sitemap = text(response).await;
        let locs: Vec<_> = sitemap.match_indices("<loc>").collect();
        assert_eq!(locs.len(), 1);
        assert!(sitemap.contains("<loc>https://clips.example.com/</loc>"));
    }

    #[tokio::test]
    async fn the_favicon_ico_goes_to_the_icon() {
        let response = get("/favicon.ico").await;
        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(location(&response), FAVICON.path());
    }

    #[tokio::test]
    async fn the_assets_are_served() {
        for asset in [&FAVICON, &STYLE, &LIB, &APP, &WORKER] {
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
