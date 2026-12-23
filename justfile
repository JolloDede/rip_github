css_in := "apps/server/assets/index.css"
css_out := "apps/server/assets/output.css"

dev: css
    cargo watch -w crates -w apps/server -x 'run --bin rip_github'

# Build the Tailwind stylesheet the server serves at /assets/app.css.
css:
    tailwindcss -i {{css_in}} -o {{css_out}} --minify

# Rebuild the stylesheet on every change; run next to `just dev`.
css-watch:
    tailwindcss -i {{css_in}} -o {{css_out}} --watch

# Build the post-receive hook into `dir`, for a `core.hooksPath` that covers every
# repository; see "The hook for every repository" in README.md.
install-hook dir="data/hooks":
    cargo build --release -p post_recieve_hook --target-dir target
    install -D -m 755 target/release/post_recieve_hook "{{dir}}/post-receive"

# Migrations also run automatically when the server starts.
migrate:
    sqlx migrate run

new_migration name:
    sqlx migrate add -r {{name}}
