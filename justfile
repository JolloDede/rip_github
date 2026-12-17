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

# Migrations also run automatically when the server starts.
migrate:
    sqlx migrate run

new_migration name:
    sqlx migrate add -r {{name}}
