// The client: it keeps the clips of each streamer in IndexedDB, fetches the
// clips that the cache does not have from /api/clips (a stream of events,
// one JSON object on each line), and renders the clip cards.
//
// IndexedDB ("clipsearch"):
// - streamers: {id, login, display_name, created, coverage, fetched, count,
//   bytes}, where coverage is the sorted list of [start, end] (Unix seconds)
//   of which the cache has all the clips (see lib.addInterval), and count
//   and bytes are the number and the approximate size of its cached clips
//   (see lib.clipBytes; undefined when unknown, see recount).
// - clips: the clips of /api/clips, with their `broadcaster` id; index
//   "broadcaster_created" ([broadcaster, created, id]: the clips of a
//   streamer, by time; see streamerRange and cachedClips).
// - games: the names of the games (categories), by id.

import * as lib from "lib";

/**
 * The most clips of the first fetch of a streamer, so that it is fast;
 * "Load all clips" gets the rest. The other fetches have no limit.
 */
const FIRST_LIMIT = 1_000;

/**
 * The shortest time between two renders while clips come. A slow render
 * (many clips) makes the time longer, see scheduleRender.
 */
const RENDER_INTERVAL = 250;

/** The time from the last change of a filter input to the render. */
const FILTER_DELAY = 100;

const PAGE_SIZE_KEY = "clipsearch:page-size";

const $ = (id) => document.getElementById(id);
const login = document.body.dataset.login || null;

const state = {
  /** The record of the streamer of the page, when the cache has one. */
  streamer: null,
  /** The clips of the streamer, by id. */
  clips: new Map(),
  /** The names of the games, by id. */
  games: new Map(),
  filters: lib.decodeFilters(new URLSearchParams(location.search).get("f")),
  /** The AbortController of the running fetch. */
  fetching: null,
  /**
   * The version of the clips and the game names: each change of them
   * (see changed) makes the sorted clips and the lists of the clippers and
   * the categories again.
   */
  version: 0,
};

/** The clips or the game names changed. */
function changed() {
  state.version++;
}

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

/**
 * The clips of the first read of the cache, small so that the newest
 * show soon, and of each read after it (see cachedClips).
 */
const FIRST_BATCH = 1_000;
const LOAD_BATCH = 50_000;

// Without a version: a new database gets version 1 and the schema, and an
// existing database opens at its version.
const db = await new Promise((resolve, reject) => {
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
 * The cached clips of a streamer, FIRST_BATCH and then LOAD_BATCH at a
 * time, newest first (one read of all the clips of a big streamer is
 * slow, and Firefox refuses results larger than about 246 MB). `batch`
 * gets the clips after each batch.
 */
async function cachedClips(broadcaster, batch = () => {}) {
  const clips = new Map();
  let upper = null;
  do {
    const size = clips.size === 0 ? FIRST_BATCH : LOAD_BATCH;
    const result = await newestBatch(broadcaster, upper, size);
    for (const c of result.clips) clips.set(c.id, c);
    batch(clips);
    upper = result.next;
  } while (upper !== null);
  return clips;
}

/**
 * Reads the cached clips of the streamer into state, with the status. The
 * clips show from the first batch (the newest) on; after a failed read,
 * no streamer is set.
 */
async function loadStreamer(record) {
  const total = record.count;
  let first = true;
  try {
    await cachedClips(record.id, (clips) => {
      const n = clips.size;
      const of = total > n ? ` of ${total.toLocaleString()}` : "";
      setStatus(`Loading cached clips… ${n.toLocaleString()}${of}`);
      state.streamer = record;
      state.clips = clips;
      changed();
      if (first) render();
      else scheduleRender();
      first = false;
    });
  } catch (e) {
    state.streamer = null;
    state.clips = new Map();
    changed();
    render();
    throw e;
  }
}

async function loadGames() {
  const s = store("games");
  const [keys, names] = await Promise.all([request(s.getAllKeys()), request(s.getAll())]);
  state.games = new Map(keys.map((k, i) => [k, names[i]]));
  changed();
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
  navigator.storage?.persist?.();
  const progress = { seen: new Set(), covered: [], oldest: null };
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
      const result = await handle(JSON.parse(line), progress);
      if (result) return result;
    }
  }
}

/** Handles an event of the stream; gives the `done` event at the end. */
async function handle(event, progress) {
  if (event.user) {
    const user = event.user;
    if (state.streamer?.id !== user.id) {
      await loadStreamer(
        (await request(store("streamers").get(user.id))) ?? {
          id: user.id,
          coverage: [],
          count: 0,
          bytes: 0,
        },
      );
    }
    await transaction(["streamers"], (tx) =>
      updateStreamer(tx, user.id, (r) =>
        Object.assign(r, {
          login: user.login,
          display_name: user.display_name,
          created: Math.floor(Date.parse(user.created_at) / 1000),
          fetched: Date.now(),
        }),
      ),
    );
    render();
  } else if (event.games) {
    const ids = Object.keys(event.games);
    const names = Object.values(event.games);
    ids.forEach((id, i) => state.games.set(id, names[i]));
    changed();
    await put("games", names, ids);
  } else if (event.clips) {
    const broadcaster = state.streamer.id;
    for (const clip of event.clips) {
      clip.broadcaster = broadcaster;
      state.clips.set(clip.id, clip);
      progress.seen.add(clip.id);
    }
    changed();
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
    stale.forEach((id) => state.clips.delete(id));
    if (stale.length) changed();
    await deleteClips(state.streamer.id, stale, (r) => {
      r.coverage = lib.addInterval(r.coverage, event.covered);
      r.fetched = Date.now();
    });
    progress.covered = lib.addInterval(progress.covered, event.covered);
    progress.oldest = Math.min(progress.oldest ?? start, start);
    showProgress(progress);
    if (stale.length) scheduleRender();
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

/**
 * The first fetch of a streamer: the newest clips, up to FIRST_LIMIT. Else
 * all the clips since the last fetch (and the holes of stopped fetches).
 */
function update() {
  const coverage = state.streamer?.coverage ?? [];
  if (coverage.length === 0) run([[0, now()]], FIRST_LIMIT);
  else run(lib.updateRanges(coverage, now()), Infinity);
}

/** All the time that the cache does not cover, until Stop. */
function loadAll() {
  run(lib.missingRanges(state.streamer.coverage, now()), Infinity);
}

/** Fetches all the cached time again: new view counts, no deleted clips. */
function refresh() {
  const coverage = state.streamer.coverage;
  if (coverage.length === 0) return update();
  run([[coverage[0][0], now()]], Infinity);
}

// --- Status

/** A fetch (`stoppable`) or a read of the cache runs; the buttons wait. */
function setBusy(busy, { stoppable = true } = {}) {
  $("spinner").hidden = !busy;
  $("stop").hidden = !busy || !stoppable;
  $("status").hidden = false;
  for (const id of ["fetch-button", "load-all", "refresh"]) $(id).disabled = busy;
  if (busy) setStatus(stoppable ? "Fetching clips…" : "Loading cached clips…");
}

function setStatus(text) {
  $("status").hidden = text === null;
  $("status-text").textContent = text ?? "";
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

function showError(message) {
  $("error").hidden = message === null;
  $("error").textContent = message ?? "";
}

const formatDate = (unix) => new Date(unix * 1000).toLocaleDateString();

// --- Render

let renderTimer = null;
/** The time of the last render, in ms. */
let renderTime = 0;

/**
 * A render soon, while clips come: after RENDER_INTERVAL, or 4 times the
 * time of the last render when that is longer, so that the renders take
 * at most a fifth of the time.
 */
function scheduleRender() {
  renderTimer ??= setTimeout(
    () => {
      renderTimer = null;
      render();
    },
    Math.max(RENDER_INTERVAL, 4 * renderTime),
  );
}

let filterTimer = null;

/** A render after FILTER_DELAY, again from the start at each call. */
function renderAfterInput() {
  clearTimeout(filterTimer);
  filterTimer = setTimeout(render, FILTER_DELAY);
}

/**
 * The clips sorted by the sort of the filters, and the names of the
 * clippers. They change only with the clips (state.version) and the sort,
 * so that a render only filters the sorted clips (the filter keeps the
 * order).
 */
const derived = {
  version: -1,
  sort: null,
  sorted: [],
  /** The names of the clippers, by id (for the pills). */
  clipperNames: new Map(),
};

const NO_CATEGORY = "(no category)";

const categoryName = (id) => (id === "" ? NO_CATEGORY : (state.games.get(id) ?? id));

/** The names of the clippers, for the current clips. */
function updateLists() {
  if (derived.version === state.version) return;
  derived.clipperNames = new Map();
  for (const c of state.clips.values()) derived.clipperNames.set(c.creator_id, c.creator_name);
  // the sorted clips are for an older version
  derived.sort = null;
  derived.version = state.version;
}

function sortedClips(f) {
  updateLists();
  const { sort, desc } = lib.effectiveSort(f);
  const sortKey = `${sort}${desc}`;
  if (derived.sort !== sortKey) {
    derived.sorted = lib.sortClips([...state.clips.values()], f, state.games);
    derived.sort = sortKey;
  }
  return derived.sorted;
}

function render() {
  clearTimeout(filterTimer);
  const started = performance.now();
  const streamer = state.streamer;
  $("clips").hidden = !streamer;
  $("cache-start").hidden = Boolean(streamer);
  if (!streamer) return;
  const f = state.filters;
  const sorted = sortedClips(f);

  $("total").textContent = sorted.length.toLocaleString();
  const link = $("streamer-link");
  link.textContent = streamer.display_name;
  link.href = `https://www.twitch.tv/${encodeURIComponent(streamer.login)}`;
  const coverage = streamer.coverage;
  $("coverage").textContent = coverage.length ? `, from ${formatDate(coverage[0][0])}` : "";
  const first = Math.max(streamer.created, 1_462_060_800);
  // hidden when the cache has all the time of the streamer without holes
  // (the time since the last fetch is for the update)
  const complete = coverage.length === 1 && coverage[0][0] <= first;
  $("load-all").hidden = coverage.length === 0 || complete;

  renderPills();
  $("clear-filters").disabled = !lib.hasFilters(f);

  const filtered = lib.applyFilters(sorted, f);
  $("shown").textContent = filtered.length.toLocaleString();
  const last = lib.lastPage(filtered.length, pageSize);
  const page = Math.min(f.page, last);
  const start = (page - 1) * pageSize;
  renderCards(filtered.slice(start, start + pageSize));

  for (const pager of document.querySelectorAll(".pager")) renderPager(pager, page, last);
  checkWrap();
  const { sort, desc } = lib.effectiveSort(f);
  for (const a of document.querySelectorAll("[data-sort]")) {
    const active = a.dataset.sort === sort;
    a.classList.toggle("active", active);
    a.querySelector(".sort-mark").textContent = active ? (desc ? " ▼" : " ▲") : "";
  }
  renderTime = performance.now() - started;
}

const template = $("card").content.firstElementChild;

/** A click that the browser does by itself: a new tab, a new window. */
const ownClick = (e) => e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey;

const clipUrl = (clip) => `https://clips.twitch.tv/${encodeURIComponent(clip.id)}`;

/**
 * The cards of the page, by clip id: {element, clip}. A render keeps the
 * card of a clip that stays on the page, so that its thumbnail does not
 * load again (a new lazy image is empty for a moment, and the list
 * blinks).
 */
let cards = new Map();

/** Shows the cards of the clips; the same cards in the same order do not change. */
function renderCards(clips) {
  const next = new Map();
  const elements = clips.map((clip) => {
    let entry = cards.get(clip.id);
    if (!entry) entry = card();
    fillCard(entry, clip);
    next.set(clip.id, entry);
    return entry.element;
  });
  cards = next;
  const container = $("cards");
  const children = container.children;
  const same = children.length === elements.length && elements.every((e, i) => children[i] === e);
  if (!same) container.replaceChildren(...elements);
}

/** A new card, without a clip (see fillCard); its links use its current clip. */
function card() {
  const entry = { element: template.cloneNode(true), clip: null };
  const $$ = (selector) => entry.element.querySelector(selector);
  $$(".thumb").addEventListener("click", (e) => {
    if (ownClick(e)) return;
    e.preventDefault();
    play(entry.clip);
  });
  $$(".category").addEventListener("click", (e) => {
    e.preventDefault();
    setFilters({ categories: [entry.clip.game] });
  });
  $$(".clipper").addEventListener("click", (e) => {
    e.preventDefault();
    setFilters({ clippers: [entry.clip.creator_id] });
  });
  return entry;
}

/** Writes the clip into a card; only what changed (the image not again). */
function fillCard(entry, clip) {
  const $$ = (selector) => entry.element.querySelector(selector);
  const set = (element, key, value) => {
    if (element[key] !== value) element[key] = value;
  };
  entry.clip = clip;
  const url = clipUrl(clip);
  const title = $$(".title");
  set(title, "href", url);
  set(title, "textContent", clip.title);
  const thumb = $$(".thumb");
  set(thumb, "href", url);
  thumb.setAttribute("aria-label", `Play ${clip.title}`);
  // the src property is the absolute URL, like the thumbnail
  set(thumb.querySelector("img"), "src", clip.thumbnail);
  const duration = $$(".duration");
  set(duration, "textContent", lib.formatDuration(clip.duration));
  set(duration, "title", `${clip.duration} s`);
  set($$(".views"), "textContent", `${clip.views.toLocaleString()} views`);
  set($$(".category"), "textContent", categoryName(clip.game));
  set($$(".clipper"), "textContent", clip.creator_name);
  const date = $$(".date");
  const created = new Date(clip.created * 1000);
  set(date, "dateTime", created.toISOString());
  set(date, "textContent", created.toLocaleString());
}

// --- Player dialog

const player = $("player");

function play(clip) {
  const title = $("player-title");
  title.href = clipUrl(clip);
  title.textContent = clip.title;
  const iframe = document.createElement("iframe");
  const params = new URLSearchParams({ clip: clip.id, parent: location.hostname, autoplay: "true" });
  iframe.src = `https://clips.twitch.tv/embed?${params}`;
  iframe.allow = "autoplay; fullscreen";
  $("player-frame").replaceChildren(iframe);
  player.showModal();
}

$("player-close").addEventListener("click", () => player.close());
// no sound after the close
player.addEventListener("close", () => $("player-frame").replaceChildren());

/**
 * The upper toolbar: the sort links at the left and the pager at the
 * right on one line, or each on its own line in the middle ("wrapped").
 * The width of its parts changes with the fonts and the page numbers, so
 * the page measures it (after each render and each change of its size).
 */
const topToolbar = $("top-toolbar");

function checkWrap() {
  const [sort, pager] = topToolbar.children;
  const wrapped = !pager.hidden && pager.offsetTop >= sort.offsetTop + sort.offsetHeight;
  topToolbar.classList.toggle("wrapped", wrapped);
}

new ResizeObserver(checkWrap).observe(topToolbar);

function renderPager(pager, page, last) {
  const nums = lib.pageNums(page, last);
  pager.hidden = nums.length === 0;
  const link = (text, target, { label, active = false, disabled = false } = {}) => {
    const li = document.createElement("li");
    const a = document.createElement("a");
    a.href = "#";
    a.textContent = text;
    if (label) a.setAttribute("aria-label", label);
    a.classList.toggle("active", active);
    a.classList.toggle("disabled", disabled);
    a.addEventListener("click", (e) => {
      e.preventDefault();
      setFilters({ page: target }, { keepPage: true });
      $("clips").scrollIntoView();
    });
    li.append(a);
    return li;
  };
  pager.firstElementChild.replaceChildren(
    link("⟪", 1, { label: "First", disabled: page <= 1 }),
    link("⟨", page - 1, { label: "Previous", disabled: page <= 1 }),
    ...nums.map((n) => link(String(n), n, { active: n === page })),
    link("⟩", page + 1, { label: "Next", disabled: page >= last }),
    link("⟫", last, { label: "Last", disabled: page >= last }),
  );
}

// --- Filters and the URL

const search = $("f-title");
const suggestions = $("suggestions");

const inputs = {
  title: search,
  from: $("f-from"),
  to: $("f-to"),
  dmin: $("f-dmin"),
  dmax: $("f-dmax"),
  vmin: $("f-vmin"),
  vmax: $("f-vmax"),
};

function filtersToForm() {
  for (const [key, input] of Object.entries(inputs)) input.value = state.filters[key];
}

function writeUrl() {
  const params = new URLSearchParams(location.search);
  params.delete("f");
  let search = params.toString();
  const f = lib.encodeFilters(state.filters);
  // encodeURIComponent and not URLSearchParams, which encodes the "~"
  if (f) search += `${search ? "&" : ""}f=${encodeURIComponent(f)}`;
  history.replaceState(null, "", `${location.pathname}${search ? `?${search}` : ""}${location.hash}`);
}

/**
 * Changes the filters; each change goes back to page 1 unless `keepPage`.
 * A change from the inputs (`input`) has its values in the form already,
 * and renders after FILTER_DELAY.
 */
function setFilters(changes, { keepPage = false, input = false } = {}) {
  Object.assign(state.filters, changes);
  if (!keepPage) state.filters.page = 1;
  writeUrl();
  if (input) {
    renderAfterInput();
  } else {
    filtersToForm();
    render();
  }
}

$("filters").addEventListener("input", () => {
  const changes = {};
  for (const [key, input] of Object.entries(inputs)) changes[key] = input.value;
  setFilters(changes, { input: true });
});

// --- The pills and the suggestions of the search box

/** The filter of each kind of token (see lib.activeToken), and its id and name in a clip. */
const KINDS = {
  by: { filter: "clippers", id: (c) => c.creator_id, name: (c) => c.creator_name },
  in: { filter: "categories", id: (c) => c.game, name: (c) => categoryName(c.game) },
};

/** The entries of the last suggestions, and the key of their filters. */
const suggestionCache = { key: null, entries: [] };

/**
 * The clippers or the categories of the token, with the number of the
 * clips that pass the other filters: the ranges, the title (without the
 * token) and the pills of the other kind. The pills of the same kind are
 * not used, because a clip can have any of them.
 */
function suggestionEntries(token) {
  const kind = KINDS[token.kind];
  const f = {
    ...state.filters,
    title: lib.removeToken(search.value, token).text,
    [kind.filter]: [],
    page: 1,
  };
  const key = `${state.version} ${token.kind} ${lib.encodeFilters(f)}`;
  if (suggestionCache.key !== key) {
    const clips = lib.applyFilters(sortedClips(state.filters), f);
    suggestionCache.entries = lib.suggestionEntries(clips, kind.id, kind.name);
    suggestionCache.key = key;
  }
  return suggestionCache.entries;
}

function pill(kind, name, remove) {
  const span = document.createElement("span");
  span.className = `pill ${kind}`;
  const label = document.createElement("span");
  label.className = "kind";
  label.textContent = `${kind} `;
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = "×";
  button.setAttribute("aria-label", `Remove ${kind} ${name}`);
  button.addEventListener("click", () => {
    remove();
    search.focus();
  });
  span.append(label, name, button);
  return span;
}

/** Removes an id from the list of a filter. */
function removeId(filter, id) {
  setFilters({ [filter]: state.filters[filter].filter((x) => x !== id) });
}

function renderPills() {
  const f = state.filters;
  $("pills").replaceChildren(
    ...f.clippers.map((id) =>
      pill("by", derived.clipperNames.get(id) ?? id, () => removeId("clippers", id)),
    ),
    ...f.categories.map((id) => pill("in", categoryName(id), () => removeId("categories", id))),
  );
}

/** The open list of suggestions: the token, the entries and the selected one. */
let suggested = null;

function closeSuggestions() {
  suggested = null;
  suggestions.hidden = true;
  search.setAttribute("aria-expanded", "false");
  search.removeAttribute("aria-activedescendant");
}

/** Shows the suggestions for the token at the caret, or closes them. */
function updateSuggestions() {
  const token =
    document.activeElement === search ? lib.activeToken(search.value, search.selectionStart) : null;
  if (!token) return closeSuggestions();
  const kind = KINDS[token.kind];
  const taken = new Set(state.filters[kind.filter]);
  const entries = lib.suggest(suggestionEntries(token), token.query, taken);
  if (entries.length === 0) return closeSuggestions();
  suggested = { token, entries, selected: 0 };
  suggestions.replaceChildren();
  suggestions.scrollTop = 0;
  showMoreSuggestions();
  suggestions.hidden = false;
  search.setAttribute("aria-expanded", "true");
  select(0);
}

/**
 * The list has all the entries, but makes their rows only SUGGESTION_ROWS
 * at a time, when it scrolls to its end (a big streamer has tens of
 * thousands of clippers).
 */
const SUGGESTION_ROWS = 100;

function showMoreSuggestions(until = 0) {
  const { entries } = suggested;
  const start = suggestions.children.length;
  const end = Math.min(entries.length, Math.max(start + SUGGESTION_ROWS, until + 1));
  const rows = [];
  for (let i = start; i < end; i++) {
    const entry = entries[i];
    const li = document.createElement("li");
    li.id = `suggestion-${i}`;
    li.setAttribute("role", "option");
    const count = document.createElement("span");
    count.className = "count";
    count.textContent = entry.count.toLocaleString();
    li.append(entry.name, count);
    // keeps the focus in the search box
    li.addEventListener("pointerdown", (e) => e.preventDefault());
    li.addEventListener("click", () => accept(i));
    rows.push(li);
  }
  suggestions.append(...rows);
}

suggestions.addEventListener("scroll", () => {
  const { scrollTop, clientHeight, scrollHeight } = suggestions;
  if (suggested && scrollTop + clientHeight > scrollHeight - 100) showMoreSuggestions();
});

function select(i) {
  if (i >= suggestions.children.length) showMoreSuggestions(i);
  suggestions.children[suggested.selected]?.setAttribute("aria-selected", "false");
  suggested.selected = i;
  const li = suggestions.children[i];
  li.setAttribute("aria-selected", "true");
  search.setAttribute("aria-activedescendant", li.id);
  li.scrollIntoView({ block: "nearest" });
}

/** Adds the suggestion as a pill, and removes its token from the text. */
function accept(i) {
  const { token, entries } = suggested;
  const filter = KINDS[token.kind].filter;
  const { text, caret } = lib.removeToken(search.value, token);
  closeSuggestions();
  setFilters({ title: text, [filter]: [...state.filters[filter], entries[i].id] });
  search.setSelectionRange(caret, caret);
}

search.addEventListener("input", updateSuggestions);
search.addEventListener("focus", updateSuggestions);
search.addEventListener("click", updateSuggestions);
search.addEventListener("blur", closeSuggestions);

search.addEventListener("keydown", (e) => {
  if (suggested) {
    const last = suggested.entries.length - 1;
    if (e.key === "ArrowDown") select(suggested.selected === last ? 0 : suggested.selected + 1);
    else if (e.key === "ArrowUp") select(suggested.selected === 0 ? last : suggested.selected - 1);
    else if (e.key === "Enter" || e.key === "Tab") accept(suggested.selected);
    else if (e.key === "Escape") closeSuggestions();
    else return;
    e.preventDefault();
  } else if (
    e.key === "Backspace" &&
    search.selectionStart === 0 &&
    search.selectionEnd === 0
  ) {
    // removes the last pill
    const { clippers, categories } = state.filters;
    if (categories.length) removeId("categories", categories[categories.length - 1]);
    else if (clippers.length) removeId("clippers", clippers[clippers.length - 1]);
  }
});

// the caret moved to another word
search.addEventListener("keyup", (e) => {
  if (["ArrowLeft", "ArrowRight", "Home", "End"].includes(e.key)) updateSuggestions();
});

// a click in the box, also outside of the text, goes to the text
$("search").addEventListener("click", (e) => {
  if (e.target === e.currentTarget) search.focus();
});

$("filters").addEventListener("reset", (e) => {
  e.preventDefault();
  const { sort, desc } = state.filters;
  setFilters({ ...lib.defaultFilters(), sort, desc });
});

$("filters").addEventListener("submit", (e) => e.preventDefault());

for (const a of document.querySelectorAll("[data-sort]")) {
  a.addEventListener("click", (e) => {
    e.preventDefault();
    setFilters(lib.nextSort(state.filters, a.dataset.sort));
  });
}

// --- Fetch controls

// --- Page size (a preference of the browser, not in the URL)

const pageSizeSelect = $("page-size");
let pageSize = Number(localStorage.getItem(PAGE_SIZE_KEY));
if (!lib.PAGE_SIZES.includes(pageSize)) pageSize = lib.PAGE_SIZES[0];
pageSizeSelect.replaceChildren(...lib.PAGE_SIZES.map((n) => new Option(String(n), String(n))));
pageSizeSelect.value = String(pageSize);
pageSizeSelect.addEventListener("change", () => {
  const size = Number(pageSizeSelect.value);
  const page = lib.pageAfterResize(state.filters.page, pageSize, size);
  pageSize = size;
  localStorage.setItem(PAGE_SIZE_KEY, String(size));
  setFilters({ page }, { keepPage: true });
});

$("fetch-form").addEventListener("submit", (e) => {
  // the same streamer: fetch the new clips without a new page
  if (login && $("user").value.trim().toLowerCase() === login) {
    e.preventDefault();
    update();
  }
});

$("stop").addEventListener("click", () => state.fetching?.abort());
$("load-all").addEventListener("click", loadAll);
$("refresh").addEventListener("click", refresh);

// --- Cache dialog

const dialog = $("cache");

/**
 * The table of the cache, from the counters of the streamers (see
 * saveClips). A streamer without counters is counted first.
 */
async function renderCache() {
  let streamers = await request(store("streamers").getAll());
  const unknown = streamers.filter((s) => s.count === undefined);
  if (unknown.length) {
    for (const s of unknown) await recount(s.id);
    streamers = await request(store("streamers").getAll());
  }
  const rows = [];
  let totalClips = 0;
  let totalBytes = 0;
  for (const streamer of streamers.sort((a, b) => b.fetched - a.fetched)) {
    const { count, bytes } = streamer;
    totalClips += count;
    totalBytes += bytes;

    const tr = document.createElement("tr");
    const name = document.createElement("a");
    name.href = `/${encodeURIComponent(streamer.login)}`;
    name.textContent = streamer.display_name;
    const coverage = streamer.coverage;
    const range = coverage.length
      ? `${formatDate(coverage[0][0])} – ${formatDate(coverage[coverage.length - 1][1])}`
      : "";
    const clear = document.createElement("button");
    clear.type = "button";
    clear.className = "danger small";
    clear.textContent = "Clear";
    clear.addEventListener("click", () => clearStreamer(streamer));
    const cells = [name, count.toLocaleString(), lib.formatBytes(bytes), range, clear];
    cells.forEach((content, i) => {
      const td = document.createElement("td");
      if (i === 1 || i === 2) td.className = "number";
      td.append(content);
      tr.append(td);
    });
    rows.push(tr);
  }
  $("cache-rows").replaceChildren(...rows);
  const plural = streamers.length === 1 ? "streamer" : "streamers";
  $("cache-clips").textContent = totalClips.toLocaleString();
  $("cache-streamers").textContent = `clips of ${streamers.length} ${plural}`;
  $("cache-bytes").textContent = lib.formatBytes(totalBytes);
  const usage = (await navigator.storage?.estimate?.())?.usage;
  $("cache-usage-box").hidden = !usage;
  $("cache-note").hidden = !usage;
  $("cache-usage").textContent = usage ? lib.formatBytes(usage) : "";
}

$("cache-recount").addEventListener("click", async () => {
  const button = $("cache-recount");
  button.disabled = true;
  try {
    for (const s of await request(store("streamers").getAll())) await recount(s.id);
    await renderCache();
  } finally {
    button.disabled = false;
  }
});

function forgetCurrent() {
  state.fetching?.abort();
  state.streamer = null;
  state.clips = new Map();
  changed();
  render();
}

async function clearStreamer(streamer) {
  const count = streamer.count?.toLocaleString() ?? "all the";
  if (!confirm(`Delete the ${count} cached clips of ${streamer.display_name}?`)) return;
  const id = streamer.id;
  if (state.streamer?.id === id) forgetCurrent();
  const keys = await request(byStreamer().getAllKeys(streamerRange(id)));
  await remove("clips", keys);
  await remove("streamers", [id]);
  await renderCache();
}

$("cache-clear-all").addEventListener("click", async () => {
  if (!confirm("Delete all the cached clips?")) return;
  forgetCurrent();
  const tx = db.transaction(["streamers", "clips", "games"], "readwrite");
  for (const name of ["streamers", "clips", "games"]) tx.objectStore(name).clear();
  await complete(tx);
  state.games = new Map();
  changed();
  await renderCache();
});

for (const button of document.querySelectorAll(".cache-open")) {
  button.addEventListener("click", () => {
    dialog.showModal();
    renderCache();
  });
}
$("cache-close").addEventListener("click", () => dialog.close());

/**
 * A click on the backdrop closes the dialog, also in the browsers without
 * `closedby`. The backdrop click has the dialog as its target, and it is
 * outside of the box of the dialog; a selection that starts in the dialog
 * and ends outside of it does not close it.
 */
function closeOnBackdrop(dialog) {
  const outside = (e) => {
    const box = dialog.getBoundingClientRect();
    return (
      e.target === dialog &&
      (e.clientX < box.left || e.clientX > box.right || e.clientY < box.top || e.clientY > box.bottom)
    );
  };
  let downOutside = false;
  dialog.addEventListener("pointerdown", (e) => {
    downOutside = outside(e);
  });
  dialog.addEventListener("click", (e) => {
    if (downOutside && outside(e)) dialog.close();
    downOutside = false;
  });
}
closeOnBackdrop(dialog);
closeOnBackdrop(player);

// --- Start

filtersToForm();
if (login) {
  setBusy(true, { stoppable: false });
  let loaded = false;
  try {
    await loadGames();
    const record = await findStreamer(login);
    if (record) await loadStreamer(record);
    loaded = true;
    setStatus(null);
  } catch (e) {
    setStatus(null);
    showError(`Cannot read the cached clips: ${e.message}`);
  } finally {
    setBusy(false);
    $("status").hidden = $("status-text").textContent === "";
  }
  render();
  if (loaded) update();
} else {
  render();
}
