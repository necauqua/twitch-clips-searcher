//! The page: the HTML document, the site CSS and the scripts.
//!
//! The server renders the forms and the empty list; `worker.js` keeps the
//! clips in IndexedDB, and `app.js` renders the cards (see `assets/`).

use lightningcss::stylesheet::{MinifyOptions, ParserOptions, PrinterOptions, StyleSheet};
use maud::{DOCTYPE, Markup, PreEscaped, html};
use pinkie::css;
use reqwest::Url;

use crate::{
    asset::{self, Asset},
    preview::{Preview, SITE_NAME},
};

/// The URL of the source code, in the header.
pub const SOURCE_URL: &str = "https://github.com/necauqua/twitch-clips-searcher";

/// The repository of the original version, in the footer.
const ORIGINAL_URL: &str = "https://github.com/Grinnz/twitch-clips-searcher";

/// The commit of the build, in the footer: the full commit id, with a
/// `-dirty` suffix when the build had changes that are not in it. `just
/// deploy` sets it; other builds show `dev`.
const COMMIT: Option<&str> = option_env!("CLIPSEARCH_COMMIT");

/// The start of the URL of a commit: the URL is this and the commit id
/// (e.g. `https://github.com/user/repo/commit/`). `just deploy` sets it;
/// without it, the commit in the footer is not a link.
const GIT_COMMIT_URL: Option<&str> = option_env!("CLIPSEARCH_GIT_COMMIT_URL");

/// The GitHub mark (from GitHub's Octicons, MIT license), in the color of
/// the text.
const GITHUB_MARK: &str = r#"<svg viewBox="0 0 16 16" width="20" height="20" fill="currentColor" aria-hidden="true"><path d="M8 0c4.42 0 8 3.58 8 8a8.013 8.013 0 0 1-5.45 7.59c-.4.08-.55-.17-.55-.38 0-.27.01-1.13.01-2.2 0-.75-.25-1.23-.54-1.48 1.78-.2 3.65-.88 3.65-3.95 0-.88-.31-1.59-.82-2.15.08-.2.36-1.02-.08-2.12 0 0-.67-.22-2.2.82-.64-.18-1.32-.27-2-.27-.68 0-1.36.09-2 .27-1.53-1.03-2.2-.82-2.2-.82-.44 1.1-.16 1.92-.08 2.12-.51.56-.82 1.28-.82 2.15 0 3.06 1.86 3.75 3.64 3.95-.23.2-.44.55-.51 1.07-.46.21-1.61.55-2.33-.66-.15-.24-.6-.83-1.23-.82-.67.01-.27.38.01.53.34.19.73.9.82 1.13.16.45.68 1.31 2.69.94 0 .67.01 1.3.01 1.49 0 .21-.15.45-.55.38A7.995 7.995 0 0 1 0 8c0-4.42 3.58-8 8-8Z"/></svg>"#;

/// The design tokens and the element defaults, not scoped to a component.
/// The look follows Bootstrap 5, with a light and a dark scheme from the
/// preference of the system.
const GLOBAL_CSS: &str = r#"
:root {
    color-scheme: light dark;
    --bg: light-dark(#fff, #212529);
    --text: light-dark(#212529, #dee2e6);
    --emphasis: light-dark(#000, #fff);
    --muted: light-dark(rgb(33 37 41 / 75%), rgb(222 226 230 / 75%));
    --border: light-dark(#dee2e6, #495057);
    --tertiary: light-dark(#f8f9fa, #2b3035);
    --secondary-bg: light-dark(#e9ecef, #343a40);
    --card: light-dark(#fff, #2b3035);
    --by: light-dark(#cfe2ff, #031633);
    --on-by: light-dark(#052c65, #9ec5fe);
    --in: light-dark(#d1e7dd, #051b11);
    --on-in: light-dark(#0a3622, #75b798);
    --shadow: 0 0.5rem 1rem rgb(0 0 0 / 15%);
    --link: light-dark(#0d6efd, #6ea8fe);
    --link-hover: light-dark(#0a58ca, #8bb9fe);
    --primary: #0d6efd;
    --primary-hover: #0b5ed7;
    --on-primary: #fff;
    --danger: #dc3545;
    --danger-hover: #bb2d3b;
    --focus-border: #86b7fe;
    --focus-ring: rgb(13 110 253 / 25%);
    --overlay: rgb(0 0 0 / 50%);
    --radius: 0.375rem;
    --radius-sm: 0.25rem;
    background: var(--bg);
    color: var(--text);
    font: 1rem/1.5 system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", "Noto Sans",
        "Liberation Sans", Arial, sans-serif;
}
*, ::before, ::after { box-sizing: border-box; }
body { margin: 0; }
[hidden] { display: none !important; }
p { margin: 0 0 1rem; }
h2 { margin: 0 0 0.5rem; font-size: 1.5rem; font-weight: 500; line-height: 1.2; }
a { color: var(--link); }
a:hover { color: var(--link-hover); }
code {
    font-family: SFMono-Regular, Menlo, Monaco, Consolas, "Liberation Mono", "Courier New",
        monospace;
    font-size: 0.875em;
}
button {
    display: inline-block;
    padding: 0.375rem 0.75rem;
    border: 1px solid var(--primary);
    border-radius: var(--radius);
    background: var(--primary);
    color: var(--on-primary);
    font: inherit;
    line-height: 1.5;
    cursor: pointer;
}
button:hover { background: var(--primary-hover); border-color: var(--primary-hover); }
button:disabled { opacity: 0.65; pointer-events: none; }
button.danger { background: var(--danger); border-color: var(--danger); }
button.danger:hover { background: var(--danger-hover); border-color: var(--danger-hover); }
button.small { padding: 0.25rem 0.5rem; border-radius: var(--radius-sm); font-size: 0.875rem; }
/* a square button with only a sign (×) that deletes, as high as an input */
button.icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: calc(2.25rem + 2px);
    height: calc(2.25rem + 2px);
    padding: 0;
    border-color: var(--danger);
    background: var(--danger);
    font-size: 1.25rem;
    line-height: 1;
}
button.icon:hover { border-color: var(--danger-hover); background: var(--danger-hover); }
button.icon:disabled { border-color: var(--border); background: var(--bg); color: var(--muted); }
/* the × that closes a dialog */
button.close {
    padding: 0 0.25rem;
    border: 0;
    background: none;
    color: var(--muted);
    font-size: 1.75rem;
    line-height: 1;
}
button.close:hover { background: none; color: var(--emphasis); }
input, select {
    padding: 0.375rem 0.75rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    line-height: 1.5;
}
input:focus, select:focus, button:focus-visible {
    border-color: var(--focus-border);
    outline: 0;
    box-shadow: 0 0 0 0.25rem var(--focus-ring);
}
table { border-collapse: collapse; width: 100%; margin-bottom: 1rem; }
th, td { padding: 0.5rem; border-bottom: 1px solid var(--border); text-align: left; vertical-align: top; }
@keyframes spin { to { transform: rotate(360deg); } }
.spinner {
    display: inline-block;
    flex: none;
    width: 1rem;
    height: 1rem;
    border: 0.15rem solid currentColor;
    border-right-color: transparent;
    border-radius: 50%;
    animation: spin 0.75s linear infinite;
}
"#;

/// All the site CSS, `/style.css`: the global rules and every `css!`
/// block, minified.
pub static STYLE: Asset = Asset::new("style", "css", asset::CSS, || {
    let css = format!("{GLOBAL_CSS}{}", pinkie::collect());
    minify(&css)
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "failed to minify css, serving it as is");
            css
        })
        .into()
});

/// The functions of the client without the DOM, IndexedDB or messages
/// (the filters, the sort, the time ranges), in a module of their own, so
/// that node can test them.
pub static LIB: Asset = Asset::new("lib", "js", asset::JS, || {
    include_bytes!("../assets/lib.js").into()
});

/// The page side of the client: the forms, the cards and the dialogs.
pub static APP: Asset = Asset::new("app", "js", asset::JS, || {
    include_bytes!("../assets/app.js").into()
});

/// The data side of the client, in a worker: the cache, the fetch, the
/// sort and the filter. A worker does not use the import map of the page,
/// so its import of `lib` gets the path of [`LIB`].
pub static WORKER: Asset = Asset::new("worker", "js", asset::JS, || {
    let source = include_str!("../assets/worker.js");
    let import = r#"from "lib";"#;
    assert!(source.contains(import), "worker.js imports lib");
    source
        .replacen(import, &format!(r#"from "{}";"#, LIB.path()), 1)
        .into()
});

/// The icon of the site.
pub static FAVICON: Asset = Asset::new("favicon", "svg", asset::SVG, || {
    include_bytes!("../assets/favicon.svg").into()
});

fn minify(css: &str) -> Result<String, String> {
    let mut sheet = StyleSheet::parse(css, ParserOptions::default()).map_err(|e| e.to_string())?;
    sheet
        .minify(MinifyOptions::default())
        .map_err(|e| e.to_string())?;
    let out = sheet
        .to_css(PrinterOptions {
            minify: true,
            ..Default::default()
        })
        .map_err(|e| e.to_string())?;
    Ok(out.code)
}

/// The configuration of the site that the pages use.
#[derive(Clone, Copy, Default)]
pub struct Site<'a> {
    /// The URL of the site; without it, the pages have no canonical URL.
    pub public_url: Option<&'a Url>,
    /// The base URL of the GoatCounter site; with it, the pages have its
    /// count script.
    pub goatcounter: Option<&'a str>,
}

/// The page, for a streamer (its login) or without one. `error` is a
/// message under the fetch form. `preview` is the link preview (Open
/// Graph).
///
/// Search engines index only the home page without an error: the pages of
/// the streamers have the same text, and their clips come only from the
/// scripts. Thus the other pages have `noindex`, and only the home page
/// has a canonical URL.
pub fn page(login: Option<&str>, error: Option<&str>, preview: &Preview, site: Site) -> Markup {
    let title = match login {
        Some(login) => format!("{login} - {SITE_NAME}"),
        None => preview.title.clone(),
    };
    let index = login.is_none() && error.is_none();
    let canonical = site
        .public_url
        .filter(|_| index)
        .and_then(|url| url.join("/").ok());
    // the name of the site in the search results
    let website = canonical.as_ref().map(|url| {
        serde_json::json!({
            "@context": "https://schema.org",
            "@type": "WebSite",
            "name": SITE_NAME,
            "url": url.as_str(),
        })
        .to_string()
        .replace("</", "<\\/")
    });
    let import_map = format!(
        r#"{{"imports":{{"lib":"{}","worker":"{}"}}}}"#,
        LIB.path(),
        WORKER.path()
    );
    // the content is not wider than this, in the middle of wide screens
    let style = css! {
        max-width: 1320px;
        margin: 0 auto;
        padding: 0 0.75rem;
    };
    let card = match &preview.image {
        Some(image) if image.large => "summary_large_image",
        _ => "summary",
    };
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="color-scheme" content="light dark";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                meta name="description" content=(preview.description);
                @if !index {
                    meta name="robots" content="noindex";
                }
                @if let Some(url) = &canonical {
                    link rel="canonical" href=(url.as_str());
                }
                link rel="icon" type="image/svg+xml" href=(FAVICON);
                meta property="og:site_name" content=(SITE_NAME);
                meta property="og:type" content="website";
                meta property="og:title" content=(preview.title);
                meta property="og:description" content=(preview.description);
                @if let Some(url) = &preview.url {
                    meta property="og:url" content=(url);
                }
                @if let Some(image) = &preview.image {
                    meta property="og:image" content=(image.url);
                    meta property="og:image:alt" content=(image.alt);
                }
                // also Discord shows a large picture only with this
                meta name="twitter:card" content=(card);
                @if let Some(website) = website {
                    script type="application/ld+json" { (PreEscaped(website)) }
                }
                link rel="stylesheet" href=(STYLE);
                script type="importmap" { (PreEscaped(import_map)) }
                script type="module" src=(APP) {}
                @if let Some(url) = site.goatcounter {
                    // count the page without its query (the filters), so that
                    // a streamer has one entry
                    script { (PreEscaped("window.goatcounter = { path: () => location.pathname };")) }
                    script data-goatcounter=(format!("{url}/count")) async src=(format!("{url}/count.js")) {}
                }
            }
            body data-login=[login] {
                div .(style) {
                    (navbar())
                    main {
                        p {
                            "Enter the username of a Twitch streamer to fetch their clips. "
                            "The browser caches them, so better allow that storage permission."
                        }
                        p {
                            "The clips are streamed, and Twitch can rate limit it for large streamers."
                        }
                        p {
                            "After fetching clips, they can be searched, sorted, and filtered further. "
                            "Clips are local and thus this is very fast once they are fetched, "
                            "unless you have a potato PC."
                        }
                        noscript { p { "This site needs JavaScript." } }
                        (fetch_form(login, error))
                        (clips())
                    }
                    (footer())
                }
                (cache_dialog())
                (player_dialog())
            }
        }
    }
}

fn navbar() -> Markup {
    let style = css! {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 1rem;
        padding: 0.5rem 0;
        margin-bottom: 1rem;

        .brand {
            margin: 0 auto 0 0;
            padding: 0.3125rem 0;
            font-size: 1.25rem;
            font-weight: normal;
            line-height: inherit;
        }
        .brand a {
            color: var(--emphasis);
            text-decoration: none;
        }
        .source {
            display: inline-flex;
            align-items: center;
            gap: 0.375rem;
            color: var(--muted);
            text-decoration: none;
        }
        .source:hover {
            color: var(--emphasis);
        }
    };
    html! {
        header .(style) {
            h1.brand { a href="/" { (SITE_NAME) } }
            a.source target="_blank" rel="noopener noreferrer" href=(SOURCE_URL) {
                (PreEscaped(GITHUB_MARK)) "Source"
            }
        }
    }
}

fn footer() -> Markup {
    let style = css! {
        padding: 1rem 0;
        margin-top: 1rem;
        border-top: 1px solid var(--border);
        color: var(--muted);
        font-size: 0.875rem;
        text-align: center;

        // the link of the commit, in the color of the text
        a.commit {
            color: inherit;
            text-decoration: none;
        }
        a.commit:hover {
            text-decoration: underline;
        }
    };
    html! {
        footer .(style) {
            div {
                s { "made" } " vibecoded by "
                a href="https://necauq.ua" { "necauq.ua" }
                ", original by "
                a target="_blank" rel="noopener noreferrer" href=(ORIGINAL_URL) { "Grinnz" }
            }
            div {
                "version "
                @if let Some(commit) = COMMIT {
                    @let (id, dirty) = commit
                        .strip_suffix("-dirty")
                        .map_or((commit, ""), |id| (id, "-dirty"));
                    @let code = html! { code { (id.get(..7).unwrap_or(id)) (dirty) } };
                    @if let Some(url) = GIT_COMMIT_URL {
                        a.commit target="_blank" rel="noopener noreferrer" href={ (url) (id) } {
                            (code)
                        }
                    } @else {
                        (code)
                    }
                } @else {
                    code { "dev" }
                }
            }
        }
    }
}

/// A row of form controls, like `row row-cols-sm-auto g-3
/// align-items-center` of Bootstrap: side by side, one under the other on
/// narrow screens.
fn form_row() -> &'static str {
    let style = css! {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 1rem;
        margin-bottom: 1rem;

        > * {
            flex: 0 0 auto;
        }
        // a part on its own line
        > .wide {
            flex-basis: 100%;
        }
        // like `form-control`: the full width of the column
        > * > input, > * > select {
            width: 100%;
        }
        @media (max-width: 575.98px) {
            > * {
                flex-basis: 100%;
            }
            // the part at the end shares the line of the part before it
            > .end {
                flex-basis: auto;
            }
            > :has(+ .end) {
                flex: 1 1 0;
            }
        }
    };
    style.class
}

/// Inputs with a text before them, like `input-group` of Bootstrap.
fn input_group(label: &str, inputs: Markup) -> Markup {
    let style = css! {
        display: flex;
        align-items: stretch;

        > .label {
            display: flex;
            align-items: center;
            padding: 0.375rem 0.75rem;
            border: 1px solid var(--border);
            border-radius: var(--radius) 0 0 var(--radius);
            background: var(--tertiary);
            white-space: nowrap;
        }
        > input {
            flex: 1 1 auto;
            min-width: 0;
            margin-left: -1px;
            border-radius: 0;
        }
        > input:last-child {
            border-radius: 0 var(--radius) var(--radius) 0;
        }
        > input:focus {
            position: relative;
        }
    };
    html! {
        div .(style) {
            span.label { (label) }
            (inputs)
        }
    }
}

fn fetch_form(login: Option<&str>, error: Option<&str>) -> Markup {
    let status = css! {
        display: inline-flex;
        align-items: center;
        gap: 0.5rem;
        color: var(--muted);
        font-size: 0.875rem;
    };
    html! {
        form #fetch-form .(form_row()) action="/" method="get" {
            div {
                (input_group("@", html! {
                    input #user type="text" name="user" placeholder="Username"
                        aria-label="Username" required value=[login];
                }))
            }
            div { button #fetch-button type="submit" { "Fetch Clips" } }
            // the start page has no clips section with its Cache button
            div #cache-start hidden {
                button.cache-open type="button" { "Cache" }
            }
            div #status .(status) hidden {
                span.spinner #spinner role="status" {}
                // before the text, which changes its width while the clips come
                button.small.danger #stop type="button" hidden { "Stop" }
                span #status-text {}
            }
            div #error .(status) hidden[error.is_none()] { (error.unwrap_or_default()) }
        }
    }
}

/// The clips: the summary, the filters, the pages and the cards. Hidden
/// until the worker has a record of the streamer.
fn clips() -> Markup {
    let summary = css! {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 0.5rem 1rem;
        margin-bottom: 1rem;

        > p {
            margin: 0;
        }
    };
    let toolbar = css! {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 0.5rem 1rem;
        margin-bottom: 1rem;

        .pager ul {
            margin: 0;
        }
        .per-page {
            margin-left: auto;
            color: var(--muted);
            font-size: 0.875rem;
        }
        .per-page select {
            padding: 0.25rem 0.5rem;
            font-size: 0.875rem;
        }
        // the parts are on two lines: each line in the middle (app.js
        // sets the class, see checkWrap)
        &.wrapped {
            justify-content: center;
        }
    };
    let cards = css! {
        display: flex;
        flex-direction: column;
        gap: 0.75rem;
        margin-bottom: 1rem;
        transition: opacity 0.2s;

        // the view for new filters did not come yet (app.js)
        &.stale {
            opacity: 0.5;
        }
    };
    html! {
        section #clips hidden {
            div .(summary) {
                p {
                    "Showing " span #shown {} " of " span #total {} " clips cached for "
                    a #streamer-link target="_blank" rel="noopener noreferrer" {}
                    span #coverage {}
                }
                button.small #load-all type="button"
                    title="Fetch all the clips that the cache does not have, until Stop" {
                    "Load all clips"
                }
                button.small #refresh type="button"
                    title="Fetch all the cached clips again: new view counts, without deleted clips" {
                    "Refresh"
                }
                button.small.cache-open type="button" { "Cache" }
            }
            (filters())
            div #top-toolbar .(toolbar) {
                (sort_bar())
                (pager())
            }
            div #cards .(cards) {}
            div .(toolbar) {
                (pager())
                label.per-page {
                    select #page-size {}
                    " per page"
                }
            }
            (card_template())
        }
    }
}

/// The links that sort the clips; a second click on the current one gives
/// the other direction (see `lib.nextSort`).
fn sort_bar() -> Markup {
    let style = css! {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 0.5rem;

        .label {
            color: var(--muted);
        }
        .group {
            display: flex;
            flex-wrap: wrap;
        }
        a {
            padding: 0.25rem 0.5rem;
            margin-left: -1px;
            border: 1px solid var(--border);
            background: var(--bg);
            font-size: 0.875rem;
            text-decoration: none;
            white-space: nowrap;
        }
        a:first-child {
            margin-left: 0;
            border-radius: var(--radius-sm) 0 0 var(--radius-sm);
        }
        a:last-child {
            border-radius: 0 var(--radius-sm) var(--radius-sm) 0;
        }
        a:hover {
            background: var(--tertiary);
        }
        a.active {
            position: relative;
            border-color: var(--primary);
            background: var(--primary);
            color: var(--on-primary);
        }
        // the links in two lines of three, as wide as the screen
        @media (max-width: 575.98px) {
            flex: 1 1 100%;

            .label {
                display: none;
            }
            .group {
                display: grid;
                flex: 1 1 auto;
                grid-template-columns: repeat(3, 1fr);
            }
            a {
                margin: -1px 0 0 -1px;
                border-radius: 0;
                text-align: center;
            }
            a:nth-child(3n + 1) {
                margin-left: 0;
            }
            a:nth-child(-n + 3) {
                margin-top: 0;
            }
            a:nth-child(1) {
                border-radius: var(--radius-sm) 0 0 0;
            }
            a:nth-child(3) {
                border-radius: 0 var(--radius-sm) 0 0;
            }
            a:nth-child(4) {
                border-radius: 0 0 0 var(--radius-sm);
            }
            a:nth-child(6) {
                border-radius: 0 0 var(--radius-sm) 0;
            }
        }
    };
    let link = |key: &str, text: &str| {
        html! { a href="#" data-sort=(key) { (text) span.sort-mark {} } }
    };
    html! {
        nav .(style) aria-label="Sort" {
            span.label { "Sort:" }
            div.group {
                (link("a", "Date"))
                (link("v", "Views"))
                (link("d", "Duration"))
                (link("t", "Title"))
                (link("g", "Category"))
                (link("c", "Clipper"))
            }
            // the worker makes the view for new filters (app.js)
            span.spinner #list-spinner role="status" aria-label="Updating the clips" hidden {}
        }
    }
}

fn filters() -> Markup {
    // the inputs have different sizes without it (with and without `max`)
    let numbers = css! {
        input {
            width: 6rem;
        }
    };
    let date = css! {
        input {
            width: 13rem;
        }
    };
    html! {
        form #filters .(form_row()) {
            (search())
            div .(date) { (input_group("From", html! { input #f-from type="datetime-local" aria-label="From"; })) }
            div .(date) { (input_group("To", html! { input #f-to type="datetime-local" aria-label="To"; })) }
            div .(numbers) {
                (input_group("Seconds", html! {
                    input #f-dmin type="number" min="0" max="60" placeholder="min" aria-label="Min Seconds";
                    input #f-dmax type="number" min="0" max="60" placeholder="max" aria-label="Max Seconds";
                }))
            }
            div .(numbers) {
                (input_group("Views", html! {
                    input #f-vmin type="number" min="0" placeholder="min" aria-label="Min Views";
                    input #f-vmax type="number" min="0" placeholder="max" aria-label="Max Views";
                }))
            }
            div.end {
                button.icon #clear-filters type="reset" aria-label="Clear filters" title="Clear filters" { "×" }
            }
        }
    }
}

/// The search box: the title search, and the clippers and the categories
/// as pills. "by:" and "in:" in the text show a list of the clippers and
/// the categories to add (see `lib.activeToken`).
fn search() -> Markup {
    let style = css! {
        position: relative;
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 0.25rem;
        padding: 0.25rem 0.5rem;
        border: 1px solid var(--border);
        border-radius: var(--radius);
        background: var(--bg);
        cursor: text;

        &:focus-within {
            border-color: var(--focus-border);
            box-shadow: 0 0 0 0.25rem var(--focus-ring);
        }
        #pills {
            display: contents;
        }
        > input {
            flex: 1 1 10rem;
            min-width: 10rem;
            padding: 0.125rem 0.25rem;
            border: 0;
            background: none;
        }
        > input:focus {
            box-shadow: none;
        }
        .pill {
            display: inline-flex;
            align-items: center;
            gap: 0.25rem;
            padding: 0 0.125rem 0 0.5rem;
            border-radius: 1rem;
            font-size: 0.875rem;
            white-space: nowrap;
        }
        .pill.by {
            background: var(--by);
            color: var(--on-by);
        }
        .pill.in {
            background: var(--in);
            color: var(--on-in);
        }
        .pill .kind {
            opacity: 0.75;
        }
        .pill > button {
            padding: 0 0.375rem;
            border: 0;
            border-radius: 1rem;
            background: none;
            color: inherit;
            line-height: 1.5;
        }
        .pill > button:hover {
            background: rgb(127 127 127 / 25%);
        }
        #suggestions {
            position: absolute;
            top: calc(100% + 2px);
            left: 0;
            z-index: 10;
            min-width: min(24rem, 100%);
            max-height: 20rem;
            margin: 0;
            padding: 0.25rem 0;
            overflow-y: auto;
            list-style: none;
            border: 1px solid var(--border);
            border-radius: var(--radius);
            background: var(--bg);
            box-shadow: var(--shadow);
            cursor: default;
        }
        #suggestions li {
            display: flex;
            justify-content: space-between;
            gap: 1rem;
            padding: 0.25rem 0.75rem;
            cursor: pointer;
        }
        #suggestions li .count {
            color: var(--muted);
            font-variant-numeric: tabular-nums;
        }
        #suggestions li[aria-selected="true"] {
            background: var(--primary);
            color: var(--on-primary);
        }
        #suggestions li[aria-selected="true"] .count {
            color: inherit;
        }
    };
    html! {
        div #search .wide .(style) {
            span #pills {}
            input #f-title type="text" enterkeyhint="search" autocomplete="off"
                role="combobox" aria-autocomplete="list" aria-expanded="false"
                aria-controls="suggestions"
                placeholder="Search titles, by:clipper, in:category" aria-label="Search"
                title="All the words must be in the title. \"a phrase\" must be in it as it is; -word and -\"a phrase\" must not be in it. The case and the accents do not matter. by: adds a clipper, in: adds a category; a clip must have one of the clippers and one of the categories.";
            ul #suggestions role="listbox" aria-label="Suggestions" hidden {}
        }
    }
}

/// The page links over and under the table, like `pagination
/// pagination-sm justify-content-center` of Bootstrap. The client makes
/// the links.
fn pager() -> Markup {
    let style = css! {
        ul {
            display: flex;
            justify-content: center;
            flex-wrap: wrap;
            padding: 0;
            margin: 0 0 1rem;
            list-style: none;
        }
        a {
            display: block;
            min-width: 2rem;
            padding: 0.25rem 0.5rem;
            margin-left: -1px;
            border: 1px solid var(--border);
            background: var(--bg);
            font-size: 0.875rem;
            text-align: center;
            text-decoration: none;
        }
        li:first-child a {
            margin-left: 0;
            border-radius: var(--radius-sm) 0 0 var(--radius-sm);
        }
        li:last-child a {
            border-radius: 0 var(--radius-sm) var(--radius-sm) 0;
        }
        a:hover {
            background: var(--tertiary);
        }
        a.active {
            position: relative;
            border-color: var(--primary);
            background: var(--primary);
            color: var(--on-primary);
        }
        a.disabled {
            color: var(--muted);
            pointer-events: none;
        }
        // the links on one line: without the first and the last page
        @media (max-width: 575.98px) {
            li:first-child, li:last-child {
                display: none;
            }
            li:nth-child(2) a {
                margin-left: 0;
                border-radius: var(--radius-sm) 0 0 var(--radius-sm);
            }
            li:nth-last-child(2) a {
                border-radius: 0 var(--radius-sm) var(--radius-sm) 0;
            }
        }
    };
    html! {
        nav.pager .(style) aria-label="Clip page navigation" hidden { ul {} }
    }
}

/// The template of a clip card, which the client copies for each clip:
/// the thumbnail at the left (it opens the player, see `player_dialog`),
/// the title and the details at the right; on narrow screens the
/// thumbnail is on top.
fn card_template() -> Markup {
    let card = css! {
        display: flex;
        gap: 1rem;
        padding: 0.5rem;
        border: 1px solid var(--border);
        border-radius: var(--radius);
        background: var(--card);

        .thumb {
            position: relative;
            flex: 0 0 240px;
            aspect-ratio: 16 / 9;
            overflow: hidden;
            border-radius: var(--radius-sm);
            background: var(--secondary-bg);
        }
        .thumb img {
            display: block;
            width: 100%;
            height: 100%;
            object-fit: cover;
        }
        .thumb::after {
            content: "▶";
            position: absolute;
            inset: 0;
            display: flex;
            align-items: center;
            justify-content: center;
            background: rgb(0 0 0 / 35%);
            color: #fff;
            font-size: 2rem;
            opacity: 0;
            transition: opacity 0.15s;
        }
        .thumb:hover::after, .thumb:focus-visible::after {
            opacity: 1;
        }
        .duration {
            position: absolute;
            right: 0.25rem;
            bottom: 0.25rem;
            z-index: 1;
            padding: 0 0.25rem;
            border-radius: var(--radius-sm);
            background: rgb(0 0 0 / 75%);
            color: #fff;
            font-size: 0.75rem;
            font-variant-numeric: tabular-nums;
        }
        .body {
            display: flex;
            flex-direction: column;
            gap: 0.25rem;
            min-width: 0;
        }
        .title {
            color: var(--emphasis);
            font-size: 1.125rem;
            font-weight: 500;
            text-decoration: none;
            overflow-wrap: anywhere;
        }
        .title:hover {
            text-decoration: underline;
        }
        .metas {
            display: flex;
            flex-direction: column;
            gap: 0.25rem;
        }
        .meta {
            color: var(--muted);
            font-size: 0.875rem;
        }
        .views, .date {
            font-variant-numeric: tabular-nums;
        }
        @media (max-width: 575.98px) {
            flex-direction: column;
            gap: 0.5rem;

            .thumb {
                flex-basis: auto;
            }
            .title {
                text-align: center;
            }
            // the two lines of details: on one line at the two sides when
            // they fit ("by" at the right), else each line at the right,
            // the views first. From the right, the lines stacked from the
            // bottom, "by" first: a line with one part has it at the right.
            .metas {
                flex-flow: row-reverse wrap-reverse;
                justify-content: space-between;
                gap: 0.25rem 1rem;
            }
            .metas > :last-child {
                order: -1;
            }
            .meta {
                text-align: right;
            }
        }
    };
    html! {
        template #card {
            article .(card) {
                a.thumb target="_blank" rel="noopener noreferrer" {
                    img loading="lazy" alt="";
                    span.duration {}
                }
                div.body {
                    a.title target="_blank" rel="noopener noreferrer" {}
                    div.metas {
                        div.meta { span.views {} " · " a.category href="#" {} }
                        div.meta { "by " a.clipper href="#" {} " · " time.date {} }
                    }
                }
            }
        }
    }
}

/// The dialog with the Twitch player of a clip.
fn player_dialog() -> Markup {
    let style = css! {
        width: min(1280px, calc(100vw - 2rem), calc((100dvh - 7rem) * 16 / 9));
        max-width: none;
        padding: 0.75rem;
        border: 1px solid var(--border);
        border-radius: var(--radius);
        background: var(--bg);
        color: var(--text);

        &::backdrop {
            background: var(--overlay);
        }
        .head {
            display: flex;
            align-items: center;
            gap: 1rem;
            margin-bottom: 0.5rem;
        }
        .head a {
            flex: 1;
            min-width: 0;
            overflow: hidden;
            color: var(--emphasis);
            font-size: 1.125rem;
            font-weight: 500;
            text-overflow: ellipsis;
            white-space: nowrap;
        }
        #player-frame {
            aspect-ratio: 16 / 9;
            background: #000;
        }
        iframe {
            display: block;
            width: 100%;
            height: 100%;
            border: 0;
        }
    };
    html! {
        dialog #player .(style) closedby="any" {
            div.head {
                a #player-title target="_blank" rel="noopener noreferrer" title="Open on Twitch" {}
                button.close #player-close type="button" aria-label="Close" { "×" }
            }
            div #player-frame {}
        }
    }
}

/// The dialog with the cached clips of each streamer, their size, and the
/// buttons that delete them.
fn cache_dialog() -> Markup {
    let style = css! {
        width: min(48rem, calc(100vw - 2rem));
        padding: 1rem;
        border: 1px solid var(--border);
        border-radius: var(--radius);
        background: var(--bg);
        color: var(--text);

        &::backdrop {
            background: var(--overlay);
        }
        .actions {
            display: flex;
            flex-wrap: wrap;
            gap: 0.5rem;
            justify-content: flex-end;
        }
        td.number, th.number {
            text-align: right;
            font-variant-numeric: tabular-nums;
            white-space: nowrap;
        }
        .muted {
            color: var(--muted);
        }
        .stats {
            display: flex;
            flex-wrap: wrap;
            gap: 0.75rem;
            margin-bottom: 0.5rem;
        }
        .stats > div {
            display: flex;
            flex: 1 1 10rem;
            flex-direction: column;
            padding: 0.5rem 0.75rem;
            border: 1px solid var(--border);
            border-radius: var(--radius);
            background: var(--tertiary);
        }
        .stats .value {
            color: var(--emphasis);
            font-size: 1.5rem;
            font-weight: 500;
            font-variant-numeric: tabular-nums;
        }
        .stats .label {
            color: var(--muted);
            font-size: 0.875rem;
        }
        .note {
            font-size: 0.875rem;
        }
    };
    html! {
        // closedby: Esc and a click on the backdrop close it (app.js does
        // the click in the browsers without closedby)
        dialog #cache .(style) closedby="any" {
            h2 { "Cache" }
            div.stats {
                div {
                    span.value #cache-clips {}
                    span.label #cache-streamers {}
                }
                div {
                    span.value #cache-bytes {}
                    span.label { "of clip data (approx.)" }
                }
                div #cache-usage-box hidden {
                    span.value #cache-usage {}
                    span.label { "browser storage used" }
                }
            }
            p.muted.note #cache-note hidden {
                "The actual storage used is larger because of database indexes, as well as old "
                "versions of updated or deleted clips that are stored until browser runs a "
                "background compaction."
            }
            table {
                thead {
                    tr {
                        th scope="col" { "Streamer" }
                        th.number scope="col" { "Clips" }
                        th.number scope="col" { "Approx. size" }
                        th scope="col" { "Time range" }
                        th scope="col" {}
                    }
                }
                tbody #cache-rows {}
            }
            div.actions {
                button #cache-recount type="button"
                    title="Count the cached clips and their sizes again" { "Recount" }
                button.danger #cache-clear-all type="button" { "Clear all" }
                button #cache-close type="button" { "Close" }
            }
        }
    }
}
