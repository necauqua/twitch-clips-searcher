use eyre::{Context as _, Result};
use reqwest::Url;
use serde::Deserialize;

pub mod asset;
pub mod fetch;
pub mod page;
pub mod preview;
pub mod routes;
pub mod search;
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
    /// The URL of the site, e.g. `https://clips.example.com`, for the
    /// canonical URL, the link previews, `robots.txt` and the sitemap.
    /// Without it, the pages have no absolute URLs and there is no
    /// sitemap.
    pub public_url: Option<String>,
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

    /// The public URL, or `None` when it is not set or empty; an error
    /// when it is not an `http` or `https` URL.
    pub fn public_url(&self) -> Result<Option<Url>> {
        let Some(url) = self
            .public_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
        else {
            return Ok(None);
        };
        let url = Url::parse(url).wrap_err_with(|| format!("bad CLIPSEARCH_PUBLIC_URL {url:?}"))?;
        if !matches!(url.scheme(), "http" | "https") || url.cannot_be_a_base() {
            eyre::bail!("CLIPSEARCH_PUBLIC_URL {url} is not an http(s) URL");
        }
        Ok(Some(url))
    }
}

fn default_listen_addr() -> String {
    "127.0.0.1:8080".into()
}

fn default_max_clips() -> usize {
    50_000
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public_url(value: &str) -> Result<Option<Url>> {
        Config {
            listen_addr: default_listen_addr(),
            twitch_client_id: String::new(),
            twitch_client_secret: String::new(),
            max_clips: default_max_clips(),
            goatcounter_url: None,
            public_url: Some(value.to_owned()),
        }
        .public_url()
    }

    #[test]
    fn the_public_url_is_an_http_url() {
        assert_eq!(public_url(" ").unwrap(), None);
        let url = public_url("https://clips.example.com").unwrap().unwrap();
        assert_eq!(
            url.join("/").unwrap().as_str(),
            "https://clips.example.com/"
        );
        assert!(public_url("clips.example.com").is_err());
        assert!(public_url("ftp://clips.example.com").is_err());
    }
}
