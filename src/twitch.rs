//! The Twitch Helix API, with an app access token (client credentials).
//!
//! All the clients of the server share the app token, and so its rate
//! limit (800 requests a minute). Thus all the requests to Helix go through
//! one semaphore (at most [`MAX_IN_FLIGHT`] at the same time, in the order
//! that they come), and all of them wait when the rate limit is almost
//! used (see [`pause_for`]).

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use chrono::{DateTime, SecondsFormat, Utc};
use eyre::{Result, bail, eyre};
use reqwest::{StatusCode, header::HeaderMap};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest as _, Sha256};
use tokio::sync::{Mutex, RwLock, Semaphore};

use crate::{
    fetch::{ClipSource, Page},
    search::{Search, TopClip},
};

const HELIX: &str = "https://api.twitch.tv/helix";
const TOKEN_URL: &str = "https://id.twitch.tv/oauth2/token";

/// The time limit of one request to Twitch.
const TIMEOUT: Duration = Duration::from_secs(15);

/// The longest wait for the rate limit of Twitch to reset.
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);

/// The time that the caches of the page previews keep an answer of
/// Twitch.
const PREVIEW_CACHE_TTL: Duration = Duration::from_secs(60 * 60);

/// The most entries of each cache of the page previews.
const PREVIEW_CACHE_SIZE: usize = 10_000;

/// The number of tries of a request that fails with a 5xx status.
const TRIES: u32 = 3;

/// The most requests to Helix at the same time, for all the clients.
const MAX_IN_FLIGHT: usize = 8;

/// When fewer requests than this remain in the rate limit, all the
/// requests wait until it resets. The requests that run at the same time
/// (at most [`MAX_IN_FLIGHT`]) can still use some.
const RESERVE: i64 = 20;

pub struct Twitch {
    http: reqwest::Client,
    client_id: String,
    client_secret: String,
    token: Mutex<Option<AppToken>>,
    /// The names of the games (categories) by id, for all requests.
    games: RwLock<HashMap<String, String>>,
    /// The users by login, for the page previews (`None`: no such user).
    users: std::sync::Mutex<Cache<Option<User>>>,
    /// The display names of the users by id, for the page previews.
    names: std::sync::Mutex<Cache<String>>,
    /// The clips of the page previews (`None`: no clip found), by the hash
    /// of the broadcaster and the search (a search can be long).
    top_clips: std::sync::Mutex<Cache<Option<TopClip>>>,
    /// Each request fails at once, without the network (for the tests).
    offline: bool,
    /// The permits of the requests to Helix (see [`MAX_IN_FLIGHT`]).
    permits: Semaphore,
    /// No request to Helix starts before this time (see [`pause_for`]).
    paused_until: std::sync::Mutex<Option<tokio::time::Instant>>,
}

struct AppToken {
    token: String,
    expires_at: Instant,
}

#[derive(Deserialize)]
struct AppTokenResponse {
    access_token: String,
    expires_in: u64,
}

#[derive(Deserialize)]
struct Data<T> {
    data: Vec<T>,
    #[serde(default)]
    pagination: Pagination,
}

#[derive(Deserialize, Default)]
struct Pagination {
    cursor: Option<String>,
}

/// A Twitch user (a streamer).
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
pub struct User {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub created_at: DateTime<Utc>,
    /// The URL of the profile picture (300×300). Only the page previews
    /// use it, thus the clients do not get it.
    #[serde(default, skip_serializing)]
    pub profile_image_url: String,
}

/// The display name of a user, from a lookup by id.
#[derive(Deserialize)]
struct UserName {
    id: String,
    display_name: String,
}

/// Values by key, each for [`PREVIEW_CACHE_TTL`], at most
/// [`PREVIEW_CACHE_SIZE`] of them.
struct Cache<V> {
    entries: HashMap<String, (Instant, V)>,
}

impl<V: Clone> Cache<V> {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    fn get(&self, key: &str) -> Option<V> {
        let (added, value) = self.entries.get(key)?;
        (added.elapsed() < PREVIEW_CACHE_TTL).then(|| value.clone())
    }

    /// Adds the value. When the cache is full, it removes the old values
    /// first, and all the values when that is not sufficient.
    fn insert(&mut self, key: String, value: V) {
        if self.entries.len() >= PREVIEW_CACHE_SIZE {
            self.entries
                .retain(|_, (added, _)| added.elapsed() < PREVIEW_CACHE_TTL);
            if self.entries.len() >= PREVIEW_CACHE_SIZE {
                self.entries.clear();
            }
        }
        self.entries.insert(key, (Instant::now(), value));
    }
}

#[derive(Deserialize)]
struct HelixClip {
    id: String,
    creator_id: String,
    creator_name: String,
    video_id: String,
    game_id: String,
    title: String,
    view_count: u64,
    created_at: DateTime<Utc>,
    thumbnail_url: String,
    duration: f64,
    vod_offset: Option<u64>,
}

/// A clip, as the clients get it: only the fields that they use, with short
/// names, because the clients keep many clips. The URLs of the clip and of
/// its embed are made from the id.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Clip {
    pub id: String,
    pub title: String,
    pub views: u64,
    /// The creation time, in Unix seconds.
    pub created: i64,
    /// The duration in seconds.
    pub duration: f64,
    /// The game (category) id, empty when the clip has none.
    pub game: String,
    pub creator_id: String,
    pub creator_name: String,
    pub thumbnail: String,
    /// The id of the VOD, empty when the VOD is not available.
    pub video: String,
    /// The offset of the clip in the VOD, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vod_offset: Option<u64>,
}

impl From<HelixClip> for Clip {
    fn from(c: HelixClip) -> Self {
        Self {
            id: c.id,
            title: c.title,
            views: c.view_count,
            created: c.created_at.timestamp(),
            duration: c.duration,
            game: c.game_id,
            creator_id: c.creator_id,
            creator_name: c.creator_name,
            thumbnail: c.thumbnail_url,
            video: c.video_id,
            vod_offset: c.vod_offset,
        }
    }
}

#[derive(Deserialize)]
struct Game {
    id: String,
    name: String,
}

impl Twitch {
    pub fn new(client_id: String, client_secret: String) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder().timeout(TIMEOUT).build()?,
            client_id,
            client_secret,
            token: Mutex::new(None),
            games: RwLock::default(),
            users: std::sync::Mutex::new(Cache::new()),
            names: std::sync::Mutex::new(Cache::new()),
            top_clips: std::sync::Mutex::new(Cache::new()),
            offline: false,
            permits: Semaphore::new(MAX_IN_FLIGHT),
            paused_until: std::sync::Mutex::new(None),
        })
    }

    /// A client of which each request fails at once, for the tests.
    #[cfg(test)]
    pub fn offline() -> Self {
        Self {
            offline: true,
            ..Self::new(String::new(), String::new()).expect("a client")
        }
    }

    /// Waits while the requests are paused for the rate limit.
    async fn wait_for_rate_limit(&self) {
        loop {
            let until = *self.paused_until.lock().expect("not poisoned");
            match until {
                Some(until) if until > tokio::time::Instant::now() => {
                    tokio::time::sleep_until(until).await;
                }
                _ => return,
            }
        }
    }

    /// Pauses all the requests when the rate limit is (almost) used.
    fn note_rate_limit(&self, status: StatusCode, headers: &HeaderMap) {
        let Some(wait) = pause_for(status, headers, Utc::now().timestamp()) else {
            return;
        };
        let until = tokio::time::Instant::now() + wait;
        let mut paused = self.paused_until.lock().expect("not poisoned");
        if paused.is_none_or(|p| p < until) {
            tracing::warn!(?wait, %status, "pausing the requests to twitch for the rate limit");
            *paused = Some(until);
        }
    }

    async fn token(&self) -> Result<String> {
        let mut token = self.token.lock().await;
        if let Some(t) = &*token
            && t.expires_at > Instant::now()
        {
            return Ok(t.token.clone());
        }
        let response: AppTokenResponse = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("grant_type", "client_credentials"),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        // renew it a minute before it expires
        let ttl = Duration::from_secs(response.expires_in.saturating_sub(60));
        *token = Some(AppToken {
            token: response.access_token.clone(),
            expires_at: Instant::now() + ttl,
        });
        Ok(response.access_token)
    }

    /// A GET request to Helix. It gets a new token after a 401, tries again
    /// after a 429 (when the rate limit resets) and after a 5xx.
    async fn get<T: DeserializeOwned>(&self, endpoint: &str, query: &[(&str, &str)]) -> Result<T> {
        if self.offline {
            bail!("twitch {endpoint}: offline");
        }
        let mut renewed = false;
        let mut tries = 0;
        loop {
            let token = self.token().await?;
            let response = {
                let _permit = self.permits.acquire().await.expect("never closed");
                self.wait_for_rate_limit().await;
                let response = self
                    .http
                    .get(format!("{HELIX}/{endpoint}"))
                    .query(query)
                    .bearer_auth(&token)
                    .header("Client-Id", &self.client_id)
                    .send()
                    .await?;
                self.note_rate_limit(response.status(), response.headers());
                response
            };
            match response.status() {
                StatusCode::UNAUTHORIZED if !renewed => {
                    renewed = true;
                    self.token.lock().await.take();
                }
                // note_rate_limit paused the requests
                StatusCode::TOO_MANY_REQUESTS => {}
                s if s.is_server_error() && tries + 1 < TRIES => {
                    tries += 1;
                    tracing::warn!(status = %s, endpoint, "twitch server error, trying again");
                    tokio::time::sleep(Duration::from_millis(500 * u64::from(tries))).await;
                }
                s if !s.is_success() => {
                    let body = response.text().await.unwrap_or_default();
                    bail!("twitch {endpoint}: {s}: {body}");
                }
                _ => return Ok(response.json().await?),
            }
        }
    }

    /// The user with this login, if there is one.
    pub async fn user(&self, login: &str) -> Result<Option<User>> {
        let users: Data<User> = self.get("users", &[("login", login)]).await?;
        Ok(users.data.into_iter().next())
    }

    /// The user with this login, if there is one, from the cache of the
    /// page previews or from Twitch.
    pub async fn cached_user(&self, login: &str) -> Result<Option<User>> {
        if let Some(user) = self.users.lock().expect("not poisoned").get(login) {
            return Ok(user);
        }
        let user = self.user(login).await?;
        self.users
            .lock()
            .expect("not poisoned")
            .insert(login.to_owned(), user.clone());
        Ok(user)
    }

    /// The display names of the users with these ids (at most 100), from
    /// the cache of the page previews or from Twitch. An id that Twitch
    /// does not know is not in the result.
    pub async fn display_names(&self, ids: &[&str]) -> Result<HashMap<String, String>> {
        let mut names = HashMap::new();
        let mut missing = Vec::new();
        {
            let cache = self.names.lock().expect("not poisoned");
            for &id in ids {
                match cache.get(id) {
                    Some(name) => {
                        names.insert(id.to_owned(), name);
                    }
                    None => missing.push(("id", id)),
                }
            }
        }
        if !missing.is_empty() {
            let found: Data<UserName> = self.get("users", &missing).await?;
            let mut cache = self.names.lock().expect("not poisoned");
            for user in found.data {
                cache.insert(user.id.clone(), user.display_name.clone());
                names.insert(user.id, user.display_name);
            }
        }
        Ok(names)
    }

    /// The clip of the page preview for a search (see
    /// [`Search::top_clip`]), from the cache or from Twitch.
    pub async fn top_clip(&self, broadcaster_id: &str, search: &Search) -> Result<Option<TopClip>> {
        let key = format!(
            "{:x}",
            Sha256::digest(format!("{broadcaster_id} {search:?}"))
        );
        if let Some(clip) = self.top_clips.lock().expect("not poisoned").get(&key) {
            return Ok(clip);
        }
        let now = Utc::now().timestamp();
        let clip = search.top_clip(self, broadcaster_id, now).await?;
        self.top_clips
            .lock()
            .expect("not poisoned")
            .insert(key, clip.clone());
        Ok(clip)
    }

    /// The names of the games with these ids, from the cache or from
    /// Twitch. An id that Twitch does not know is not in the result.
    pub async fn game_names(&self, ids: &[&str]) -> Result<HashMap<String, String>> {
        let mut names = HashMap::new();
        let mut missing = Vec::new();
        {
            let games = self.games.read().await;
            for &id in ids {
                match games.get(id) {
                    Some(name) => {
                        names.insert(id.to_owned(), name.clone());
                    }
                    None => missing.push(id),
                }
            }
        }
        for chunk in missing.chunks(100) {
            let query: Vec<_> = chunk.iter().map(|&id| ("id", id)).collect();
            let found: Data<Game> = self.get("games", &query).await?;
            let mut games = self.games.write().await;
            for game in found.data {
                games.insert(game.id.clone(), game.name.clone());
                names.insert(game.id, game.name);
            }
        }
        Ok(names)
    }
}

impl ClipSource for Twitch {
    async fn clips_page(
        &self,
        broadcaster_id: &str,
        start: i64,
        end: i64,
        cursor: Option<&str>,
    ) -> Result<Page> {
        let start = rfc3339(start)?;
        let end = rfc3339(end)?;
        let mut query = vec![
            ("broadcaster_id", broadcaster_id),
            ("first", "100"),
            ("started_at", start.as_str()),
            ("ended_at", end.as_str()),
        ];
        if let Some(cursor) = cursor {
            query.push(("after", cursor));
        }
        let page: Data<HelixClip> = self.get("clips", &query).await?;
        Ok(Page {
            clips: page.data.into_iter().map(Clip::from).collect(),
            cursor: page.pagination.cursor.filter(|c| !c.is_empty()),
        })
    }

    async fn game_names(&self, ids: &[&str]) -> Result<HashMap<String, String>> {
        Twitch::game_names(self, ids).await
    }

    fn rate_limit_wait(&self) -> Option<Duration> {
        let until = (*self.paused_until.lock().expect("not poisoned"))?;
        Some(until.saturating_duration_since(tokio::time::Instant::now()))
            .filter(|wait| !wait.is_zero())
    }
}

fn rfc3339(unix: i64) -> Result<String> {
    let time = DateTime::from_timestamp(unix, 0).ok_or_else(|| eyre!("bad time {unix}"))?;
    Ok(time.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// How long all the requests wait after a response (at the Unix time
/// `now`): after a 429, or when fewer than [`RESERVE`] requests remain
/// (`Ratelimit-Remaining`), until the rate limit resets (`Ratelimit-Reset`,
/// a Unix time).
fn pause_for(status: StatusCode, headers: &HeaderMap, now: i64) -> Option<Duration> {
    let header = |name| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok())
    };
    let remaining = header("ratelimit-remaining");
    let low = remaining.is_some_and(|r| r < RESERVE);
    if status != StatusCode::TOO_MANY_REQUESTS && !low {
        return None;
    }
    let wait = match header("ratelimit-reset") {
        Some(reset) => Duration::from_secs((reset - now).max(1) as u64),
        None => Duration::from_secs(5),
    };
    Some(wait.min(MAX_RATE_LIMIT_WAIT))
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;

    use super::*;

    fn headers(remaining: Option<i64>, reset: Option<i64>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(r) = remaining {
            headers.insert("ratelimit-remaining", HeaderValue::from(r));
        }
        if let Some(r) = reset {
            headers.insert("ratelimit-reset", HeaderValue::from(r));
        }
        headers
    }

    #[test]
    fn pauses_when_the_rate_limit_is_almost_used() {
        let ok = StatusCode::OK;
        let now = 1000;
        assert_eq!(pause_for(ok, &headers(Some(500), Some(1030)), now), None);
        assert_eq!(pause_for(ok, &headers(None, None), now), None);
        assert_eq!(
            pause_for(ok, &headers(Some(5), Some(1030)), now),
            Some(Duration::from_secs(30))
        );
        // a reset in the past: wait a bit
        assert_eq!(
            pause_for(ok, &headers(Some(0), Some(990)), now),
            Some(Duration::from_secs(1))
        );
        // never very long
        assert_eq!(
            pause_for(ok, &headers(Some(0), Some(5000)), now),
            Some(MAX_RATE_LIMIT_WAIT)
        );
    }

    #[test]
    fn pauses_after_a_429() {
        let status = StatusCode::TOO_MANY_REQUESTS;
        assert_eq!(
            pause_for(status, &headers(Some(500), Some(1010)), 1000),
            Some(Duration::from_secs(10))
        );
        assert_eq!(
            pause_for(status, &headers(None, None), 1000),
            Some(Duration::from_secs(5))
        );
    }
}
