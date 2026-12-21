# the SSH host of the production server (in .env)
host := env("CLIPSEARCH_DEPLOY_HOST", "")
url := "https://clips.necauq.ua"
image := "localhost/clipsearch:latest"
# the start of the URL of a commit, for the link in the footer
commit_url := "https://github.com/necauqua/twitch-clips-searcher/commit/"

default:
    @just --list

# Run the server, and open it in the browser when it answers
dev:
    #!/usr/bin/env bash
    set -euo pipefail
    (
        while kill -0 $$ 2> /dev/null; do
            if curl -fsS "http://$CLIPSEARCH_LISTEN_ADDR/health" > /dev/null 2>&1; then
                xdg-open "http://$CLIPSEARCH_LISTEN_ADDR" > /dev/null 2>&1
                exit
            fi
            sleep 0.5
        done
    ) &
    exec cargo run

# The Rust and the JS tests
test:
    cargo test
    node --test tests/*.test.mjs

# Build the image and run it on the production server
deploy:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "{{host}}" ]]; then
        echo "set CLIPSEARCH_DEPLOY_HOST (the SSH host, e.g. in .env)" >&2
        exit 1
    fi
    # the parent of the working copy, "-dirty" when the working copy has
    # changes
    commit="$(jj log --no-graph -r @- -T commit_id)"
    commit+="$(jj log --no-graph -r @ -T 'if(empty, "", "-dirty")')"
    podman build \
        --build-arg CLIPSEARCH_COMMIT="$commit" \
        --build-arg CLIPSEARCH_GIT_COMMIT_URL="{{commit_url}}" \
        --build-arg CLIPSEARCH_PUBLIC_URL="{{url}}" \
        -t "{{image}}" .

    # the root shell of the server is fish, so the scripts go to bash
    ssh "{{host}}" bash -s <<'EOF'
    if docker image inspect localhost/clipsearch:latest > /dev/null 2>&1; then
        docker tag localhost/clipsearch:latest localhost/clipsearch:previous
    fi
    EOF

    podman save --format docker-archive "{{image}}" | zstd -T0 \
        | ssh "{{host}}" 'zstd -d | docker load'

    ssh "{{host}}" bash -s <<'EOF'
    set -e
    systemctl restart docker-clipsearch
    docker image prune -f > /dev/null
    EOF

    # the body, and not only the status: without the server, the proxy can
    # answer with a redirect
    for _ in $(seq 60); do
        if [[ "$(curl -fsS --max-redirs 0 "{{url}}/health" 2> /dev/null)" == ok ]]; then
            echo "{{url}} is up"
            exit 0
        fi
        sleep 1
    done
    echo "{{url}} did not answer in 60 s, see: ssh {{host}} journalctl -t clipsearch" >&2
    exit 1
