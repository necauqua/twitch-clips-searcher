# The server.
#
#   podman build -t localhost/clipsearch .

FROM docker.io/library/rust:1-slim-trixie AS build

WORKDIR /build

# build the dependencies first, so that they stay cached when only the code
# changes
COPY Cargo.toml Cargo.lock ./
RUN mkdir src \
    && echo 'fn main() {}' > src/main.rs \
    && touch src/lib.rs \
    && cargo build --release \
    && rm -rf src

COPY . .

# the commit id and the start of its URL for the footer (`just deploy` gives
# them; the build does not see .jj or .git)
ARG CLIPSEARCH_COMMIT
ARG CLIPSEARCH_GIT_COMMIT_URL

# touch: cargo must not use the stub builds from above
RUN touch src/main.rs src/lib.rs \
    && cargo build --release \
    && cp target/release/clipsearch /clipsearch


FROM docker.io/library/debian:trixie-slim

# the system CA certificates for the requests to Twitch
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=build /clipsearch /usr/local/bin/clipsearch

# the URL of the site (`just deploy` gives it), for the canonical URL, the
# link previews and the sitemap; the config of the container can replace it
ARG CLIPSEARCH_PUBLIC_URL
ENV CLIPSEARCH_PUBLIC_URL=$CLIPSEARCH_PUBLIC_URL

ENV CLIPSEARCH_LISTEN_ADDR=0.0.0.0:8080

EXPOSE 8080

CMD ["clipsearch"]
