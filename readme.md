# Twitch Clips Searcher

Search, sort and filter all the Twitch clips of a streamer:
https://clips.necauq.ua.

A fork of [Grinnz/twitch-clips-searcher](https://github.com/Grinnz/twitch-clips-searcher),
written again in Rust (axum, maud, pinkie).

- The browser keeps the clips (IndexedDB). The next fetch gets only the new
  clips. The Cache dialog shows the size of the cache of each streamer and
  deletes it.
- The clips come as a stream, so the list fills while the fetch runs.
- The search box finds words in the titles. Type `by:` for a clipper and
  `in:` for a category; they become pills.
- Twitch gives at most about 1000 clips for one query. The server queries
  small time windows, so it gets all the clips. The first fetch of a
  streamer gets the newest 1,000 clips; "Load all clips" gets the rest,
  until you stop it.
- The URL has the streamer and all the filters: `/forsen?f=d10-30sV~funny`
  (see `encodeFilters` in `assets/lib.js`). A page with a streamer fetches
  the new clips when it opens.

## Development

The dev environment is [devenv](https://devenv.sh) (with direnv). Put the
credentials of a Twitch application into `.env` (see `.env.example`), then:

```sh
just dev     # run the server at http://127.0.0.1:8080
just test    # the Rust and the JS tests
just deploy  # build the image and run it on the production server
```

## License

The original is Copyright (c) 2022 by Dan Book. This version is
Copyright (c) 2026 Anton Bulakh <him@necauq.ua>.

The Artistic License 2.0, like the original (see `LICENSE`).
