//! The static files of the website (the CSS and the scripts), at
//! content-addressed paths: the path has a hash of the content
//! (`/style.3f9a1c2b4d5e6f70.css`), so that a browser can keep the file
//! for ever. A change of the content gives a new path, and the page links
//! to it. Only the path of the current content exists; an old path is a
//! 404.

use std::{
    fmt::Write as _,
    sync::{LazyLock, OnceLock},
};

use axum::{
    Router,
    http::header,
    response::{IntoResponse, Response},
    routing::get,
};
use maud::Render;
use sha2::{Digest as _, Sha256};

/// The number of hex digits of the hash in a path.
const HASH_LEN: usize = 16;

/// The `Cache-Control` of an asset: the content of its path never changes.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

pub const CSS: &str = "text/css";
pub const JS: &str = "text/javascript";
pub const SVG: &str = "image/svg+xml";

/// A static file at a content-addressed path. It makes its content and its
/// path on first use, so that it can be a `static`.
///
/// It renders as its path in maud (`src=(SCRIPT)`), and
/// [`into_router`](Self::into_router) gives the route that serves it.
pub struct Asset {
    stem: &'static str,
    ext: &'static str,
    content_type: &'static str,
    body: LazyLock<Vec<u8>>,
    path: OnceLock<String>,
}

impl Asset {
    /// The file with the content that `body` makes, at
    /// `/{stem}.{hash}.{ext}`.
    pub const fn new(
        stem: &'static str,
        ext: &'static str,
        content_type: &'static str,
        body: fn() -> Vec<u8>,
    ) -> Self {
        Self {
            stem,
            ext,
            content_type,
            body: LazyLock::new(body),
            path: OnceLock::new(),
        }
    }

    /// The path of the file, with the hash of its content.
    pub fn path(&self) -> &str {
        self.path.get_or_init(|| {
            let mut hash = String::with_capacity(HASH_LEN);
            for byte in &Sha256::digest(self.body.as_slice())[..HASH_LEN / 2] {
                write!(hash, "{byte:02x}").expect("writing to a string does not fail");
            }
            format!("/{}.{hash}.{}", self.stem, self.ext)
        })
    }

    /// The router with the route of the file, at its [`path`](Self::path).
    pub fn into_router<S: Clone + Send + Sync + 'static>(&'static self) -> Router<S> {
        Router::new().route(self.path(), get(move || async move { self }))
    }
}

impl IntoResponse for &'static Asset {
    fn into_response(self) -> Response {
        (
            [
                (header::CONTENT_TYPE, self.content_type),
                (header::CACHE_CONTROL, IMMUTABLE),
            ],
            self.body.as_slice(),
        )
            .into_response()
    }
}

impl Render for Asset {
    fn render_to(&self, buffer: &mut String) {
        self.path().render_to(buffer);
    }
}
