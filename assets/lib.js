// The pure functions of the client: the filters and their compact form in
// the URL, the sort, the pages, and the time ranges of the cache. No DOM, so
// that node can test them (tests/lib.test.mjs).

/** The clips on one page of the table. */
export const PAGE_SIZE = 100;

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
 * time). `category` is a game id ("" for clips without a category) or null
 * for any; `clipper` is a user id or null. `sort` is a key of SORT_KEYS or
 * null (the default sort: newest first, see effectiveSort).
 */
export function defaultFilters() {
  return {
    title: "",
    category: null,
    clipper: null,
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
 * - `g509658` category (game id; `g_` for clips without a category)
 * - `c12345` clipper (user id)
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
  if (f.category !== null) out += `g${f.category === "" ? "_" : f.category}`;
  if (f.clipper !== null) out += `c${f.clipper}`;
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
  /^(?:([dv])(\d*)-(\d*)|([gc])(\d+|_)|([ab])(\d{12}|\d{8})|s([a-zA-Z])|p(\d+)|~([^]*))/;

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
      f.category = idValue === "_" ? "" : idValue;
    } else if (id === "c" && idValue !== "_") {
      f.clipper = idValue;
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

/**
 * The key of a text for the text sorts: normalized, with each number
 * padded with zeros, so that "clip 2" comes before "clip 10".
 */
export function sortKey(text) {
  return normalize(text).replace(/\d+/g, (digits) => digits.padStart(12, "0"));
}

/**
 * The terms of a title search: words and `"phrases"` that the title must
 * have, and `-words` and `-"phrases"` that it must not have. A quote
 * without its end goes to the end of the text. Normalized (see normalize).
 */
export function parseQuery(text) {
  const include = [];
  const exclude = [];
  const TERM = /(-?)(?:"([^"]*)"?|(\S+))/g;
  for (const [, minus, phrase, word] of normalize(text).matchAll(TERM)) {
    const term = (phrase ?? word).trim();
    // also a lone "-", which is no term
    if (!term || (!minus && term === "-")) continue;
    (minus ? exclude : include).push(term);
  }
  return { include, exclude };
}

/** Whether a normalized title matches the terms of parseQuery. */
export function matchesQuery(key, { include, exclude }) {
  return include.every((t) => key.includes(t)) && !exclude.some((t) => key.includes(t));
}

/** The clips that pass the filters, in the same order. */
export function applyFilters(clips, f) {
  const from = localToUnix(f.from);
  const to = localToUnix(f.to);
  const dmin = number(f.dmin);
  const dmax = number(f.dmax);
  const vmin = number(f.vmin);
  const vmax = number(f.vmax);
  const query = parseQuery(f.title);
  const search = query.include.length > 0 || query.exclude.length > 0;
  return clips.filter(
    (c) =>
      (f.category === null || c.game === f.category) &&
      (f.clipper === null || c.creator_id === f.clipper) &&
      (from === null || c.created >= from) &&
      (to === null || c.created <= to) &&
      (dmin === null || c.duration >= dmin) &&
      (dmax === null || c.duration <= dmax) &&
      (vmin === null || c.views >= vmin) &&
      (vmax === null || c.views <= vmax) &&
      (!search || matchesQuery(titleKey(c), query)),
  );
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
    t: text((c) => (c[TITLE_SORT] ??= sortKey(c.title))),
    d: num((c) => c.duration),
    v: num((c) => c.views),
    g: text((c) => gameKey(c.game)),
    c: text((c) => (c[CLIPPER_SORT] ??= sortKey(c.creator_name))),
    a: num((c) => c.created),
  };
  const cmp = compare[sort];
  return clips.sort(desc ? (a, b) => cmp(b, a) : cmp);
}

/** The number of the last page for this many clips (at least 1). */
export function lastPage(count) {
  return Math.max(1, Math.ceil(count / PAGE_SIZE));
}

/** The page numbers that the pager shows: up to 10 around the current page. */
export function pageNums(current, last) {
  if (last <= 1) return [];
  let page = current < 5 ? 1 : current > last - 5 ? last - 9 : current - 5;
  if (page < 1) page = 1;
  const pages = [];
  while ((page < current + 5 || pages.length < 10) && page <= last) {
    pages.push(page++);
  }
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

/** The ranges of "Load older clips": all the time that the cache does not cover. */
export function olderRanges(coverage, now) {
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
