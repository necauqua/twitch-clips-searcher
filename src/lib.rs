use serde::Deserialize;

pub mod asset;
pub mod fetch;
pub mod page;
pub mod routes;
pub mod twitch;

/// Server configuration, loaded from `CLIPSEARCH_`-prefixed env vars.
#[derive(Deserialize, Debug, Clone)]
pub struct Config {
    #[serde(default = "default_listen_addr")]
    pub listen_addr: String,
    pub twitch_client_id: String,
    pub twitch_client_secret: String,
    /// The maximum number of clips of one request to `/api/clips`. A client
    /// that wants more sends more requests.
    #[serde(default = "default_max_clips")]
    pub max_clips: usize,
    /// The base URL of the GoatCounter site of this server, e.g.
    /// `https://clips.stats.example.com`. Without it, the pages have no
    /// analytics script.
    pub goatcounter_url: Option<String>,
}

impl Config {
    /// The GoatCounter base URL without a trailing `/`, or `None` when it
    /// is not set or empty.
    pub fn goatcounter_url(&self) -> Option<&str> {
        self.goatcounter_url
            .as_deref()
            .map(|url| url.trim().trim_end_matches('/'))
            .filter(|url| !url.is_empty())
    }
}

fn default_listen_addr() -> String {
    "127.0.0.1:8080".into()
}

fn default_max_clips() -> usize {
    50_000
}
