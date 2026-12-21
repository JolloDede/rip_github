//! Markdown to HTML for READMEs and `.md` files.
//!
//! The text comes from whoever pushed to the repository, so the output must be
//! safe to put in a page as is:
//!
//! * raw HTML in the Markdown is shown as text, never passed through;
//! * link and image targets with a scheme other than `http`, `https` and
//!   `mailto` (`javascript:`, `data:`, ...) become `#`.
//!
//! Relative targets are resolved against the file's directory in the
//! repository, so `docs/setup.md` in a README opens that file in the browser
//! and `img/logo.png` loads the image from the raw route.

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, html};

/// Where relative links in one Markdown file point.
pub struct LinkBase<'a> {
    /// URL prefix for files and directories at the revision being shown,
    /// such as `/ada/site/blob/main`. Relative links go here.
    pub blob: &'a str,
    /// URL prefix for raw file contents, such as `/ada/site/raw/main`. Relative images go here.
    pub raw: &'a str,
    /// The directory the Markdown file is in, `/`-separated, `""` for the root.
    pub dir: &'a str,
}

/// `text` as HTML, safe to insert with `Raw`.
pub fn render(text: &str, base: &LinkBase<'_>) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    let events = Parser::new_ext(text, options).map(|event| match event {
        Event::Html(html) | Event::InlineHtml(html) => Event::Text(html),
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: resolve(dest_url, base.blob, base.dir),
            title,
            id,
        }),
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Image {
            link_type,
            dest_url: resolve(dest_url, base.raw, base.dir),
            title,
            id,
        }),
        other => other,
    });
    let mut out = String::with_capacity(text.len() * 3 / 2);
    html::push_html(&mut out, events);
    out
}

fn resolve<'a>(url: CowStr<'a>, prefix: &str, dir: &str) -> CowStr<'a> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return url;
    }
    if let Some(scheme) = scheme(trimmed) {
        let allowed = ["http", "https", "mailto"]
            .iter()
            .any(|ok| ok.eq_ignore_ascii_case(scheme));
        return if allowed { url } else { CowStr::Borrowed("#") };
    }

    // Keep `?query` and `#fragment` as they are; only the path is resolved.
    let split = trimmed.find(['?', '#']).unwrap_or(trimmed.len());
    let (path, rest) = trimmed.split_at(split);
    let (start, path) = match path.strip_prefix('/') {
        Some(from_root) => ("", from_root),
        None => (dir, path),
    };
    let mut parts: Vec<&str> = start.split('/').filter(|p| !p.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            // Stepping above the root stays at the root.
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let joined = parts.join("/");
    let url = if joined.is_empty() {
        format!("{prefix}{rest}")
    } else {
        format!("{prefix}/{joined}{rest}")
    };
    CowStr::Boxed(url.into_boxed_str())
}

/// The scheme of an absolute URL (`https` in `https://...`), if it has one.
fn scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    (first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
    .then_some(scheme)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: LinkBase<'static> = LinkBase {
        blob: "/ada/site/blob/main",
        raw: "/ada/site/raw/main",
        dir: "docs",
    };

    #[test]
    fn raw_html_is_escaped() {
        let html = render(
            "hi <script>alert(1)</script>\n\n<img src=x onerror=alert(1)>",
            &BASE,
        );
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("<img"), "{html}");
        assert!(html.contains("&lt;script&gt;"), "{html}");
    }

    #[test]
    fn dangerous_schemes_are_dropped() {
        for url in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,x",
            "vbscript:x",
        ] {
            let html = render(&format!("[x]({url}) ![y]({url})"), &BASE);
            assert!(!html.to_lowercase().contains(&url.to_lowercase()), "{html}");
            assert!(html.contains("href=\"#\""), "{html}");
        }
        let html = render("[a](https://example.com) [b](mailto:a@b.c)", &BASE);
        assert!(html.contains("href=\"https://example.com\""));
        assert!(html.contains("href=\"mailto:a@b.c\""));
    }

    #[test]
    fn relative_links_point_into_the_repository() {
        let html = render(
            "[a](setup.md) [b](../README.md#usage) [c](/src/lib.rs) [d](#top) ![e](img/logo.png)",
            &BASE,
        );
        assert!(
            html.contains("href=\"/ada/site/blob/main/docs/setup.md\""),
            "{html}"
        );
        assert!(
            html.contains("href=\"/ada/site/blob/main/README.md#usage\""),
            "{html}"
        );
        assert!(
            html.contains("href=\"/ada/site/blob/main/src/lib.rs\""),
            "{html}"
        );
        assert!(html.contains("href=\"#top\""), "{html}");
        assert!(
            html.contains("src=\"/ada/site/raw/main/docs/img/logo.png\""),
            "{html}"
        );
        // `..` past the root stays inside the repository.
        let html = render("[x](../../../etc/passwd)", &BASE);
        assert!(
            html.contains("href=\"/ada/site/blob/main/etc/passwd\""),
            "{html}"
        );
    }

    #[test]
    fn tables_and_task_lists_render() {
        let html = render("| a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] done\n", &BASE);
        assert!(html.contains("<table>"), "{html}");
        assert!(html.contains("checkbox"), "{html}");
    }
}
