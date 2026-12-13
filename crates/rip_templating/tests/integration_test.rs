use rip_templating::{Raw, Render, html};

#[test]
fn basic() {
    let test = html!("Hello World");
    assert_eq!(test, "Hello World");
}

#[test]
fn basic_html() {
    let test = html! {
        div { "Test" }
    };
    assert_eq!(test, "<div>Test</div>");
}

#[test]
fn nested_html() {
    let test = html! {
        div { div { "Test" } }
    };
    assert_eq!(test, "<div><div>Test</div></div>");
}

#[test]
fn class_html() {
    let test = html! {
        div {
            class: "bg-red-600",
            "Test"
        }
    };
    assert_eq!(test, "<div class=\"bg-red-600\">Test</div>");
}

#[test]
fn htmx_tags() {
    let test = html! {
        div {
            hx_trigger: "click",
            "Test"
        }
    };
    assert_eq!(test, "<div hx-trigger=\"click\">Test</div>");
}

#[test]
fn special_elements() {
    let test = html! {
        hr {}
    };
    assert_eq!(test, "<hr>");

    let test = html! {
        img {
            src: "bla",
            alt: "bla"
        }
    };
    assert_eq!(test, "<img src=\"bla\" alt=\"bla\">");
}

fn html_comp(children: impl Render) -> impl Render {
    html! {
       html {
          {children}
       }
    }
}

#[test]
fn component_call() {
    let test = html! {
        html_comp {
           p {
               "test"
           }
        }
    };

    assert_eq!(test, "<html><p>test</p></html>");
}

#[test]
fn conditionals() {
    let test_true = html! {
        p {
            {
                if true {
                    "test"
                }else{""}
            }
        }
    };

    let test_false = html! {
        p {
            {
                if false {
                    "test"
                }else{""}
            }
        }
    };

    assert_eq!(test_true, "<p>test</p>");
    assert_eq!(test_false, "<p></p>");
}

#[test]
fn inline_condition() {
    let test_true = html! {
        p {
            if true {
                "test"
            }
        }
        if true {
            p {}
        }
    };

    let test_false = html! {
        p {
            if false {
                ""
            } else {
                "test"
            }
        }
    };

    let test_bracket = html! {
        p {
            if (true && true) {
                "test"
            }
        }
    };

    assert_eq!(test_true, "<p>test</p><p></p>");
    assert_eq!(test_false, "<p>test</p>");
    assert_eq!(test_bracket, "<p>test</p>");
}

#[test]
fn mapping_lists() {
    let list = vec!["bla", "test"];
    let test = html! {
        ul {
            {
                Raw(list.iter().map(|item| html! { li { {format!("{}", item)} } }.render()).collect::<String>())
            }
        }
    };

    assert_eq!(test, "<ul><li>bla</li><li>test</li></ul>");
}

#[test]
fn loops() {
    let list = vec!["bla", "test"];
    let test = html! {
        ul {
            for item in list {
                li {
                    {item}
                }
            }
        }
    };

    assert_eq!(test, "<ul><li>bla</li><li>test</li></ul>");
}

#[test]
fn nested_tuple_deconstruction_in_loops() {
    let list = vec![(("first", "last"), 2)];
    let test = html! {
        ul {
            for ((first, last), count) in list {
                li {
                    p {{first}}
                    p {{last}}
                    p {{count}}
                }
            }
        }
    };

    assert_eq!(test, "<ul><li><p>first</p><p>last</p><p>2</p></li></ul>");
}

#[test]
fn deconstruction_in_loops() {
    let list = vec![("name", "alter"), ("name 2", "neues alter")];
    let test = html! {
        ul {
            for (name, alter) in list {
                li {
                    p {{name}}
                    p {{alter}}
                }
            }
        }
    };

    assert_eq!(
        test,
        "<ul><li><p>name</p><p>alter</p></li><li><p>name 2</p><p>neues alter</p></li></ul>"
    );
}

#[test]
fn nested_loops() {
    let lists = vec!["first", "second"];
    let items = vec!["bla", "test"];

    let test = html! {
        for list in lists {
            h1 { {list} }
           ul {
               for item in &items {
                   li {
                       {item}
                   }
               }
           }
        }
    };

    assert_eq!(
        test,
        "<h1>first</h1><ul><li>bla</li><li>test</li></ul><h1>second</h1><ul><li>bla</li><li>test</li></ul>"
    );
}

#[test]
fn expressions_as_attributes() {
    let class = "test";

    let test = html! {
        p {
            class: {class},
            name: {"test"}
        }
    };

    assert_eq!(test, "<p class=\"test\" name=\"test\"></p>")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum States {
    Stopped,
    Starting,
    Running,
}

#[test]
fn match_statements() {
    let state = States::Starting;

    let test = html! {
        p {
            match state {
               States::Starting => "starting" ,
               States::Stopped => "stopped" ,
               States::Running => "running" ,
            }
        }
    };

    assert_eq!(test, "<p>starting</p>")
}

#[test]
fn control_flow_can_render_html_nodes() {
    let state = States::Running;
    let test = html! {
        section {
            if state == States::Running {
                strong { "running" }
            } else {
                "stopped"
            }
            match state {
                States::Starting => "starting",
                States::Stopped => em { "stopped" },
                States::Running => span { "running" },
            }
        }
    };

    assert_eq!(
        test,
        "<section><strong>running</strong><span>running</span></section>"
    );
}

#[test]
fn if_let() {
    let opt = Some("test");

    let test = html! {
        p {
            if let Some(text) = opt {
                {text}
            }
        }
    };

    assert_eq!(test, "<p>test</p>")
}

#[test]
fn option_select() {
    let selected = html! {
        option {
            selected: true,
        }
    };

    let not_selected = html! {
        option {
            selected: false,
        }
    };

    assert_eq!(selected, "<option selected></option>");
    assert_eq!(not_selected, "<option></option>");
}

#[test]
fn autofocus() {
    let autofocused = html! {
        input {
            autofocus: true,
        }
    };

    let not_autofocused = html! {
        button {
            autofocus: false,
        }
    };

    assert_eq!(autofocused, "<input autofocus>");
    assert_eq!(not_autofocused, "<button></button>");
}

#[test]
fn escapes_expressions() {
    let title = "<script>alert('x')</script> & co";
    let test = html! {
        p { {title} }
    };

    assert_eq!(
        test,
        "<p>&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt; &amp; co</p>"
    );
}

#[test]
fn escapes_attribute_values() {
    let class = "a\" onclick=\"evil()";
    let test = html! {
        div {
            class: {class},
            hx_vals: r#"{"id": 1}"#,
        }
    };

    assert_eq!(
        test,
        "<div class=\"a&quot; onclick=&quot;evil()\" hx-vals=\"{&quot;id&quot;: 1}\"></div>"
    );
}

#[test]
fn escapes_text_literals() {
    let test = html! {
        p { "1 < 2 & 3 > 2" }
    };

    assert_eq!(test, "<p>1 &lt; 2 &amp; 3 &gt; 2</p>");
}

#[test]
fn raw_is_not_escaped() {
    let trusted = "<b>bold</b>";
    let test = html! {
        p { {Raw(trusted)} }
    };

    assert_eq!(test, "<p><b>bold</b></p>");
}

fn html_layout(children: impl Render) -> impl Render {
    html! {
        html {
            body {
                main { {children} }
            }
        }
    }
}

fn html_card(children: impl Render) -> impl Render {
    html! {
        div {
            class: "card",
            {children}
        }
    }
}

#[test]
fn nested_components_share_one_buffer() {
    let items = vec!["one", "two"];
    let test = html! {
        html_layout {
            for item in items {
                html_card { p { {item} } }
            }
        }
    };

    assert_eq!(
        test,
        "<html><body><main><div class=\"card\"><p>one</p></div><div class=\"card\"><p>two</p></div></main></body></html>"
    );
}

fn issue_row(title: &str, open: bool) -> impl Render + '_ {
    html! {
        li {
            {title}
            if open { span { "open" } }
        }
    }
}

#[test]
fn components_with_arguments_can_be_spliced() {
    let test = html! {
        ul {
            {issue_row("First", true)}
            {issue_row("Second", false)}
        }
    };

    assert_eq!(
        test,
        "<ul><li>First<span>open</span></li><li>Second</li></ul>"
    );
}

#[test]
fn markup_can_be_rendered_more_than_once() {
    let names = vec![String::from("Ada"), String::from("Grace")];
    let test = html! {
        for name in names {
            p { {name} }
        }
    };

    assert_eq!(test.render(), "<p>Ada</p><p>Grace</p>");
    assert_eq!(test.render(), "<p>Ada</p><p>Grace</p>");
}

#[test]
fn void_elements_have_no_closing_tag() {
    let test = html! {
        input { r#type: "text", name: "username" }
        br {}
        meta { name: "viewport" }
    };

    assert_eq!(
        test,
        "<input type=\"text\" name=\"username\"><br><meta name=\"viewport\">"
    );
}

#[test]
fn boolean_attributes() {
    let checked = true;
    let disabled = false;
    let test = html! {
        input { r#type: "checkbox", checked: checked, disabled: disabled }
    };

    assert_eq!(test, "<input type=\"checkbox\" checked>");
}

#[test]
fn else_if_chains() {
    let n = 2;
    let test = html! {
        if n == 1 {
            "one"
        } else if n == 2 {
            "two"
        } else {
            "many"
        }
    };

    assert_eq!(test, "two");
}

#[test]
fn render_into_string() {
    let test: String = html! { p { "x" } }.into();
    assert_eq!(test, "<p>x</p>");
}

#[test]
fn loops_over_references_and_fields() {
    struct Repo {
        branches: Vec<&'static str>,
    }
    let repo = Repo {
        branches: vec!["main", "dev"],
    };
    let slice: &[&str] = &["a", "b"];
    let test = html! {
        for branch in repo.branches { {branch} }
        for item in slice { {item} }
        for i in 0..2 { {i} }
    };

    assert_eq!(test, "maindevab01");
}
