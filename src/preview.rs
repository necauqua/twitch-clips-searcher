//! The link previews of the pages (Open Graph): the title, the description
//! and the picture that a chat app shows for a link. The preview of the
//! page of a streamer tells its filters (the `f` URL parameter), so that a
//! link to a search shows that search.

use std::collections::HashMap;

use reqwest::Url;

use crate::{search::TopClip, twitch::User};

/// The name of the site, in the titles and the previews.
pub const SITE_NAME: &str = "Twitch Clips Searcher";

/// The most names of a list of categories or clippers in a preview; for
/// the others, it tells their number.
pub const LIST_MAX: usize = 3;

/// The most characters of the title search in a preview.
const SEARCH_MAX: usize = 100;

/// The name of the clips without a category, as the page shows it.
const NO_CATEGORY: &str = "(no category)";

/// The filters of an `f` URL parameter, as far as a preview shows them. It
/// reads the parameter like `decodeFilters` in `lib.js`: a sigil and a
/// value for each filter, until the first bad part.
#[derive(Debug, PartialEq)]
pub struct Filters {
    /// The text of the title search.
    pub title: String,
    /// The game ids; empty for the clips without a category.
    pub categories: Vec<String>,
    /// The user ids of the clippers.
    pub clippers: Vec<String>,
    /// The dates, as in the parameter: `YYYYMMDD` or `YYYYMMDDhhmm`.
    pub from: Option<String>,
    pub to: Option<String>,
    /// The bounds of the duration (seconds) and of the views, as in the
    /// parameter: digits, empty for no bound.
    pub duration: (String, String),
    pub views: (String, String),
    /// The sort key (a key of `SORT_KEYS` in `lib.js`) and if it is
    /// descending; `None` is the default sort (newest first).
    pub sort: Option<(char, bool)>,
    pub page: u64,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            title: String::new(),
            categories: Vec::new(),
            clippers: Vec::new(),
            from: None,
            to: None,
            duration: Default::default(),
            views: Default::default(),
            sort: None,
            page: 1,
        }
    }
}

/// The digits at the start of the text, and the rest.
fn digits(text: &str) -> (&str, &str) {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    text.split_at(end)
}

/// A list of ids (digits or `_`, separated by commas) at the start of the
/// text, and the rest; `None` without one id.
fn ids(text: &str) -> Option<(Vec<&str>, &str)> {
    fn id(text: &str) -> Option<(&str, &str)> {
        match digits(text) {
            ("", rest) => rest.strip_prefix('_').map(|rest| ("_", rest)),
            found => Some(found),
        }
    }
    let (first, mut rest) = id(text)?;
    let mut ids = vec![first];
    while let Some((next, after)) = rest.strip_prefix(',').and_then(id) {
        ids.push(next);
        rest = after;
    }
    Some((ids, rest))
}

/// The values without the repeated ones, in their order.
fn unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

impl Filters {
    /// The filters of the value of an `f` URL parameter.
    pub fn decode(value: &str) -> Self {
        let mut f = Self::default();
        let mut rest = value;
        while let Some(sigil) = rest.chars().next() {
            let value = &rest[sigil.len_utf8()..];
            rest = match sigil {
                'd' | 'v' => {
                    let (min, after) = digits(value);
                    let Some(after) = after.strip_prefix('-') else {
                        break;
                    };
                    let (max, after) = digits(after);
                    let range = (min.to_owned(), max.to_owned());
                    if sigil == 'd' {
                        f.duration = range;
                    } else {
                        f.views = range;
                    }
                    after
                }
                'g' | 'c' => {
                    let Some((ids, after)) = ids(value) else {
                        break;
                    };
                    let ids = ids.into_iter().map(str::to_owned);
                    if sigil == 'g' {
                        f.categories =
                            unique(ids.map(|id| if id == "_" { String::new() } else { id }));
                    } else {
                        f.clippers = unique(ids.filter(|id| id != "_"));
                    }
                    after
                }
                'a' | 'b' => {
                    let len = match digits(value).0.len() {
                        12.. => 12,
                        8.. => 8,
                        _ => break,
                    };
                    let (date, after) = value.split_at(len);
                    let date = Some(date.to_owned());
                    if sigil == 'a' {
                        f.from = date;
                    } else {
                        f.to = date;
                    }
                    after
                }
                's' => {
                    let Some(key) = value.chars().next().filter(char::is_ascii_alphabetic) else {
                        break;
                    };
                    let lower = key.to_ascii_lowercase();
                    if "tdvgca".contains(lower) {
                        f.sort = Some((lower, key != lower));
                    }
                    &value[1..]
                }
                'p' => {
                    let (page, after) = digits(value);
                    if page.is_empty() {
                        break;
                    }
                    f.page = page.parse().unwrap_or(u64::MAX).max(1);
                    after
                }
                '~' => {
                    f.title = value.to_owned();
                    break;
                }
                _ => break,
            };
        }
        f
    }

    /// The ids of the categories of which the preview shows the names.
    pub fn named_categories(&self) -> Vec<&str> {
        self.categories
            .iter()
            .take(LIST_MAX)
            .map(String::as_str)
            .filter(|id| !id.is_empty())
            .collect()
    }

    /// The ids of the clippers of which the preview shows the names.
    pub fn named_clippers(&self) -> Vec<&str> {
        self.clippers
            .iter()
            .take(LIST_MAX)
            .map(String::as_str)
            .collect()
    }

    /// The parts of the description of the filters other than the title
    /// search, in the order of the filter form; empty without filters.
    pub fn summary(&self, names: &Names) -> Vec<String> {
        let mut parts = Vec::new();
        if !self.categories.is_empty() {
            let name = |id: &str| match id {
                "" => Some(NO_CATEGORY.to_owned()),
                id => names.categories.get(id).cloned(),
            };
            parts.push(format!(
                "In: {}",
                list(&self.categories, name, "category", "categories")
            ));
        }
        if !self.clippers.is_empty() {
            let name = |id: &str| names.clippers.get(id).cloned();
            parts.push(format!(
                "By: {}",
                list(&self.clippers, name, "clipper", "clippers")
            ));
        }
        match (&self.from, &self.to) {
            (Some(from), Some(to)) => {
                parts.push(format!("Clipped {} – {}", date(from), date(to)));
            }
            (Some(from), None) => parts.push(format!("Clipped since {}", date(from))),
            (None, Some(to)) => parts.push(format!("Clipped until {}", date(to))),
            (None, None) => {}
        }
        if let Some(range) = range(
            &self.duration,
            |n| format!("{n} s long"),
            |a, b| format!("{a}–{b} s long"),
        ) {
            parts.push(range);
        }
        if let Some(range) = range(
            &self.views,
            |n| format!("{n} views"),
            |a, b| format!("{a}–{b} views"),
        ) {
            parts.push(range);
        }
        if let Some((key, desc)) = self.sort {
            parts.push(sort_label(key, desc).to_owned());
        }
        if self.page > 1 {
            parts.push(format!("Page {}", self.page));
        }
        parts
    }
}

/// The names of the ids in the filters, from Twitch.
#[derive(Debug, Default)]
pub struct Names {
    /// The names of the games by id.
    pub categories: HashMap<String, String>,
    /// The display names of the clippers by id.
    pub clippers: HashMap<String, String>,
}

/// The names of the first ids, and the number of the others (also of the
/// first ones without a name): `A, B and 2 more`. Without names, only the
/// number: `3 categories`.
fn list(ids: &[String], name: impl Fn(&str) -> Option<String>, one: &str, many: &str) -> String {
    let names: Vec<_> = ids
        .iter()
        .take(LIST_MAX)
        .filter_map(|id| name(id))
        .collect();
    let others = ids.len() - names.len();
    match (names.is_empty(), others) {
        (true, 1) => format!("1 {one}"),
        (true, n) => format!("{n} {many}"),
        (false, 0) => names.join(", "),
        (false, n) => format!("{} and {n} more", names.join(", ")),
    }
}

/// A date of the parameter as the preview shows it: `2024-05-06`, with
/// ` 13:45` when it has a time other than midnight.
fn date(compact: &str) -> String {
    let day = format!("{}-{}-{}", &compact[..4], &compact[4..6], &compact[6..8]);
    match &compact[8..] {
        "" | "0000" => day,
        time => format!("{day} {}:{}", &time[..2], &time[2..]),
    }
}

/// A number of digits with thousands separators, without the zeros at
/// its start: `001234567` → `1,234,567`.
fn number(digits: &str) -> String {
    let digits = digits.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The text of a range of the filters: `one` of a bound for one side
/// (`At least …`, `At most …`), `both` of the two bounds.
fn range(
    (min, max): &(String, String),
    one: impl Fn(String) -> String,
    both: impl Fn(String, String) -> String,
) -> Option<String> {
    match (min.is_empty(), max.is_empty()) {
        (false, false) => Some(both(number(min), number(max))),
        (false, true) => Some(format!("At least {}", one(number(min)))),
        (true, false) => Some(format!("At most {}", one(number(max)))),
        (true, true) => None,
    }
}

/// The name of a sort (see `SORT_KEYS` in `lib.js`).
fn sort_label(key: char, desc: bool) -> &'static str {
    match (key, desc) {
        ('t', false) => "Title A–Z",
        ('t', true) => "Title Z–A",
        ('d', false) => "Shortest first",
        ('d', true) => "Longest first",
        ('v', false) => "Least viewed first",
        ('v', true) => "Most viewed first",
        ('g', false) => "Category A–Z",
        ('g', true) => "Category Z–A",
        ('c', false) => "Clipper A–Z",
        ('c', true) => "Clipper Z–A",
        ('a', false) => "Oldest first",
        _ => "Newest first",
    }
}

/// The text with at most `max` characters, with `…` at the end when it
/// was longer.
fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// The URL of a path of the site, with the `f` parameter when it is not
/// empty.
pub fn absolute(base: &Url, path: &str, f: Option<&str>) -> Option<String> {
    let mut url = base.join(path).ok()?;
    if let Some(f) = f.filter(|f| !f.is_empty()) {
        url.query_pairs_mut().append_pair("f", f);
    }
    Some(url.into())
}

/// The picture of a link preview.
#[derive(Debug, PartialEq)]
pub struct Image {
    pub url: String,
    /// The alternative text.
    pub alt: String,
    /// Whether the preview shows it large, above or below the text (a clip),
    /// or small, next to the text (a profile picture).
    pub large: bool,
}

/// The link preview of a page.
#[derive(Debug, PartialEq)]
pub struct Preview {
    pub title: String,
    pub description: String,
    /// The URL of the page, when the server knows its public URL.
    pub url: Option<String>,
    pub image: Option<Image>,
}

/// The description of the site, and of the home page.
const SITE_DESCRIPTION: &str = "Search all the Twitch clips of a streamer by title, and sort and \
     filter them by views, date, duration, category and clipper.";

impl Preview {
    /// The preview of the home page.
    pub fn home(base: Option<&Url>) -> Self {
        Self {
            title: format!("{SITE_NAME} – search Twitch clips by title"),
            description: SITE_DESCRIPTION.to_owned(),
            url: base.and_then(|base| absolute(base, "/", None)),
            image: None,
        }
    }

    /// The preview of the page of a streamer with the filters of `f`.
    /// The picture is the one of `clip` (the most viewed clip of the
    /// search), else the profile picture. `user` gives the display name and
    /// the profile picture; without it, the preview has the login.
    pub fn streamer(
        login: &str,
        f: Option<&str>,
        user: Option<&User>,
        clip: Option<&TopClip>,
        names: &Names,
        base: Option<&Url>,
    ) -> Self {
        let filters = Filters::decode(f.unwrap_or_default());
        let name = user.map_or(login, |u| u.display_name.as_str());
        let search = filters.title.trim();
        let title = if search.is_empty() {
            format!("Twitch clips of {name}")
        } else {
            format!("Twitch clips of {name}: “{}”", truncate(search, SEARCH_MAX))
        };
        let summary = filters.summary(names);
        let description = if summary.is_empty() {
            format!(
                "Search all the Twitch clips of {name} by title, and sort and filter them by \
                 views, date, duration, category and clipper."
            )
        } else {
            summary.join(" · ")
        };
        let clip = clip.map(|c| Image {
            url: c.thumbnail.clone(),
            alt: format!("The clip “{}”", c.title),
            large: true,
        });
        let image = clip.or_else(|| {
            let user = user.filter(|u| !u.profile_image_url.is_empty())?;
            Some(Image {
                url: user.profile_image_url.clone(),
                alt: format!("The profile picture of {name}"),
                large: false,
            })
        });
        Self {
            title,
            description,
            url: base.and_then(|base| absolute(base, &format!("/{login}"), f)),
            image,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(value: &str) -> Filters {
        Filters::decode(value)
    }

    #[test]
    fn decodes_each_filter() {
        let f =
            decode("d10-30v1000-g509658,_,509658c12,_,34a20240501b202405061345sVp3~funny -fail");
        assert_eq!(
            f,
            Filters {
                title: "funny -fail".into(),
                categories: vec!["509658".into(), "".into()],
                clippers: vec!["12".into(), "34".into()],
                from: Some("20240501".into()),
                to: Some("202405061345".into()),
                duration: ("10".into(), "30".into()),
                views: ("1000".into(), "".into()),
                sort: Some(('v', true)),
                page: 3,
            }
        );
    }

    #[test]
    fn stops_at_the_first_bad_part() {
        assert_eq!(decode("sVx~funny").sort, Some(('v', true)));
        assert_eq!(decode("sVx~funny").title, "");
        assert_eq!(decode("d10sv"), Filters::default());
        assert_eq!(decode("g1,sv").categories, ["1"]);
        assert_eq!(decode("g1,sv").sort, None);
        assert_eq!(decode("a2024050sv"), Filters::default());
        // 10 digits: the date has 8, and the other 2 are a bad part
        let f = decode("a2024050112sv");
        assert_eq!(f.from.as_deref(), Some("20240501"));
        assert_eq!(f.sort, None);
    }

    #[test]
    fn ignores_an_unknown_sort_and_a_page_below_one() {
        let f = decode("sxp0~a");
        assert_eq!(f.sort, None);
        assert_eq!(f.page, 1);
        assert_eq!(f.title, "a");
    }

    #[test]
    fn a_later_filter_replaces_an_earlier_one() {
        let f = decode("g1g2sVst");
        assert_eq!(f.categories, ["2"]);
        assert_eq!(f.sort, Some(('t', false)));
    }

    fn names() -> Names {
        Names {
            categories: [("509658", "Just Chatting"), ("21779", "League of Legends")]
                .map(|(id, name)| (id.to_owned(), name.to_owned()))
                .into(),
            clippers: [("12", "Alice"), ("34", "bob")]
                .map(|(id, name)| (id.to_owned(), name.to_owned()))
                .into(),
        }
    }

    fn summary(f: &str) -> String {
        decode(f).summary(&names()).join(" · ")
    }

    #[test]
    fn describes_the_filters() {
        assert_eq!(summary(""), "");
        assert_eq!(
            summary("d10-30v1000-g509658,_c12a20240501b202405061345sVp3~funny"),
            "In: Just Chatting, (no category) · By: Alice · Clipped 2024-05-01 – 2024-05-06 13:45 \
             · 10–30 s long · At least 1,000 views · Most viewed first · Page 3"
        );
        assert_eq!(summary("d-30"), "At most 30 s long");
        assert_eq!(summary("v001234567-"), "At least 1,234,567 views");
        assert_eq!(summary("a202405010000"), "Clipped since 2024-05-01");
        assert_eq!(summary("b20240501"), "Clipped until 2024-05-01");
        assert_eq!(summary("sa"), "Oldest first");
    }

    #[test]
    fn counts_the_ids_without_a_name() {
        assert_eq!(summary("c12,34,56,78"), "By: Alice, bob and 2 more");
        assert_eq!(summary("c56"), "By: 1 clipper");
        assert_eq!(summary("g1,2"), "In: 2 categories");
        assert_eq!(summary("g1,509658"), "In: Just Chatting and 1 more");
    }

    #[test]
    fn names_only_the_first_ids() {
        let f = decode("g_,1,2,3,4c1,2,3,4");
        assert_eq!(f.named_categories(), ["1", "2"]);
        assert_eq!(f.named_clippers(), ["1", "2", "3"]);
    }

    fn user() -> User {
        User {
            id: "1".into(),
            login: "xqc".into(),
            display_name: "xQc".into(),
            created_at: Default::default(),
            profile_image_url: "https://example.com/xqc.png".into(),
        }
    }

    #[test]
    fn the_streamer_preview_has_the_search_in_its_title() {
        let base = Url::parse("https://clips.example.com").unwrap();
        let preview = Preview::streamer(
            "xqc",
            Some("sV~funny moment"),
            Some(&user()),
            None,
            &names(),
            Some(&base),
        );
        assert_eq!(preview.title, "Twitch clips of xQc: “funny moment”");
        assert_eq!(preview.description, "Most viewed first");
        assert_eq!(
            preview.url.as_deref(),
            Some("https://clips.example.com/xqc?f=sV%7Efunny+moment")
        );
        assert_eq!(preview.image.unwrap().url, "https://example.com/xqc.png");
    }

    #[test]
    fn the_clip_of_the_search_replaces_the_profile_picture() {
        let clip = TopClip {
            title: "Funny".into(),
            thumbnail: "https://example.com/clip.jpg".into(),
        };
        let preview = Preview::streamer(
            "xqc",
            Some("~funny"),
            Some(&user()),
            Some(&clip),
            &names(),
            None,
        );
        let image = preview.image.unwrap();
        assert_eq!(image.url, "https://example.com/clip.jpg");
        assert!(image.large);
    }

    #[test]
    fn the_streamer_preview_without_twitch_has_the_login() {
        let preview = Preview::streamer("xqc", None, None, None, &Names::default(), None);
        assert_eq!(preview.title, "Twitch clips of xqc");
        assert!(preview.description.contains("of xqc by title"));
        assert_eq!(preview.url, None);
        assert_eq!(preview.image, None);
    }

    #[test]
    fn a_long_search_is_shortened() {
        let search = "word ".repeat(40);
        let preview = Preview::streamer(
            "x",
            Some(&format!("~{search}")),
            None,
            None,
            &Names::default(),
            None,
        );
        assert!(preview.title.ends_with("word…”"), "{}", preview.title);
        assert!(preview.title.chars().count() < SEARCH_MAX + 30);
    }
}
