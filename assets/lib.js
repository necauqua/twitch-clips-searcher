// The functions of the client without the DOM, IndexedDB or messages: the
// filters and their compact form in the URL, the search, the sort and the
// sorted list of the clips (ClipList), the pages, and the time ranges of the
// cache. Node tests them (tests/lib.test.mjs).

/** The choices of the number of clips on one page; the first is the default. */
export const PAGE_SIZES = [10, 25, 50, 100];

/** The sort keys of the `f` parameter (see encodeFilters). */
export const SORT_KEYS = {
  t: "title",
  d: "duration",
  v: "views",
  g: "category",
  c: "clipper",
  a: "date",
};

/** The sort keys that sort in descending order at the first click. */
export const DESC_FIRST = new Set(["d", "v", "a"]);

/**
 * The filters with no effect. The numbers and the dates are the strings of
 * their inputs (a date is the value of a datetime-local input, in local
 * time). `categories` are game ids ("" for clips without a category) and
 * `clippers` are user ids: a clip must have one of them (empty: any).
 * `sort` is a key of SORT_KEYS or null (the default sort: newest first,
 * see effectiveSort).
 */
export function defaultFilters() {
  return {
    title: "",
    categories: [],
    clippers: [],
    from: "",
    to: "",
    dmin: "",
    dmax: "",
    vmin: "",
    vmax: "",
    sort: null,
    desc: false,
    page: 1,
  };
}

// "2024-05-06T13:45" <-> "202405061345", or "20240506" at midnight
function dateToCompact(date) {
  const m = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})/.exec(date);
  if (!m) return null;
  const compact = m.slice(1).join("");
  return compact.endsWith("0000") ? compact.slice(0, 8) : compact;
}

function compactToDate(compact) {
  const m = /^(\d{4})(\d{2})(\d{2})(?:(\d{2})(\d{2}))?$/.exec(compact);
  if (!m) return "";
  return `${m[1]}-${m[2]}-${m[3]}T${m[4] ?? "00"}:${m[5] ?? "00"}`;
}

/**
 * The filters as the compact value of the `f` URL parameter: a sigil and a
 * value for each filter that has an effect, in this order:
 *
 * - `d10-30` duration from 10 to 30 s (`d10-`, `d-30` for one side)
 * - `v1000-` views (like the duration)
 * - `g509658,21779` categories (game ids; `_` for clips without a category)
 * - `c12345,678` clippers (user ids)
 * - `a20240501`, `b202405061345` from and to (local time, minutes optional)
 * - `sv` sort key (SORT_KEYS), uppercase for descending (`sV`)
 * - `p3` page
 * - `~` and the title search: the rest of the value
 *
 * For example `d10-30sV~funny`.
 */
export function encodeFilters(f) {
  let out = "";
  if (f.dmin !== "" || f.dmax !== "") out += `d${f.dmin}-${f.dmax}`;
  if (f.vmin !== "" || f.vmax !== "") out += `v${f.vmin}-${f.vmax}`;
  if (f.categories.length) out += `g${f.categories.map((id) => id || "_").join(",")}`;
  if (f.clippers.length) out += `c${f.clippers.join(",")}`;
  const from = dateToCompact(f.from);
  if (from) out += `a${from}`;
  const to = dateToCompact(f.to);
  if (to) out += `b${to}`;
  if (f.sort) out += `s${f.desc ? f.sort.toUpperCase() : f.sort}`;
  if (f.page > 1) out += `p${f.page}`;
  if (f.title !== "") out += `~${f.title}`;
  return out;
}

const TOKEN =
  /^(?:([dv])(\d*)-(\d*)|([gc])((?:\d+|_)(?:,(?:\d+|_))*)|([ab])(\d{12}|\d{8})|s([a-zA-Z])|p(\d+)|~([^]*))/;

/** The filters of an `f` URL parameter; it stops at the first bad part. */
export function decodeFilters(value) {
  const f = defaultFilters();
  let rest = value ?? "";
  while (rest) {
    const m = TOKEN.exec(rest);
    if (!m) break;
    rest = rest.slice(m[0].length);
    const [, range, min, max, id, idValue, date, dateValue, sort, page, title] = m;
    if (range) {
      f[`${range}min`] = min;
      f[`${range}max`] = max;
    } else if (id === "g") {
      f.categories = [...new Set(idValue.split(",").map((v) => (v === "_" ? "" : v)))];
    } else if (id === "c") {
      f.clippers = [...new Set(idValue.split(",").filter((v) => v !== "_"))];
    } else if (date) {
      f[date === "a" ? "from" : "to"] = compactToDate(dateValue);
    } else if (sort) {
      const key = sort.toLowerCase();
      if (key in SORT_KEYS) {
        f.sort = key;
        f.desc = sort !== key;
      }
    } else if (page) {
      f.page = Math.max(1, Number(page));
    } else if (title !== undefined) {
      f.title = title;
    }
  }
  return f;
}

/** The Unix time of the value of a datetime-local input, or null. */
export function localToUnix(value) {
  if (!value) return null;
  const ms = new Date(value).getTime();
  return Number.isNaN(ms) ? null : Math.floor(ms / 1000);
}

function number(value) {
  if (value === "" || value === null || value === undefined) return null;
  const n = Number(value);
  return Number.isNaN(n) ? null : n;
}

/**
 * A text for the search: compatibility forms (full-width letters,
 * ligatures) to their plain letters, without accents, in lowercase.
 */
export function normalize(text) {
  return text.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase();
}

// The keys of the search and of the sort are made once for each clip
// object, in properties with symbol keys: they are faster than a WeakMap,
// and IndexedDB does not keep them (structured clone skips symbol keys).
const TITLE_SEARCH = Symbol("title search");
const TITLE_SORT = Symbol("title sort");
const CLIPPER_SORT = Symbol("clipper sort");

/** The normalized title of a clip, for the search. */
export function titleKey(clip) {
  return (clip[TITLE_SEARCH] ??= normalize(clip.title));
}

const padNumbers = (text) => text.replace(/\d+/g, (digits) => digits.padStart(12, "0"));

/**
 * The key of a text for the text sorts: normalized, with each number
 * padded with zeros, so that "clip 2" comes before "clip 10".
 */
export function sortKey(text) {
  return padNumbers(normalize(text));
}

const titleSortKey = (clip) => (clip[TITLE_SORT] ??= padNumbers(titleKey(clip)));

/** The sort keys of the clipper names, by name (many clips have the same clipper). */
const clipperKeys = new Map();

function clipperSortKey(clip) {
  let key = clip[CLIPPER_SORT];
  if (key === undefined) {
    key = clipperKeys.get(clip.creator_name);
    if (key === undefined) clipperKeys.set(clip.creator_name, (key = sortKey(clip.creator_name)));
    clip[CLIPPER_SORT] = key;
  }
  return key;
}

/**
 * Makes the search and sort keys of a clip, so that the first search or
 * sort does not make them for all the clips.
 */
export function prepareKeys(clip) {
  titleSortKey(clip);
  clipperSortKey(clip);
}

/**
 * The terms of a title search: words and `"phrases"` that the title must
 * have, and `-words` and `-"phrases"` that it must not have. A quote
 * without its end goes to the end of the text. Normalized (see normalize).
 * A word that starts with "by:" or "in:" is not a term: it is a clipper or
 * a category that the user is typing (see activeToken).
 */
export function parseQuery(text) {
  const include = [];
  const exclude = [];
  const TERM = /(-?)(?:"([^"]*)"?|(\S+))/g;
  for (const [, minus, phrase, word] of normalize(text).matchAll(TERM)) {
    const term = (phrase ?? word).trim();
    // also a lone "-", which is no term
    if (!term || (!minus && term === "-")) continue;
    if (word !== undefined && TOKEN_KINDS.test(word)) continue;
    (minus ? exclude : include).push(term);
  }
  return { include, exclude };
}

const TOKEN_KINDS = /^(?:by|in):/;

/**
 * The "by:" (clipper) or "in:" (category) token of the search text at the
 * caret, or null: {kind: "by" | "in", query, start, end}. `query` is the
 * text after the colon, `start` and `end` are the bounds of the token in
 * the text (to the end of the word at the caret). A category name can
 * have spaces, a login not.
 */
export function activeToken(text, caret) {
  const before = text.slice(0, caret);
  const marker = /(?:^|\s)(by|in):/gi;
  let found = null;
  for (const m of before.matchAll(marker)) found = m;
  if (!found) return null;
  const kind = found[1].toLowerCase();
  const start = found.index + found[0].length - kind.length - 1;
  const end = caret + /^\S*/.exec(text.slice(caret))[0].length;
  const query = text.slice(start + kind.length + 1, end);
  if (kind === "by" && /\s/.test(query)) return null;
  return { kind, query, start, end };
}

/**
 * The entries for a token query (see activeToken), up to `limit`: first
 * the entries whose name starts with the query, then the ones that have it.
 * `entries` are {id, key, count}, sorted by count, most first; `key` is
 * the normalized name. The ids in `taken` are not in the result.
 */
export function suggest(entries, query, taken = new Set(), limit = Infinity) {
  const q = normalize(query).trim();
  const starts = [];
  const contains = [];
  for (const entry of entries) {
    if (taken.has(entry.id)) continue;
    const at = entry.key.indexOf(q);
    if (at === 0) {
      starts.push(entry);
      if (starts.length === limit) break;
    } else if (at > 0 && contains.length < limit) {
      contains.push(entry);
    }
  }
  return [...starts, ...contains].slice(0, limit);
}

/**
 * The text without the token (see activeToken), with one space between
 * the words before and after it, and the place of the caret there.
 */
export function removeToken(text, token) {
  const before = text.slice(0, token.start).trimEnd();
  const after = text.slice(token.end).trimStart();
  const caret = before ? before.length + 1 : 0;
  if (before && after) return { text: `${before} ${after}`, caret };
  return { text: before ? `${before} ` : after, caret };
}

/**
 * The entries of lib.suggest for the clips: each id (`idOf`) with its
 * name (`nameOf`) and its number of clips, most clips first.
 */
export function suggestionEntries(clips, idOf, nameOf) {
  const entries = new Map();
  for (const c of clips) {
    const id = idOf(c);
    const entry = entries.get(id);
    if (entry) entry.count++;
    else entries.set(id, { id, name: nameOf(c), count: 1 });
  }
  const list = [...entries.values()];
  for (const entry of list) entry.key = normalize(entry.name);
  return list.sort((a, b) => b.count - a.count || compareText(a.name, b.name));
}

/** Whether filters other than the sort and the page have an effect. */
export function hasFilters(f) {
  const { sort, desc, page, ...rest } = defaultFilters();
  return Object.keys(rest).some((key) => JSON.stringify(f[key]) !== JSON.stringify(rest[key]));
}

/** The duration of a clip as m:ss. */
export function formatDuration(seconds) {
  const s = Math.round(seconds);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** Whether a normalized title matches the terms of parseQuery. */
export function matchesQuery(key, { include, exclude }) {
  return include.every((t) => key.includes(t)) && !exclude.some((t) => key.includes(t));
}

/** The clips that pass the filters, in the same order. */
export function applyFilters(clips, f) {
  return clips.filter(clipFilter(f));
}

/** The function that tells if a clip passes the filters. */
export function clipFilter(f) {
  const base = baseFilter(f);
  const title = titleFilter(f);
  if (!base) return title ?? (() => true);
  if (!title) return base;
  return (c) => base(c) && title(c);
}

/**
 * The values of the filters other than the title search: the bounds as
 * numbers (null: no bound), and the categories and the clippers as sets.
 */
function baseBounds(f) {
  return {
    from: localToUnix(f.from),
    to: localToUnix(f.to),
    dmin: number(f.dmin),
    dmax: number(f.dmax),
    vmin: number(f.vmin),
    vmax: number(f.vmax),
    categories: new Set(f.categories),
    clippers: new Set(f.clippers),
  };
}

/**
 * A key of the filters other than the title search: equal for filters
 * that let the same clips pass these filters.
 */
export function baseFilterKey(f) {
  const { categories, clippers, ...bounds } = baseBounds(f);
  return JSON.stringify([Object.values(bounds), [...categories].sort(), [...clippers].sort()]);
}

/**
 * The function that tells if a clip passes the filters other than the
 * title search (date, duration, views, categories, clippers), or null
 * when they have no effect. These are the first pass of the filters, so
 * that the title search (titleFilter) examines only the clips that pass
 * them.
 */
export function baseFilter(f) {
  const { from, to, dmin, dmax, vmin, vmax, categories, clippers } = baseBounds(f);
  const none = [from, to, dmin, dmax, vmin, vmax].every((bound) => bound === null);
  if (none && categories.size === 0 && clippers.size === 0) return null;
  return (c) =>
    (categories.size === 0 || categories.has(c.game)) &&
    (clippers.size === 0 || clippers.has(c.creator_id)) &&
    (from === null || c.created >= from) &&
    (to === null || c.created <= to) &&
    (dmin === null || c.duration >= dmin) &&
    (dmax === null || c.duration <= dmax) &&
    (vmin === null || c.views >= vmin) &&
    (vmax === null || c.views <= vmax);
}

/**
 * The function that tells if a clip passes the title search, or null when
 * it has no effect.
 */
export function titleFilter(f) {
  const query = parseQuery(f.title);
  if (query.include.length === 0 && query.exclude.length === 0) return null;
  return (c) => matchesQuery(titleKey(c), query);
}

/**
 * Whether the terms of parseQuery `query` let only clips pass that the
 * terms `old` let pass too, so that a filter of the clips of `old` is
 * enough: each include term of `old` is in an include term of `query`,
 * and each exclude term of `old` has an exclude term of `query` in it.
 * For example "omega" narrows "omeg", and "-f" narrows "-fa".
 */
export function narrows(query, old) {
  return (
    old.include.every((t) => query.include.some((u) => u.includes(t))) &&
    old.exclude.every((t) => query.exclude.some((u) => t.includes(u)))
  );
}

/**
 * The clips of one page of the clips that pass the filters, in the order of
 * `clips`: {clips, shown, page, last}, where `shown` is the number of the
 * clips that pass, `page` is the page of the filters but not before the
 * first or after the last page, and `last` is the last page. Options:
 * `early` gets the clips of the page and the index in `clips` after the
 * last of them, before the end of the scan; `test` is the filter function
 * (default: all the filters), when `clips` already passed some of them;
 * `matched` is an array that gets all the clips that pass.
 */
export function pageOf(clips, f, size, { early = null, test = clipFilter(f), matched = null } = {}) {
  const wanted = Math.max(1, f.page);
  let start = (wanted - 1) * size;
  let found = [];
  let shown = 0;
  for (let i = 0; i < clips.length; i++) {
    const c = clips[i];
    if (!test(c)) continue;
    matched?.push(c);
    if (shown >= start && shown < start + size) {
      found.push(c);
      if (found.length === size) early?.(found, i + 1);
    }
    shown++;
  }
  const last = lastPage(shown, size);
  const page = Math.min(wanted, last);
  if (page !== wanted) {
    // the page is after the last page: the clips of the last page
    start = (page - 1) * size;
    found = (matched ?? clips.filter(test)).slice(start, start + size);
  }
  return { clips: found, shown, page, last };
}

/** The sort of the filters: without a key, by date, newest first. */
export function effectiveSort(f) {
  return f.sort ? { sort: f.sort, desc: f.desc } : { sort: "a", desc: true };
}

/**
 * The sort after a click on the header of `key`: the other direction for
 * the current key, else the first direction of the key. The default sort
 * has no key, so that it is not in the URL.
 */
export function nextSort(f, key) {
  const current = effectiveSort(f);
  const desc = key === current.sort ? !current.desc : DESC_FIRST.has(key);
  return key === "a" && desc ? { sort: null, desc: false } : { sort: key, desc };
}

const collator = new Intl.Collator(undefined, { sensitivity: "base", numeric: true });

/**
 * Compares two texts like the text sorts, for short lists (it is slower
 * than sortKey for many texts).
 */
export const compareText = collator.compare;

/**
 * Sorts the clips in place (see effectiveSort). `games` maps the game ids
 * to their names.
 */
export function sortClips(clips, f, games) {
  return clips.sort(clipComparator(f, games));
}

/**
 * The compare function of the sort of the filters (see effectiveSort).
 * `games` maps the game ids to their names.
 */
export function clipComparator(f, games) {
  const { sort, desc } = effectiveSort(f);
  const text = (get) => (a, b) => get(a).localeCompare(get(b));
  const num = (get) => (a, b) => get(a) - get(b);
  const gameKeys = new Map();
  const gameKey = (id) => {
    let key = gameKeys.get(id);
    if (key === undefined) gameKeys.set(id, (key = sortKey(games.get(id) ?? "")));
    return key;
  };
  const compare = {
    t: text(titleSortKey),
    d: num((c) => c.duration),
    v: num((c) => c.views),
    g: text((c) => gameKey(c.game)),
    c: text(clipperSortKey),
    a: num((c) => c.created),
  };
  const by = compare[sort];
  const directed = desc ? (a, b) => by(b, a) : by;
  // the id orders equal clips (in the two directions), so that each sort
  // of the same clips gives the same order (also a merge, see updateSorted)
  return (a, b) => directed(a, b) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}

/**
 * The clips of a streamer by id, and the clips sorted by one sort. A new
 * sort sorts all the clips; else the clips that came and went since the
 * last call of `sorted` change the sorted list with one merge (see
 * updateSorted).
 */
export class ClipList {
  #byId = new Map();
  #key = null;
  #list = [];
  #added = [];
  #removed = new Set();

  get size() {
    return this.#byId.size;
  }

  get(id) {
    return this.#byId.get(id);
  }

  values() {
    return this.#byId.values();
  }

  /** Adds clips; a clip with the id of another one replaces it. */
  add(clips) {
    for (const clip of clips) {
      const old = this.#byId.get(clip.id);
      if (old === clip) continue;
      if (old) this.#removed.add(old);
      this.#byId.set(clip.id, clip);
      // a deleted clip that comes again is still in the sorted or the added clips
      if (!this.#removed.delete(clip)) this.#added.push(clip);
    }
  }

  /** Removes the clips with these ids. */
  delete(ids) {
    for (const id of ids) {
      const old = this.#byId.get(id);
      if (!old) continue;
      this.#removed.add(old);
      this.#byId.delete(id);
    }
  }

  /**
   * The next call of `sorted` sorts all the clips (the keys of the sort
   * changed), when `test` (if given) gives true for the name of the sort.
   */
  resort(test = () => true) {
    if (this.#key !== null && test(this.#key)) this.#key = null;
  }

  /** All the clips, sorted by `compare`; `key` is the name of the sort. */
  sorted(key, compare) {
    if (this.#key !== key) {
      this.#list = [...this.#byId.values()].sort(compare);
      this.#key = key;
    } else if (this.#added.length || this.#removed.size) {
      this.#list = updateSorted(this.#list, this.#added, this.#removed, compare);
    } else {
      return this.#list;
    }
    this.#added = [];
    this.#removed = new Set();
    return this.#list;
  }
}

/**
 * The clips of `sorted` (sorted by `compare`) without the clips in the
 * set `removed` and with the clips of `added`, sorted: one sort of the
 * added clips and one merge, not a sort of all the clips. Of equal clips,
 * the clips of `sorted` come first. It does not change `sorted`.
 */
export function updateSorted(sorted, added, removed, compare) {
  const kept = removed.size ? sorted.filter((c) => !removed.has(c)) : sorted;
  const extra = (removed.size ? added.filter((c) => !removed.has(c)) : [...added]).sort(compare);
  if (extra.length === 0) return kept === sorted ? [...sorted] : kept;
  const out = new Array(kept.length + extra.length);
  let i = 0;
  let j = 0;
  let k = 0;
  while (i < kept.length && j < extra.length) {
    out[k++] = compare(extra[j], kept[i]) < 0 ? extra[j++] : kept[i++];
  }
  while (i < kept.length) out[k++] = kept[i++];
  while (j < extra.length) out[k++] = extra[j++];
  return out;
}

/** The number of the last page for this many clips (at least 1). */
export function lastPage(count, size) {
  return Math.max(1, Math.ceil(count / size));
}

/** The page with the first clip of `page` after a change of the page size. */
export function pageAfterResize(page, oldSize, newSize) {
  return Math.floor(((page - 1) * oldSize) / newSize) + 1;
}

/** The page numbers that the pager shows: up to `count` around the current page. */
export function pageNums(current, last, count = 5) {
  if (last <= 1) return [];
  const first = Math.min(Math.max(1, current - Math.floor(count / 2)), Math.max(1, last - count + 1));
  const pages = [];
  for (let page = first; page <= last && pages.length < count; page++) pages.push(page);
  return pages;
}

// The time ranges of the cache: sorted lists of [start, end] in Unix
// seconds, without overlaps.

/** The intervals with one more, merged with the ones it touches. */
export function addInterval(intervals, [start, end]) {
  const out = [];
  let merged = [start, end];
  for (const [s, e] of intervals) {
    if (e < merged[0] - 1 || s > merged[1] + 1) {
      out.push([s, e]);
    } else {
      merged = [Math.min(s, merged[0]), Math.max(e, merged[1])];
    }
  }
  out.push(merged);
  return out.sort((a, b) => a[0] - b[0]);
}

/** The parts of [from, to] that the intervals do not cover, newest first. */
export function gaps(intervals, from, to) {
  const out = [];
  let end = to;
  for (const [s, e] of [...intervals].sort((a, b) => b[0] - a[0])) {
    if (e < from) break;
    if (s > end) continue;
    if (e < end) out.push([Math.max(e, from), end]);
    end = Math.min(end, s);
    if (end <= from) break;
  }
  if (end > from) out.push([from, end]);
  return out.filter(([s, e]) => e > s);
}

/**
 * Twitch can show a clip some time after it was made, so an update fetches
 * this much time before the end of the cache again.
 */
export const UPDATE_OVERLAP = 3600;

/**
 * The ranges of an update: all the time from the start of the cache to now
 * that the cache does not cover (also the last hour of the cache again).
 * With an empty cache, all the time.
 */
export function updateRanges(coverage, now) {
  if (coverage.length === 0) return [[0, now]];
  const oldest = coverage[0][0];
  const newest = coverage[coverage.length - 1][1];
  const recent = Math.max(oldest, Math.min(newest, now) - UPDATE_OVERLAP);
  return [[recent, now], ...gaps(coverage, oldest, recent)];
}

/** The ranges of "Load all clips": all the time that the cache does not cover. */
export function missingRanges(coverage, now) {
  return gaps(coverage, 0, now);
}

const isHighSurrogate = (unit) => unit >= 0xd800 && unit < 0xdc00;
const isLowSurrogate = (unit) => unit >= 0xdc00 && unit < 0xe000;

/** The number of bytes of a text in UTF-8, without the encoding. */
export function utf8Length(text) {
  let bytes = 0;
  for (let i = 0; i < text.length; i++) {
    const unit = text.charCodeAt(i);
    if (unit < 0x80) bytes += 1;
    else if (unit < 0x800) bytes += 2;
    else if (isHighSurrogate(unit) && isLowSurrogate(text.charCodeAt(i + 1))) {
      // a surrogate pair: one character of 4 bytes
      bytes += 4;
      i++;
    } else bytes += 3; // also a lone surrogate, which becomes U+FFFD
  }
  return bytes;
}

/**
 * The approximate size of a cached clip: its JSON in UTF-8 (IndexedDB
 * keeps another encoding, and its indexes and compression change the
 * size on the disk).
 */
export function clipBytes(clip) {
  return utf8Length(JSON.stringify(clip));
}

/**
 * The message of a failed fetch, from its HTTP status (the server does not
 * send the cause).
 */
export function fetchErrorMessage(status) {
  if (status === 404) return "There is no Twitch user with this name.";
  if (status === 400) return "The request is not valid.";
  return `Twitch is not available now (${status}). Try again later.`;
}

/** A number of bytes for people. */
export function formatBytes(bytes) {
  const units = ["B", "KB", "MB", "GB"];
  let i = 0;
  while (bytes >= 1024 && i < units.length - 1) {
    bytes /= 1024;
    i++;
  }
  return `${i === 0 ? bytes : bytes.toFixed(1)} ${units[i]}`;
}
