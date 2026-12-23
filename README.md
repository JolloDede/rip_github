# rip github

## running

Run `just css` before `cargo build --release`: the release binary carries the
stylesheet inside it. Behind an HTTPS proxy, let the proxy set `X-Forwarded-Proto`
so clone links start with `https://`.

The database uses SQLite's write-ahead log. While the server runs, the newest
data can be in the `-wal` file next to the database, so back up with
`sqlite3 <database> ".backup copy.db"` and not by copying the one file.

### The hook for every repository

The server does not install the hook into the repositories. Instead, git can use
one hook folder for every repository below a directory. Build the hook into
`data/hooks`:

```sh
just install-hook
```

Then add this to the git config of the user that runs the server (`~/.gitconfig`),
with the absolute path of the repositories folder and a `/` at its end:

```ini
[includeIf "gitdir:/path/to/rip_git/data/repos/"]
	path = ~/.gitconfig-rip
```

and create `~/.gitconfig-rip`:

```ini
[core]
	hooksPath = /path/to/rip_git/data/hooks
```

It covers new repositories too, over HTTPS and SSH. Hooks inside a repository's
own `hooks` folder no longer run there. Run `just install-hook` again after the
hook changes. The server and the hook need `RIP_HOOK_SECRET`; a hook that the
server's own git starts gets it from the server.

## testing

### post_recieve_hook

Run from the repo root:

```sh
cargo build -p post_recieve_hook
rm -rf tmp/hooktest   # start clean, a rerun with nothing new to push never fires the hook
mkdir -p tmp/hooktest && cd tmp/hooktest
git init --bare remote.git
# A relative symlink resolves from the directory the link lives in
# (tmp/hooktest/remote.git/hooks), not from the current directory,
# so it takes four `..` to get back to the repo root.
ln -s ../../../../target/debug/post_recieve_hook remote.git/hooks/post-receive
git clone remote.git work && cd work
echo hi > a.txt && git add . && git commit -m test
git push origin HEAD
```

The hook's output appears in the push output on lines starting with `remote:`.
Git silently skips a hook whose symlink is broken, so if nothing shows up check
`readlink -f ../remote.git/hooks/post-receive` from inside `work`.

Git does not pass the pushed refs as arguments: `post-receive` reads them on
stdin, one line per ref, as `<old-sha> <new-sha> <ref-name>`.

The hook sends the new commits as JSON arrays of `rip_api::NewCommit` to
`POST /api/commits/batch`, up to 500 commits per request. It finds the server at `$RIP_SERVER_URL`, or at
`http://127.0.0.1:$API_PORT` (default port 8080) when that is not set. The
paths and defaults are consts in `crates/rip_api`, which the server uses too.
The route only accepts the hook when both sides share a secret: set
`RIP_HOOK_SECRET` to the same value for the server and for the `git push` that
runs the hook (for example `export RIP_HOOK_SECRET=$(openssl rand -hex 32)` in
both shells). The hook sends it as `Authorization: Bearer <secret>`. Without
it the server refuses every commit with `503`, and a wrong secret gets `401`.

The server looks the repository up by `repo_path`, so the commits are only
stored for a repository it created (through `/new` or `POST /api/repos`); for
the `tmp/hooktest` repository above it answers `404`. When a
request fails the hook stops and prints a `could not send` line with the number
of commits; the push itself still succeeds. Resending commits the server already
has is fine, it skips them. `POST /api/commits` takes a single commit.
