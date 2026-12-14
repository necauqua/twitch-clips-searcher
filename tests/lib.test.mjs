// The tests of assets/lib.js: node --test tests/

import assert from "node:assert/strict";
import { test } from "node:test";

import * as lib from "../assets/lib.js";

test("the filters go through the f parameter", () => {
  const f = {
    ...lib.defaultFilters(),
    title: "funny ~ moment & stuff",
    categories: ["509658", ""],
    clippers: ["12345", "678"],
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
  assert.equal(
    encoded,
    "d10-v-1000g509658,_c12345,678a20240501b202405061345sVp3~funny ~ moment & stuff",
  );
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
  const f = { ...lib.defaultFilters(), categories: [""] };
  assert.equal(lib.encodeFilters(f), "g_");
  assert.deepEqual(lib.decodeFilters("g_"), f);
});

test("the lists of ids in the f parameter", () => {
  assert.deepEqual(lib.decodeFilters("c5,5,7").clippers, ["5", "7"]);
  assert.deepEqual(lib.decodeFilters("c_,9").clippers, ["9"]);
  // a list without its end stops the decoding there
  const f = lib.decodeFilters("g1,sV");
  assert.deepEqual([f.categories, f.sort], [["1"], null]);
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
  assert.deepEqual(ids({ categories: ["2"] }), ["b"]);
  assert.deepEqual(ids({ categories: [""] }), ["d"]);
  assert.deepEqual(ids({ categories: ["2", ""] }), ["b", "d"]);
  assert.deepEqual(ids({ clippers: ["8"] }), ["c"]);
  assert.deepEqual(ids({ clippers: ["8", "7"], categories: ["2"] }), ["b"]);
  assert.deepEqual(ids({ dmax: "10" }), ["c"]);
});

test("the base filter and the title filter together are the filters", () => {
  const clips = [
    clip("a", { title: "funny", views: 5 }),
    clip("b", { title: "funny", views: 500, game: "2" }),
    clip("c", { title: "sad", views: 500, game: "2" }),
    clip("d", { title: "funny", views: 500, creator_id: "8" }),
  ];
  const f = { ...lib.defaultFilters(), title: "funny", vmin: "100", categories: ["2"] };
  const base = clips.filter(lib.baseFilter(f));
  assert.deepEqual(base.map((c) => c.id), ["b", "c"]);
  assert.deepEqual(base.filter(lib.titleFilter(f)).map((c) => c.id), ["b"]);
  assert.deepEqual(lib.applyFilters(clips, f).map((c) => c.id), ["b"]);
  // no effect: no function
  assert.equal(lib.baseFilter({ ...lib.defaultFilters(), title: "funny" }), null);
  assert.equal(lib.titleFilter({ ...lib.defaultFilters(), title: "  ", vmin: "1" }), null);
});

test("a query narrows another when it lets fewer clips pass", () => {
  const narrows = (query, old) => lib.narrows(lib.parseQuery(query), lib.parseQuery(old));
  // typing a word, a phrase, more words
  assert.ok(narrows("omega", "omeg"));
  assert.ok(narrows("omega lul", "omega"));
  assert.ok(narrows("omega ", "omega"));
  assert.ok(narrows('"chat mo', '"chat m'));
  assert.ok(narrows('"chat m', "chat"));
  assert.ok(narrows("omega by:cl", "omega"));
  assert.ok(narrows("omega -", "omega"));
  assert.ok(narrows("omega -f", "omega"));
  assert.ok(narrows("omega -f", "omega -fa"));
  assert.ok(narrows("Omégá", "omeg"));
  // fewer or other terms: not
  assert.ok(!narrows("omeg", "omega"));
  assert.ok(!narrows("omega -fa", "omega -f"));
  assert.ok(!narrows("omega", "omega -f"));
  assert.ok(!narrows("lul", "omega"));
  assert.ok(!narrows('"chat m', "chat moment"));
  assert.ok(!narrows("-omega", "omega"));
  // the clips of a narrower query pass the old query
  const clips = ["omega lul", "omegalul", "omega fail", "chat moment", "fa", ""].map((title, i) =>
    clip(String(i), { title }),
  );
  const pairs = [["omega", "omeg"], ["omega lul", "omega"], ["omega -f", "omega -fa"], ['"a m', "a"]];
  for (const [query, old] of pairs) {
    const passed = lib.applyFilters(clips, { ...lib.defaultFilters(), title: old });
    const narrowed = lib.applyFilters(passed, { ...lib.defaultFilters(), title: query });
    assert.deepEqual(narrowed, lib.applyFilters(clips, { ...lib.defaultFilters(), title: query }));
  }
});

test("the base filter key ignores the title, the sort, the page and the order of ids", () => {
  const key = (changes) => lib.baseFilterKey({ ...lib.defaultFilters(), ...changes });
  assert.equal(key({ vmin: "100" }), key({ vmin: "0100", title: "x", sort: "v", page: 3 }));
  assert.equal(key({ clippers: ["1", "2"] }), key({ clippers: ["2", "1"] }));
  assert.notEqual(key({ vmin: "100" }), key({ vmax: "100" }));
  assert.notEqual(key({ categories: ["1"] }), key({ clippers: ["1"] }));
  assert.notEqual(key({}), key({ categories: [""] }));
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
  // the by:/in: tokens are no terms; short words are
  assert.deepEqual(lib.parseQuery('fu -ab by:xqc in:just "gg" -"x"'), {
    include: ["fu", "gg"],
    exclude: ["ab", "x"],
  });
});

test("the by: and in: token at the caret", () => {
  const at = (text, caret = text.length) => lib.activeToken(text, caret);
  assert.deepEqual(at("funny by:xq"), { kind: "by", query: "xq", start: 6, end: 11 });
  assert.deepEqual(at("By:"), { kind: "by", query: "", start: 0, end: 3 });
  // the rest of the word after the caret
  assert.deepEqual(at("by:xqc funny", 5), { kind: "by", query: "xqc", start: 0, end: 6 });
  // a category with spaces, a login without
  assert.deepEqual(at("in:just ch"), { kind: "in", query: "just ch", start: 0, end: 10 });
  assert.equal(at("by:xqc funny"), null);
  assert.equal(at("standby:x"), null);
  assert.equal(at("funny"), null);
});

test("the suggestions of a token", () => {
  const entry = (id, name, count) => ({ id, key: lib.normalize(name), count });
  const entries = [
    entry("1", "Just Chatting", 900),
    entry("2", "Grand Theft Auto V", 500),
    entry("3", "Chess", 100),
    entry("4", "Pokémon", 50),
  ];
  const ids = (query, taken) => lib.suggest(entries, query, taken).map((e) => e.id);
  // the names that start with it first
  assert.deepEqual(ids("ch"), ["3", "1"]);
  assert.deepEqual(ids("POKE"), ["4"]);
  assert.deepEqual(ids(""), ["1", "2", "3", "4"]);
  assert.deepEqual(ids("ch", new Set(["3"])), ["1"]);
  assert.deepEqual(lib.suggest(entries, "", new Set(), 2).length, 2);
});

test("the text without the token", () => {
  const text = "funny by:xq moment";
  assert.deepEqual(lib.removeToken(text, lib.activeToken(text, 11)), { text: "funny moment", caret: 6 });
  assert.deepEqual(lib.removeToken("by:xq", lib.activeToken("by:xq", 5)), { text: "", caret: 0 });
  assert.deepEqual(lib.removeToken("funny in:ch", lib.activeToken("funny in:ch", 11)), { text: "funny ", caret: 6 });
});

test("the entries of the suggestions count the clips", () => {
  const clips = [
    clip("a", { creator_id: "1", creator_name: "Bob" }),
    clip("b", { creator_id: "2", creator_name: "Ann" }),
    clip("c", { creator_id: "1", creator_name: "Bob" }),
    clip("d", { creator_id: "3", creator_name: "Émile" }),
  ];
  const entries = lib.suggestionEntries(clips, (c) => c.creator_id, (c) => c.creator_name);
  assert.deepEqual(
    entries.map((e) => [e.id, e.count, e.key]),
    [["1", 2, "bob"], ["2", 1, "ann"], ["3", 1, "emile"]],
  );
});

test("the filters with an effect", () => {
  assert.equal(lib.hasFilters({ ...lib.defaultFilters(), sort: "v", page: 3 }), false);
  assert.equal(lib.hasFilters({ ...lib.defaultFilters(), clippers: ["1"] }), true);
  assert.equal(lib.hasFilters({ ...lib.defaultFilters(), dmin: "5" }), true);
});

test("the messages of a failed fetch", () => {
  assert.match(lib.fetchErrorMessage(404), /no Twitch user/);
  assert.match(lib.fetchErrorMessage(502), /\(502\)/);
});

test("the durations", () => {
  assert.equal(lib.formatDuration(30.2), "0:30");
  assert.equal(lib.formatDuration(59.6), "1:00");
  assert.equal(lib.formatDuration(5), "0:05");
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

test("a sorted list takes new clips and loses old ones like a new sort", () => {
  const make = (n, from) =>
    Array.from({ length: n }, (_, i) =>
      clip(String(from + i), { views: ((from + i) * 37) % 11, title: `t ${(from + i) % 13}` }),
    );
  const old = make(60, 0);
  const added = make(25, 100);
  for (const [sort, desc] of [["v", true], ["v", false], ["t", false], [null, false]]) {
    const compare = lib.clipComparator({ ...lib.defaultFilters(), sort, desc }, new Map());
    const sorted = [...old].sort(compare);
    const removed = new Set([old[3], old[17], added[5]]);
    const result = lib.updateSorted(sorted, added, removed, compare);
    const expected = [...old, ...added].filter((c) => !removed.has(c)).sort(compare);
    assert.deepEqual(result.map((c) => c.id), expected.map((c) => c.id), `${sort} ${desc}`);
    // a new list, the old one is the same
    assert.notEqual(lib.updateSorted(sorted, [], new Set(), compare), sorted);
    assert.equal(sorted.length, old.length);
  }
});

test("a clip list keeps its sorted list like a new sort", () => {
  const compare = lib.clipComparator({ ...lib.defaultFilters(), sort: "v", desc: true }, new Map());
  const list = new lib.ClipList();
  const ids = () => list.sorted("v", compare).map((c) => `${c.id}:${c.views}`);
  list.add([clip("a", { views: 1 }), clip("b", { views: 5 }), clip("c", { views: 3 })]);
  assert.deepEqual(ids(), ["b:5", "c:3", "a:1"]);
  // replaced twice and added then deleted before one sorted list
  list.add([clip("a", { views: 4 })]);
  list.add([clip("a", { views: 9 })]);
  list.add([clip("d", { views: 2 })]);
  list.delete(["d", "c", "nothing"]);
  assert.deepEqual(ids(), ["a:9", "b:5"]);
  assert.equal(list.size, 2);
  assert.equal(list.get("a").views, 9);
  // a deleted clip that comes again
  list.add([clip("c", { views: 6 })]);
  assert.deepEqual(ids(), ["a:9", "c:6", "b:5"]);
  // the same object again, and deleted and added again before one sorted list
  const b = list.get("b");
  list.add([b]);
  list.delete(["b"]);
  list.add([b]);
  const f = clip("f", { views: 1 });
  list.add([f]);
  list.delete(["f"]);
  list.add([f]);
  assert.deepEqual(ids(), ["a:9", "c:6", "b:5", "f:1"]);
  assert.equal(list.size, 4);
  // the resort test gets the name of the sort
  const names = [];
  list.resort((key) => names.push(key) && false);
  assert.deepEqual(names, ["v"]);
  // equal clips keep their order when one of them is replaced
  list.add([clip("b", { views: 6 })]);
  assert.deepEqual(ids(), ["a:9", "b:6", "c:6", "f:1"]);
  list.resort();
  assert.deepEqual(ids(), ["a:9", "b:6", "c:6", "f:1"]);
  list.delete(["f"]);
  // another sort, and a sort again after its keys changed
  const games = new Map([["1", "B"], ["2", "A"]]);
  list.add([clip("e", { game: "2" })]);
  const byGame = () =>
    list.sorted("g", lib.clipComparator({ ...lib.defaultFilters(), sort: "g" }, games)).map((c) => c.id);
  assert.deepEqual(byGame(), ["e", "a", "b", "c"]);
  games.set("2", "C");
  list.resort();
  assert.deepEqual(byGame(), ["a", "b", "c", "e"]);
});

test("a page of the filtered clips", () => {
  const clips = Array.from({ length: 30 }, (_, i) => clip(String(i), { views: i }));
  const f = (changes) => ({ ...lib.defaultFilters(), vmin: "5", ...changes });
  const ids = (r) => r.clips.map((c) => c.id);
  const second = lib.pageOf(clips, f({ page: 2 }), 10);
  assert.deepEqual(ids(second), ["15", "16", "17", "18", "19", "20", "21", "22", "23", "24"]);
  assert.deepEqual([second.shown, second.page, second.last], [25, 2, 3]);
  // before the first page: the first page
  const before = lib.pageOf(clips, f({ page: 0 }), 10);
  assert.deepEqual([before.clips[0].id, before.page], ["5", 1]);
  // after the last page: the last page
  const after = lib.pageOf(clips, f({ page: 9 }), 10);
  assert.deepEqual(ids(after), ["25", "26", "27", "28", "29"]);
  assert.deepEqual([after.page, after.last], [3, 3]);
  // the clips of the page before the end of the scan
  const early = [];
  lib.pageOf(clips, f({}), 10, { early: (found, next) => early.push([found.map((c) => c.id), next]) });
  assert.deepEqual(early, [[["5", "6", "7", "8", "9", "10", "11", "12", "13", "14"], 15]]);
  early.length = 0;
  lib.pageOf(clips, f({ page: 2 }), 10, { early: (found, next) => early.push([found[0].id, next]) });
  assert.deepEqual(early, [["15", 25]]);
  // no early clips for a page that is not full
  early.length = 0;
  lib.pageOf(clips, f({ page: 3 }), 10, { early: () => early.push(true) });
  assert.deepEqual(early, []);
  // all the clips that pass, also for a page after the last
  const matched = [];
  const late = lib.pageOf(clips, f({ page: 9, vmin: "22" }), 5, { matched });
  assert.deepEqual(matched.map((c) => c.id), ["22", "23", "24", "25", "26", "27", "28", "29"]);
  assert.deepEqual(ids(late), ["27", "28", "29"]);
  // only the given test
  const all = lib.pageOf(clips, f({ vmin: "100" }), 10, { test: () => true });
  assert.equal(all.shown, 30);
  // no clips: one empty page
  const none = lib.pageOf(clips, f({ vmin: "100" }), 10);
  assert.deepEqual([none.clips, none.shown, none.page, none.last], [[], 0, 1, 1]);
});

test("prepared keys sort and search like keys made at once", () => {
  const titles = ["Clip 10", "clip 2", "Élan", "banana"];
  const fresh = () => titles.map((title, i) => clip(String(i), { title, creator_name: titles[3 - i] }));
  const prepared = fresh();
  prepared.forEach(lib.prepareKeys);
  for (const sort of ["t", "c"]) {
    const f = { ...lib.defaultFilters(), sort };
    const ids = (clips) => lib.sortClips(clips, f, new Map()).map((c) => c.id);
    assert.deepEqual(ids([...prepared]), ids(fresh()));
  }
  assert.deepEqual(lib.applyFilters(prepared, { ...lib.defaultFilters(), title: "elan" }).map((c) => c.id), ["2"]);
  // the keys were made before: a later change of the title does not change them
  const later = fresh();
  later.forEach(lib.prepareKeys);
  later[3].title = "zzz";
  const f = { ...lib.defaultFilters(), sort: "t" };
  assert.deepEqual(lib.sortClips(later, f, new Map()).map((c) => c.id), ["3", "1", "0", "2"]);
  assert.deepEqual(lib.applyFilters(later, { ...lib.defaultFilters(), title: "banana" }).map((c) => c.id), ["3"]);
});

test("equal clips sort by id in the two directions", () => {
  const clips = ["d", "a", "c", "b"].map((id) => clip(id, { views: 5, title: "Same" }));
  for (const [sort, desc] of [["v", true], ["v", false], ["t", false], ["t", true]]) {
    const ids = lib.sortClips([...clips], { ...lib.defaultFilters(), sort, desc }, new Map()).map((c) => c.id);
    assert.deepEqual(ids, ["a", "b", "c", "d"], `${sort} ${desc}`);
  }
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
  assert.deepEqual(lib.pageNums(7, 50), [5, 6, 7, 8, 9]);
  assert.deepEqual(lib.pageNums(1, 50), [1, 2, 3, 4, 5]);
  assert.deepEqual(lib.pageNums(50, 50), [46, 47, 48, 49, 50]);
  assert.deepEqual(lib.pageNums(10, 20, 10), [5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
  assert.equal(lib.lastPage(0, 10), 1);
  assert.equal(lib.lastPage(101, 100), 2);
  assert.equal(lib.lastPage(101, 10), 11);
  // the first clip of the page stays on the page
  assert.equal(lib.pageAfterResize(3, 10, 25), 1);
  assert.equal(lib.pageAfterResize(6, 10, 25), 3);
  assert.equal(lib.pageAfterResize(3, 50, 10), 11);
  assert.equal(lib.pageAfterResize(1, 100, 10), 1);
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
  // "Load all" fetches all that the cache does not have
  assert.deepEqual(lib.missingRanges(coverage, 10_000), [[8000, 10_000], [2000, 3000], [0, 1000]]);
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
