//! The Twitch Helix API, with an app access token (client credentials).

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use chrono::{DateTime, SecondsFormat, Utc};
use eyre::{Result, bail, eyre};
use reqwest::{StatusCode, header::HeaderMap};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::{Mutex, RwLock};

use crate::fetch::{ClipSource, Page};

const HELIX: &str = "https://api.twitch.tv/helix";
const TOKEN_URL: &str = "https://id.twitch.tv/oauth2/token";

/// The time limit of one request to Twitch.
const TIMEOUT: Duration = Duration::from_secs(15);

/// The longest wait for the rate limit of Twitch to reset.
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);

/// The number of tries of a request that fails with a 5xx status.
const TRIES: u32 = 3;

pub struct Twitch {
    http: reqwest::Client,
    client_id: String,
    client_secret: String,
    token: Mutex<Option<AppToken>>,
    /// The names of the games (categories) by id, for all requests.
    games: RwLock<HashMap<String, String>>,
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
        })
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

    /// A GET request to Helix. It gets a new token after a 401, waits for
    /// the rate limit after a 429, and tries again after a 5xx.
    async fn get<T: DeserializeOwned>(&self, endpoint: &str, query: &[(&str, &str)]) -> Result<T> {
        let mut renewed = false;
        let mut tries = 0;
        loop {
            let token = self.token().await?;
            let response = self
                .http
                .get(format!("{HELIX}/{endpoint}"))
                .query(query)
                .bearer_auth(&token)
                .header("Client-Id", &self.client_id)
                .send()
                .await?;
            match response.status() {
                StatusCode::UNAUTHORIZED if !renewed => {
                    renewed = true;
                    self.token.lock().await.take();
                }
                StatusCode::TOO_MANY_REQUESTS => {
                    let wait = rate_limit_wait(response.headers());
                    tracing::warn!(?wait, "twitch rate limit");
                    tokio::time::sleep(wait).await;
                }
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
}

fn rfc3339(unix: i64) -> Result<String> {
    let time = DateTime::from_timestamp(unix, 0).ok_or_else(|| eyre!("bad time {unix}"))?;
    Ok(time.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// The time until the rate limit of Twitch resets (its `Ratelimit-Reset`
/// header has the Unix time of the reset).
fn rate_limit_wait(headers: &HeaderMap) -> Duration {
    let reset = headers
        .get("ratelimit-reset")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok());
    let wait = match reset {
        Some(reset) => Duration::from_secs((reset - Utc::now().timestamp()).max(1) as u64),
        None => Duration::from_secs(5),
    };
    wait.min(MAX_RATE_LIMIT_WAIT)
}
