//! Try the browser from the command line on any repository, bare or not:
//!
//! ```sh
//! cargo run -p rip_browse --example browse -- <repo-path> summary
//! cargo run -p rip_browse --example browse -- <repo-path> branches
//! cargo run -p rip_browse --example browse -- <repo-path> tags
//! cargo run -p rip_browse --example browse -- <repo-path> tree [rev] [path]
//! cargo run -p rip_browse --example browse -- <repo-path> cat <rev> <path>
//! cargo run -p rip_browse --example browse -- <repo-path> readme [rev] [dir]
//! cargo run -p rip_browse --example browse -- <repo-path> log [rev] [path]
//! cargo run -p rip_browse --example browse -- <repo-path> show <rev>
//! cargo run -p rip_browse --example browse -- --root data/repos list
//! ```
//!
//! `rev` defaults to the repository's default branch.

use std::{env, process::exit};

use rip_browse::{Browser, EntryKind, FileContent, Repo};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Err(err) = run(&args) {
        eprintln!("error: {err}");
        exit(1);
    }
}

fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let arg = |i: usize| args.get(i).map(String::as_str);
    if arg(0) == Some("--root") {
        let browser = Browser::new(arg(1).ok_or("--root needs a directory")?);
        for repo in browser.list()? {
            println!("{}/{}\t{}", repo.owner, repo.name, repo.path.display());
        }
        return Ok(());
    }

    let path = arg(0).ok_or("usage: browse <repo-path> <command> [args], see the source for commands")?;
    let repo = Repo::open(path)?;
    let default = repo.default_rev()?;
    let rev = |i: usize| arg(i).map(str::to_owned).or_else(|| default.clone()).ok_or("the repository is empty");

    match arg(1).unwrap_or("summary") {
        "summary" => {
            println!("description: {}", repo.description().unwrap_or_default());
            println!("HEAD branch: {}", repo.head_branch()?.unwrap_or_else(|| "(detached)".into()));
            println!("default rev: {}", default.as_deref().unwrap_or("(empty repository)"));
        }
        "branches" => {
            for b in repo.branches()? {
                let mark = if b.is_head { '*' } else { ' ' };
                println!("{mark} {:<30} {} {} {}", b.name, b.commit.short_id, b.commit.author.time.format("%F"), b.commit.summary);
            }
        }
        "tags" => {
            for t in repo.tags()? {
                println!("{:<20} {} {}", t.name, t.commit.short_id, t.message.unwrap_or_default());
            }
        }
        "tree" => {
            for e in repo.tree(&rev(2)?, arg(3).unwrap_or(""))? {
                let kind = match e.kind {
                    EntryKind::Dir => "dir ",
                    EntryKind::File => "file",
                    EntryKind::Executable => "exec",
                    EntryKind::Symlink => "link",
                    EntryKind::Submodule => "sub ",
                };
                let size = e.size.map(|s| s.to_string()).unwrap_or_default();
                println!("{kind} {size:>9}  {}", e.path);
            }
        }
        "cat" => {
            let file = repo.file(&rev(2)?, arg(3).ok_or("cat needs <rev> <path>")?)?;
            match file.content {
                FileContent::Text(text) => print!("{text}"),
                FileContent::Binary => println!("(binary file, {} bytes)", file.size),
                FileContent::TooLarge => println!("(file too large to show, {} bytes)", file.size),
            }
        }
        "readme" => match repo.readme(&rev(2)?, arg(3).unwrap_or(""))? {
            Some(readme) => print!("--- {} ---\n{}", readme.file.path, readme.file.text().unwrap_or("(not text)")),
            None => println!("(no README)"),
        },
        "log" => {
            let page = repo.log(&rev(2)?, arg(3).unwrap_or(""), 0, 30)?;
            for c in &page.commits {
                println!("{} {} {:<20} {}", c.short_id, c.author.time.format("%F %R"), c.author.name, c.summary);
            }
            if page.has_more {
                println!("...");
            }
        }
        "show" => {
            let c = repo.commit(&rev(2)?)?;
            println!("commit {}", c.id);
            println!("Author: {} <{}>  {}", c.author.name, c.author.email, c.author.time.to_rfc2822());
            println!("Parents: {}", c.parents.join(" "));
            println!("\n    {}\n", c.summary);
            for line in c.body.lines() {
                println!("    {line}");
            }
        }
        other => return Err(format!("unknown command {other}").into()),
    }
    Ok(())
}
