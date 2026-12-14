// The page of the client: the forms, the clip cards, the search box with
// its pills, and the player and cache dialogs. The data (the cache in
// IndexedDB, the fetch, the sort and the filter) is in a worker (see
// worker.js), so that the page does not stop while it works: the page
// sends it the filters, and it sends back the clips of the page.

import * as lib from "lib";

/**
 * The time from the last change of a filter input to the new view, when
 * the last view was slow (see FAST_VIEW).
 */
const FILTER_DELAY = 100;

/**
 * A view that the worker makes in less time than this (the sort and the
 * filter, in ms) is fast: the next filter input goes to the worker at
 * once, without FILTER_DELAY.
 */
const FAST_VIEW = 10;

/**
 * The time from a change of the filters to the dim cards and the spinner,
 * when the view for them did not come yet.
 */
const STALE_DELAY = 150;

const PAGE_SIZE_KEY = "clipsearch:page-size";

const $ = (id) => document.getElementById(id);
const login = document.body.dataset.login || null;

const state = {
  filters: lib.decodeFilters(new URLSearchParams(location.search).get("f")),
  /** The number of the newest filters; only the view with this seq shows (see sendView). */
  sent: 0,
  /** The last complete view of the worker (see worker.js). */
  view: null,
  /** The names of the clippers (by) and the categories (in) of the pills, by id. */
  names: { by: new Map(), in: new Map() },
};

// --- The worker

/** The worker, or null when the browser cannot start it (see workerFailed). */
let worker = null;
try {
  worker = new Worker(import.meta.resolve("worker"), { type: "module" });
} catch {
  // a browser without module workers
}

/** The calls that wait for their reply, by id: {resolve, reject}. */
const calls = new Map();
let lastCall = 0;

/** Whether the worker sent a message: an error before it is a failed load. */
let workerAlive = false;
/** The worker did not load: no answer comes. */
let workerDead = false;

/** Calls a function of the worker (see `methods` in worker.js). */
function call(method, ...args) {
  if (workerDead || !worker) return Promise.reject(new Error("The worker did not load"));
  return new Promise((resolve, reject) => {
    const id = ++lastCall;
    calls.set(id, { resolve, reject });
    worker.postMessage({ type: "call", id, method, args });
  });
}

/** Calls a function of the worker without its result; a failure shows as the error. */
const send = (method, ...args) =>
  call(method, ...args).catch((e) => {
    if (!workerDead) showError(e.message);
  });

worker?.addEventListener("message", ({ data }) => {
  workerAlive = true;
  if (data.type === "view") {
    showView(data);
  } else if (data.type === "reply") {
    // none after workerFailed
    const pending = calls.get(data.id);
    if (!pending) return;
    const { resolve, reject } = pending;
    calls.delete(data.id);
    if ("error" in data) reject(new Error(data.error));
    else resolve(data.result);
  } else if (data.type === "busy") {
    setBusy(data.busy, data.stoppable);
  } else if (data.type === "status") {
    setStatus(data.text);
  } else if (data.type === "error") {
    showError(data.message);
  }
});

// The back-forward cache freezes the worker of a page that it keeps, also
// in a transaction: then the IndexedDB of the other pages waits until that
// page goes. A terminated worker ends its transactions and its fetch; a
// page that comes back from the cache loads again, with a new worker.
addEventListener("pagehide", () => worker?.terminate());
addEventListener("pageshow", (e) => {
  if (e.persisted) location.reload();
});

worker?.addEventListener("error", (e) => {
  if (workerAlive) return showError(`The client does not work: ${e.message}`);
  workerFailed();
});

/** The worker did not load (or did not start), and no answer comes. */
function workerFailed() {
  workerDead = true;
  showError("The client does not work: its worker did not start. Reload the page, or use a newer browser.");
  setStatus(null);
  setBusy(false, false);
  // the fetch form still opens the page of another streamer
  for (const id of ["load-all", "refresh"]) $(id).disabled = true;
  clearTimeout(filterTimer);
  clearTimeout(staleTimer);
  setStale(false, false);
  $("cards").removeAttribute("aria-busy");
  for (const { reject } of calls.values()) reject(new Error("The worker did not load"));
  calls.clear();
}

// --- Status

/** A fetch (`stoppable`) or a read of the cache runs; the buttons wait. */
function setBusy(busy, stoppable) {
  if (busy && stoppable) navigator.storage?.persist?.();
  $("spinner").hidden = !busy;
  $("stop").hidden = !busy || !stoppable;
  $("status").hidden = !busy && $("status-text").textContent === "";
  for (const id of ["fetch-button", "load-all", "refresh"]) $(id).disabled = busy;
}

function setStatus(text) {
  $("status").hidden = text === null && $("spinner").hidden;
  $("status-text").textContent = text ?? "";
}

function showError(message) {
  $("error").hidden = message === null;
  $("error").textContent = message ?? "";
}

const formatDate = (unix) => new Date(unix * 1000).toLocaleDateString();

// --- Render

let filterTimer = null;
let staleTimer = null;

/**
 * Sends the filters to the worker, which sends the view for them (and
 * again when the clips change). When the view does not come in
 * STALE_DELAY, the cards dim and the spinner shows.
 */
function sendView() {
  clearTimeout(filterTimer);
  if (workerDead) return renderControls();
  state.sent++;
  worker?.postMessage({ type: "view", seq: state.sent, filters: state.filters, pageSize });
  $("cards").setAttribute("aria-busy", "true");
  renderControls();
  clearTimeout(staleTimer);
  staleTimer = setTimeout(() => setStale(true, true), STALE_DELAY);
}

/** The time of the worker for the last complete view (ms; see FAST_VIEW). */
let viewTime = Infinity;

/**
 * A new view at once when the last view was fast, else after
 * FILTER_DELAY, again from the start at each call.
 */
function sendViewAfterInput() {
  if (workerDead) return;
  if (viewTime < FAST_VIEW) return sendView();
  // the filters changed: the cards and the views for the old filters are old
  state.sent++;
  $("cards").setAttribute("aria-busy", "true");
  clearTimeout(filterTimer);
  filterTimer = setTimeout(sendView, FILTER_DELAY);
}

/** Dims the cards (`dim`), shows the spinner of the list (`spin`). */
function setStale(dim, spin) {
  $("cards").classList.toggle("stale", dim);
  $("list-spinner").hidden = !spin;
}

/**
 * Shows a view of the worker, when it is for the newest filters. A
 * partial view has only the cards; the counts and the pager wait for the
 * complete view.
 */
function showView(view) {
  if (view.seq !== state.sent) return;
  if (view.partial) {
    renderCards(view.clips);
    clearTimeout(staleTimer);
    setStale(false, true);
    return;
  }
  clearTimeout(staleTimer);
  setStale(false, false);
  $("cards").removeAttribute("aria-busy");
  viewTime = view.time;
  state.view = view;
  render();
}

function render() {
  const view = state.view;
  if (!view) return;
  const streamer = view.streamer;
  $("clips").hidden = !streamer;
  $("cache-start").hidden = Boolean(streamer);
  if (!streamer) return;
  for (const [id, name] of view.names.clippers) state.names.by.set(id, name);
  for (const [id, name] of view.names.categories) state.names.in.set(id, name);

  $("total").textContent = view.total.toLocaleString();
  $("shown").textContent = view.shown.toLocaleString();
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

  renderCards(view.clips);
  for (const pager of document.querySelectorAll(".pager")) renderPager(pager, view.page, view.last);
  checkWrap();
  renderControls();
}

/** The parts of the page that only the filters change: the pills, the sort links. */
function renderControls() {
  const f = state.filters;
  renderPills();
  $("clear-filters").disabled = !lib.hasFilters(f);
  const { sort, desc } = lib.effectiveSort(f);
  for (const a of document.querySelectorAll("[data-sort]")) {
    const active = a.dataset.sort === sort;
    a.classList.toggle("active", active);
    a.querySelector(".sort-mark").textContent = active ? (desc ? " ▼" : " ▲") : "";
  }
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
    state.names.in.set(entry.clip.game, entry.clip.category);
    setFilters({ categories: [entry.clip.game] });
  });
  $$(".clipper").addEventListener("click", (e) => {
    e.preventDefault();
    state.names.by.set(entry.clip.creator_id, entry.clip.creator_name);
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
  set($$(".category"), "textContent", clip.category);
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
 * and the view can wait FILTER_DELAY (see sendViewAfterInput).
 */
function setFilters(changes, { keepPage = false, input = false } = {}) {
  Object.assign(state.filters, changes);
  if (!keepPage) state.filters.page = 1;
  writeUrl();
  if (input) {
    sendViewAfterInput();
  } else {
    filtersToForm();
    sendView();
  }
}

$("filters").addEventListener("input", () => {
  const changes = {};
  for (const [key, input] of Object.entries(inputs)) changes[key] = input.value;
  setFilters(changes, { input: true });
});

// --- The pills and the suggestions of the search box

/** The filter of each kind of token (see lib.activeToken). */
const KINDS = {
  by: { filter: "clippers" },
  in: { filter: "categories" },
};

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
      pill("by", state.names.by.get(id) ?? id, () => removeId("clippers", id)),
    ),
    ...f.categories.map((id) =>
      pill("in", state.names.in.get(id) ?? id, () => removeId("categories", id)),
    ),
  );
}

/** The open list of suggestions: the token, the entries and the selected one. */
let suggested = null;

/** The number of the newest request of suggestions (see updateSuggestions). */
let suggestSeq = 0;
/** Whether a request of suggestions waits for its answer. */
let suggesting = false;
/**
 * The request of suggestions during which Enter or Tab came (0: none):
 * its first suggestion is accepted when it comes. A newer request (more
 * input) discards it.
 */
let acceptFirst = 0;

function closeSuggestions() {
  suggestSeq++;
  suggesting = false;
  suggestions.removeAttribute("aria-busy");
  acceptFirst = 0;
  suggested = null;
  suggestions.hidden = true;
  search.setAttribute("aria-expanded", "false");
  search.removeAttribute("aria-activedescendant");
}

/**
 * Shows the suggestions for the token at the caret, or closes them: the
 * clippers or the categories of the clips that pass the other filters
 * (the ranges, the title without the token and the pills of the other
 * kind; not the pills of the same kind, because a clip can have any of
 * them), with their number of clips. The worker makes them; a newer
 * request or a close discards the answer of an older one.
 */
async function updateSuggestions() {
  const token =
    document.activeElement === search ? lib.activeToken(search.value, search.selectionStart) : null;
  if (!token) return closeSuggestions();
  const seq = ++suggestSeq;
  // the open list removes the token at its new place (see accept)
  if (suggested?.token.kind === token.kind) suggested.token = token;
  const filter = KINDS[token.kind].filter;
  const filters = {
    ...state.filters,
    title: lib.removeToken(search.value, token).text,
    [filter]: [],
    page: 1,
  };
  let entries;
  suggesting = true;
  suggestions.setAttribute("aria-busy", "true");
  try {
    entries = await call("suggest", {
      kind: token.kind,
      filters,
      query: token.query,
      taken: state.filters[filter],
    });
  } catch {
    entries = [];
  }
  if (seq !== suggestSeq) return;
  suggesting = false;
  suggestions.removeAttribute("aria-busy");
  if (entries.length === 0) return closeSuggestions();
  suggested = { token, entries, selected: 0 };
  suggestions.replaceChildren();
  suggestions.scrollTop = 0;
  showMoreSuggestions();
  suggestions.hidden = false;
  search.setAttribute("aria-expanded", "true");
  select(0);
  if (acceptFirst === seq) accept(0);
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
  state.names[token.kind].set(entries[i].id, entries[i].name);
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
  // the keys of an input method
  if (e.isComposing) return;
  if (suggesting && (e.key === "Enter" || e.key === "Tab")) {
    // the open list can be for an older text
    e.preventDefault();
    acceptFirst = suggestSeq;
  } else if (suggesting && e.key === "Escape") {
    e.preventDefault();
    closeSuggestions();
  } else if (suggested) {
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

// --- Fetch controls

/** Starts a fetch of the worker; the buttons wait at once, not after the answer of the worker. */
function startFetch(method) {
  setBusy(true, true);
  setStatus("Fetching clips…");
  call(method).catch((e) => {
    setStatus(null);
    setBusy(false, true);
    showError(e.message);
  });
}

$("fetch-form").addEventListener("submit", (e) => {
  // the same streamer: fetch the new clips without a new page
  // without the worker, the form opens the page again
  if (login && worker && !workerDead && $("user").value.trim().toLowerCase() === login) {
    e.preventDefault();
    startFetch("update");
  }
});

$("stop").addEventListener("click", () => send("stop"));
$("load-all").addEventListener("click", () => startFetch("loadAll"));
$("refresh").addEventListener("click", () => startFetch("refresh"));

// --- Cache dialog

const dialog = $("cache");

/** The table of the cache, from the counters of the streamers (see saveClips in worker.js). */
async function renderCache() {
  const streamers = await call("streamers");
  const rows = [];
  let totalClips = 0;
  let totalBytes = 0;
  // the largest first; equal sizes by login
  streamers.sort(
    (a, b) => b.bytes - a.bytes || (a.login < b.login ? -1 : a.login > b.login ? 1 : 0),
  );
  for (const streamer of streamers) {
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
    await call("recount");
    await renderCache();
  } catch (e) {
    showFailure(e);
  } finally {
    button.disabled = false;
  }
});

/** A failure of the worker in the dialog shows as the error. */
const showFailure = (e) => showError(e.message);

function clearStreamer(streamer) {
  const count = streamer.count?.toLocaleString() ?? "all the";
  if (!confirm(`Delete the ${count} cached clips of ${streamer.display_name}?`)) return;
  call("clear", streamer.id).then(renderCache).catch(showFailure);
}

$("cache-clear-all").addEventListener("click", () => {
  if (!confirm("Delete all the cached clips?")) return;
  call("clearAll").then(renderCache).catch(showFailure);
});

for (const button of document.querySelectorAll(".cache-open")) {
  button.addEventListener("click", () => {
    dialog.showModal();
    renderCache().catch(showFailure);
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
sendView();
// the buttons wait at once, not after the answer of the worker
if (login) {
  setBusy(true, false);
  setStatus("Loading cached clips…");
}
if (worker) send("start", login);
else workerFailed();
