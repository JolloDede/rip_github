use rip_templating::{DOCTYPE, Markup, Raw, Render, html};

use super::{auth::LOGOUT, style};
use crate::db::models::User;

/// Where the Tailwind build (`just css`) is served, see `handlers::stylesheet`.
pub const STYLESHEET: &str = "/assets/app.css";

/// Puts the `.dark` theme class on `<html>` when the OS asks for dark mode.
/// Inline in `<head>` so the page never flashes light first.
const THEME_SCRIPT: &str = "document.documentElement.classList.toggle('dark', \
    window.matchMedia('(prefers-color-scheme: dark)').matches);";

/// The nav dropdowns are `<details>` elements, so they open without JS. This
/// only closes an open one on a click outside it, on Escape, or when another
/// one opens.
const DROPDOWN_SCRIPT: &str = "(function(){\
    var menus=function(){return document.querySelectorAll('details[data-dropdown]')};\
    document.addEventListener('click',function(e){menus().forEach(function(d){\
    if(d.open&&!d.contains(e.target))d.open=false;});});\
    document.addEventListener('keydown',function(e){if(e.key==='Escape')menus().forEach(function(d){\
    if(d.open){d.open=false;d.querySelector('summary').focus();}});});\
    menus().forEach(function(d){d.addEventListener('toggle',function(){if(d.open)menus().forEach(function(o){\
    if(o!==d)o.open=false;});});});})();";

/// The page shell every full page is rendered into, with the navigation bar
/// for `user` (`None` for an anonymous visitor) on top:
/// `{page(Some(&user), html! { h1 { "Hi" } })}`.
pub fn page<'a>(
    user: Option<&'a User>,
    children: impl Render + 'a,
) -> Markup<impl Fn(&mut String) + 'a> {
    shell(user, style::MAIN, children)
}

/// Like [`page`], with a content column as wide as the navigation bar, for
/// pages that show code and file lists.
pub fn wide_page<'a>(
    user: Option<&'a User>,
    children: impl Render + 'a,
) -> Markup<impl Fn(&mut String) + 'a> {
    shell(user, style::MAIN_WIDE, children)
}

fn shell<'a>(
    user: Option<&'a User>,
    main_class: &'static str,
    children: impl Render + 'a,
) -> Markup<impl Fn(&mut String) + 'a> {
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
                {navbar(user)}
                main {
                    class: main_class,
                    {children}
                }
                script { {Raw(DROPDOWN_SCRIPT)} }
            }
        }
    }
}

/// The bar across the top: the site name and Groups on the left; for a signed-in
/// user a "+" menu (New repository, New group) and a menu under their name (Your
/// profile, Sign out) on the right, otherwise links to sign in or register.
fn navbar(user: Option<&User>) -> impl Render + '_ {
    html! {
        header {
            class: style::NAV,
            nav {
                class: style::NAV_INNER,
                aria_label: "Main",
                div {
                    class: "flex items-center gap-3",
                    a { class: style::NAV_BRAND, href: "/", "rip_git" }
                    a { class: style::NAV_LINK, href: super::groups::GROUPS_PAGE, "Groups" }
                }
                div {
                    class: "flex items-center gap-2",
                    if let Some(user) = user {
                        details {
                            class: style::DROPDOWN,
                            data_dropdown: true,
                            summary {
                                class: style::NAV_BUTTON,
                                aria_label: "Create new",
                                title: "Create new",
                                span { class: "text-lg leading-none", aria_hidden: "true", "+" }
                                span { class: style::CARET, aria_hidden: "true", "▾" }
                            }
                            div {
                                class: style::DROPDOWN_MENU,
                                a {
                                    class: style::DROPDOWN_ITEM,
                                    href: rip_api::NEW_REPO_PAGE,
                                    "New repository"
                                }
                                a {
                                    class: style::DROPDOWN_ITEM,
                                    href: super::groups::NEW_GROUP_PAGE,
                                    "New group"
                                }
                            }
                        }
                        details {
                            class: style::DROPDOWN,
                            data_dropdown: true,
                            summary {
                                class: style::NAV_BUTTON,
                                span { class: "max-w-40 truncate", {user.username.as_str()} }
                                span { class: style::CARET, aria_hidden: "true", "▾" }
                            }
                            div {
                                class: style::DROPDOWN_MENU,
                                p {
                                    class: style::DROPDOWN_HEADER,
                                    "Signed in as "
                                    strong { class: "text-ink", {user.username.as_str()} }
                                }
                                a {
                                    class: style::DROPDOWN_ITEM,
                                    href: {rip_api::user_page(&user.username)},
                                    "Your profile"
                                }
                                a {
                                    class: style::DROPDOWN_ITEM,
                                    href: super::tokens::TOKENS_PAGE,
                                    "Access tokens"
                                }
                                a {
                                    class: style::DROPDOWN_ITEM,
                                    href: super::keys::KEYS_PAGE,
                                    "SSH keys"
                                }
                                form {
                                    method: "post",
                                    action: LOGOUT,
                                    button {
                                        class: style::DROPDOWN_ITEM,
                                        r#type: "submit",
                                        "Sign out"
                                    }
                                }
                            }
                        }
                    } else {
                        a { class: style::NAV_LINK, href: "/login", "Sign in" }
                        a { class: style::BUTTON, href: "/register", "Sign up" }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn user() -> User {
        User {
            id: 1,
            username: "dede".into(),
            e_mail: "dede@example.com".into(),
            created_at: Utc::now(),
            last_login: None,
            role: "user".into(),
            password_hash: None,
        }
    }

    #[test]
    fn signed_in_nav_has_new_repo_and_sign_out_menus() {
        let user = user();
        let html = page(Some(&user), "body").render();
        assert!(html.contains("<nav"));
        assert!(html.contains(&format!("href=\"{}\"", rip_api::NEW_REPO_PAGE)));
        assert!(html.contains("New repository"));
        assert!(html.contains("dede"));
        assert!(html.contains("href=\"/dede\""));
        assert!(html.contains("Your profile"));
        assert!(html.contains(&format!("action=\"{LOGOUT}\"")));
        assert!(!html.contains("href=\"/login\""));
    }

    #[test]
    fn anonymous_nav_links_to_sign_in() {
        let html = page(None, "body").render();
        assert!(html.contains("href=\"/login\""));
        assert!(html.contains("href=\"/register\""));
        assert!(!html.contains("New repository"));
        assert!(!html.contains(LOGOUT));
    }
}
