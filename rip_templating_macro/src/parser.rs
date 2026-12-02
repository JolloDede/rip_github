use syn::Ident;
use syn::LitStr;
use syn::Result;
use syn::Token;
use syn::parse::{Parse, ParseStream};
use syn::token::Brace;

use crate::consts::HTML_ATTRIBUTES;
use crate::consts::HTMX_ATTRIBUTES;
use crate::consts::SPECIAL_ELEMENTS;

pub struct HtmlInput {
    pub nodes: Vec<Node>,
}

impl Parse for HtmlInput {
    fn parse(input: ParseStream) -> Result<Self> {
        let mut nodes = Vec::new();

        while !input.is_empty() {
            nodes.push(input.parse()?);
        }

        Ok(HtmlInput { nodes })
    }
}

pub struct Attribute {
    pub name: String,
    pub value: AttributeValue,
}

pub enum AttributeValue {
    Literal(String),
    Expression(syn::Expr),
}

pub enum Node {
    Element {
        name: String,
        children: Vec<Node>,
        attributes: Vec<Attribute>,
    },
    Text(String),
    Variable(syn::Expr),
    Component {
        name: String,
        children: Vec<Node>,
    },
    Loop {
        pattern: syn::Pat,
        list: syn::Expr,
        children: Vec<Node>,
    },
    If {
        condition: Box<syn::Expr>,
        then_branch: Vec<Node>,
        else_branch: Option<ElseBranch>,
    },
    Match {
        expression: syn::Expr,
        arms: Vec<MatchArm>,
    },
}

pub enum ElseBranch {
    Nodes(Vec<Node>),
    If(Box<Node>),
}

pub struct MatchArm {
    pub pattern: syn::Pat,
    pub guard: Option<syn::Expr>,
    pub body: Vec<Node>,
}

impl Parse for Node {
    fn parse(input: ParseStream) -> Result<Self> {
        if input.peek(Ident) {
            let ident: Ident = input.parse()?;
            let content;
            syn::braced!(content in input);
            let attributes = parse_attributes(&content)?;
            let children = parse_children(&content)?;
            if SPECIAL_ELEMENTS.contains(&ident.to_string().as_str()) && !children.is_empty() {
                return Err(input.error(format!(
                    "Elements in this list: {} dont have child elements",
                    SPECIAL_ELEMENTS.join(",")
                )));
            }

            let name = ident.to_string();
            if name.starts_with("html_") {
                return Ok(Node::Component { name, children });
            }

            return Ok(Node::Element {
                name,
                attributes: attributes,
                children: children,
            });
        }

        if input.peek(LitStr) {
            let lit: LitStr = input.parse()?;
            return Ok(Node::Text(lit.value()));
        }

        if input.peek(Brace) {
            let content;
            syn::braced!(content in input);
            let expression = content.parse()?;
            return Ok(Node::Variable(expression));
        }

        if input.peek(Token![for]) {
            let _: Token![for] = input.parse()?;
            let pattern = input.call(syn::Pat::parse_single)?;
            let _: Token![in] = input.parse()?;
            let list = input.call(syn::Expr::parse_without_eager_brace)?;
            let content;
            syn::braced!(content in input);
            let expression = parse_children(&content)?;

            return Ok(Node::Loop {
                pattern,
                list,
                children: expression,
            });
        }

        if input.peek(Token![if]) {
            input.parse::<Token![if]>()?;
            let condition = input.call(syn::Expr::parse_without_eager_brace)?;
            let content;
            syn::braced!(content in input);
            let then_branch = parse_children(&content)?;
            let else_branch = if input.peek(Token![else]) {
                input.parse::<Token![else]>()?;
                if input.peek(Token![if]) {
                    Some(ElseBranch::If(Box::new(input.parse()?)))
                } else {
                    let content;
                    syn::braced!(content in input);
                    Some(ElseBranch::Nodes(parse_children(&content)?))
                }
            } else {
                None
            };

            return Ok(Node::If {
                condition: Box::new(condition),
                then_branch,
                else_branch,
            });
        }

        if input.peek(Token![match]) {
            input.parse::<Token![match]>()?;
            let expression = input.call(syn::Expr::parse_without_eager_brace)?;
            let content;
            syn::braced!(content in input);
            let mut arms = Vec::new();

            while !content.is_empty() {
                let pattern = content.call(syn::Pat::parse_multi)?;
                let guard = if content.peek(Token![if]) {
                    content.parse::<Token![if]>()?;
                    Some(content.call(syn::Expr::parse_without_eager_brace)?)
                } else {
                    None
                };
                content.parse::<Token![=>]>()?;
                let body = vec![content.parse()?];
                if content.peek(Token![,]) {
                    content.parse::<Token![,]>()?;
                }
                arms.push(MatchArm {
                    pattern,
                    guard,
                    body,
                });
            }

            return Ok(Node::Match { expression, arms });
        }

        Err(input.error("expected string literal or element"))
    }
}

fn parse_children(input: ParseStream) -> Result<Vec<Node>> {
    let mut nodes = Vec::new();
    while !input.is_empty() {
        if input.peek(syn::Token![,]) {
            let _: syn::Token![,] = input.parse()?;
            continue;
        }
        nodes.push(input.parse()?);
    }
    Ok(nodes)
}

fn parse_attributes(input: ParseStream) -> Result<Vec<Attribute>> {
    let mut attributes = Vec::new();
    while !input.is_empty() {
        if input.peek(Ident) && input.peek2(syn::Token![:]) {
            let name: Ident = input.parse()?;
            // if !valid_attributes(name.to_string().as_str()) {
            //     return Err(syn::Error::new(name.span(), "invalid attribute"));
            // }
            let _: syn::Token![:] = input.parse()?;
            let value = if input.peek(Brace) {
                let content;
                syn::braced!(content in input);
                AttributeValue::Expression(content.parse()?)
            } else if input.peek(LitStr) {
                AttributeValue::Literal(input.parse::<LitStr>()?.value())
            } else {
                AttributeValue::Expression(input.call(syn::Expr::parse_without_eager_brace)?)
            };
            attributes.push(Attribute {
                name: name.to_string(),
                value,
            });

            if input.peek(syn::Token![,]) {
                let _: syn::Token![,] = input.parse()?;
            }
        } else {
            break;
        }
    }
    Ok(attributes)
}

fn valid_attributes(attribute: &str) -> bool {
    return HTML_ATTRIBUTES.contains(&attribute) || HTMX_ATTRIBUTES.contains(&attribute);
}
