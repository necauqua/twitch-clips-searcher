// The data of the client, in a worker, so that the page does not stop
// while the clips load, sort and filter: it keeps the clips of each
// streamer in IndexedDB, fetches the clips that the cache does not have
// from /api/clips (a stream of events, one JSON object on each line), and
// sends the page what it shows (see app.js).
//
// IndexedDB ("clipsearch"):
// - streamers: {id, login, display_name, created, coverage, fetched, count,
//   bytes}, where coverage is the sorted list of [start, end] (Unix seconds)
//   of which the cache has all the clips (see lib.addInterval), and count
//   and bytes are the number and the approximate size of its cached clips
//   (see lib.clipBytes; undefined when unknown, see recount).
// - clips: the clips of /api/clips, with their `broadcaster` id; index
//   "broadcaster_created" ([broadcaster, created, id]: the clips of a
//   streamer, by time; see streamerRange and loadStreamer).
// - games: the names of the games (categories), by id.
//
// The messages from the page:
// - {type: "view", seq, filters, pageSize}: the filters of the page. The
//   worker sends a view for the newest filters, and again when the clips
//   change.
// - {type: "call", id, method, args}: a function of `methods`; the worker
//   sends {type: "reply", id, result} or {type: "reply", id, error}.
//
// The messages to the page:
// - {type: "view", seq, partial, streamer, total, shown, page, last, clips,
//   names, time}: what the page shows for the filters of `seq` (see
//   sendView); `time` is the time of the sort and the filter in ms. A
//   partial view has only `clips`, before the end of the filter; a view
//   without a streamer has only `streamer: null`. No view goes before the
//   start has read the first clips of the streamer from the cache, or found
//   that the cache has none or cannot read it.
// - {type: "busy", busy, stoppable}, {type: "status", text},
//   {type: "error", message}: the state of a fetch or of a read.

// The server replaces "lib" with the path of lib.js (a worker does not
// use the import map of the page).
import * as lib from "lib";

/**
 * The most clips of the first fetch of a streamer, so that it is fast;
 * "Load all clips" gets the rest. The other fetches have no limit.
 */
const FIRST_LIMIT = 1_000;

/**
 * The shortest time between two views while clips come. A slow view (many
 * clips) makes the time longer, see scheduleRender.
 */
const RENDER_INTERVAL = 250;

/**
 * The first view for new filters sends the clips of its page before the
 * end of the filter when more clips than this are left to filter.
 */
const EARLY_REST = 20_000;

/**
 * The clips of the first read of the cache, small so that the newest
 * show soon, and of each read after it (see loadStreamer).
 */
const FIRST_BATCH = 1_000;
const LOAD_BATCH = 50_000;

/** The clips of one step of prepareKeys. */
const KEYS_STEP = 2_000;

const post = (message) => postMessage(message);

const state = {
  /** The record of the streamer of the page, when the cache has one. */
  streamer: null,
  /** The clips of the streamer (see lib.ClipList). */
  clips: new lib.ClipList(),
  /** The names of the clippers, by id (for the pills). */
  clipperNames: new Map(),
  /** The names of the games, by id. */
  games: new Map(),
  /** The newest view message of the page. */
  view: null,
  /**
   * Whether the start read the first clips of the streamer from the cache
   * (or found no streamer there); views wait until then.
   */
  ready: false,
  /**
   * The ids of the streamers that the cache dialog cleared, in order ("*":
   * all): a start that sees a new clear of its streamer does not use what
   * it read.
   */
  clears: [],
  /** The promise of the start; the fetches wait for it. */
  starting: null,
  /** The AbortController of the running fetch. */
  fetching: null,
  /**
   * The version of the clips and the game names, for the cache of the
   * suggestions: each change of them makes it larger.
   */
  version: 0,
};

// --- The clips

/** Adds clips to the clips of the streamer; a clip with the same id replaces the old one. */
function addClips(clips) {
  state.clips.add(clips);
  for (const clip of clips) state.clipperNames.set(clip.creator_id, clip.creator_name);
  for (const clip of clips) keysQueue.push(clip);
  state.version++;
  prepareKeys();
}

function deleteClipsFromState(ids) {
  state.clips.delete(ids);
  state.version++;
}

function resetClips() {
  state.clips = new lib.ClipList();
  state.clipperNames = new Map();
  keysQueue = [];
  state.version++;
}

/** The clips sorted by the sort of the filters (see lib.ClipList). */
function sortedClips(f) {
  const { sort, desc } = lib.effectiveSort(f);
  return state.clips.sorted(`${sort}${desc}`, lib.clipComparator(f, state.games));
}

/**
 * The last results of baseClips, newest first: one for the view and one
 * for the suggestions (their filters do not have the clippers or the
 * categories of the suggested kind).
 */
let baseResults = [];
const BASE_RESULTS = 2;

/**
 * The most clips in the title results of one base result (see
 * titleSource), other than the newest result, which stays.
 */
const TITLE_BUDGET = 1_000_000;
const TITLE_RESULTS = 16;

/**
 * The clips of the sort of the filters that pass the filters other than
 * the title search (lib.baseFilter), in that order: {clips, titles}. A
 * result stays until the clips, the sort or these filters change, so that
 * a change of the title search examines only these clips. `titles` are
 * the newest results of title searches in these clips (see titleSource).
 */
function baseClips(f) {
  const list = sortedClips(f);
  const key = lib.baseFilterKey(f);
  let result = baseResults.find((r) => r.list === list && r.key === key);
  if (!result) {
    const test = lib.baseFilter(f);
    result = { list, key, clips: test ? list.filter(test) : list, titles: [] };
  }
  baseResults = [result, ...baseResults.filter((r) => r !== result && r.list === list)];
  baseResults.length = Math.min(baseResults.length, BASE_RESULTS);
  return result;
}

/**
 * The clips to search for the terms `query` (lib.parseQuery) in a base
 * result: the smallest title result whose query `query` narrows
 * (lib.narrows), else all the clips of the base result. So typing a word
 * examines only the clips of the word before the last key.
 */
function titleSource(base, query) {
  let source = base.clips;
  for (const t of base.titles) {
    if (t.clips.length < source.length && lib.narrows(query, t.query)) source = t.clips;
  }
  return source;
}

/** Keeps the result of a title search in a base result (see titleSource). */
function keepTitle(base, query, clips) {
  // a query with the same clips (narrows in the two directions) goes
  const same = (t) => lib.narrows(query, t.query) && lib.narrows(t.query, query);
  let sum = 0;
  const older = base.titles.filter((t) => !same(t) && (sum += t.clips.length) <= TITLE_BUDGET);
  base.titles = [{ query, clips }, ...older.slice(0, TITLE_RESULTS - 1)];
}

/** The clips whose keys prepareKeys did not make yet. */
let keysQueue = [];
let keysTimer = null;

/**
 * Makes the search and sort keys of the new clips (lib.prepareKeys),
 * KEYS_STEP clips at a time, so that the messages of the page come between
 * the steps.
 */
function prepareKeys() {
  keysTimer ??= setTimeout(() => {
    keysTimer = null;
    const step = keysQueue.splice(-KEYS_STEP);
    for (const clip of step) lib.prepareKeys(clip);
    if (keysQueue.length) prepareKeys();
  }, 0);
}

const NO_CATEGORY = "(no category)";

const categoryName = (id) => (id === "" ? NO_CATEGORY : (state.games.get(id) ?? id));

// --- IndexedDB

const request = (r) =>
  new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });

const complete = (tx) =>
  new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = tx.onabort = () => reject(tx.error);
  });

// Without a version: a new database gets version 1 and the schema, and an
// existing database opens at its version.
const opening = new Promise((resolve, reject) => {
  const open = indexedDB.open("clipsearch");
  open.onupgradeneeded = () => {
    const db = open.result;
    db.createObjectStore("streamers", { keyPath: "id" }).createIndex("login", "login");
    db.createObjectStore("clips", { keyPath: "id" }).createIndex("broadcaster_created", [
      "broadcaster",
      "created",
      "id",
    ]);
    db.createObjectStore("games");
  };
  open.onsuccess = () => resolve(open.result);
  open.onerror = () => reject(open.error);
});
let db = null;

const store = (name, mode = "readonly") => db.transaction(name, mode).objectStore(name);

/** The index of the clips of a streamer, by time (see streamerRange). */
const byStreamer = (tx) => (tx ?? db.transaction("clips")).objectStore("clips").index("broadcaster_created");

/**
 * All the keys of the clips of a streamer in "broadcaster_created": a
 * shorter array is less than a longer one with the same start, and an
 * array is greater than all numbers.
 */
const streamerRange = (id) => IDBKeyRange.bound([id], [id, []]);

async function put(name, values, keys) {
  const tx = db.transaction(name, "readwrite");
  const s = tx.objectStore(name);
  values.forEach((v, i) => s.put(v, keys?.[i]));
  await complete(tx);
}

/** Runs `work` with a readwrite transaction of the stores, until the commit. */
async function transaction(names, work) {
  const tx = db.transaction(names, "readwrite");
  work(tx);
  await complete(tx);
}

/**
 * Changes the record of a streamer in the transaction, from its version in
 * the database (another tab can have changed it), and copies it into
 * state.streamer when that is this streamer.
 */
function updateStreamer(tx, id, mutate) {
  const streamers = tx.objectStore("streamers");
  const get = streamers.get(id);
  get.onsuccess = () => {
    const record = get.result ?? { id, coverage: [], count: 0, bytes: 0 };
    mutate(record);
    streamers.put(record);
    if (state.streamer?.id === id) Object.assign(state.streamer, record);
  };
}

/** Adds to the counters of a record, when it has them. */
function addCounts(record, count, bytes) {
  if (record.count === undefined) return;
  record.count += count;
  record.bytes += bytes;
}

/**
 * Writes the clips of a streamer, and changes its counters by the
 * difference: a clip that the cache has changes only the size.
 */
function saveClips(id, clips) {
  return transaction(["clips", "streamers"], (tx) => {
    const store = tx.objectStore("clips");
    let count = 0;
    let bytes = 0;
    let pending = clips.length;
    for (const clip of clips) {
      const get = store.get(clip.id);
      get.onsuccess = () => {
        if (get.result) bytes -= lib.clipBytes(get.result);
        else count++;
        bytes += lib.clipBytes(clip);
        store.put(clip);
        if (--pending === 0) updateStreamer(tx, id, (r) => addCounts(r, count, bytes));
      };
    }
  });
}

/**
 * Deletes clips of a streamer, then changes its record with `mutate` (and
 * its counters), in the same transaction.
 */
function deleteClips(id, keys, mutate = () => {}) {
  return transaction(["clips", "streamers"], (tx) => {
    const store = tx.objectStore("clips");
    let count = 0;
    let bytes = 0;
    let pending = keys.length;
    const finish = () =>
      updateStreamer(tx, id, (r) => {
        addCounts(r, -count, -bytes);
        mutate(r);
      });
    if (pending === 0) return finish();
    for (const key of keys) {
      const get = store.get(key);
      get.onsuccess = () => {
        if (get.result) {
          count++;
          bytes += lib.clipBytes(get.result);
          store.delete(key);
        }
        if (--pending === 0) finish();
      };
    }
  });
}

/**
 * Counts the cached clips of a streamer again, one at a time (a cursor, so
 * that they are not all in memory), and writes its counters. A write of
 * clips at the same time can make them wrong again.
 */
async function recount(id) {
  let count = 0;
  let bytes = 0;
  await new Promise((resolve, reject) => {
    const cursor = byStreamer().openCursor(streamerRange(id));
    cursor.onsuccess = () => {
      const c = cursor.result;
      if (!c) return resolve();
      count++;
      bytes += lib.clipBytes(c.value);
      c.continue();
    };
    cursor.onerror = () => reject(cursor.error);
  });
  await transaction(["streamers"], (tx) =>
    updateStreamer(tx, id, (r) => {
      r.count = count;
      r.bytes = bytes;
    }),
  );
}

async function remove(name, keys) {
  const tx = db.transaction(name, "readwrite");
  const s = tx.objectStore(name);
  for (const key of keys) s.delete(key);
  await complete(tx);
}

/** The cached streamer with this login (the newest, when a login moved). */
async function findStreamer(login) {
  const found = await request(store("streamers").index("login").getAll(login));
  return found.sort((a, b) => b.fetched - a.fetched)[0] ?? null;
}

/**
 * The newest `size` clips of a streamer with an index key up to `upper`
 * (null: all), and the key before them (null: no more clips). A key
 * cursor goes from the newest back over `size` keys (advance does not
 * call the script for each key); one getAll reads the clips after that
 * key. The key has the id, so that no clip is in two batches.
 */
function newestBatch(broadcaster, upper, size) {
  return new Promise((resolve, reject) => {
    const index = byStreamer();
    const top = upper ?? [broadcaster, []];
    const range = IDBKeyRange.bound([broadcaster], top);
    const read = (window, next) => {
      const get = index.getAll(window);
      get.onsuccess = () => resolve({ clips: get.result, next });
      get.onerror = () => reject(get.error);
    };
    const cursor = index.openKeyCursor(range, "prev");
    let started = false;
    cursor.onsuccess = () => {
      const c = cursor.result;
      if (!started && !c) return resolve({ clips: [], next: null });
      if (!started) {
        started = true;
        return c.advance(size);
      }
      // fewer than `size` clips are left: all of them
      if (!c) return read(range, null);
      read(IDBKeyRange.bound(c.key, top, true), c.key);
    };
    cursor.onerror = () => reject(cursor.error);
  });
}

/**
 * Reads the cached clips of the streamer into state, FIRST_BATCH and then
 * LOAD_BATCH at a time, newest first (one read of all the clips of a big
 * streamer is slow, and Firefox refuses results larger than about
 * 246 MB), with the status. The clips show from the first batch on; after
 * a failed read, no streamer is set. Gives false when the streamer was
 * forgotten (see forgetCurrent) before the end.
 */
async function loadStreamer(record) {
  const total = record.count;
  state.streamer = record;
  resetClips();
  try {
    let upper = null;
    do {
      const size = state.clips.size === 0 ? FIRST_BATCH : LOAD_BATCH;
      const result = await newestBatch(record.id, upper, size);
      if (state.streamer !== record) return false;
      addClips(result.clips);
      state.ready = true;
      const n = state.clips.size;
      const of = total > n ? ` of ${total.toLocaleString()}` : "";
      setStatus(`Loading cached clips… ${n.toLocaleString()}${of}`);
      if (upper === null) render();
      else scheduleRender();
      upper = result.next;
    } while (upper !== null);
    return true;
  } catch (e) {
    if (state.streamer !== record) return false;
    state.streamer = null;
    resetClips();
    render();
    throw e;
  }
}

async function loadGames() {
  const s = store("games");
  const [keys, names] = await Promise.all([request(s.getAllKeys()), request(s.getAll())]);
  state.games = new Map(keys.map((k, i) => [k, names[i]]));
  state.version++;
}

// --- Fetch

/**
 * Fetches the clips of the ranges (newest first) into the cache, until
 * `limit` new clips (Infinity: all). The server stops at its own limit
 * too; then this sends the rest again.
 */
async function run(ranges, limit) {
  state.fetching?.abort();
  const controller = new AbortController();
  state.fetching = controller;
  const progress = { seen: new Set(), covered: [], oldest: null };
  // the countdown of a fetch that this one replaces
  stopWaiting();
  setBusy(true);
  showError(null);
  try {
    let todo = ranges;
    while (todo.length > 0) {
      const left = limit - progress.seen.size;
      const done = await stream(todo, left, progress, controller.signal);
      if (!done.limited || done.count >= left) break;
      todo = ranges.flatMap(([s, e]) => lib.gaps(progress.covered, s, e));
    }
    const count = progress.seen.size;
    setStatus(count ? `Fetched ${count.toLocaleString()} clips.` : "No new clips.");
  } catch (e) {
    if (e.name !== "AbortError") {
      setStatus(null);
      showError(e.message);
    } else if (state.fetching === controller) {
      // stopped, not replaced by another fetch: the cache keeps the clips
      // that came, and the next update fetches the rest
      const count = progress.seen.size;
      setStatus(`Stopped after ${count.toLocaleString()} clips.`);
    }
  } finally {
    // cancels the response body after each end (done, error, stop)
    controller.abort();
    if (state.fetching === controller) {
      state.fetching = null;
      stopWaiting();
      setBusy(false);
    }
    render();
  }
}

async function stream(ranges, limit, progress, signal) {
  const params = new URLSearchParams();
  params.set("ranges", ranges.map(([s, e]) => `${s}-${e}`).join(","));
  if (Number.isFinite(limit)) params.set("limit", limit);
  const response = await fetch(`/api/clips/${encodeURIComponent(login)}?${params}`, { signal });
  if (!response.ok) throw new Error(lib.fetchErrorMessage(response.status));
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) throw new Error("The connection closed before the end of the clips");
    buffer += value;
    let newline;
    while ((newline = buffer.indexOf("\n")) >= 0) {
      const line = buffer.slice(0, newline);
      buffer = buffer.slice(newline + 1);
      if (!line) continue;
      // also the lines that came before a stop
      signal.throwIfAborted();
      const result = await handle(JSON.parse(line), progress, signal);
      if (result) return result;
    }
  }
}

/**
 * Handles an event of the stream; gives the `done` event at the end. A
 * stop or a clear in the cache dialog (which stops the fetch) between its
 * steps stops it.
 */
async function handle(event, progress, signal) {
  if (event.user) {
    const user = event.user;
    if (state.streamer?.id !== user.id) {
      const mark = state.clears.length;
      const record = (await request(store("streamers").get(user.id))) ?? {
        id: user.id,
        coverage: [],
        count: 0,
        bytes: 0,
      };
      // the page shows the name also when a stop comes before the write below
      Object.assign(record, userFields(user));
      signal.throwIfAborted();
      const cleared = () => new DOMException("The streamer was cleared", "AbortError");
      // the cache dialog cleared it during the read of the record
      if (clearedSince(mark, user.id)) throw cleared();
      // false: the cache dialog cleared it during the read of the clips
      if (!(await loadStreamer(record))) throw cleared();
      signal.throwIfAborted();
    }
    await transaction(["streamers"], (tx) =>
      updateStreamer(tx, user.id, (r) => Object.assign(r, userFields(user), { fetched: Date.now() })),
    );
    render();
  } else if (event.games) {
    const ids = Object.keys(event.games);
    const names = Object.values(event.games);
    // cached clips can have an id without a name
    const renamed = ids.some((id, i) => state.games.get(id) !== names[i]);
    ids.forEach((id, i) => state.games.set(id, names[i]));
    state.version++;
    // the category sort uses the names
    if (renamed) state.clips.resort((key) => key.startsWith("g"));
    await put("games", names, ids);
  } else if (event.clips) {
    const broadcaster = state.streamer.id;
    for (const clip of event.clips) {
      clip.broadcaster = broadcaster;
      progress.seen.add(clip.id);
    }
    addClips(event.clips);
    await saveClips(broadcaster, event.clips);
    showProgress(progress);
    scheduleRender();
  } else if (event.covered) {
    const [start, end] = event.covered;
    // the clips of the window that did not come again are deleted
    const stale = [];
    for (const clip of state.clips.values()) {
      if (clip.created >= start && clip.created <= end && !progress.seen.has(clip.id)) {
        stale.push(clip.id);
      }
    }
    if (stale.length) deleteClipsFromState(stale);
    await deleteClips(state.streamer.id, stale, (r) => {
      r.coverage = lib.addInterval(r.coverage, event.covered);
      r.fetched = Date.now();
    });
    progress.covered = lib.addInterval(progress.covered, event.covered);
    progress.oldest = Math.min(progress.oldest ?? start, start);
    showProgress(progress);
    scheduleRender();
  } else if (event.done) {
    return event.done;
  } else if (event.waiting !== undefined) {
    showWaiting(event.waiting, progress);
  } else if (event.error) {
    throw new Error(lib.fetchErrorMessage(event.error));
  }
  return null;
}

const now = () => Math.floor(Date.now() / 1000);

/** The parts of a streamer record from the `user` event. */
const userFields = (user) => ({
  login: user.login,
  display_name: user.display_name,
  created: Math.floor(Date.parse(user.created_at) / 1000),
});

/** Whether the cache dialog cleared the streamer `id` (or all) after the clear number `mark`. */
const clearedSince = (mark, id) => state.clears.slice(mark).some((c) => c === "*" || c === id);

/** The login of the page, null on the start page. */
let login = null;

/**
 * The first fetch of a streamer: the newest clips, up to FIRST_LIMIT. Else
 * all the clips since the last fetch (and the holes of stopped fetches).
 */
function update() {
  const coverage = state.streamer?.coverage ?? [];
  if (coverage.length === 0) run([[0, now()]], FIRST_LIMIT);
  else run(lib.updateRanges(coverage, now()), Infinity);
}

// --- Status

/** A fetch (`stoppable`) or a read of the cache runs; the buttons wait. */
function setBusy(busy, { stoppable = true } = {}) {
  post({ type: "busy", busy, stoppable });
  if (busy) setStatus(stoppable ? "Fetching clips…" : "Loading cached clips…");
}

function setStatus(text) {
  post({ type: "status", text });
}

function showError(message) {
  post({ type: "error", message });
}

let waitTimer = null;

/**
 * The server waits `seconds` for the rate limit of Twitch (0: it does
 * not wait any more): a countdown in the status, until the end of the
 * wait.
 */
function showWaiting(seconds, progress) {
  stopWaiting();
  if (seconds === 0) return showProgress(progress);
  const end = Date.now() + seconds * 1000;
  const tick = () => {
    const left = Math.max(0, Math.ceil((end - Date.now()) / 1000));
    setStatus(`Rate-limited by Twitch, waiting... ${left} s`);
  };
  tick();
  waitTimer = setInterval(tick, 1000);
}

function stopWaiting() {
  clearInterval(waitTimer);
  waitTimer = null;
}

function showProgress(progress) {
  let text = `Fetching clips… ${progress.seen.size.toLocaleString()} clips`;
  if (progress.oldest !== null) text += `, back to ${formatDate(progress.oldest)}`;
  setStatus(text);
}

const formatDate = (unix) => new Date(unix * 1000).toLocaleDateString();

// --- The view

let renderTimer = null;
/** Whether renderTimer is for a view at once (see render). */
let renderSoon = false;
/** The time of the last view, in ms. */
let renderTime = 0;
/** The seq of the last complete view. */
let sentSeq = 0;

/**
 * A view at once, after the messages that wait: of many view messages
 * that came while the worker was busy, usually only the last makes a view
 * (the page ignores the views of older filters).
 */
function render() {
  if (renderSoon) return;
  clearTimeout(renderTimer);
  renderSoon = true;
  renderTimer = setTimeout(sendView, 0);
}

/**
 * A view soon, while clips come: after RENDER_INTERVAL, or 4 times the
 * time of the last view when that is longer, so that the views take at
 * most a fifth of the time.
 */
function scheduleRender() {
  renderTimer ??= setTimeout(sendView, Math.max(RENDER_INTERVAL, 4 * renderTime));
}

/** The clip for the page: with the name of its category. */
const forPage = (clip) => ({ ...clip, category: categoryName(clip.game) });

/** Sends the view of the newest filters of the page (see the top of the file). */
function sendView() {
  renderTimer = null;
  renderSoon = false;
  const view = state.view;
  if (!view || !state.ready) return;
  const started = performance.now();
  const { seq, filters: f, pageSize } = view;
  const streamer = state.streamer && {
    login: state.streamer.login,
    display_name: state.streamer.display_name,
    coverage: state.streamer.coverage,
    created: state.streamer.created,
  };
  if (!streamer) {
    sentSeq = seq;
    return post({ type: "view", seq, partial: false, streamer: null, time: 0 });
  }
  const total = state.clips.size;
  const base = baseClips(f);
  const test = lib.titleFilter(f);
  const query = lib.parseQuery(f.title);
  const source = test ? titleSource(base, query) : base.clips;
  // only for new filters, not again while clips come
  const early = (clips, next) => {
    if (seq !== sentSeq && source.length - next > EARLY_REST) {
      post({ type: "view", seq, partial: true, clips: clips.map(forPage) });
    }
  };
  const matched = test ? [] : null;
  const { clips, shown, page, last } = lib.pageOf(source, f, pageSize, {
    early,
    test: test ?? (() => true),
    matched,
  });
  if (test) keepTitle(base, query, matched);
  renderTime = performance.now() - started;
  post({
    type: "view",
    seq,
    partial: false,
    time: renderTime,
    streamer,
    total,
    shown,
    page,
    last,
    clips: clips.map(forPage),
    names: {
      clippers: f.clippers.map((id) => [id, state.clipperNames.get(id) ?? id]),
      categories: f.categories.map((id) => [id, categoryName(id)]),
    },
  });
  sentSeq = seq;
}

// --- The functions of the page

/** The entries of the last suggestions, and the key of their filters. */
const suggestionCache = { key: null, entries: [] };

const KINDS = {
  by: { id: (c) => c.creator_id, name: (c) => c.creator_name },
  in: { id: (c) => c.game, name: (c) => categoryName(c.game) },
};

const methods = {
  /** Reads the cache of the streamer of the page, then fetches the new clips. */
  async start(pageLogin) {
    login = pageLogin;
    state.starting = readCache();
    if (await state.starting) update();
  },

  async update() {
    await state.starting;
    update();
  },

  /** All the time that the cache does not cover, until Stop. */
  async loadAll() {
    await state.starting;
    if (!state.streamer) return update();
    run(lib.missingRanges(state.streamer.coverage, now()), Infinity);
  },

  /** Fetches all the cached time again: new view counts, no deleted clips. */
  async refresh() {
    await state.starting;
    const coverage = state.streamer?.coverage ?? [];
    if (coverage.length === 0) return update();
    run([[coverage[0][0], now()]], Infinity);
  },

  stop() {
    state.fetching?.abort();
  },

  /**
   * The clippers or the categories (`kind`) of the clips that pass the
   * filters, with their number of clips, for the query (see lib.suggest):
   * [{id, name, count}].
   */
  suggest({ kind, filters, query, taken }) {
    const key = `${state.version} ${kind} ${lib.encodeFilters(filters)}`;
    if (suggestionCache.key !== key) {
      const test = lib.titleFilter(filters);
      const base = baseClips(filters);
      let clips = base.clips;
      if (test) {
        const query = lib.parseQuery(filters.title);
        clips = titleSource(base, query).filter(test);
        keepTitle(base, query, clips);
      }
      suggestionCache.entries = lib.suggestionEntries(clips, KINDS[kind].id, KINDS[kind].name);
      suggestionCache.key = key;
    }
    return lib
      .suggest(suggestionCache.entries, query, new Set(taken))
      .map(({ id, name, count }) => ({ id, name, count }));
  },

  /**
   * The records of all the cached streamers. A streamer without counters
   * is counted first.
   */
  async streamers() {
    let streamers = await request(store("streamers").getAll());
    const unknown = streamers.filter((s) => s.count === undefined);
    if (unknown.length) {
      for (const s of unknown) await recount(s.id);
      streamers = await request(store("streamers").getAll());
    }
    return streamers;
  },

  /** Counts the clips of all the streamers again. */
  async recount() {
    for (const s of await request(store("streamers").getAll())) await recount(s.id);
  },

  /** Deletes the cached clips of a streamer. */
  async clear(id) {
    state.clears.push(id);
    if (state.streamer?.id === id) forgetCurrent();
    const keys = await request(byStreamer().getAllKeys(streamerRange(id)));
    await remove("clips", keys);
    await remove("streamers", [id]);
  },

  /** Deletes all the cache. */
  async clearAll() {
    state.clears.push("*");
    forgetCurrent();
    const tx = db.transaction(["streamers", "clips", "games"], "readwrite");
    for (const name of ["streamers", "clips", "games"]) tx.objectStore(name).clear();
    await complete(tx);
    state.games = new Map();
    state.version++;
  },
};

/**
 * Reads the cached clips of the streamer of the page (none on the start
 * page); gives whether the fetch of the new clips can start: false on the
 * start page, after a failed read, and after a clear of the cache during
 * the read.
 */
async function readCache() {
  if (!login) {
    state.ready = true;
    render();
    return false;
  }
  setBusy(true, { stoppable: false });
  let loaded = false;
  try {
    const mark = state.clears.length;
    await loadGames();
    const record = await findStreamer(login);
    if (record && !clearedSince(mark, record.id)) {
      // the views show the clips from the first batch on; false after a
      // clear in the cache dialog during the read
      loaded = await loadStreamer(record);
    } else {
      state.ready = true;
      // no fetch after a clear in the cache dialog, as on a page with clips
      loaded = !record;
    }
    setStatus(null);
  } catch (e) {
    setStatus(null);
    showError(`Cannot read the cached clips: ${e.message}`);
  } finally {
    state.ready = true;
    setBusy(false);
  }
  render();
  return loaded;
}

function forgetCurrent() {
  state.fetching?.abort();
  state.streamer = null;
  resetClips();
  render();
}

onmessage = async ({ data }) => {
  try {
    db ??= await opening;
  } catch (e) {
    // the page gets an end state: no streamer, not busy
    if (data.type === "call") post({ type: "reply", id: data.id, error: e.message });
    if (data.type === "view") post({ type: "view", seq: data.seq, partial: false, streamer: null });
    setStatus(null);
    post({ type: "busy", busy: false, stoppable: false });
    return showError(`Cannot open the cache: ${e.message}`);
  }
  if (data.type === "view") {
    state.view = data;
    render();
  } else if (data.type === "call") {
    try {
      const result = await methods[data.method](...data.args);
      post({ type: "reply", id: data.id, result });
    } catch (e) {
      post({ type: "reply", id: data.id, error: e.message });
    }
  }
};
