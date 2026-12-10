//! The page: the HTML document, the site CSS and the scripts.
//!
//! The server renders the forms and the empty table; `app.js` keeps the
//! clips in IndexedDB and renders the rows (see `assets/app.js`).

use lightningcss::stylesheet::{MinifyOptions, ParserOptions, PrinterOptions, StyleSheet};
use maud::{DOCTYPE, Markup, PreEscaped, html};
use pinkie::css;

use crate::asset::{self, Asset};

/// The URL of the source code, in the header.
pub const SOURCE_URL: &str = "https://github.com/necauqua/twitch-clips-searcher";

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

/// The pure functions of the client (the filters, the time ranges), in a
/// module of their own, so that node can test them.
pub static LIB: Asset = Asset::new("lib", "js", asset::JS, || {
    include_bytes!("../assets/lib.js").into()
});

/// The client: the cache, the fetch and the table.
pub static APP: Asset = Asset::new("app", "js", asset::JS, || {
    include_bytes!("../assets/app.js").into()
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

/// The page, for a streamer (its login) or without one. `error` is a
/// message under the fetch form.
pub fn page(login: Option<&str>, error: Option<&str>) -> Markup {
    let title = match login {
        Some(login) => format!("{login} - Twitch Clips Searcher"),
        None => "Twitch Clips Searcher".to_owned(),
    };
    let import_map = format!(r#"{{"imports":{{"lib":"{}"}}}}"#, LIB.path());
    let style = css! {
        padding: 0 0.75rem;
    };
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="color-scheme" content="light dark";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                link rel="stylesheet" href=(STYLE);
                script type="importmap" { (PreEscaped(import_map)) }
                script type="module" src=(APP) {}
            }
            body data-login=[login] {
                (navbar())
                main .(style) {
                    p {
                        "Enter the username of a Twitch streamer to fetch their clips. "
                        "Your browser keeps the clips, so the next fetch gets only the new clips."
                    }
                    p {
                        "The first fetch gets the newest 1,000 clips. "
                        "\"Load all clips\" gets the rest, until you stop it."
                    }
                    p { "After fetching clips, they can be searched, sorted, and filtered further." }
                    noscript { p { "This site needs JavaScript." } }
                    (fetch_form(login, error))
                    (clips())
                }
                (cache_dialog())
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
        padding: 0.5rem 0.75rem;
        margin-bottom: 1rem;

        .brand {
            margin-right: auto;
            padding: 0.3125rem 0;
            color: var(--emphasis);
            font-size: 1.25rem;
            text-decoration: none;
        }
        .text {
            color: var(--muted);
        }
    };
    html! {
        nav .(style) {
            a.brand href="/" { "Twitch Clips Searcher" }
            button.small #cache-open type="button" hidden { "Cache" }
            span.text { a target="_blank" rel="noopener noreferrer" href=(SOURCE_URL) { "Source" } }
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
        // like `form-control`: the full width of the column
        > * > input, > * > select {
            width: 100%;
        }
        @media (max-width: 575.98px) {
            > * {
                flex-basis: 100%;
            }
        }
    };
    style.class
}

/// An input with a text before it, like `input-group` of Bootstrap.
fn input_group(label: &str, input: Markup) -> Markup {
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
            border-radius: 0 var(--radius) var(--radius) 0;
        }
    };
    html! {
        div .(style) {
            span.label { (label) }
            (input)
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

        .spinner {
            display: inline-block;
            width: 1rem;
            height: 1rem;
            border: 0.15rem solid currentColor;
            border-right-color: transparent;
            border-radius: 50%;
            animation: spin 0.75s linear infinite;
        }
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

/// The clips: the summary, the filters, the pages and the table. Hidden
/// until the client has clips of the streamer.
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
            }
            (filters())
            (pager())
            table {
                thead {
                    tr {
                        (sort_header("t", "Clip"))
                        (sort_header("d", "Duration"))
                        (sort_header("v", "Views"))
                        (sort_header("g", "Category"))
                        (sort_header("c", "Clipper"))
                        (sort_header("a", "Date"))
                    }
                }
                tbody #rows {}
            }
            (pager())
            (row_template())
        }
    }
}

fn sort_header(key: &str, text: &str) -> Markup {
    html! {
        th scope="col" {
            a href="#" data-sort=(key) { (text) }
            span.sort-mark {}
        }
    }
}

fn filters() -> Markup {
    // the inputs have different sizes without it (with and without `max`)
    let number = css! {
        width: 9rem;
    };
    let date = css! {
        > input {
            width: 13rem;
        }
    };
    html! {
        form #filters .(form_row()) {
            div { button.danger type="reset" { "Clear Filters" } }
            div {
                input #f-title type="search" placeholder="Search Titles" aria-label="Search Titles"
                    title="All the words must be in the title. \"a phrase\" must be in it as it is; -word and -\"a phrase\" must not be in it. The case and the accents do not matter.";
            }
            div {
                select #f-category aria-label="Category" { option value="" { "Any Category" } }
            }
            div {
                select #f-clipper aria-label="Clipper" { option value="" { "Any Clipper" } }
            }
            div .(date) { (input_group("From", html! { input #f-from type="datetime-local" aria-label="From"; })) }
            div .(date) { (input_group("To", html! { input #f-to type="datetime-local" aria-label="To"; })) }
            div .(number) { input #f-dmin type="number" min="0" max="60" placeholder="Min (s)" aria-label="Min Seconds"; }
            div .(number) { input #f-dmax type="number" min="0" max="60" placeholder="Max (s)" aria-label="Max Seconds"; }
            div .(number) { input #f-vmin type="number" min="0" placeholder="Min Views" aria-label="Min Views"; }
            div .(number) { input #f-vmax type="number" min="0" placeholder="Max Views" aria-label="Max Views"; }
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
    };
    html! {
        nav.pager .(style) aria-label="Clip page navigation" hidden { ul {} }
    }
}

/// The template of a table row, which the client copies for each clip.
fn row_template() -> Markup {
    let clip = css! {
        .head {
            display: flex;
            flex-wrap: wrap;
            align-items: center;
            gap: 0.5rem;
            margin-bottom: 0.5rem;
        }
        // like `btn-check` and `btn-outline-primary btn-sm` of Bootstrap
        .embed {
            position: relative;
            padding: 0.25rem 0.5rem;
            border: 1px solid var(--primary);
            border-radius: var(--radius-sm);
            color: var(--primary);
            font-size: 0.875rem;
            cursor: pointer;
            user-select: none;

            &:hover, &:has(:checked) {
                background: var(--primary);
                color: var(--on-primary);
            }
            &:has(:focus-visible) {
                box-shadow: 0 0 0 0.25rem var(--focus-ring);
            }
            > input {
                position: absolute;
                opacity: 0;
                pointer-events: none;
            }
        }
        img, iframe {
            display: block;
            max-width: 100%;
            border: 0;
        }
        img {
            height: 180px;
            width: 320px;
            object-fit: cover;
        }
        iframe {
            aspect-ratio: 16 / 9;
            width: 544px;
        }
    };
    let number = css! {
        font-variant-numeric: tabular-nums;
        white-space: nowrap;
    };
    html! {
        template #row {
            tr {
                td .(clip) {
                    div.head {
                        label.embed { input type="checkbox" autocomplete="off"; "Embed" }
                        a.title target="_blank" rel="noopener noreferrer" {}
                    }
                    a.thumb target="_blank" rel="noopener noreferrer" {
                        img loading="lazy" alt="";
                    }
                }
                td.duration .(number) {}
                td.views .(number) {}
                td { a.category href="#" {} }
                td { a.clipper href="#" {} }
                td.date .(number) {}
            }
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
