{
  description = "rust flake";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    {
      nixpkgs,
      rust-overlay,
      flake-utils,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        overlays = [ (import rust-overlay) ];
        pkgs = import nixpkgs {
          inherit system overlays;
        };

        postgresql = pkgs.postgresql_17;

        # Shared env setup for the pg-* helpers. PGDATA / PGHOST / PGPORT are
        # exported by the shellHook, but defaults keep the scripts usable on their own.
        pgEnv = ''
          export PGDATA="''${PGDATA:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)/.pgdata}"
          export PGPORT="''${PGPORT:-5432}"
          # Unix sockets have a ~107 char path limit, so keep them out of deep project paths.
          export PGHOST="''${PGHOST:-''${XDG_RUNTIME_DIR:-/tmp}/pg-$(printf %s "$PGDATA" | md5sum | cut -c1-8)}"
          export PATH="${postgresql}/bin:$PATH"
        '';

        pg-start = pkgs.writeShellScriptBin "pg-start" ''
          set -euo pipefail
          ${pgEnv}
          if [ ! -f "$PGDATA/PG_VERSION" ]; then
            echo "Initializing PostgreSQL cluster in $PGDATA..."
            initdb --auth=trust --no-locale --encoding=UTF8 -U postgres >/dev/null
          fi
          if pg_ctl status >/dev/null 2>&1; then
            echo "PostgreSQL already running (port $PGPORT)."
            exit 0
          fi
          mkdir -p "$PGHOST"
          echo "Starting PostgreSQL on port $PGPORT..."
          if ! pg_ctl -l "$PGDATA/postgres.log" -w \
            -o "-k $PGHOST -p $PGPORT -c listen_addresses=localhost" start >/dev/null; then
            echo "PostgreSQL failed to start. Last log lines ($PGDATA/postgres.log):" >&2
            tail -n 5 "$PGDATA/postgres.log" >&2
            echo "Port in use? Set another one, e.g. PGPORT=5433 pg-start" >&2
            exit 1
          fi
          echo "PostgreSQL running. Connect: psql -U postgres  (or postgres://postgres@localhost:$PGPORT/postgres)"
        '';

        pg-stop = pkgs.writeShellScriptBin "pg-stop" ''
          set -euo pipefail
          ${pgEnv}
          if pg_ctl status >/dev/null 2>&1; then
            echo "Stopping PostgreSQL..."
            pg_ctl -m fast -w stop >/dev/null
          else
            echo "PostgreSQL is not running."
          fi
        '';

        pg-status = pkgs.writeShellScriptBin "pg-status" ''
          ${pgEnv}
          pg_ctl status
        '';
      in
      {
        devShells.default =
          with pkgs;
          mkShell {
            buildInputs = [
              # Rust dependencies
              (rust-bin.stable.latest.default.override {
                extensions = [
                  "rust-src"
                  "rust-analyzer"
                  "clippy"
                ];
              })
              pkg-config
              pkgs.lldb

              pkgs.just

              pkgs.cargo-watch
              pkgs.sqlx-cli
              pkgs.tailwindcss_4
              pkgs.tailwindcss-language-server

              postgresql
              pg-start
              pg-stop
              pg-status
            ];
            shellHook = ''
              ${pgEnv}
              export PGUSER=postgres

              # Auto start/stop only for an interactive `nix develop` shell.
              # Under direnv the hook runs in a short-lived subshell, so an EXIT
              # trap would stop the server immediately; use pg-start / pg-stop there.
              if [ -z "''${DIRENV_IN_ENVRC:-}" ]; then
                pg-start
                trap 'pg-stop' EXIT
              fi
            '';
            RUST_SRC_PATH = "${pkgs.rust.packages.stable.rustPlatform.rustLibSrc}";
            RUST_BACKTRACE = 1;
          };
      }
    );
}
