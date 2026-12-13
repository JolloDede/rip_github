//! Code generation for `html!`.
//!
//! A template is compiled into a closure that writes into one `&mut String`.
//! Static HTML next to each other (tags, attributes, text literals) is merged into a
//! single string literal at compile time, so `div { class: "card", p { "Hi" } }`
//! becomes one `push_str("<div class=\"card\"><p>Hi</p></div>")`. Only expressions,
//! control flow and component calls produce extra code.

use proc_macro2::{Ident, Span, TokenStream};
use quote::quote;
use syn::LitStr;

use crate::consts::{BOOLEAN_ATTRIBUTES, VOID_ELEMENTS};
use crate::{Attribute, AttributeValue, ElseBranch, Node};

/// One piece of generated output: static HTML, or code that writes dynamic HTML.
enum Part {
    Static(String),
    Code(TokenStream),
}

/// Collects the parts of one block of template code.
struct Block<'a> {
    buf: &'a Ident,
    parts: Vec<Part>,
    /// Bytes of static HTML in this block and every block nested in it.
    static_len: usize,
}

impl<'a> Block<'a> {
    fn new(buf: &'a Ident) -> Self {
        Block {
            buf,
            parts: Vec::new(),
            static_len: 0,
        }
    }

    /// Adds static HTML, merging it into the previous static part when there is one.
    fn push_static(&mut self, html: &str) {
        self.static_len += html.len();
        if let Some(Part::Static(last)) = self.parts.last_mut() {
            last.push_str(html);
        } else {
            self.parts.push(Part::Static(html.to_owned()));
        }
    }

    fn push_code(&mut self, code: TokenStream) {
        self.parts.push(Part::Code(code));
    }

    /// Writes `expression` into the buffer, HTML-escaped unless it is a `Raw` or `Markup`.
    /// Types that implement `Render` take the fast path; any other `Display` type falls
    /// back to escaped formatting (see `rip_templating::__private`).
    fn push_expression(&mut self, expression: &syn::Expr) {
        let buf = self.buf;
        self.push_code(quote! {
            {
                #[allow(unused_imports)]
                use ::rip_templating::__private::{ViaDisplay as _, ViaRender as _};
                (&::rip_templating::__private::Wrap(&(#expression))).__rip_render(#buf);
            }
        });
    }

    /// Compiles `nodes` into a nested block, such as a loop body, and returns its code.
    fn nested(&mut self, nodes: &[Node]) -> TokenStream {
        let mut block = Block::new(self.buf);
        block.push_nodes(nodes);
        self.static_len += block.static_len;
        block.finish()
    }

    fn finish(self) -> TokenStream {
        let buf = self.buf;
        let statements = self.parts.into_iter().map(|part| match part {
            Part::Static(html) => {
                let lit = LitStr::new(&html, Span::call_site());
                quote! { #buf.push_str(#lit); }
            }
            Part::Code(code) => code,
        });
        quote! { #(#statements)* }
    }

    fn push_nodes(&mut self, nodes: &[Node]) {
        for node in nodes {
            self.push_node(node);
        }
    }

    fn push_node(&mut self, node: &Node) {
        match node {
            Node::Text(text) => self.push_static(&escape(text)),
            Node::Variable(expression) => self.push_expression(expression),
            Node::Element {
                name,
                attributes,
                children,
            } => {
                self.push_static("<");
                self.push_static(name);
                for attribute in attributes {
                    self.push_attribute(attribute);
                }
                self.push_static(">");
                if !VOID_ELEMENTS.contains(&name.as_str()) {
                    self.push_nodes(children);
                    self.push_static("</");
                    self.push_static(name);
                    self.push_static(">");
                }
            }
            Node::Component { name, children } => {
                // The children become a lazy `Markup` that the component writes into
                // the same buffer, so nothing is rendered into a temporary String.
                let component = Ident::new(name, Span::call_site());
                let buf = self.buf;
                let mut block = Block::new(buf);
                block.push_nodes(children);
                let children_hint = block.static_len;
                self.static_len += children_hint;
                let children = block.finish();
                self.push_code(quote! {
                    ::rip_templating::Render::render_to(
                        &#component(::rip_templating::Markup::new(
                            #children_hint,
                            |#buf: &mut ::std::string::String| { #children },
                        )),
                        #buf,
                    );
                });
            }
            Node::Loop {
                pattern,
                list,
                children,
            } => {
                let body = self.nested(children);
                let list = borrow_if_place(list);
                self.push_code(quote! {
                    for #pattern in #list {
                        #body
                    }
                });
            }
            Node::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let code = self.if_chain(condition, then_branch, else_branch.as_ref());
                self.push_code(code);
            }
            Node::Match { expression, arms } => {
                let arms: Vec<TokenStream> = arms
                    .iter()
                    .map(|arm| {
                        let pattern = &arm.pattern;
                        let guard = arm.guard.as_ref().map(|guard| quote! { if #guard });
                        let body = self.nested(&arm.body);
                        quote! { #pattern #guard => { #body } }
                    })
                    .collect();
                self.push_code(quote! {
                    match #expression {
                        #(#arms),*
                    }
                });
            }
        }
    }

    fn if_chain(
        &mut self,
        condition: &syn::Expr,
        then_branch: &[Node],
        else_branch: Option<&ElseBranch>,
    ) -> TokenStream {
        let then_body = self.nested(then_branch);
        let else_code = match else_branch {
            None => quote! {},
            Some(ElseBranch::Nodes(nodes)) => {
                let body = self.nested(nodes);
                quote! { else { #body } }
            }
            Some(ElseBranch::If(node)) => match node.as_ref() {
                Node::If {
                    condition,
                    then_branch,
                    else_branch,
                } => {
                    let nested = self.if_chain(condition, then_branch, else_branch.as_ref());
                    quote! { else #nested }
                }
                other => {
                    let body = self.nested(std::slice::from_ref(other));
                    quote! { else { #body } }
                }
            },
        };
        quote! {
            if #condition {
                #then_body
            } #else_code
        }
    }

    fn push_attribute(&mut self, attribute: &Attribute) {
        let name = attribute_name(&attribute.name);
        match &attribute.value {
            AttributeValue::Literal(value) => {
                self.push_static(&format!(" {name}=\"{}\"", escape(value)));
            }
            AttributeValue::Expression(expression)
                if BOOLEAN_ATTRIBUTES.contains(&name.as_str()) =>
            {
                let buf = self.buf;
                let html = LitStr::new(&format!(" {name}"), Span::call_site());
                self.push_code(quote! {
                    if #expression {
                        #buf.push_str(#html);
                    }
                });
            }
            AttributeValue::Expression(expression) => {
                self.push_static(&format!(" {name}=\""));
                self.push_expression(expression);
                self.push_static("\"");
            }
        }
    }
}

/// Generates a `rip_templating::Markup` that renders `nodes`.
pub fn render(nodes: Vec<Node>) -> TokenStream {
    // Mixed-site hygiene keeps the buffer variable invisible to user expressions.
    let buf = Ident::new("__rip_buf", Span::mixed_site());
    let mut block = Block::new(&buf);
    block.push_nodes(&nodes);
    let size_hint = block.static_len;
    let body = block.finish();
    quote! {
        ::rip_templating::Markup::new(
            #size_hint,
            move |#buf: &mut ::std::string::String| {
                let _ = &#buf;
                #body
            },
        )
    }
}

/// `hx_get` becomes `hx-get`, and `r#type` becomes `type`.
fn attribute_name(name: &str) -> String {
    name.strip_prefix("r#").unwrap_or(name).replace('_', "-")
}

/// A template is rendered by a `Fn` closure and may be rendered more than once, so a
/// loop over a variable or field (`for item in items`) iterates it by reference instead
/// of moving it. Other expressions, such as `0..n` or `items.iter()`, are left as they are.
/// The method call auto-derefs, so this also works when `items` is already a reference.
fn borrow_if_place(list: &syn::Expr) -> TokenStream {
    match list {
        syn::Expr::Path(_) | syn::Expr::Field(_) => quote! { (&#list).into_iter() },
        _ => quote! { #list },
    }
}

/// HTML-escapes text that is known at compile time.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}
