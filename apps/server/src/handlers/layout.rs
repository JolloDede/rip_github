use rip_templating::{DOCTYPE, Raw, Render, html};

use super::style;

/// Where the Tailwind build (`just css`) is served, see `handlers::stylesheet`.
pub const STYLESHEET: &str = "/assets/app.css";

/// Puts the `.dark` theme class on `<html>` when the OS asks for dark mode.
/// Inline in `<head>` so the page never flashes light first.
const THEME_SCRIPT: &str = "document.documentElement.classList.toggle('dark', \
    window.matchMedia('(prefers-color-scheme: dark)').matches);";

/// The page shell every full page is rendered into: `html_layout { h1 { "Hi" } }`.
pub fn html_layout(children: impl Render) -> impl Render {
    html! {
        {DOCTYPE}
        html {
            head {
                meta { charset: "utf-8" }
                meta { name: "viewport", content: "width=device-width, initial-scale=1" }
                title { "rip_git" }
                link { rel: "stylesheet", href: STYLESHEET }
                script { {Raw(THEME_SCRIPT)} }
            }
            body {
                class: style::BODY,
                main {
                    class: style::MAIN,
                    {children}
                }
            }
        }
    }
}
