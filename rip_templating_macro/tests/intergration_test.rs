use rip_templating_macro::html;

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

fn html_comp(children: String) -> String {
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
                list.iter().map(|item| html! { li { {format!("{}", item)} } }).collect::<String>()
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

    assert_eq!(autofocused, "<input autofocus></input>");
    assert_eq!(not_autofocused, "<button></button>");
}
