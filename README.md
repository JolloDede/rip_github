# rip github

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

For every new commit the hook sends a `rip_api::NewCommit` as JSON to
`POST /api/commits`. It finds the server at `$RIP_SERVER_URL`, or at
`http://127.0.0.1:$API_PORT` (default port 8080) when that is not set. The
paths and defaults are consts in `crates/rip_api`, which the server uses too.
Until the server has that route, the push prints a `could not send commit`
line for each commit; the push itself still succeeds.
