// The tests of assets/lib.js: node --test tests/

import assert from "node:assert/strict";
import { test } from "node:test";

import * as lib from "../assets/lib.js";

test("the filters go through the f parameter", () => {
  const f = {
    ...lib.defaultFilters(),
    title: "funny ~ moment & stuff",
    category: "509658",
    clipper: "12345",
    from: "2024-05-01T00:00",
    to: "2024-05-06T13:45",
    dmin: "10",
    dmax: "",
    vmin: "",
    vmax: "1000",
    sort: "v",
    desc: true,
    page: 3,
  };
  const encoded = lib.encodeFilters(f);
  assert.equal(encoded, "d10-v-1000g509658c12345a20240501b202405061345sVp3~funny ~ moment & stuff");
  assert.deepEqual(lib.decodeFilters(encoded), f);
  // and through the URL
  const url = new URL("http://x/forsen");
  url.searchParams.set("f", encoded);
  assert.deepEqual(lib.decodeFilters(new URL(url.href).searchParams.get("f")), f);
});

test("the default filters are an empty f parameter", () => {
  assert.equal(lib.encodeFilters(lib.defaultFilters()), "");
  assert.deepEqual(lib.decodeFilters(""), lib.defaultFilters());
  assert.deepEqual(lib.decodeFilters(null), lib.defaultFilters());
});

test("clips without a category have their own filter", () => {
  const f = { ...lib.defaultFilters(), category: "" };
  assert.equal(lib.encodeFilters(f), "g_");
  assert.deepEqual(lib.decodeFilters("g_"), f);
});

test("decoding stops at a bad part", () => {
  const f = lib.decodeFilters("sVxyz~title");
  assert.equal(f.sort, "v");
  assert.equal(f.title, "");
  assert.equal(lib.decodeFilters("sq").sort, null);
});

const clip = (id, extra) => ({
  id,
  title: `Clip ${id}`,
  views: 10,
  created: 1000,
  duration: 30,
  game: "1",
  creator_id: "7",
  creator_name: "someone",
  ...extra,
});

test("the filters select clips", () => {
  const clips = [
    clip("a", { title: "A Funny one", views: 5 }),
    clip("b", { views: 500, game: "2" }),
    clip("c", { duration: 5, creator_id: "8" }),
    clip("d", { game: "" }),
  ];
  const ids = (changes) =>
    lib.applyFilters(clips, { ...lib.defaultFilters(), ...changes }).map((c) => c.id);
  assert.deepEqual(ids({}), ["a", "b", "c", "d"]);
  assert.deepEqual(ids({ title: "funny" }), ["a"]);
  assert.deepEqual(ids({ vmin: "10", vmax: "100" }), ["c", "d"]);
  assert.deepEqual(ids({ category: "2" }), ["b"]);
  assert.deepEqual(ids({ category: "" }), ["d"]);
  assert.deepEqual(ids({ clipper: "8" }), ["c"]);
  assert.deepEqual(ids({ dmax: "10" }), ["c"]);
});

test("the search text is normalized", () => {
  assert.equal(lib.normalize("Pokémon CAFÉ"), "pokemon cafe");
  assert.equal(lib.normalize("ｆｕｎｎｙ"), "funny");
  assert.equal(lib.normalize("ﬁre"), "fire");
  assert.equal(lib.normalize("Привіт"), "привіт");
});

test("the keys of the clips do not go into IndexedDB", () => {
  const c = clip("a", { title: "Some Title 2" });
  lib.titleKey(c);
  lib.sortClips([c, clip("b")], { ...lib.defaultFilters(), sort: "t" }, new Map());
  // IndexedDB keeps the structured clone of a value
  assert.deepEqual(Object.keys(structuredClone(c)), Object.keys(clip("a")));
  assert.equal(Object.getOwnPropertySymbols(structuredClone(c)).length, 0);
});

test("the search terms", () => {
  assert.deepEqual(lib.parseQuery(""), { include: [], exclude: [] });
  assert.deepEqual(lib.parseQuery('Funny "Chat  Moment" -fail -"bad clip" - ""'), {
    include: ["funny", "chat  moment"],
    exclude: ["fail", "bad clip"],
  });
  // a quote without its end goes to the end
  assert.deepEqual(lib.parseQuery('win "big pl'), { include: ["win", "big pl"], exclude: [] });
});

test("the title search", () => {
  const clips = [
    clip("a", { title: "Funny chat moment" }),
    clip("b", { title: "funny FAIL" }),
    clip("c", { title: "Pokémon moment, chat" }),
  ];
  const ids = (title) =>
    lib.applyFilters(clips, { ...lib.defaultFilters(), title }).map((c) => c.id);
  assert.deepEqual(ids("funny"), ["a", "b"]);
  assert.deepEqual(ids("chat moment"), ["a", "c"]);
  assert.deepEqual(ids('"chat moment"'), ["a"]);
  assert.deepEqual(ids("funny -fail"), ["a"]);
  assert.deepEqual(ids('-"chat moment"'), ["b", "c"]);
  assert.deepEqual(ids("pokemon"), ["c"]);
  assert.deepEqual(ids("  "), ["a", "b", "c"]);
});

test("the filter keeps the order of the sort", () => {
  const clips = Array.from({ length: 50 }, (_, i) =>
    clip(String(i), { views: (i * 37) % 50, duration: i % 7 }),
  );
  const f = { ...lib.defaultFilters(), sort: "v", desc: true, dmax: "3" };
  const sortThenFilter = lib.applyFilters(lib.sortClips([...clips], f, new Map()), f);
  const filterThenSort = lib.sortClips(lib.applyFilters(clips, f), f, new Map());
  assert.deepEqual(sortThenFilter, filterThenSort);
});

test("the text sort ignores the case and the accents, and orders the numbers", () => {
  const titles = ["clip 10", "Clip 2", "élan", "Banana", "apple"];
  const clips = titles.map((title, i) => clip(String(i), { title }));
  const sorted = lib.sortClips(clips, { ...lib.defaultFilters(), sort: "t" }, new Map());
  assert.deepEqual(
    sorted.map((c) => c.title),
    ["apple", "Banana", "Clip 2", "clip 10", "élan"],
  );
});

test("the sort", () => {
  const clips = [
    clip("a", { views: 1, created: 20 }),
    clip("b", { views: 3, created: 10 }),
    clip("c", { views: 2, created: 30 }),
  ];
  const ids = (sort, desc) =>
    lib.sortClips([...clips], { ...lib.defaultFilters(), sort, desc }, new Map()).map((c) => c.id);
  // newest first without a key
  assert.deepEqual(ids(null, false), ["c", "a", "b"]);
  assert.deepEqual(ids("a", false), ["b", "a", "c"]);
  assert.deepEqual(ids("v", false), ["a", "c", "b"]);
  assert.deepEqual(ids("v", true), ["b", "c", "a"]);
  assert.deepEqual(ids("t", true), ["c", "b", "a"]);
});

test("a click on a sort header", () => {
  const f = (sort, desc) => ({ ...lib.defaultFilters(), sort, desc });
  // the date is the default sort: a click gives the oldest first
  assert.deepEqual(lib.nextSort(f(null, false), "a"), { sort: "a", desc: false });
  // and the next click goes back to the default, without a key
  assert.deepEqual(lib.nextSort(f("a", false), "a"), { sort: null, desc: false });
  assert.deepEqual(lib.nextSort(f(null, false), "v"), { sort: "v", desc: true });
  assert.deepEqual(lib.nextSort(f("v", true), "v"), { sort: "v", desc: false });
  assert.deepEqual(lib.nextSort(f("v", true), "t"), { sort: "t", desc: false });
  assert.deepEqual(lib.nextSort(f("v", true), "a"), { sort: null, desc: false });
  assert.deepEqual(lib.effectiveSort(f(null, false)), { sort: "a", desc: true });
});

test("the page numbers", () => {
  assert.deepEqual(lib.pageNums(1, 1), []);
  assert.deepEqual(lib.pageNums(1, 3), [1, 2, 3]);
  assert.deepEqual(lib.pageNums(1, 20), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
  assert.deepEqual(lib.pageNums(10, 20), [5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
  assert.deepEqual(lib.pageNums(20, 20), [11, 12, 13, 14, 15, 16, 17, 18, 19, 20]);
  assert.equal(lib.lastPage(0), 1);
  assert.equal(lib.lastPage(101), 2);
});

test("intervals merge", () => {
  let list = [];
  list = lib.addInterval(list, [10, 20]);
  list = lib.addInterval(list, [30, 40]);
  assert.deepEqual(list, [[10, 20], [30, 40]]);
  list = lib.addInterval(list, [20, 25]);
  assert.deepEqual(list, [[10, 25], [30, 40]]);
  list = lib.addInterval(list, [26, 29]);
  assert.deepEqual(list, [[10, 40]]);
  list = lib.addInterval(list, [0, 100]);
  assert.deepEqual(list, [[0, 100]]);
});

test("gaps are the parts without the intervals, newest first", () => {
  const list = [[10, 20], [30, 40]];
  assert.deepEqual(lib.gaps(list, 0, 50), [[40, 50], [20, 30], [0, 10]]);
  assert.deepEqual(lib.gaps(list, 15, 35), [[20, 30]]);
  assert.deepEqual(lib.gaps(list, 12, 18), []);
  assert.deepEqual(lib.gaps([], 0, 5), [[0, 5]]);
  assert.deepEqual(lib.gaps(list, 40, 50), [[40, 50]]);
});

test("an update fetches the new time, the holes and the last hour again", () => {
  assert.deepEqual(lib.updateRanges([], 10_000), [[0, 10_000]]);
  const coverage = [[1000, 2000], [3000, 8000]];
  assert.deepEqual(lib.updateRanges(coverage, 10_000), [
    [8000 - lib.UPDATE_OVERLAP, 10_000],
    [2000, 3000],
  ]);
  // never older than the cache
  assert.deepEqual(lib.updateRanges([[9000, 9500]], 10_000), [[9000, 10_000]]);
  // "Load older" fetches all that the cache does not have
  assert.deepEqual(lib.olderRanges(coverage, 10_000), [[8000, 10_000], [2000, 3000], [0, 1000]]);
});

test("the UTF-8 length is the length of the encoding", () => {
  for (const text of ["", "abc", "Привіт", "Pokémon", "日本語", "emoji 😂🎉", "\ud800 lone"]) {
    assert.equal(lib.utf8Length(text), new TextEncoder().encode(text).length, text);
  }
});

test("bytes for people", () => {
  assert.equal(lib.formatBytes(512), "512 B");
  assert.equal(lib.formatBytes(1536), "1.5 KB");
  assert.equal(lib.formatBytes(5 * 1024 * 1024), "5.0 MB");
});
