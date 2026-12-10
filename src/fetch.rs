//! The fetch of the clips of a streamer, as a stream of [`Event`]s.
//!
//! Twitch gives at most about 1000 clips for one query (`started_at` to
//! `ended_at`), sorted by views. To get all the clips of a time range, the
//! fetch walks back in time from the end of the range, one window at a
//! time. When a window gives that many clips, it is possibly incomplete:
//! the fetch tries again with a much smaller window. The size of the next window
//! follows the number of clips of the last one, so that most windows have
//! a few hundred clips.
//!
//! After all the clips of a window, the fetch sends [`Event::Covered`]: the
//! client then has all the clips of that window, and it can delete the
//! clips of the window that it has from an earlier fetch and that did not
//! come again (Twitch deleted them).

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    future::Future,
};

use eyre::Result;
use serde::Serialize;
use tokio::sync::mpsc;

use crate::twitch::{Clip, User};

/// A window with this many clips is possibly incomplete, so the fetch
/// splits it. Twitch stops at about 1000 clips (sometimes a bit more or
/// less), so this is below that.
pub const SATURATED: usize = 900;

/// The smallest window. A window of this size is never split, also when it
/// is full.
pub const MIN_WINDOW: i64 = 60;

/// A full window becomes this many times smaller. Each full window costs 9
/// pages of clips, so a large step is better than halving: a window that is
/// too small costs only one query, and the next one is larger again.
pub const SPLIT: i64 = 8;

/// The largest window.
pub const MAX_WINDOW: i64 = 366 * 24 * 3600;

/// The first window: small, so that the first clips come fast.
pub const FIRST_WINDOW: i64 = 24 * 3600;

/// The number of clips that the fetch aims at for each window.
pub const TARGET: i64 = 400;

/// One page of clips of a query.
pub struct Page {
    pub clips: Vec<Clip>,
    /// The cursor of the next page, `None` at the last page.
    pub cursor: Option<String>,
}

/// Where the clips come from: Twitch, or a fake in the tests.
pub trait ClipSource {
    /// A page of the clips of the broadcaster that were made from `start`
    /// to `end` (Unix seconds).
    fn clips_page(
        &self,
        broadcaster_id: &str,
        start: i64,
        end: i64,
        cursor: Option<&str>,
    ) -> impl Future<Output = Result<Page>> + Send;

    /// The names of the games with these ids.
    fn game_names(
        &self,
        ids: &[&str],
    ) -> impl Future<Output = Result<HashMap<String, String>>> + Send;
}

/// An event of the stream, one JSON object on each line:
/// `{"<kind>": <value>}`.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// The streamer, always the first event.
    User(User),
    /// The names of the games of the next clips that this stream did not
    /// name before, by id.
    Games(HashMap<String, String>),
    /// Clips that this stream did not send before.
    Clips(Vec<Clip>),
    /// The stream sent all the clips from the first to the second time
    /// (Unix seconds).
    Covered([i64; 2]),
    /// The end of the stream. `limited` is true when the fetch stopped at
    /// the limit before the start of the ranges.
    Done { count: usize, limited: bool },
    /// The fetch failed, the stream ends.
    Error(String),
}

/// The receiver of the events closed (the client went away).
#[derive(Debug)]
pub struct Closed;

/// Sends the clips of the broadcaster in the `ranges` (Unix seconds,
/// `[start, end]`), the most recent range first, until `limit` clips.
/// The limit applies at the end of a window, so the fetch can send a few
/// hundred clips more.
pub async fn fetch(
    source: &impl ClipSource,
    broadcaster_id: &str,
    mut ranges: Vec<(i64, i64)>,
    limit: usize,
    events: &mpsc::Sender<Event>,
) -> Result<(), Closed> {
    let mut fetch = Fetch {
        source,
        broadcaster_id,
        events,
        seen: HashSet::new(),
        named_games: HashSet::new(),
        count: 0,
    };
    let done = match fetch.ranges(&mut ranges, limit).await {
        Ok(limited) => Event::Done {
            count: fetch.count,
            limited,
        },
        Err(Stop::Closed) => return Err(Closed),
        Err(Stop::Failed(e)) => {
            tracing::warn!(error = %e, broadcaster_id, "fetch failed");
            Event::Error(e.to_string())
        }
    };
    events.send(done).await.map_err(|_| Closed)
}

enum Stop {
    Closed,
    Failed(eyre::Report),
}

impl From<eyre::Report> for Stop {
    fn from(e: eyre::Report) -> Self {
        Self::Failed(e)
    }
}

struct Fetch<'a, S> {
    source: &'a S,
    broadcaster_id: &'a str,
    events: &'a mpsc::Sender<Event>,
    /// The ids of the clips that the stream sent.
    seen: HashSet<String>,
    /// The ids of the games that the stream named.
    named_games: HashSet<String>,
    /// The number of clips that the stream sent.
    count: usize,
}

impl<S: ClipSource> Fetch<'_, S> {
    async fn send(&self, event: Event) -> Result<(), Stop> {
        self.events.send(event).await.map_err(|_| Stop::Closed)
    }

    /// Fetches the ranges; true when it stopped at the limit.
    async fn ranges(&mut self, ranges: &mut [(i64, i64)], limit: usize) -> Result<bool, Stop> {
        ranges.sort_by_key(|&(_, end)| Reverse(end));
        let mut size = FIRST_WINDOW;
        for &(from, to) in &*ranges {
            let mut end = to;
            while end > from {
                if self.count >= limit {
                    return Ok(true);
                }
                let start = (end - size).max(from);
                let span = end - start;
                let Some(found) = self.window(start, end, span > MIN_WINDOW).await? else {
                    size = (span / SPLIT).max(MIN_WINDOW);
                    continue;
                };
                self.send(Event::Covered([start, end])).await?;
                end = start;
                size = next_size(span, found);
            }
        }
        Ok(false)
    }

    /// Sends the clips of one window, and gives their number. When `split`
    /// is true and the window is full, it stops early and gives `None`: the
    /// caller fetches smaller windows.
    async fn window(&mut self, start: i64, end: i64, split: bool) -> Result<Option<usize>, Stop> {
        let mut found = 0;
        let mut cursor = None;
        loop {
            let page = self
                .source
                .clips_page(self.broadcaster_id, start, end, cursor.as_deref())
                .await?;
            found += page.clips.len();
            let new: Vec<Clip> = page
                .clips
                .into_iter()
                .filter(|c| self.seen.insert(c.id.clone()))
                .collect();
            self.name_games(&new).await?;
            if !new.is_empty() {
                self.count += new.len();
                self.send(Event::Clips(new)).await?;
            }
            if found >= SATURATED {
                if split {
                    return Ok(None);
                }
                tracing::warn!(
                    broadcaster_id = self.broadcaster_id,
                    start,
                    end,
                    "a window of the minimum size is full, some clips can be missing"
                );
            }
            cursor = page.cursor;
            if cursor.is_none() {
                return Ok(Some(found));
            }
        }
    }

    /// Sends the names of the games of the clips that the stream did not
    /// name before.
    async fn name_games(&mut self, clips: &[Clip]) -> Result<(), Stop> {
        let ids: HashSet<&str> = clips
            .iter()
            .map(|c| c.game.as_str())
            .filter(|g| !g.is_empty() && !self.named_games.contains(*g))
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let ids: Vec<&str> = ids.into_iter().collect();
        let names = self.source.game_names(&ids).await?;
        self.named_games.extend(ids.iter().map(|&id| id.to_owned()));
        if !names.is_empty() {
            self.send(Event::Games(names)).await?;
        }
        Ok(())
    }
}

/// The size of the next window, after a window of `span` seconds with
/// `found` clips: about [`TARGET`] clips at the same rate, but at most 4
/// times smaller or larger.
fn next_size(span: i64, found: usize) -> i64 {
    let found = found as i64;
    let size = if found == 0 {
        span * 4
    } else {
        (span * TARGET / found).clamp(span / 4, span * 4)
    };
    size.clamp(MIN_WINDOW, MAX_WINDOW)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Like Twitch: pages of 100 clips sorted by views, at most `cap` clips
    /// for a query.
    struct Fake {
        /// (created, views)
        clips: Vec<(i64, u64)>,
        cap: usize,
        queries: Mutex<usize>,
    }

    fn clip(index: usize, created: i64, views: u64) -> Clip {
        Clip {
            id: format!("clip{index}"),
            title: format!("Clip {index}"),
            views,
            created,
            duration: 30.0,
            game: format!("{}", index % 3),
            creator_id: "1".into(),
            creator_name: "someone".into(),
            thumbnail: String::new(),
            video: String::new(),
            vod_offset: None,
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
            *self.queries.lock().unwrap() += 1;
            let mut found: Vec<(usize, &(i64, u64))> = self
                .clips
                .iter()
                .enumerate()
                .filter(|(_, (created, _))| (start..=end).contains(created))
                .collect();
            found.sort_by_key(|(_, (_, views))| Reverse(*views));
            found.truncate(self.cap);
            let offset: usize = cursor.map_or(0, |c| c.parse().unwrap());
            let page: Vec<Clip> = found
                .iter()
                .skip(offset)
                .take(100)
                .map(|&(i, &(created, views))| clip(i, created, views))
                .collect();
            let next = offset + page.len();
            Ok(Page {
                clips: page,
                cursor: (next < found.len()).then(|| next.to_string()),
            })
        }

        async fn game_names(&self, ids: &[&str]) -> Result<HashMap<String, String>> {
            Ok(ids
                .iter()
                .map(|&id| (id.to_owned(), format!("Game {id}")))
                .collect())
        }
    }

    const DAY: i64 = 24 * 3600;
    const NOW: i64 = 1_700_000_000;

    /// Clips over 400 days: a few each day, 5000 on one busy day, and
    /// 3000 in one minute of another day.
    fn fake() -> Fake {
        let mut clips = Vec::new();
        let mut views = 7u64;
        let mut next_views = || {
            views = views * 48271 % 2_147_483_647;
            views
        };
        for day in 0..400 {
            for i in 0..5 {
                clips.push((NOW - day * DAY - i * 3000, next_views()));
            }
        }
        for i in 0..5000 {
            clips.push((NOW - 100 * DAY + i * 17 % DAY, next_views()));
        }
        for i in 0..3000 {
            clips.push((NOW - 200 * DAY + i % 60, next_views()));
        }
        Fake {
            clips,
            cap: 1000,
            queries: Mutex::new(0),
        }
    }

    async fn run(fake: &Fake, ranges: Vec<(i64, i64)>, limit: usize) -> Vec<Event> {
        let (tx, mut rx) = mpsc::channel(1 << 20);
        fetch(fake, "1", ranges, limit, &tx).await.unwrap();
        drop(tx);
        let mut events = Vec::new();
        while let Some(e) = rx.recv().await {
            events.push(e);
        }
        events
    }

    fn sent_clips(events: &[Event]) -> Vec<&Clip> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Clips(c) => Some(c),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn covered(events: &[Event]) -> Vec<[i64; 2]> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Covered(c) => Some(*c),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn sends_each_clip_of_the_range_once() {
        let fake = fake();
        let events = run(&fake, vec![(NOW - 500 * DAY, NOW)], usize::MAX).await;

        let clips = sent_clips(&events);
        let ids: HashSet<&str> = clips.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids.len(), clips.len(), "a clip came twice");
        // the 3000 clips of one minute do not fit in the smallest window:
        // only some of them come, all the other clips come
        let busy_minute = NOW - 200 * DAY..NOW - 200 * DAY + 60;
        let (busy, other): (Vec<&&Clip>, Vec<&&Clip>) =
            clips.iter().partition(|c| busy_minute.contains(&c.created));
        let expected_other = fake
            .clips
            .iter()
            .filter(|(c, _)| !busy_minute.contains(c))
            .count();
        assert_eq!(other.len(), expected_other);
        assert!(busy.len() >= 1000, "{}", busy.len());

        assert_eq!(
            events.last(),
            Some(&Event::Done {
                count: clips.len(),
                limited: false
            })
        );
        // the windows go back in time without holes
        let windows = covered(&events);
        assert_eq!(windows.first().unwrap()[1], NOW);
        assert_eq!(windows.last().unwrap()[0], NOW - 500 * DAY);
        for pair in windows.windows(2) {
            assert_eq!(pair[0][0], pair[1][1]);
        }
        // the window sizes adapt: far fewer queries than one for each day
        assert!(*fake.queries.lock().unwrap() < 400, "{:?}", fake.queries);
    }

    #[tokio::test]
    async fn a_covered_window_comes_after_all_its_clips() {
        let fake = fake();
        let events = run(&fake, vec![(NOW - 500 * DAY, NOW)], usize::MAX).await;
        // the client deletes the clips of a covered window that did not
        // come, so all of them must have come before (but for the full
        // windows of the minimum size)
        let busy_minute = NOW - 200 * DAY..NOW - 200 * DAY + 60;
        let mut sent = HashSet::new();
        for event in &events {
            match event {
                Event::Clips(clips) => sent.extend(clips.iter().map(|c| c.id.clone())),
                Event::Covered([start, end]) => {
                    for (i, (created, _)) in fake.clips.iter().enumerate() {
                        if (start..=end).contains(&created) && !busy_minute.contains(created) {
                            assert!(sent.contains(&format!("clip{i}")), "clip{i} at {created}");
                        }
                    }
                }
                _ => {}
            }
        }
    }

    #[tokio::test]
    async fn stops_at_the_limit_after_a_window() {
        let fake = fake();
        let events = run(&fake, vec![(NOW - 500 * DAY, NOW)], 300).await;
        let Some(Event::Done { count, limited }) = events.last() else {
            panic!("no done: {events:?}");
        };
        assert!(*limited);
        assert!(*count >= 300 && *count < 300 + SATURATED, "{count}");
        assert_eq!(*count, sent_clips(&events).len());
        let windows = covered(&events);
        // the clips are the clips of the covered windows
        let oldest = windows.last().unwrap()[0];
        let expected = fake
            .clips
            .iter()
            .filter(|(c, _)| (oldest..=NOW).contains(c))
            .count();
        assert_eq!(*count, expected);
    }

    #[tokio::test]
    async fn fetches_the_ranges_newest_first() {
        let fake = fake();
        let ranges = vec![(NOW - 300 * DAY, NOW - 290 * DAY), (NOW - 10 * DAY, NOW)];
        let events = run(&fake, ranges, usize::MAX).await;
        let windows = covered(&events);
        assert_eq!(windows.first().unwrap()[1], NOW);
        assert_eq!(windows.last().unwrap()[0], NOW - 300 * DAY);
        let clips = sent_clips(&events);
        assert!(clips.iter().all(|c| {
            (NOW - 300 * DAY..=NOW - 290 * DAY).contains(&c.created)
                || (NOW - 10 * DAY..=NOW).contains(&c.created)
        }));
        assert_eq!(
            clips.len(),
            fake.clips
                .iter()
                .filter(|(c, _)| (NOW - 300 * DAY..=NOW - 290 * DAY).contains(c)
                    || (NOW - 10 * DAY..=NOW).contains(c))
                .count()
        );
    }

    #[tokio::test]
    async fn names_each_game_once_before_its_clips() {
        let fake = fake();
        let events = run(&fake, vec![(NOW - 20 * DAY, NOW)], usize::MAX).await;
        let mut named = HashSet::new();
        for event in &events {
            match event {
                Event::Games(games) => {
                    for id in games.keys() {
                        assert!(named.insert(id.clone()), "game {id} named twice");
                    }
                }
                Event::Clips(clips) => {
                    assert!(clips.iter().all(|c| named.contains(&c.game)));
                }
                _ => {}
            }
        }
        assert_eq!(named.len(), 3);
    }

    #[tokio::test]
    async fn stops_when_the_client_goes_away() {
        let fake = fake();
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let result = fetch(&fake, "1", vec![(NOW - 500 * DAY, NOW)], usize::MAX, &tx).await;
        assert!(result.is_err());
        assert_eq!(*fake.queries.lock().unwrap(), 1);
    }

    #[test]
    fn next_size_aims_at_the_target() {
        assert_eq!(next_size(DAY, TARGET as usize), DAY);
        assert_eq!(next_size(DAY, 0), 4 * DAY);
        assert_eq!(next_size(DAY, 100_000), DAY / 4);
        assert_eq!(next_size(MAX_WINDOW, 0), MAX_WINDOW);
        assert_eq!(next_size(MIN_WINDOW, 100_000), MIN_WINDOW);
    }
}
