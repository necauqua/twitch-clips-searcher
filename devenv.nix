{ pkgs, ... }:
{
  languages.rust.enable = true;
  # the tests of assets/lib.js (node --test)
  languages.javascript.enable = true;
  packages = with pkgs; [ just podman zstd ];

  env = {
    CLIPSEARCH_LISTEN_ADDR = "127.0.0.1:8080";
    # CLIPSEARCH_TWITCH_CLIENT_ID and CLIPSEARCH_TWITCH_CLIENT_SECRET go
    # into .env
  };
}
