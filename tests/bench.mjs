// How long the filter and the sort of lib.js take for many clips (node).
import * as lib from "../assets/lib.js";

const words = ["funny", "clip", "OMEGALUL", "pog", "fail", "win", "noita", "chat", "moment", "lmao"];
function clips(n) {
  return Array.from({ length: n }, (_, i) => ({
    id: `c${i}`,
    title: Array.from({ length: 5 }, (_, j) => words[(i * 7 + j * 13) % words.length]).join(" ") + ` ${i}`,
    views: (i * 7919) % 100000,
    created: 1_600_000_000 + i * 60,
    duration: 5 + (i % 56),
    game: String(i % 50),
    creator_id: String(i % 3000),
    creator_name: `clipper_${i % 3000}`,
  }));
}

function time(label, fn, runs = 5) {
  fn();
  const start = performance.now();
  for (let i = 0; i < runs; i++) fn();
  console.log(label.padEnd(40), ((performance.now() - start) / runs).toFixed(1), "ms");
}

for (const n of [10_000, 50_000, 200_000]) {
  const all = clips(n);
  const f = (changes) => ({ ...lib.defaultFilters(), ...changes });
  console.log(`--- ${n} clips`);
  time("filter: none", () => lib.applyFilters(all, f({})));
  time("filter: title 'omegalul'", () => lib.applyFilters(all, f({ title: "omegalul" })));
  time("filter: title 'pog -fail \"chat moment\"'", () =>
    lib.applyFilters(all, f({ title: 'pog -fail "chat moment"' })),
  );
  // the worker keeps the result of the base filter while only the title changes
  const narrow = f({ vmin: "95000", title: "omegalul" });
  time("filter: base views >= 95000", () => all.filter(lib.baseFilter(narrow)));
  const base = all.filter(lib.baseFilter(narrow));
  time("filter: title 'omegalul' of that base", () => base.filter(lib.titleFilter(narrow)));
  const shuffled = [...all].sort((a, b) => (a.views * 31 + a.duration) % 97 - (b.views * 31 + b.duration) % 97);
  time("sort: date (mixed order)", () => lib.sortClips([...shuffled], f({}), new Map()));
  time("sort: date (default)", () => lib.sortClips([...all], f({}), new Map()));
  time("sort: views", () => lib.sortClips([...all], f({ sort: "v", desc: true }), new Map()));
  time("sort: title (localeCompare)", () => lib.sortClips([...all], f({ sort: "t" }), new Map()), 1);
  time("sort: clipper (localeCompare)", () => lib.sortClips([...all], f({ sort: "c" }), new Map()), 1);
  // the list of the clippers, after each change of the clips
  const clippers = new Map();
  time("clipper list (count + sort)", () => {
    clippers.clear();
    for (const c of all) {
      const e = clippers.get(c.creator_id);
      if (e) e.count++;
      else clippers.set(c.creator_id, { id: c.creator_id, key: lib.normalize(c.creator_name), count: 1 });
    }
    [...clippers.values()].sort((a, b) => b.count - a.count);
  });
  const entries = [...clippers.values()].sort((a, b) => b.count - a.count);
  time("suggestions: by:clipper_1", () => lib.suggest(entries, "clipper_1"));
}
