# rip_templating

A small Rust HTML templating library built around a proc-macro `html!` macro for composing HTML fragments and components without writing raw string concatenation.

## Features

- Declarative HTML generation with Rust-like syntax
- Component support via the `#[Component]` attribute
- Automatic attribute rendering for HTML and HTMX attributes
- Works in plain Rust and with `axum::response::Html`
- Lightweight, no runtime templating engine required

## Installation

Add this crate to your project:

```toml
[dependencies]
rip_templating = { version = "0.2.3" }
```

If you want Axum integration, enable the feature:

```toml
[dependencies]
rip_templating = { version = "0.2.3", features = ["axum"] }
```

## Usage

```rust
use rip_templating::html;

let page = html! {
    html {
        head {
            title { "Welcome" }
        }
        body {
            div {
                class: "container",
                p { "Hello from rip_templating!" }
            }
        }
    }
};

assert!(page.contains("<div class=\"container\">"));
```

### HTMX attributes

```rust
use rip_templating::html;

let button = html! {
    button {
        hx_get: "/items",
        hx_trigger: "click",
        "Load items"
    }
};

assert!(button.contains("hx-get=\"/items\""));
```

### Conditionals

Use Rust-like `if`, `if let`, and `else` blocks to render content conditionally. Branches
can contain any template nodes, including elements, text, expressions, loops, and
components:

```rust
use rip_templating::html;

let logged_in = true;

let page = html! {
    div {
        if logged_in {
            p { "Welcome back!" }
        } else {
            p { "Please sign in." }
        }
    }
};

assert!(page.contains("Welcome back!"));
```

`if let` patterns can be used when rendering optional values:

```rust
use rip_templating::html;

let username = Some("Ada");

let page = html! {
    p {
        if let Some(name) = username {
            "Welcome, "
            {name}
        } else {
            "Please sign in."
        }
    }
};

assert!(page.contains("Welcome, Ada"));
```

### Match expressions

Use `match` to select template content based on a Rust value. Match arms support
normal Rust patterns and can render text, expressions, or complete HTML nodes:

```rust
use rip_templating::html;

enum Status {
    Loading,
    Ready,
    Failed,
}

let status = Status::Ready;

let page = html! {
    div {
        match status {
            Status::Loading => p { "Loading..." },
            Status::Ready => strong { "Ready" },
            Status::Failed => "Something went wrong.",
        }
    }
};

assert!(page.contains("<strong>Ready</strong>"));
```

### For loops

Use `for` loops to render repeated content from an iterable:

```rust
use rip_templating::html;

let items = vec!["One", "Two", "Three"];

let list = html! {
    ul {
        for item in items {
            li { {item} }
        }
    }
};

assert!(list.contains("<li>One</li>"));
assert!(list.contains("<li>Three</li>"));
```

Loop sources can also be borrowed, which is useful for nested loops or when the
collection must remain available after rendering:

```rust
use rip_templating::html;

let groups = vec!["First", "Second"];
let items = vec!["One", "Two"];

let list = html! {
    for group in &groups {
        h2 { {group} }
        ul {
            for item in &items {
                li { {item} }
            }
        }
    }
};

assert!(list.contains("<h2>First</h2>"));
assert!(list.contains("<li>Two</li>"));
```

### Boolean option attributes

For an `option` element, `selected` is rendered as an HTML boolean attribute:
`selected: true` produces `selected`, while `selected: false` omits it.

```rust
use rip_templating::html;

let is_selected = true;

let option = html! {
    option {
        selected: is_selected,
        "Preferred option"
    }
};

assert!(option.contains("<option selected>"));
```

### Components

```rust
use rip_templating::{Component, html};

#[Component]
fn card(children: Element) {
    html! {
        div {
            class: "card",
            {children}
        }
    }
}

let output = html! {
    card {
        p { "Hello" }
    }
};

assert!(output.contains("<div class=\"card\"><p>Hello</p></div>"));
```

## Axum support

With the `axum` feature enabled, the `html!` macro returns `axum::response::Html`:

```rust
use rip_templating::html;

async fn handler() -> axum::response::Html {
    html! {
        div { "Rendered by Axum" }
    }
}
```

## Running tests

```bash
cargo test
```

## License

This project is licensed under the MIT License. See the [LICENSE](LICENSE) file for details.
