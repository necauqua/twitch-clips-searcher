//! The fetch of the clips of a streamer, as a stream of [`Event`]s.
//!
//! Twitch gives at most about 1000 clips for one query (`started_at` to
//! `ended_at`), sorted by views. To get all the clips of a time range, the
//! fetch walks back in time from the end of the range, one window at a
//! time, with up to [`PARALLEL`] windows at the same time. When a window
//! gives that many clips, it is possibly incomplete: the fetch splits it
//! into much smaller windows. The size of the next window follows the
//! number of clips of the last one, so that most windows have a few
//! hundred clips.
//!
//! After all the clips of a window, the fetch sends [`Event::Covered`]: the
//! client then has all the clips of that window, and it can delete the
//! clips of the window that it has from an earlier fetch and that did not
//! come again (Twitch deleted them). The windows can end in any order.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    pin::pin,
    time::Duration,
};

use eyre::Result;
use futures_util::{StreamExt as _, stream::FuturesUnordered};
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

/// A full window becomes this many smaller windows. Each full window costs
/// 9 pages of clips, so a large step is better than halving: a window that
/// is too small costs only one query, and the next one is larger again.
pub const SPLIT: i64 = 8;

/// The largest window.
pub const MAX_WINDOW: i64 = 366 * 24 * 3600;

/// The first window: small, so that the first clips come fast.
pub const FIRST_WINDOW: i64 = 24 * 3600;

/// The number of clips that the fetch aims at for each window.
pub const TARGET: i64 = 400;

/// The most windows that the fetch queries at the same time. Twitch allows
/// 800 requests a minute for the app token of the server (for all its
/// clients).
pub const PARALLEL: usize = 4;

/// How often the fetch looks for a pause of the rate limit while it waits
/// for a page (see [`Event::Waiting`]).
pub const WAIT_POLL: Duration = Duration::from_secs(1);

/// One page of clips of a query.
pub struct Page {
    pub clips: Vec<Clip>,
    /// The cursor of the next page, `None` at the last page.
    pub cursor: Option<String>,
}

/// Where the clips come from: Twitch, or a fake in the tests.
pub trait ClipSource: Sync {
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

    /// The time until the requests start again, while they are paused for
    /// the rate limit.
    fn rate_limit_wait(&self) -> Option<Duration> {
        None
    }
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
    /// The requests wait this many seconds for the rate limit of Twitch;
    /// 0 when they do not wait any more.
    Waiting(u64),
    /// The end of the stream. `limited` is true when the fetch stopped at
    /// the limit before the start of the ranges.
    Done { count: usize, limited: bool },
    /// The fetch failed, the stream ends. Only an HTTP status (404: no
    /// such streamer, 502: Twitch failed): the cause goes into the log,
    /// not to the client.
    Error(u16),
}

/// The receiver of the events closed (the client went away).
#[derive(Debug)]
pub struct Closed;

/// Sends the clips of the broadcaster in the `ranges` (Unix seconds,
/// `[start, end]`), the most recent range first, until `limit` clips. At
/// the limit, the windows that did not end are not covered, and the fetch
/// can have sent a few hundred clips more.
pub async fn fetch(
    source: &impl ClipSource,
    broadcaster_id: &str,
    mut ranges: Vec<(i64, i64)>,
    limit: usize,
    events: &mpsc::Sender<Event>,
) -> Result<(), Closed> {
    ranges.sort_by_key(|&(_, end)| Reverse(end));
    let mut fetch = Fetch {
        source,
        broadcaster_id,
        events,
        seen: HashSet::new(),
        named_games: HashSet::new(),
        count: 0,
    };
    let done = match fetch.ranges(ranges, limit).await {
        Ok(limited) => Event::Done {
            count: fetch.count,
            limited,
        },
        Err(Stop::Closed) => return Err(Closed),
        Err(Stop::Failed(e)) => {
            tracing::warn!(error = %e, broadcaster_id, "fetch failed");
            Event::Error(502)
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

/// Awaits `future`, and meanwhile tells the client when the requests wait
/// for the rate limit: [`Event::Waiting`] when a pause starts, and
/// `Waiting(0)` when it ends (at the latest when `future` ends).
pub async fn report_waits<T>(
    source: &impl ClipSource,
    events: &mpsc::Sender<Event>,
    future: impl Future<Output = T>,
) -> Result<T, Closed> {
    let mut future = pin!(future);
    let mut waiting = false;
    let out = loop {
        tokio::select! {
            out = &mut future => break out,
            () = tokio::time::sleep(WAIT_POLL) => {
                let event = match source.rate_limit_wait() {
                    Some(wait) if !waiting => Event::Waiting(wait.as_secs_f64().ceil() as u64),
                    None if waiting => Event::Waiting(0),
                    _ => continue,
                };
                waiting = !waiting;
                events.send(event).await.map_err(|_| Closed)?;
            }
        }
    };
    if waiting {
        events.send(Event::Waiting(0)).await.map_err(|_| Closed)?;
    }
    Ok(out)
}

/// The windows of the ranges that the fetch did not start, from the most
/// recent: it cuts the next window from the end of the current range.
#[derive(Clone)]
struct Cursor {
    /// The ranges, the most recent first.
    ranges: Vec<(i64, i64)>,
    index: usize,
    /// The end of the next window.
    end: i64,
}

impl Cursor {
    fn new(ranges: Vec<(i64, i64)>) -> Self {
        let end = ranges.first().map_or(0, |&(_, end)| end);
        Self {
            ranges,
            index: 0,
            end,
        }
    }

    /// The next window, of at most `size` seconds.
    fn next(&mut self, size: i64) -> Option<(i64, i64)> {
        while let Some(&(from, _)) = self.ranges.get(self.index) {
            if self.end > from {
                let start = (self.end - size).max(from);
                let window = (start, self.end);
                self.end = start;
                return Some(window);
            }
            self.index += 1;
            if let Some(&(_, end)) = self.ranges.get(self.index) {
                self.end = end;
            }
        }
        None
    }

    fn is_done(&self) -> bool {
        self.clone().next(MIN_WINDOW).is_none()
    }
}

/// A window that the fetch queries.
struct Window {
    start: i64,
    end: i64,
    /// The number of clips of its pages so far.
    found: usize,
}

impl Window {
    /// A window larger than the minimum is split when it is full.
    fn can_split(&self) -> bool {
        self.end - self.start > MIN_WINDOW
    }

    /// The smaller windows of a full window, the most recent first.
    fn split(&self) -> Vec<(i64, i64)> {
        let size = ((self.end - self.start) / SPLIT).max(MIN_WINDOW);
        let mut pieces = Vec::new();
        let mut end = self.end;
        while end > self.start {
            let start = (end - size).max(self.start);
            pieces.push((start, end));
            end = start;
        }
        pieces
    }
}

/// A page of a window (by its id).
async fn page(
    source: &impl ClipSource,
    broadcaster_id: &str,
    id: usize,
    (start, end): (i64, i64),
    cursor: Option<String>,
) -> (usize, Result<Page>) {
    let page = source
        .clips_page(broadcaster_id, start, end, cursor.as_deref())
        .await;
    (id, page)
}

impl<S: ClipSource> Fetch<'_, S> {
    async fn send(&self, event: Event) -> Result<(), Stop> {
        self.events.send(event).await.map_err(|_| Stop::Closed)
    }

    /// Fetches the ranges (the most recent first); true when it stopped at
    /// the limit.
    async fn ranges(&mut self, ranges: Vec<(i64, i64)>, limit: usize) -> Result<bool, Stop> {
        let (source, broadcaster_id) = (self.source, self.broadcaster_id);
        let mut cursor = Cursor::new(ranges);
        // the smaller windows of the full windows, the most recent first;
        // they come before the windows of the cursor, which are older
        let mut splits: VecDeque<(i64, i64)> = VecDeque::new();
        let mut windows: HashMap<usize, Window> = HashMap::new();
        let mut next_id = 0;
        let mut pages = FuturesUnordered::new();
        let mut size = FIRST_WINDOW;
        // one window until the first one ends, so that the size of the
        // windows fits the rate of the clips before more start
        let mut parallel = 1;
        loop {
            if self.count >= limit {
                return Ok(!windows.is_empty() || !splits.is_empty() || !cursor.is_done());
            }
            while windows.len() < parallel {
                let Some((start, end)) = splits.pop_front().or_else(|| cursor.next(size)) else {
                    break;
                };
                windows.insert(
                    next_id,
                    Window {
                        start,
                        end,
                        found: 0,
                    },
                );
                pages.push(page(source, broadcaster_id, next_id, (start, end), None));
                next_id += 1;
            }
            let next = report_waits(source, self.events, pages.next())
                .await
                .map_err(|_| Stop::Closed)?;
            let Some((id, result)) = next else {
                return Ok(false);
            };
            let page_ = result?;
            let window = windows.get_mut(&id).expect("each page has its window");
            window.found += page_.clips.len();
            self.send_clips(page_.clips).await?;

            let window = &windows[&id];
            let (start, end, found) = (window.start, window.end, window.found);
            if found >= SATURATED && window.can_split() {
                let pieces = window.split();
                size = size.min(pieces[0].1 - pieces[0].0);
                for piece in pieces.into_iter().rev() {
                    splits.push_front(piece);
                }
                windows.remove(&id);
                continue;
            }
            if found >= SATURATED && page_.cursor.is_none() {
                tracing::warn!(
                    broadcaster_id,
                    start,
                    end,
                    "a window of the minimum size is full, some clips can be missing"
                );
            }
            match page_.cursor {
                Some(next) => {
                    pages.push(page(source, broadcaster_id, id, (start, end), Some(next)))
                }
                None => {
                    windows.remove(&id);
                    self.send(Event::Covered([start, end])).await?;
                    size = next_size(end - start, found);
                    parallel = PARALLEL;
                }
            }
        }
    }

    /// Sends the clips that the stream did not send before, after the
    /// names of their games.
    async fn send_clips(&mut self, clips: Vec<Clip>) -> Result<(), Stop> {
        let new: Vec<Clip> = clips
            .into_iter()
            .filter(|c| self.seen.insert(c.id.clone()))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        self.name_games(&new).await?;
        self.count += new.len();
        self.send(Event::Clips(new)).await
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
        /// The queries that run now, and the most at the same time.
        in_flight: Mutex<(usize, usize)>,
        /// The first query waits this long, like a pause of the rate limit.
        first_wait: Duration,
        paused_until: Mutex<Option<tokio::time::Instant>>,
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
            let first = {
                let mut queries = self.queries.lock().unwrap();
                *queries += 1;
                *queries == 1
            };
            if first && !self.first_wait.is_zero() {
                let until = tokio::time::Instant::now() + self.first_wait;
                *self.paused_until.lock().unwrap() = Some(until);
                tokio::time::sleep_until(until).await;
                *self.paused_until.lock().unwrap() = None;
            }
            {
                let mut in_flight = self.in_flight.lock().unwrap();
                in_flight.0 += 1;
                in_flight.1 = in_flight.1.max(in_flight.0);
            }
            tokio::task::yield_now().await;
            self.in_flight.lock().unwrap().0 -= 1;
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

        fn rate_limit_wait(&self) -> Option<Duration> {
            let until = (*self.paused_until.lock().unwrap())?;
            Some(until.saturating_duration_since(tokio::time::Instant::now()))
                .filter(|wait| !wait.is_zero())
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
            in_flight: Mutex::new((0, 0)),
            first_wait: Duration::ZERO,
            paused_until: Mutex::new(None),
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

    /// The covered windows, merged where they touch.
    fn merged(events: &[Event]) -> Vec<[i64; 2]> {
        let mut windows = covered(events);
        windows.sort();
        let mut out: Vec<[i64; 2]> = Vec::new();
        for [start, end] in windows {
            match out.last_mut() {
                Some(last) if last[1] >= start => last[1] = last[1].max(end),
                _ => out.push([start, end]),
            }
        }
        out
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
        // the windows cover the range without holes
        assert_eq!(merged(&events), vec![[NOW - 500 * DAY, NOW]]);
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
    async fn stops_at_the_limit() {
        let fake = fake();
        let events = run(&fake, vec![(NOW - 500 * DAY, NOW)], 300).await;
        let Some(Event::Done { count, limited }) = events.last() else {
            panic!("no done: {events:?}");
        };
        assert!(*limited);
        // the windows that run at the limit can add some clips
        assert!(*count >= 300 && *count < 300 + PARALLEL * 1000, "{count}");
        assert_eq!(*count, sent_clips(&events).len());
        // the newest time first
        assert_eq!(covered(&events)[0][1], NOW);
        assert!(merged(&events)[0][0] > NOW - 500 * DAY);
    }

    #[tokio::test]
    async fn queries_windows_at_the_same_time() {
        let fake = fake();
        run(&fake, vec![(NOW - 500 * DAY, NOW)], usize::MAX).await;
        let (_, most) = *fake.in_flight.lock().unwrap();
        assert!(most > 1 && most <= PARALLEL, "{most}");
    }

    #[tokio::test]
    async fn fetches_the_ranges_newest_first() {
        let fake = fake();
        let ranges = vec![(NOW - 300 * DAY, NOW - 290 * DAY), (NOW - 10 * DAY, NOW)];
        let events = run(&fake, ranges, usize::MAX).await;
        assert_eq!(covered(&events)[0][1], NOW);
        assert_eq!(
            merged(&events),
            vec![[NOW - 300 * DAY, NOW - 290 * DAY], [NOW - 10 * DAY, NOW]]
        );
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

    #[tokio::test(start_paused = true)]
    async fn tells_when_it_waits_for_the_rate_limit() {
        let fake = Fake {
            first_wait: Duration::from_secs(10),
            ..fake()
        };
        let events = run(&fake, vec![(NOW - 20 * DAY, NOW)], usize::MAX).await;
        let waits: Vec<u64> = events
            .iter()
            .filter_map(|e| match e {
                Event::Waiting(s) => Some(*s),
                _ => None,
            })
            .collect();
        // once at the start of the pause, then its end
        assert_eq!(waits, vec![9, 0]);
        let first_clips = events
            .iter()
            .position(|e| matches!(e, Event::Clips(_)))
            .unwrap();
        let end_of_wait = events.iter().position(|e| *e == Event::Waiting(0)).unwrap();
        assert!(end_of_wait < first_clips);
    }

    #[tokio::test(start_paused = true)]
    async fn tells_the_waits_of_any_request() {
        // like the lookup of the streamer during a pause
        let fake = fake();
        let pause = Duration::from_secs(5);
        *fake.paused_until.lock().unwrap() = Some(tokio::time::Instant::now() + pause);
        let (tx, mut rx) = mpsc::channel(16);
        let out = report_waits(&fake, &tx, async {
            tokio::time::sleep(pause).await;
            *fake.paused_until.lock().unwrap() = None;
            "user"
        })
        .await
        .unwrap();
        assert_eq!(out, "user");
        drop(tx);
        let mut events = Vec::new();
        while let Some(e) = rx.recv().await {
            events.push(e);
        }
        assert_eq!(events, vec![Event::Waiting(4), Event::Waiting(0)]);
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
