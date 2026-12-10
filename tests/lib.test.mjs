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

test("the sort", () => {
  const clips = [clip("a", { views: 1 }), clip("b", { views: 3 }), clip("c", { views: 2 })];
  const ids = (sort, desc) => lib.sortClips([...clips], sort, desc, new Map()).map((c) => c.id);
  assert.deepEqual(ids(null, false), ["b", "c", "a"]);
  assert.deepEqual(ids("v", false), ["a", "c", "b"]);
  assert.deepEqual(ids("v", true), ["b", "c", "a"]);
  assert.deepEqual(ids("t", true), ["c", "b", "a"]);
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

test("bytes for people", () => {
  assert.equal(lib.formatBytes(512), "512 B");
  assert.equal(lib.formatBytes(1536), "1.5 KB");
  assert.equal(lib.formatBytes(5 * 1024 * 1024), "5.0 MB");
});
