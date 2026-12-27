# Twitch Clips Searcher

A fork of Grinnz/twitch-clips-searcher (Perl + Vue), written again as a
Rust MPA (axum, maud, pinkie). The crate, the binary and the image are
`clipsearch`; the env vars have the prefix `CLIPSEARCH_`. Production is
https://clips.necauq.ua.

## Layout

- `src/main.rs` - startup: config, logging (text at a terminal, else JSON
  lines), the server.
- `src/lib.rs` - `Config`. The optional `CLIPSEARCH_GOATCOUNTER_URL` (the
  base URL of a GoatCounter site) adds its `count.js` to the `head` of the
  pages; without it (development, tests) there is no analytics script.
  The pages are counted by their path, without the query (the filters).
  The optional `CLIPSEARCH_PUBLIC_URL` (the URL of the site) gives the
  absolute URLs: the canonical URL, `og:url`, the sitemap; without it,
  the pages do not have them and `/sitemap.xml` is a 404.
- `src/twitch.rs` - the Helix client (app access token, 401/429/5xx
  handling, the cache of the game names, the caches of the page previews:
  users by login, display names by id and clips by search, 1 hour, at most 10,000 each)
  and `Clip`, the short form of a
  clip that the clients get and keep. All the clients share the rate limit
  of the app token (800 requests a minute): all the requests go through one
  FIFO semaphore (8 at the same time), and all of them wait for the reset
  when fewer than 20 requests remain or after a 429.
- `src/fetch.rs` - the windowed fetch of the clips as a stream of `Event`s
  (see below). It uses the `ClipSource` trait, so that the tests use a fake
  Twitch with the cap of 1000 clips.
- `src/routes.rs` - `/` (the fetch form, `?user=` redirects to
  `/{login}`), `/{login}` (the page of a streamer, lowercase),
  `/api/clips/{login}` (the NDJSON stream), `/health`, the assets,
  `/robots.txt` (no `/api/`: a crawler that renders a page of a
  streamer must not use the rate limit of Twitch), `/sitemap.xml` (only
  `/`), `/favicon.ico` (a redirect to the SVG icon). The page of a
  streamer waits at most 1 s (`PREVIEW_WAIT`) for the Twitch lookups of
  its preview; a slower lookup continues and fills the caches. The clip
  of the preview has more time (`CLIP_WAIT`, 2.5 s together), but a
  browser (it sends `Sec-Fetch-Dest`) does not get it: only the servers
  that make link previews wait for it and use the rate limit. The tests
  use `Twitch::offline()`, of which each request fails at once.
- `src/preview.rs` - the link previews (Open Graph). The preview of a
  streamer has the display name, a picture, the title search
  in its title, and the other filters of `f` in its description (`Filters`
  reads `f` like `lib.decodeFilters`: a change of the format changes
  both). It names the first 3 categories and clippers, and counts the
  others. The picture is the thumbnail of the most viewed clip that
  passes the filters, for each sort (a large card). It is the profile
  picture (a small card) when the link has no filters (the sort and the
  page are not filters), or when no clip was found in time.
- `src/search.rs` - the search for that clip: the first one that passes in
  the at most 1000 most viewed clips of the time range (one query, sorted
  by views). It copies `parseQuery` and `clipFilter` of `lib.js`: a
  change of these changes both. The dates are in UTC here, because the
  time zone of the link is not known. `TopClips` keeps the results and
  protects the rate limit: the same search at the same time runs once, at
  most 2 searches run (`MAX_SEARCHES`), and none starts while the requests
  are paused for the rate limit; a skipped search gives no clip.
- `src/page.rs` - the page (maud) and the CSS (`GLOBAL_CSS` and the
  `css!` blocks of pinkie). The look copies Bootstrap 5 (the original used
  it from a CDN), light and dark from the system preference. A worker
  does not use the import map of the page, so `WORKER` puts the path of
  `lib.js` into the `import` of `worker.js`; the page gets the worker
  path from its import map (`import.meta.resolve`). Search engines index
  only `/`: the pages of the streamers have the same text (the clips come
  from the scripts), so they and the error pages have `noindex`, and only
  `/` has a canonical URL and the `WebSite` JSON-LD (the site name in the
  results). All the pages have the Open Graph tags.
- `src/asset.rs` - the static files at content-addressed paths.
- `assets/lib.js` - the functions of the client without the DOM,
  IndexedDB or messages: the filters and their compact form in the `f`
  URL parameter, the title search (words, `"phrases"`, `-word`;
  normalized: no case, no accents, NFKD), the `by:`/`in:` tokens and
  their suggestions, the sort (equal clips by id), `ClipList` (the clips
  and their sorted list), the pages, the time intervals of the cache.
  The page and the worker import it as `lib`. The search and sort keys
  of a clip are made once, in properties with symbol keys (faster than a
  `WeakMap`; IndexedDB does not keep them).
- `assets/worker.js` - the data side of the client, in a module worker,
  so that the page does not stop on a slow PC: IndexedDB, the fetch, the
  sort, the filter and the suggestions. It keeps the clips sorted by the
  current sort (`lib.ClipList`): new and deleted clips change the sorted
  list with one merge (`lib.updateSorted`), a new sort sorts again. It
  filters in two passes: first the filters other than the title search
  (`lib.baseFilter`: date, duration, views, categories, clippers), then
  the title search (`lib.titleFilter`) on the clips that passed. It keeps
  the result of the first pass (`baseClips`; one for the view and one for
  the suggestions) until the clips, the sort or those filters change, so
  that a change of the search text examines only those clips. It also
  keeps the newest results of the title search (`titleSource`, at most
  1,000,000 clips together): a query that is at least as strict as one of
  them (`lib.narrows`: each include term in a longer one, each exclude
  term with a shorter one in it) filters only the clips of the smallest
  of them, so that typing a word examines fewer clips at each key. It
  makes the search/sort keys of new clips in small steps. The page sends
  the filters (`view` messages with a `seq`); the worker answers only the
  newest (after the start has read the first clips from the cache), and
  sends a view again when the clips change (while clips come, at least
  250 ms and 4 times the time of the last view between two views). The
  first view for new filters sends the clips of its page early (a
  `partial` view) when much of the list is left to filter. The other functions are `call` messages (`methods`).
- `assets/app.js` - the page side: the clip cards, the search box with
  its pills (`by:` clippers, `in:` categories; several of each kind: a
  clip must have one of them), the player and cache dialogs, the status.
  It shows only the view of its newest filters; while a view waits (also
  during the input delay), `#cards` has `aria-busy`, and after 150 ms
  it dims and the spinner after the sort links shows. A filter input
  sends the filters at once when the worker made the last view in less
  than 10 ms (its sort and filter), else after 100 ms. Enter or
  Tab before the suggestions came accepts the first. At `pagehide` it
  terminates the worker: the back-forward cache (Firefox) freezes the
  worker of a page that it keeps, also in a transaction, and then the
  IndexedDB of all the other pages waits. A page that comes back from
  that cache loads again.
- `tests/bench.mjs` - the times of the filter and the sort for many
  clips (`node tests/bench.mjs`).
- `tests/lib.test.mjs` - the tests of `lib.js` (`node --test`).

## How the fetch works

- Twitch gives at most about 1000 clips for one query, sorted by views.
  The server walks back in time from the end of each requested range, one
  window at a time, then (after the first window ended) up to 4 windows
  at the same time (`PARALLEL`). A window with 900 or more clips is
  possibly incomplete: the server fetches it again as 8 smaller windows
  (`SPLIT`), down to 60 s. The size of the next window aims at 400 clips.
  The windows end in any order. At the limit, the fetch stops at once:
  the windows that did not end are not covered.
- The events: `user` (first), `games` (names of the game ids that come
  next), `clips`, `covered` (`[start, end]`, all the clips of that window
  came), `waiting` (seconds of a pause for the rate limit, sent once a
  second at most while a page waits; 0 at its end), and `done`
  (`{count, limited}`) or `error` (only an HTTP status: 404 no such
  streamer, 502) at the end. The stream starts before the lookup of the
  streamer, so that its `waiting` shows too. A bad request is an HTTP 400
  without a body; the cause of a failure goes into the log, and the
  client makes the message (`lib.fetchErrorMessage`).
- The client asks for `ranges` (Unix seconds) and a `limit`. The server
  clamps the ranges to the account creation (not before May 2016) and to
  now, and the limit to `CLIPSEARCH_MAX_CLIPS`. When it stops at its own
  limit, the client asks again for the rest.
- IndexedDB `clipsearch`: `streamers` (with `coverage`, the time
  intervals of which the cache has all the clips), `clips` (index
  `broadcaster_created`), `games`. At a `covered` event, the client deletes the
  cached clips of that window that did not come again (Twitch deleted
  them), and adds the window to `coverage`.
- Each streamer record has `count` and `bytes` (the JSON of its clips in
  UTF-8, `lib.clipBytes`; approximate, IndexedDB keeps another encoding).
  Each write and delete of clips changes them in the same transaction, from
  the stored clips and the stored record (`saveClips`, `deleteClips`,
  `updateStreamer`), so that two tabs do not overwrite each other. The
  cache dialog shows only the counters; "Recount" (and a record without
  counters) counts the clips again with a cursor.
- The first fetch of a streamer gets the newest 1,000 clips
  (`FIRST_LIMIT`). After that, an update fetches the time that
  `coverage` does not have from its start to now, plus the last hour of
  the cache again (`UPDATE_OVERLAP`). "Load all clips" fetches all the
  time that it does not have. "Refresh" fetches all the time of the cache
  again (new view counts, no deleted clips). These have no limit: they
  run until the end or until Stop (the client sends a new request when
  the server stops at `CLIPSEARCH_MAX_CLIPS`).

## Conventions

- Run cargo in the sandbox with `CARGO_TARGET_DIR=target/sandbox` (the
  toolchain of the sandbox is different from the toolchain of the host),
  with `.devenv/profile/bin` first in `PATH` when direnv did not load the
  devenv: the rustc of rustup cannot load the proc macros that the `cc`
  of nix links (`can't find crate for pinkie_macros`, a newer glibc).
- Never write a test that only renders a page and looks for its text or
  markup. Test behavior: the fetch logic, the routes (status, redirects),
  and the pure JS.
- Comments describe the current state, in ASD-STE100 English.
- There are no IndexedDB migrations: the site was not public when the
  schema was made. The client opens the database without a version (a
  new one gets version 1 and the full schema). A change of the schema
  after the release needs a version and an upgrade.
- Browser checks (puppeteer-core, scripts in the untracked `local/`) run
  in the sandbox against the debug server. The server embeds the assets
  at compile time: build it again after a change of `assets/`. Request interception catches
  the fetches of the worker (Chromium and Firefox); `page.workers()`
  reaches the worker (Chromium only). Wait for `#cards` without
  `aria-busy` before a read or a click of the list, and for
  `#suggestions` without `aria-busy` (the worker makes the suggestions)
  before a read of the suggestions or a key for them. CPU throttling
  (`Emulation.setCPUThrottlingRate`) does not apply to workers. Chromium needs
  `FONTCONFIG_FILE` (a fonts.conf with DejaVu), else it crashes on the
  first text of its own UI. Firefox (`browser: "firefox"`) needs a
  writable `HOME` and `MOZ_DISABLE_CONTENT_SANDBOX=1`
  (`MOZ_DISABLE_RDD_SANDBOX`, `MOZ_DISABLE_SOCKET_PROCESS_SANDBOX`,
  `MOZ_DISABLE_GMP_SANDBOX` too), else its content processes crash.
- IndexedDB reads stay small: Firefox refuses a result larger than about
  246 MB ("The serialized value is too large"), so the clips of a
  streamer come in batches (`loadStreamer` in `worker.js`), newest first: a small first
  batch shows soon, and the default sort does not move it.
- Deploy: `just deploy` builds the image with podman, loads it into docker
  on the SSH host in `CLIPSEARCH_DEPLOY_HOST` (in `.env`; the image before
  it stays as `localhost/clipsearch:previous`) and restarts the
  `docker-clipsearch` unit, then waits for the `ok` of `/health`. The
  config of the server is not in this repository. Its container does not
  pull the image, so on a new server the image must be there (`just
  deploy`) before the config that starts the unit. The build does not see
  `.jj`, so `just deploy` gives the commit id of `@-` (with `-dirty` when
  `@` is not empty) as the build arg `CLIPSEARCH_COMMIT`, and the start of
  the URL of a commit as `CLIPSEARCH_GIT_COMMIT_URL`; the footer shows the
  commit, a link when it has the URL, and `dev` without the commit. It
  also gives its `url` as `CLIPSEARCH_PUBLIC_URL`, which the image keeps
  in its environment. The stream sends `X-Accel-Buffering: no`, so that a
  reverse proxy (nginx) does not buffer it.
- Do not write internal details of the infrastructure (host names, other
  projects, machine names) into this repository.
