run:
    cargo run

# Migrations also run automatically when the server starts.
migrate:
    sqlx migrate run

new_migration name:
    sqlx migrate add -r {{name}}
