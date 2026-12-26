//! The search for the clip of a link preview: the most viewed clip that
//! passes the filters of a link. The filters are the ones of `lib.js`
//! (`parseQuery`, `clipFilter`): a change there changes this too.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use chrono::NaiveDateTime;
use eyre::Result;
use sha2::{Digest as _, Sha256};
use tokio::sync::{OnceCell, Semaphore};
use unicode_normalization::{UnicodeNormalization as _, char::is_combining_mark};

use crate::{
    fetch::ClipSource,
    preview::Filters,
    routes::CLIPS_EPOCH,
    twitch::{Cache, Clip},
};

/// The most pages (of 100 clips) that a search examines. Twitch gives
/// about this many for one query.
const MAX_PAGES: usize = 10;

/// The most searches at the same time. Each one sends its requests one
/// after the other (about 0.3 s each), so together they use at most about
/// half of the rate limit of Twitch, which the clip streams share.
const MAX_SEARCHES: usize = 2;

/// The filters of a link that select clips (not the sort and the page).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Search {
    include: Vec<String>,
    exclude: Vec<String>,
    categories: Vec<String>,
    clippers: Vec<String>,
    /// The dates in Unix seconds. The time zone of the person who made the
    /// link is not known, thus they are in UTC.
    from: Option<i64>,
    to: Option<i64>,
    duration: (Option<f64>, Option<f64>),
    views: (Option<f64>, Option<f64>),
}

/// The clip of a link preview.
#[derive(Debug, Clone, PartialEq)]
pub struct TopClip {
    pub title: String,
    pub thumbnail: String,
}

impl Search {
    /// The search of the filters; `None` when they let all the clips pass.
    pub fn new(f: &Filters) -> Option<Self> {
        let (include, exclude) = parse_query(&f.title);
        let bounds =
            |(min, max): &(String, String)| (min.parse::<f64>().ok(), max.parse::<f64>().ok());
        let search = Self {
            include,
            exclude,
            categories: f.categories.clone(),
            clippers: f.clippers.clone(),
            from: f.from.as_deref().and_then(unix),
            to: f.to.as_deref().and_then(unix),
            duration: bounds(&f.duration),
            views: bounds(&f.views),
        };
        (search != Self::default()).then_some(search)
    }

    /// Whether the clip passes the filters other than the dates, which are
    /// in the query to Twitch.
    fn matches(&self, clip: &Clip) -> bool {
        fn within(value: f64, (min, max): (Option<f64>, Option<f64>)) -> bool {
            min.is_none_or(|min| value >= min) && max.is_none_or(|max| value <= max)
        }
        if !(self.categories.is_empty() || self.categories.contains(&clip.game))
            || !(self.clippers.is_empty() || self.clippers.contains(&clip.creator_id))
            || !within(clip.duration, self.duration)
            || !within(clip.views as f64, self.views)
        {
            return false;
        }
        let title = normalize(&clip.title);
        self.include.iter().all(|t| title.contains(t.as_str()))
            && !self.exclude.iter().any(|t| title.contains(t.as_str()))
    }

    /// The most viewed clip of the broadcaster that passes the filters.
    /// Twitch gives the clips of a query by views, so this is the first
    /// one that passes. `None` when none of the most viewed clips of the
    /// time range ([`MAX_PAGES`]) passes.
    pub async fn top_clip(
        &self,
        source: &impl ClipSource,
        broadcaster_id: &str,
        now: i64,
    ) -> Result<Option<TopClip>> {
        let start = self.from.unwrap_or(CLIPS_EPOCH).max(CLIPS_EPOCH);
        let end = self.to.unwrap_or(now).min(now);
        if start >= end {
            return Ok(None);
        }
        let mut cursor = None;
        for _ in 0..MAX_PAGES {
            let page = source
                .clips_page(broadcaster_id, start, end, cursor.as_deref())
                .await?;
            let found = page
                .clips
                .into_iter()
                .find(|c| !c.thumbnail.is_empty() && self.matches(c));
            if let Some(clip) = found {
                return Ok(Some(TopClip {
                    title: clip.title,
                    thumbnail: clip.thumbnail,
                }));
            }
            cursor = page.cursor;
            if cursor.is_none() {
                break;
            }
        }
        Ok(None)
    }
}

/// The clips of the link previews, from a cache or from a search.
pub struct TopClips {
    /// The results (`None`: no clip found), by the hash of the broadcaster
    /// and the search (a search can be long).
    cache: Mutex<Cache<Option<TopClip>>>,
    /// The searches that run now, by the same key. A result goes into the
    /// cache before its search goes away from here.
    running: Mutex<HashMap<String, Arc<OnceCell<Option<TopClip>>>>>,
    /// The permits of the searches (see [`MAX_SEARCHES`]).
    permits: Semaphore,
}

impl TopClips {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(Cache::new()),
            running: Mutex::default(),
            permits: Semaphore::new(MAX_SEARCHES),
        }
    }

    /// The result of [`Search::top_clip`], from the cache, from the same
    /// search when it runs now, or from a new search. There is no new
    /// search, and no clip, while [`MAX_SEARCHES`] others run or while the
    /// requests are paused for the rate limit. A failure goes into the log
    /// and not into the cache.
    pub async fn get(
        &self,
        source: &impl ClipSource,
        broadcaster_id: &str,
        search: &Search,
        now: i64,
    ) -> Option<TopClip> {
        let key = format!(
            "{:x}",
            Sha256::digest(format!("{broadcaster_id} {search:?}"))
        );
        let (cell, permit) = {
            let mut running = self.running.lock().expect("not poisoned");
            if let Some(clip) = self.cache.lock().expect("not poisoned").get(&key) {
                return clip;
            }
            if let Some(cell) = running.get(&key) {
                (cell.clone(), None)
            } else {
                if source.rate_limit_wait().is_some() {
                    return None;
                }
                let permit = self.permits.try_acquire().ok()?;
                let cell = Arc::new(OnceCell::new());
                running.insert(key.clone(), cell.clone());
                (cell, Some(permit))
            }
        };
        let clip = cell
            .get_or_init(|| async {
                match search.top_clip(source, broadcaster_id, now).await {
                    Ok(clip) => {
                        self.cache
                            .lock()
                            .expect("not poisoned")
                            .insert(key.clone(), clip.clone());
                        clip
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, broadcaster_id, "preview: the clip search failed");
                        None
                    }
                }
            })
            .await
            .clone();
        // the call that started the search also ends it
        if permit.is_some() {
            self.running.lock().expect("not poisoned").remove(&key);
        }
        clip
    }
}

impl Default for TopClips {
    fn default() -> Self {
        Self::new()
    }
}

/// The Unix time of a date of the `f` parameter (`YYYYMMDD` or
/// `YYYYMMDDhhmm`) in UTC; `None` when there is no such date.
fn unix(compact: &str) -> Option<i64> {
    let time = NaiveDateTime::parse_from_str(&format!("{compact:0<12}"), "%Y%m%d%H%M").ok()?;
    Some(time.and_utc().timestamp())
}

/// The text for the search, like `normalize` in `lib.js`.
fn normalize(text: &str) -> String {
    text.nfkd()
        .filter(|&c| !is_combining_mark(c))
        .collect::<String>()
        .to_lowercase()
}

/// The terms that a title must have and must not have, like `parseQuery`
/// in `lib.js`.
fn parse_query(text: &str) -> (Vec<String>, Vec<String>) {
    let text = normalize(text);
    let (mut include, mut exclude) = (Vec::new(), Vec::new());
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let (minus, value) = match rest.strip_prefix('-') {
            // a lone "-" is no term
            Some(value) if value.is_empty() || value.starts_with(char::is_whitespace) => {
                rest = value.trim_start();
                continue;
            }
            Some(value) => (true, value),
            None => (false, rest),
        };
        let (term, after) = if let Some(phrase) = value.strip_prefix('"') {
            phrase.split_once('"').unwrap_or((phrase, ""))
        } else {
            let end = value.find(char::is_whitespace).unwrap_or(value.len());
            let (word, after) = value.split_at(end);
            // a clipper or a category that the user did not complete
            let token = word.starts_with("by:") || word.starts_with("in:");
            (if token { "" } else { word }, after)
        };
        let term = term.trim();
        if !term.is_empty() {
            if minus { &mut exclude } else { &mut include }.push(term.to_owned());
        }
        rest = after.trim_start();
    }
    (include, exclude)
}

#[cfg(test)]
mod tests {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    use super::*;
    use crate::fetch::Page;

    const NOW: i64 = 1_700_000_000;

    /// Pages of 100 clips, by views, without an end when `endless`.
    struct Fake {
        clips: Vec<Clip>,
        endless: bool,
        pages: AtomicUsize,
        /// Each page fails.
        broken: bool,
        /// The requests are paused for the rate limit.
        paused: bool,
    }

    impl Fake {
        fn new(mut clips: Vec<Clip>) -> Self {
            clips.sort_by_key(|c| std::cmp::Reverse(c.views));
            Self {
                clips,
                endless: false,
                pages: AtomicUsize::new(0),
                broken: false,
                paused: false,
            }
        }
    }

    impl ClipSource for Fake {
        async fn clips_page(
            &self,
            _: &str,
            start: i64,
            end: i64,
            cursor: Option<&str>,
        ) -> Result<Page> {
            self.pages.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(300)).await;
            if self.broken {
                eyre::bail!("broken");
            }
            let offset: usize = cursor.map_or(0, |c| c.parse().unwrap());
            let found: Vec<_> = self
                .clips
                .iter()
                .filter(|c| (start..=end).contains(&c.created))
                .collect();
            Ok(Page {
                clips: found
                    .iter()
                    .skip(offset)
                    .take(100)
                    .map(|&c| c.clone())
                    .collect(),
                cursor: (self.endless || offset + 100 < found.len())
                    .then(|| (offset + 100).to_string()),
            })
        }

        async fn game_names(&self, _: &[&str]) -> Result<HashMap<String, String>> {
            Ok(HashMap::new())
        }

        fn rate_limit_wait(&self) -> Option<Duration> {
            self.paused.then_some(Duration::from_secs(10))
        }
    }

    fn clip(title: &str, views: u64) -> Clip {
        Clip {
            id: title.into(),
            title: title.into(),
            views,
            created: NOW - 1000,
            duration: 30.0,
            game: "1".into(),
            creator_id: "2".into(),
            creator_name: "someone".into(),
            thumbnail: format!("https://example.com/{views}.jpg"),
            video: String::new(),
            vod_offset: None,
        }
    }

    fn search(f: &str) -> Option<Search> {
        Search::new(&Filters::decode(f))
    }

    async fn top(fake: &Fake, f: &str) -> Option<String> {
        let search = search(f).expect("a search");
        let top = search.top_clip(fake, "1", NOW).await.unwrap();
        top.map(|c| c.title)
    }

    #[test]
    fn the_sort_and_the_page_are_not_a_search() {
        for f in ["", "sV", "sVp3", "~  ", "~by:some", "~-", "d-", "a20249999"] {
            assert_eq!(search(f), None, "{f}");
        }
        for f in ["~a", "~-a", "g_", "c1", "d10-", "v-5", "a20240501"] {
            assert!(search(f).is_some(), "{f}");
        }
    }

    #[test]
    fn parses_the_query_like_the_client() {
        let (include, exclude) = parse_query(
            "Pokémon \"Big  Win\" -fail -\"no no\" - by:x -in:y a\"b --c \"\" \"open end",
        );
        assert_eq!(include, ["pokemon", "big  win", "a\"b", "open end"]);
        assert_eq!(exclude, ["fail", "no no", "-c"]);
    }

    #[tokio::test(start_paused = true)]
    async fn finds_the_most_viewed_clip_that_passes() {
        let mut other = clip("funny other", 40);
        other.game = String::new();
        other.creator_id = "3".into();
        other.duration = 10.0;
        other.created = 1_600_000_000; // 2020-09-13T12:26:40Z
        let mut hidden = clip("funny hidden", 1000);
        hidden.thumbnail = String::new();
        let fake = Fake::new(vec![
            clip("funny small", 10),
            clip("boring", 100),
            clip("FÚNNY big", 50),
            other,
            hidden,
        ]);
        for (f, expected) in [
            ("~funny", "FÚNNY big"),
            ("sap2~funny", "FÚNNY big"),
            ("~funny -big", "funny other"),
            ("g_", "funny other"),
            ("c3", "funny other"),
            ("d-10", "funny other"),
            ("v-10", "funny small"),
            ("b20200914", "funny other"),
            ("a202009131226b202009131227", "funny other"),
            ("a20200914", "boring"),
        ] {
            assert_eq!(top(&fake, f).await.as_deref(), Some(expected), "{f}");
        }
        assert_eq!(top(&fake, "~nothing").await, None);
        assert_eq!(top(&fake, "a20240101b20230101").await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn examines_the_next_pages_up_to_the_limit() {
        let mut clips: Vec<_> = (0..250).map(|i| clip("boring", 1000 + i)).collect();
        clips.push(clip("funny", 1));
        let mut fake = Fake::new(clips);
        assert_eq!(top(&fake, "~funny").await.as_deref(), Some("funny"));
        assert_eq!(fake.pages.load(Ordering::Relaxed), 3);

        fake.endless = true;
        fake.pages = AtomicUsize::new(0);
        assert_eq!(top(&fake, "~nothing").await, None);
        assert_eq!(fake.pages.load(Ordering::Relaxed), MAX_PAGES);
    }

    async fn get(clips: &TopClips, fake: &Fake, f: &str) -> Option<String> {
        let search = search(f).expect("a search");
        clips.get(fake, "1", &search, NOW).await.map(|c| c.title)
    }

    #[tokio::test(start_paused = true)]
    async fn the_same_search_runs_once() {
        let fake = Fake::new(vec![clip("funny", 1)]);
        let clips = TopClips::new();
        let found = tokio::join!(
            get(&clips, &fake, "~funny"),
            get(&clips, &fake, "~funny"),
            get(&clips, &fake, "sV~funny"),
            get(&clips, &fake, "~funny"),
        );
        let funny = || Some("funny".to_owned());
        assert_eq!(found, (funny(), funny(), funny(), funny()));
        // later, from the cache
        assert_eq!(get(&clips, &fake, "~funny").await, funny());
        assert_eq!(fake.pages.load(Ordering::Relaxed), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn no_more_searches_than_the_limit_run() {
        let fake = Fake::new(vec![clip("a b c", 1)]);
        let clips = TopClips::new();
        let (a, b, c) = tokio::join!(
            get(&clips, &fake, "~a"),
            get(&clips, &fake, "~b"),
            get(&clips, &fake, "~c"),
        );
        assert!(a.is_some() && b.is_some());
        assert_eq!(c, None);
        assert_eq!(fake.pages.load(Ordering::Relaxed), MAX_SEARCHES);
        // the skipped search is not in the cache, and it runs now
        assert!(get(&clips, &fake, "~c").await.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn no_search_starts_in_a_pause_of_the_rate_limit() {
        let mut fake = Fake::new(vec![clip("a b", 1)]);
        let clips = TopClips::new();
        assert!(get(&clips, &fake, "~a").await.is_some());
        fake.paused = true;
        assert_eq!(get(&clips, &fake, "~b").await, None);
        assert_eq!(fake.pages.load(Ordering::Relaxed), 1);
        // the cache does not need Twitch
        assert!(get(&clips, &fake, "~a").await.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_search_runs_again_later() {
        let mut fake = Fake::new(vec![clip("a", 1)]);
        fake.broken = true;
        let clips = TopClips::new();
        for _ in 0..=MAX_SEARCHES {
            assert_eq!(get(&clips, &fake, "~a").await, None);
        }
        fake.broken = false;
        assert!(get(&clips, &fake, "~a").await.is_some());
    }
}
