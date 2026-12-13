# rip_templating

A small Rust HTML templating library built around a proc-macro `html!` macro for composing HTML fragments and components without writing raw string concatenation.

## Features

- Declarative HTML generation with Rust-like syntax
- Compiled at build time: neighbouring static HTML is merged into a single string literal
- Lazy rendering into one buffer: layouts and components write into the same `String`,
  with no intermediate allocations
- Expressions and text are HTML-escaped by default, `Raw` opts out
- Component support through ordinary functions that take and return `impl Render`
- Automatic attribute rendering for HTML and HTMX attributes
- Works in plain Rust, and as an Axum response with the `axum` feature

## Installation

Add this crate to your project:

```toml
[dependencies]
rip_templating = { version = "0.5.0" }
```

If you want Axum integration, enable the feature:

```toml
[dependencies]
rip_templating = { version = "0.5.0", features = ["axum"] }
```

## Usage

`html!` returns a `Markup`: a lazy template that writes HTML when it is rendered.
Call `.render()` (from the `Render` trait) to get a `String`, or return it from an Axum
handler. Comparing a `Markup` with a string renders it, which keeps tests short.

```rust
use rip_templating::{Render, html};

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

assert!(page.render().contains("<div class=\"container\">"));
```

`html!` builds a `move` closure, so the values it uses are moved into the template.
That is what lets a handler or component return it. To keep using a `String` after a
template uses it, borrow it first (`let name = &name;`).

### Escaping

Text literals, `{expressions}` and attribute values are HTML-escaped. Use `Raw` for HTML
you trust; never wrap user input in it.

```rust
use rip_templating::{Raw, html};

let title = "<script>alert(1)</script>";
let page = html! {
    h1 { {title} }
    div { {Raw("<b>trusted</b>")} }
};

assert_eq!(page, "<h1>&lt;script&gt;alert(1)&lt;/script&gt;</h1><div><b>trusted</b></div>");
```

`{expr}` accepts anything that implements `Render` (strings, numbers, `Option`,
`Markup`, `Raw`, ...) or `std::fmt::Display`. `DOCTYPE` is a `Raw` constant.

### HTMX attributes

```rust
use rip_templating::{Render, html};

let button = html! {
    button {
        hx_get: "/items",
        hx_trigger: "click",
        "Load items"
    }
};

assert!(button.render().contains("hx-get=\"/items\""));
```

### Conditionals

Use Rust-like `if`, `if let`, and `else` blocks to render content conditionally. Branches
can contain any template nodes, including elements, text, expressions, loops, and
components:

```rust
use rip_templating::{Render, html};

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

assert!(page.render().contains("Welcome back!"));
```

`if let` patterns can be used when rendering optional values:

```rust
use rip_templating::{Render, html};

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

assert!(page.render().contains("Welcome, Ada"));
```

### Match expressions

Use `match` to select template content based on a Rust value. Match arms support
normal Rust patterns and can render text, expressions, or complete HTML nodes:

```rust
use rip_templating::{Render, html};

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

assert!(page.render().contains("<strong>Ready</strong>"));
```

### For loops

Use `for` loops to render repeated content from an iterable. A template can be rendered
more than once, so a loop over a variable or field (`for item in items`) iterates it by
reference. Other expressions, such as `0..n` or `items.iter().rev()`, are used as written.

```rust
use rip_templating::{Render, html};

let items = vec!["One", "Two", "Three"];

let list = html! {
    ul {
        for item in items {
            li { {item} }
        }
    }
};

assert!(list.render().contains("<li>One</li>"));
assert!(list.render().contains("<li>Three</li>"));
```

Loop sources can also be borrowed, which is useful for nested loops or when the
collection must remain available after rendering:

```rust
use rip_templating::{Render, html};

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

assert!(list.render().contains("<h2>First</h2>"));
assert!(list.render().contains("<li>Two</li>"));
```

Loop patterns support tuple deconstruction, including nested tuples:

```rust
use rip_templating::{Render, html};

let people = vec![("Ada", 36), ("Grace", 85)];
let list = html! {
    ul {
        for (name, age) in people {
            li {
                {name}
                ": "
                {age}
            }
        }
    }
};

assert!(list.render().contains("<li>Ada: 36</li>"));
```

### Boolean attributes

`autofocus`, `checked`, `disabled`, `hidden`, `multiple`, `readonly`, `required` and
`selected` take a `bool` expression: `selected: true` produces `selected`, while
`selected: false` omits it.

```rust
use rip_templating::{Render, html};

let is_selected = true;

let option = html! {
    option {
        selected: is_selected,
        "Preferred option"
    }
};

assert!(option.render().contains("<option selected>"));
```

### Void elements

`area`, `base`, `br`, `col`, `embed`, `hr`, `img`, `input`, `link`, `meta`, `source`,
`track` and `wbr` have no closing tag and cannot have children: `input { name: "q" }`
renders `<input name="q">`.

### Components

Component functions are ordinary functions that take their children as `impl Render` and
return `impl Render`. Prefix the function name with `html_` so the template parser
recognizes it as a component. The children are passed lazily and the component writes
them straight into the caller's buffer, so nesting layouts and components does not copy
any HTML.

```rust
use rip_templating::{Render, html};

fn html_card(children: impl Render) -> impl Render {
    html! {
        div {
            class: "card",
            {children}
        }
    }
}

let output = html! {
    html_card {
        p { "Hello" }
    }
};

assert_eq!(output, "<div class=\"card\"><p>Hello</p></div>");
```

Any function that returns `impl Render` can also be spliced in as an expression, which
is the way to pass arguments:

```rust
use rip_templating::{Render, html};

fn issue_row(title: &str, open: bool) -> impl Render + '_ {
    html! {
        li {
            {title}
            if open { span { "open" } }
        }
    }
}

let list = html! {
    ul {
        {issue_row("Fix login", true)}
    }
};

assert_eq!(list, "<ul><li>Fix login<span>open</span></li></ul>");
```

## Axum support

With the `axum` feature enabled, `Markup` implements `IntoResponse`, so a handler can
return `html!` directly. It is rendered into one buffer and sent as `text/html`:

```rust,ignore
use axum::response::IntoResponse;
use rip_templating::html;

async fn handler() -> impl IntoResponse {
    let issues = vec![String::from("Fix login")];
    html! {
        ul {
            for issue in issues {
                li { {issue} }
            }
        }
    }
}
```

## Running tests

```bash
cargo test
```

## License

This project is licensed under the MIT License. See the [LICENSE](LICENSE) file for details.
