use rip_templating::{DOCTYPE, Render, html};

/// The page shell every full page is rendered into: `html_layout { h1 { "Hi" } }`.
pub fn html_layout(children: impl Render) -> impl Render {
    html! {
        {DOCTYPE}
        html {
            head {
                meta { charset: "utf-8" }
                meta { name: "viewport", content: "width=device-width, initial-scale=1" }
                title { "rip_git" }
            }
            body {
                main {
                    {children}
                }
            }
        }
    }
}
