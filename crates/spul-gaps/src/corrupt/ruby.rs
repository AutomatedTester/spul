//! What Ruby does its own way: a method gives its last value without a word
//! for it, a block is what `lambda` and `define_method` make a method of,
//! and a method can be one expression.

use tree_sitter::Node;

/// The name of the method that a lambda or a block is: `paid` of
/// `scope :paid, -> { ... }`, `scope :paid, lambda { ... }` and
/// `define_method(:paid) { ... }`. `None` for any other.
pub fn named<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    let arguments = if node.kind() == "lambda" {
        node.parent()?
    } else {
        let call = made_a_lambda(node, source)?;
        match called(call, source) {
            Some("lambda") => call.parent()?,
            _ => call.child_by_field_name("arguments")?,
        }
    };
    let first = arguments.named_child(0)?;
    if arguments.kind() != "argument_list" || first.kind() != "simple_symbol" {
        return None;
    }
    source.get(first.start_byte() + 1..first.end_byte())
}

/// The call that a block is given to, if it makes a lambda or a method of
/// it: a `return` in there is the block's own.
fn made_a_lambda<'a>(block: Node<'a>, source: &str) -> Option<Node<'a>> {
    let is_block = matches!(block.kind(), "block" | "do_block");
    let call = block.parent().filter(|p| {
        is_block && p.kind() == "call" && p.child_by_field_name("receiver").is_none()
    })?;
    matches!(
        called(call, source),
        Some("lambda" | "define_method" | "define_singleton_method")
    )
    .then_some(call)
}

fn called<'a>(call: Node, source: &'a str) -> Option<&'a str> {
    source.get(call.child_by_field_name("method")?.byte_range())
}

/// Whether the word at `node`, in a class or a file, only declares: a bare
/// `private`, one of names or a method, or the loading of a file.
pub fn declares(node: Node, source: &str) -> bool {
    match &source[node.byte_range()] {
        "require" | "require_relative" => true,
        "private" | "protected" | "public" | "module_function" => {
            let Some(arguments) = node
                .parent()
                .and_then(|call| call.child_by_field_name("arguments"))
            else {
                return true;
            };
            let mut cursor = arguments.walk();
            let names = arguments
                .named_children(&mut cursor)
                .all(|n| matches!(n.kind(), "simple_symbol" | "method" | "singleton_method"));
            names
        }
        _ => false,
    }
}

/// The values `function` gives, in order: those of its own `return`s, or
/// `next`s if it is a lambda, and the last of each branch. One can hold
/// others.
pub fn values<'a>(function: Node<'a>, body: Node<'a>, source: &str) -> Vec<Node<'a>> {
    let is_method = matches!(function.kind(), "method" | "singleton_method");
    let mut out = Vec::new();
    said(body, source, !is_method, &mut out);
    last(body, source, &mut out);
    // One that holds another comes before it.
    out.sort_by_key(|n| (n.start_byte(), std::cmp::Reverse(n.end_byte())));
    out
}

/// The values of the `return`s in `body`, and of the `next`s if they are
/// its own.
fn said<'a>(body: Node<'a>, source: &str, next: bool, out: &mut Vec<Node<'a>>) {
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        match child.kind() {
            "method" | "singleton_method" | "lambda" | "class" | "module" => continue,
            "block" | "do_block" => {
                if made_a_lambda(child, source).is_none() {
                    said(child, source, false, out);
                }
                continue;
            }
            "return" => out.extend(child.named_child(0)),
            "next" if next => out.extend(child.named_child(0)),
            _ => {}
        }
        said(child, source, next, out);
    }
}

/// The values a statement can come to: the last of each of its branches.
fn last<'a>(node: Node<'a>, source: &str, out: &mut Vec<Node<'a>>) {
    let mut cursor = node.walk();
    match node.kind() {
        "body_statement" | "block_body" | "begin" | "then" | "else" => {
            let children: Vec<Node> = node.named_children(&mut cursor).collect();
            // What follows a body that raised nothing is its value.
            let end = children.iter().rfind(|n| n.kind() == "else");
            let end = end.or_else(|| {
                children.iter().rfind(|n| {
                    !matches!(
                        n.kind(),
                        "comment" | "heredoc_body" | "empty_statement" | "rescue" | "ensure"
                    )
                })
            });
            let rescues = children.iter().filter(|n| n.kind() == "rescue");
            for of in end.into_iter().chain(rescues) {
                last(*of, source, out);
            }
        }
        "if" | "unless" | "elsif" => {
            for field in ["consequence", "alternative"] {
                if let Some(branch) = node.child_by_field_name(field) {
                    last(branch, source, out);
                }
            }
        }
        "case" | "case_match" => {
            for branch in node.named_children(&mut cursor) {
                if matches!(branch.kind(), "when" | "in_clause" | "else") {
                    last(branch, source, out);
                }
            }
        }
        "block" | "do_block" | "when" | "in_clause" | "rescue" | "if_modifier"
        | "unless_modifier" => {
            if let Some(body) = node.child_by_field_name("body") {
                last(body, source, out);
            }
        }
        // These give nothing, or go elsewhere.
        "return" | "while" | "until" | "for" | "while_modifier" | "until_modifier" | "break"
        | "next" | "redo" | "retry" | "alias" | "undef" | "class" | "module" | "match_pattern" => {}
        "call" | "identifier" if raises(node, source) => {}
        _ => out.push(node),
    }
}

fn raises(node: Node, source: &str) -> bool {
    let method = node.child_by_field_name("method").unwrap_or(node);
    let receiver = node.child_by_field_name("receiver");
    matches!(&source[method.byte_range()], "raise" | "fail")
        && receiver.map_or(true, |r| &source[r.byte_range()] == "Kernel")
}

/// The source of the value at `node`, which reads `text`, as one
/// expression: `return 1, 2` is a list.
pub fn expression(node: Node, text: &str) -> String {
    if node.kind() != "argument_list" {
        return text.to_owned();
    }
    let mut cursor = node.walk();
    let kinds: Vec<&str> = node.named_children(&mut cursor).map(|n| n.kind()).collect();
    match kinds[..] {
        ["pair" | "hash_splat_argument", ..] => format!("{{{text}}}"),
        [one] if one != "splat_argument" => text.to_owned(),
        _ => format!("[{text}]"),
    }
}

/// What to put before `body`, and after it, for it to give nothing before
/// anything else; or, if it is not to `end` there, what looks like that.
/// `None` for the body of `def total = 1`, which has no statements.
pub fn first(body: Node, end: bool) -> Option<(usize, String, usize, &'static str)> {
    let body = match body.kind() {
        "block" | "do_block" => body.child_by_field_name("body")?,
        "body_statement" | "block_body" => body,
        _ => return None,
    };
    // Behind a condition, or Ruby warns that the rest is not reached.
    let nothing = format!("return if {end}; ");
    let mut cursor = body.walk();
    let ensures = body
        .named_children(&mut cursor)
        .any(|n| n.kind() == "ensure");
    let from = body.start_byte();
    if !ensures {
        return Some((from, nothing, from, ""));
    }
    // What it ensures is done after any `return` beside it, so that goes
    // around it all, up to the function's own `end`.
    let of = body.parent()?;
    let end = of.child(of.child_count().checked_sub(1)?)?;
    Some((from, nothing + "begin; ", end.start_byte(), "end; "))
}

/// `value`, an expression, made wrong when it runs, or kept the `same`.
/// What a `predicate` gives is only ever asked whether it is true.
pub fn wrong(value: &str, predicate: bool, same: bool) -> String {
    if predicate && !same {
        return format!("(!({value}))");
    }
    format!(
        "->(w, v) {{ {}w.(w, v, {{}}) }}.(->(w, v, s) {{ \
         case v \
         when true, false then !v \
         when nil then \"~\" \
         when ::Numeric then v == v ? (v.zero? ? 1 : -v) : 0 \
         when ::Symbol then :\"#{{v.to_s.reverse}}~\" \
         when ::String then (v.reverse + \"~\".encode(v.encoding) rescue nil) \
         when ::Array then s[v.object_id] || begin; \
         a = s[v.object_id] = []; v.each {{ |x| a << w.(w, x, s) }}; a << \"~\" if v.empty?; a; end \
         when ::Hash then s[v.object_id] || begin; \
         h = s[v.object_id] = {{}}; v.each {{ |k, x| h[k] = w.(w, x, s) }}; h[\"~\"] = 1 if v.empty?; h; end \
         else defined?(::Set) && ::Set === v ? ::Set.new(w.(w, v.to_a, s)) : nil end }}, ({value}))",
        if same { "next v if true; " } else { "" }
    )
}
