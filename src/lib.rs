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
}

fn default_listen_addr() -> String {
    "127.0.0.1:8080".into()
}

fn default_max_clips() -> usize {
    50_000
}
