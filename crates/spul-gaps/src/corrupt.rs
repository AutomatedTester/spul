//! Corrupting one function's output in its source: what it returns comes
//! out wrong but of the same shape (a number with the other sign, a string
//! backwards and longer, a list or object with each value wrong), and a
//! function that returns nothing does nothing. The order of numbers or
//! strings changes too, or a test of a sort would not notice.

mod component;
mod ruby;

use component::Framework;
use tree_sitter::{Node, Parser};

/// A language whose functions can be corrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Ruby,
}

impl Language {
    /// The language of a source file, by its extension.
    pub fn of(path: &str) -> Option<Language> {
        let (_, extension) = path.rsplit_once('.')?;
        Some(match extension {
            "py" => Language::Python,
            "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
            // A declaration file has no code.
            _ if path.ends_with(".d.ts") => return None,
            "ts" | "mts" | "cts" => Language::TypeScript,
            "tsx" => Language::Tsx,
            "rb" | "rake" => Language::Ruby,
            _ => return None,
        })
    }

    fn grammar(self) -> tree_sitter::Language {
        match self {
            Language::Python => tree_sitter_python::LANGUAGE.into(),
            Language::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Language::Ruby => tree_sitter_ruby::LANGUAGE.into(),
        }
    }
}

/// A function some changed line is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// Its name, after its class's if it is a method: `Cart.total`.
    pub name: String,
    /// The line it starts on, from 1, or that of its first `return` that
    /// changed, if others did not and are left as they are.
    pub line: usize,
    /// Whether it returns a value, so what it returns is corrupted;
    /// otherwise it is made to do nothing.
    pub returns: bool,
    /// The whole file, with only this function's output corrupted.
    pub corrupted: String,
    /// The file changed at the same places, in much the same words, so that
    /// it does what it did: whatever fails with this reads the code and
    /// does not run it, as a linter does.
    pub same: String,
    /// When it returns a value, two more ways for it to be wrong.
    pub silent: Option<Silent>,
    /// Set for a component whose script changed outside functions. It is
    /// made to show nothing, and its script still runs: a test that notices
    /// reads what the component shows, and that none does says nothing.
    pub only_shown: bool,
}

/// A function that gives nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Silent {
    /// It still does what it does before that.
    pub after_all: String,
    /// It does nothing. A second form gives a promise of nothing, for a
    /// caller that would fail on anything else.
    pub at_once: Vec<String>,
    /// Whether that is so of all of it, and not only where it changed.
    pub whole: bool,
}

/// What changed lines are in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The functions, each with its output corrupted, as they come.
    pub functions: Vec<Function>,
    /// The first changed line of code that is in none of them: outside
    /// functions, or in a constructor. Imports and types are not counted,
    /// as they do nothing.
    pub outside: Option<usize>,
}

/// The named functions of `source` that hold a line of `changed` (first and
/// last lines, from 1), and the code that is in none. Where lines went, a
/// change is the line after them and then the one before, and belongs to the
/// function around both. A line in a callback belongs to the named function
/// around it, a decorator's to what it decorates; blank lines and comments
/// belong to none. `None` when `source` does not parse.
pub fn functions(language: Language, source: &str, changed: &[(usize, usize)]) -> Option<Found> {
    Some(functions_and_lost(language, source, source, changed)?.0)
}

/// Whether the functions of the file at `path` can be corrupted.
pub fn can_read(path: &str) -> bool {
    Language::of(path).is_some() || Framework::of(path).is_some()
}

/// [`functions`] of the file at `path`. A Vue or Svelte component is one of
/// them, by its file's name: what it shows is its output. `None` also when
/// it is not a file that [`can_read`] knows.
pub fn functions_of(path: &str, source: &str, changed: &[(usize, usize)]) -> Option<Found> {
    if let Some(framework) = Framework::of(path) {
        let file = path.rsplit('/').next().unwrap_or(path);
        let name = file.rsplit_once('.').map_or(file, |(name, _)| name);
        return component::functions(framework, name, source, changed);
    }
    functions(Language::of(path)?, source, changed)
}

/// [`functions`] of `text`, which stands in `source` at the same places, and
/// each line after which lines went that were in no function.
fn functions_and_lost(
    language: Language,
    text: &str,
    source: &str,
    changed: &[(usize, usize)],
) -> Option<(Found, Vec<usize>)> {
    let mut parser = Parser::new();
    parser.set_language(&language.grammar()).ok()?;
    let tree = parser.parse(text, None)?;
    let root = tree.root_node();
    // Ruby's grammar does not know every way to write a method, such as
    // `def say = puts "it"`, and knows the ones around it all the same.
    let mut unread = Vec::new();
    if root.has_error() {
        if language != Language::Ruby {
            return None;
        }
        errors_in(root, &mut unread);
    }
    let mut all = Vec::new();
    named_in(root, source, &mut all);
    let mut found: Vec<Node> = Vec::new();
    let mut outside = None;
    let mut lost = Vec::new();
    // A class cannot be made without its constructor, so doing nothing
    // is not an output it could have.
    let is_constructor = |f: &Node| match f.kind() {
        "method_definition" => named(*f, source) == Some("constructor"),
        "function_definition" => matches!(named(*f, source), Some("__init__" | "__new__")),
        "method" => named(*f, source) == Some("initialize"),
        _ => false,
    };
    // The changed lines that hold code.
    let mut code = Vec::new();
    let mut changed = changed.to_vec();
    for (after, before) in &mut changed {
        if after <= before {
            continue;
        }
        let around =
            |f: &&Node| f.start_position().row < *before && f.end_position().row + 1 >= *after;
        match all.iter().rfind(around) {
            Some(f) if is_constructor(f) => outside = outside.or(Some(*before)),
            Some(f) if !found.contains(f) => found.push(*f),
            Some(_) => {}
            // A Python function ends with its last statement, which may be
            // what went: then it is around the line before.
            None if language == Language::Python => {
                let lines: Vec<&str> = text.lines().take(*before).collect();
                let comment = |l: &&&str| l.starts_with([' ', '\t']) && l.trim().starts_with('#');
                let up = lines.iter().rev().take_while(comment).count();
                *before -= up;
                *after = *before;
            }
            None => lost.push(*before),
        }
    }
    for (i, line) in text.lines().enumerate() {
        let number = i + 1;
        let is_changed = changed.iter().any(|(a, b)| (*a..=*b).contains(&number));
        let text = line.trim_end();
        if !is_changed || text.trim().is_empty() {
            continue;
        }
        let at = tree_sitter::Point::new(i, text.len() - text.trim_start().len());
        // A line inside a comment, or a Python docstring, is no code.
        let node = root.descendant_for_point_range(at, at);
        if node.is_some_and(is_comment) {
            continue;
        }
        code.push(number);
        if let Some(of) = node.and_then(decorated) {
            match is_function(of) && !is_constructor(&of) {
                true if found.contains(&of) => {}
                true => found.push(of),
                false => outside = outside.or(Some(number)),
            }
            continue;
        }
        // The functions that start on the line, else the innermost around
        // it: those come in order, so the last that holds it.
        let starts: Vec<Node> = all
            .iter()
            .filter(|f| f.start_position().row == i)
            .copied()
            .collect();
        let around = all
            .iter()
            .rfind(|f| f.start_position() < at && at < f.end_position());
        // `return { go: () => 1 }` is a line of both.
        let mut returned = Vec::new();
        if let Some((f, body)) = around.and_then(|f| Some((f, f.child_by_field_name("body")?))) {
            match language {
                Language::Ruby => returned = ruby::values(*f, body, source),
                _ => returns(body, &mut returned),
            }
        }
        let starts_here = |v: &Node| returned_from(*v) == i;
        let of_line: Vec<Node> = match starts.is_empty() || returned.iter().any(starts_here) {
            true => around.copied().into_iter().chain(starts).collect(),
            false => starts,
        };
        let does_something =
            of_line.is_empty() && node.is_some_and(|n| runs(language, source, n, root));
        if does_something || of_line.iter().any(is_constructor) {
            outside = outside.or(Some(number));
        }
        for f in of_line.into_iter().filter(|f| !is_constructor(f)) {
            if !found.contains(&f) {
                found.push(f);
            }
        }
    }
    found.sort_by_key(Node::start_byte);
    found.retain(|f| {
        let rows = f.start_position().row..=f.end_position().row;
        let read = !unread
            .iter()
            .any(|(from, to)| from <= rows.end() && to >= rows.start());
        if !read {
            outside = outside.or(Some(rows.start() + 1));
        }
        read
    });
    let functions = found
        .into_iter()
        .filter_map(|f| corrupt(language, source, f, &code))
        .collect();
    Some((Found { functions, outside }, lost))
}

/// Whether the code at `node`, outside any function, does something when it
/// runs: not an import, a type, a function's or class's own line, or a
/// closing bracket.
fn runs(language: Language, source: &str, node: Node, root: Node) -> bool {
    if language == Language::Ruby && ruby::declares(node, source) {
        return false;
    }
    if !node.is_named()
        && matches!(
            node.kind(),
            "}" | ")" | "]" | "};" | ";" | "class" | "abstract" | "@" | "module" | "end"
        )
    {
        return false;
    }
    // The word itself: what it exports counts.
    if node.kind() == "export" {
        let Some(of) = node.parent() else {
            return false;
        };
        return match of.child_by_field_name("declaration") {
            Some(what) => !matches!(
                what.kind(),
                "interface_declaration"
                    | "type_alias_declaration"
                    | "ambient_declaration"
                    | "function_signature"
                    | "function_declaration"
                    | "generator_function_declaration"
                    | "class_declaration"
                    | "abstract_class_declaration"
            ),
            None => {
                let mut cursor = of.walk();
                let assigns = of.children(&mut cursor).any(|c| c.kind() == "=");
                assigns || of.child_by_field_name("value").is_some()
            }
        };
    }
    let mut node = Some(node);
    while let Some(n) = node.filter(|n| *n != root) {
        if matches!(
            n.kind(),
            "import_statement"
                | "import_from_statement"
                | "future_import_statement"
                | "interface_declaration"
                | "type_alias_declaration"
                | "ambient_declaration"
                | "function_signature"
                | "method_signature"
                | "abstract_method_signature"
                | "type_alias_statement"
                | "export_clause"
        ) {
            return false;
        }
        node = n.parent();
    }
    true
}

/// The first and last rows of each place under `node` that did not parse.
fn errors_in(node: Node, out: &mut Vec<(usize, usize)>) {
    if node.is_error() || node.is_missing() {
        out.push((node.start_position().row, node.end_position().row));
    } else if node.has_error() {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            errors_in(child, out);
        }
    }
}

/// Every named function under `node`, in the order they start.
fn named_in<'a>(node: Node<'a>, source: &str, out: &mut Vec<Node<'a>>) {
    if named(node, source).is_some() {
        out.push(node);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        named_in(child, source, out);
    }
}

/// What the decorator that `node` is in decorates.
fn decorated(node: Node) -> Option<Node> {
    let mut decorator = node;
    while decorator.kind() != "decorator" {
        decorator = decorator.parent()?;
    }
    let mut next = decorator.next_named_sibling();
    while let Some(n) = next.filter(|n| matches!(n.kind(), "decorator" | "comment")) {
        next = n.next_named_sibling();
    }
    next
}

fn is_comment(node: Node) -> bool {
    let docstring = |n: Node| {
        n.kind() == "string"
            && n.parent()
                .is_some_and(|p| p.kind() == "expression_statement")
    };
    let mut node = Some(node);
    while let Some(n) = node {
        if n.kind() == "comment" || docstring(n) {
            return true;
        }
        node = n.parent();
    }
    false
}

fn is_function(node: Node) -> bool {
    matches!(
        node.kind(),
        // `lambda` is Python's; its body is what it returns.
        "function_definition"
            | "function_declaration"
            | "generator_function_declaration"
            | "method_definition"
            | "arrow_function"
            | "function_expression"
            | "generator_function"
            | "lambda"
            | "method"
            | "singleton_method"
    )
}

/// Whether a call is of a method that uses the function it is given and does
/// not make another of it: `const paid = all.filter((x) => x.paid)` gives
/// `paid` no function.
fn only_uses(call: Node, source: &str) -> bool {
    let method = call
        .child_by_field_name("function")
        .and_then(|f| f.child_by_field_name("property"))
        .and_then(|p| source.get(p.byte_range()));
    matches!(
        method,
        Some(
            "map"
                | "flatMap"
                | "filter"
                | "find"
                | "findIndex"
                | "findLast"
                | "findLastIndex"
                | "some"
                | "every"
                | "reduce"
                | "reduceRight"
                | "forEach"
                | "sort"
                | "toSorted"
                | "from"
                | "then"
                | "catch"
                | "finally"
                | "replace"
                | "replaceAll"
        )
    )
}

/// The name a function has: its own, or that of the variable, property or
/// class field it is the value of. `None` for any other node.
fn named<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    if let Some(name) = ruby::named(node, source) {
        return Some(name);
    }
    if !is_function(node) || node.kind() == "lambda" {
        return None;
    }
    let own = node.child_by_field_name("name");
    let name = own.or_else(|| {
        let mut parent = node.parent()?;
        // `const Cart = memo(() => ...)`.
        while matches!(parent.kind(), "arguments" | "parenthesized_expression")
            || (parent.kind() == "call_expression"
                && matches!(
                    parent.parent().map(|p| p.kind()),
                    Some("arguments" | "variable_declarator")
                ))
        {
            if parent.kind() == "call_expression" && only_uses(parent, source) {
                return None;
            }
            parent = parent.parent()?;
        }
        if parent.kind() == "export_statement" {
            // `export default () => ...`: the word names it.
            let mut cursor = parent.walk();
            let word = parent.children(&mut cursor).find(|c| c.kind() == "default");
            return word;
        }
        let field = match parent.kind() {
            "assignment_expression" => "left",
            "variable_declarator" | "public_field_definition" => "name",
            "field_definition" => "property",
            "pair" => "key",
            _ => return None,
        };
        parent.child_by_field_name(field)
    })?;
    source.get(name.byte_range())
}

/// Text to put at a place in the source, instead of what is there.
struct Edit {
    from: usize,
    to: usize,
    text: String,
}

/// `function` with its output corrupted: only where it returns on one of the
/// lines `changed`, if it does, as a test of the rest would hide that none
/// checks what is new.
fn corrupt(
    language: Language,
    source: &str,
    function: Node,
    changed: &[usize],
) -> Option<Function> {
    let name = named(function, source)?;
    let body = function.child_by_field_name("body")?;
    let mut returned = values(language, source, function, body);
    let is_expression = match language {
        Language::Ruby => ruby::first(body, true).is_none(),
        _ => is_expression(function, body),
    };
    let is_changed = |value: &Node| {
        let (from, to) = (returned_from(*value) + 1, value.end_position().row + 1);
        changed.iter().any(|line| (from..=to).contains(line))
    };
    let mut line = function.start_position().row + 1;
    let new: Vec<Node> = returned.iter().copied().filter(is_changed).collect();
    // Ruby's calls the block it was given.
    let yields = language != Language::Ruby && holds_yield(body);
    let whole = yields || new.is_empty() || new.len() == returned.len();
    if !whole {
        line = returned_from(new[0]) + 1;
        returned = new;
    }
    let with = |edits: Vec<Edit>| {
        let mut text = source.to_owned();
        for edit in edits.iter().rev() {
            text.replace_range(edit.from..edit.to, &edit.text);
        }
        text
    };
    let each = |made: &dyn Fn(&str) -> String| with(edits(language, source, &returned, made));
    // What a generator returns is seldom read: what it yields is its output.
    let gives = !returned.is_empty() && !yields;
    let (corrupted, same, silent) = if gives {
        let mut at_once = Vec::new();
        for value in nothing(language) {
            at_once.push(match is_expression || !whole {
                // What it holds stays, or a compiler may say a name in it
                // is not used.
                true if language == Language::Python => {
                    each(&|v| format!("({value} if True else ({v}))"))
                }
                true if language == Language::Ruby => {
                    each(&|v| format!("(true ? {value} : ({v}))"))
                }
                true => each(&|v| format!("(Number(\"1\") ? {value} : ({v}))")),
                false => with(first(language, source, body, true, value)?),
            });
        }
        let silent = Silent {
            after_all: each(&|v| silenced(language, v)),
            at_once,
            whole,
        };
        (
            each(&|v| wrong(language, name, v, false)),
            each(&|v| wrong(language, name, v, true)),
            Some(silent),
        )
    } else {
        if is_empty(body) {
            return None;
        }
        let nothing = |end: bool| match language {
            // `def total = raise`.
            Language::Ruby if is_expression => Some(with(vec![
                Edit {
                    from: body.start_byte(),
                    to: body.start_byte(),
                    text: format!("({end} ? nil : ("),
                },
                Edit {
                    from: body.end_byte(),
                    to: body.end_byte(),
                    text: "))".into(),
                },
            ])),
            _ => Some(with(first(language, source, body, end, "")?)),
        };
        (nothing(true)?, nothing(false)?, None)
    };
    let mut name = name.to_owned();
    let mut outer = function.parent();
    while let Some(n) = outer {
        if matches!(
            n.kind(),
            "class_definition" | "class_declaration" | "class" | "module"
        ) {
            if let Some(class) = n.child_by_field_name("name") {
                name = format!("{}.{name}", source.get(class.byte_range())?);
            }
            break;
        }
        if is_function(n) {
            break;
        }
        outer = n.parent();
    }
    Some(Function {
        name,
        line,
        returns: gives,
        corrupted,
        same,
        silent,
        only_shown: false,
    })
}

/// Whether `function` is `(x) => x`, all of whose `body` is what it returns.
fn is_expression(function: Node, body: Node) -> bool {
    function.kind() == "arrow_function" && body.kind() != "statement_block"
}

/// The values `function` returns, in order.
fn values<'a>(
    language: Language,
    source: &str,
    function: Node<'a>,
    body: Node<'a>,
) -> Vec<Node<'a>> {
    if language == Language::Ruby {
        return ruby::values(function, body, source);
    }
    let mut out = Vec::new();
    if is_expression(function, body) {
        out.push(body);
    } else {
        returns(body, &mut out);
    }
    out
}

/// Each of `values` as `made` makes it. One that holds others, as a block
/// that returns early does, holds them made so.
fn edits(
    language: Language,
    source: &str,
    values: &[Node],
    made: &dyn Fn(&str) -> String,
) -> Vec<Edit> {
    let mut out = Vec::new();
    let mut rest = values;
    while let Some((value, after)) = rest.split_first() {
        let inside = after.partition_point(|n| n.start_byte() < value.end_byte());
        let mut text = source[value.byte_range()].to_owned();
        for edit in edits(language, source, &after[..inside], made).iter().rev() {
            let at = value.start_byte();
            text.replace_range(edit.from - at..edit.to - at, &edit.text);
        }
        if language == Language::Ruby {
            text = ruby::expression(*value, &text);
        }
        out.push(Edit {
            from: value.start_byte(),
            to: value.end_byte(),
            text: made(&text),
        });
        rest = &after[inside..];
    }
    out
}

/// The line a value is returned on, from 0: that of its `return`, which can
/// be on a line before it.
fn returned_from(value: Node) -> usize {
    let of = value.parent().filter(|p| {
        // Ruby has the value of the last statement, with no word for it.
        !matches!(
            p.kind(),
            "body_statement"
                | "block_body"
                | "then"
                | "else"
                | "begin"
                | "if_modifier"
                | "unless_modifier"
        )
    });
    of.unwrap_or(value).start_position().row
}

/// The values `body`'s own `return`s give, less those of functions in it.
fn returns<'a>(body: Node<'a>, out: &mut Vec<Node<'a>>) {
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if is_function(child) || child.kind().starts_with("class") {
            continue;
        }
        if child.kind() == "return_statement" {
            let mut inside = child.walk();
            let value = child
                .named_children(&mut inside)
                .find(|n| n.kind() != "comment");
            out.extend(value);
            continue;
        }
        returns(child, out);
    }
}

fn holds_yield(body: Node) -> bool {
    let mut cursor = body.walk();
    let found = body.named_children(&mut cursor).any(|child| {
        matches!(child.kind(), "yield" | "yield_expression")
            || (!is_function(child) && holds_yield(child))
    });
    found
}

/// Whether a function with this body does nothing as it is.
fn is_empty(body: Node) -> bool {
    let mut cursor = body.walk();
    let empty = body.named_children(&mut cursor).all(|n| match n.kind() {
        "comment" | "pass_statement" | "empty_statement" => true,
        "return_statement" => n.named_child_count() == 0,
        "expression_statement" => n
            .named_child(0)
            .is_some_and(|c| matches!(c.kind(), "string" | "ellipsis")),
        _ => false,
    });
    empty
}

/// A `return` of `value` before anything else in `body`, or if it is not to
/// `end` there, what looks like one.
fn first(
    language: Language,
    source: &str,
    body: Node,
    end: bool,
    value: &str,
) -> Option<Vec<Edit>> {
    if language == Language::Ruby {
        let (from, before, to, after) = ruby::first(body, end)?;
        return Some(vec![
            Edit {
                from,
                to: from,
                text: before,
            },
            Edit {
                from: to,
                to,
                text: after.into(),
            },
        ]);
    }
    if language != Language::Python {
        let at = body.start_byte() + 1;
        // Behind a condition, or a type checker may say the rest is dead.
        return Some(vec![Edit {
            from: at,
            to: at,
            text: format!(
                " if (Number(\"{}\")) return {value};",
                if end { 1 } else { 0 }
            )
            .replace("return ;", "return;"),
        }]);
    }
    let mut cursor = body.walk();
    let docstring = |n: &Node| {
        n.kind() == "expression_statement" && n.named_child(0).is_some_and(|c| c.kind() == "string")
    };
    let first = body
        .named_children(&mut cursor)
        .find(|n| n.kind() != "comment" && !docstring(n))?;
    let at = first.start_byte();
    let line = source[..at].rfind('\n').map_or(0, |i| i + 1);
    let indent = &source[line..at];
    let word = if end { "return" } else { "pass" };
    let text = if indent.trim().is_empty() {
        format!("{word}\n{indent}")
    } else {
        format!("{word}; ")
    };
    Some(vec![Edit {
        from: at,
        to: at,
        text,
    }])
}

/// No value, and a promise of none.
fn nothing(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => &["None"],
        Language::Ruby => &["nil"],
        Language::JavaScript => &["undefined", "Promise.resolve()"],
        Language::TypeScript | Language::Tsx => {
            &["(undefined as any)", "(Promise.resolve() as any)"]
        }
    }
}

/// `value` worked out, and then not given.
fn silenced(language: Language, value: &str) -> String {
    let drop = "return v && typeof v.then === \"function\" ? v.then(() => undefined) : undefined;";
    match language {
        Language::Python => format!("(lambda v: None)(({value}))"),
        Language::Ruby => format!("->(_) {{ nil }}.(({value}))"),
        Language::JavaScript => format!("(function (v) {{ {drop} }})(({value}))"),
        Language::TypeScript | Language::Tsx => {
            format!("((function (v: any): any {{ {drop} }})(({value})) as any)")
        }
    }
}

/// `value`, an expression, made wrong when it runs, or kept the `same`. It
/// is on one line, so every other line keeps its number.
fn wrong(language: Language, name: &str, value: &str, same: bool) -> String {
    match language {
        Language::Ruby => ruby::wrong(value, name.ends_with('?'), same),
        Language::Python => format!(
            "(lambda w: lambda v: {}w(w, v, ()))(lambda w, v, s: \
             v if id(v) in s \
             else (not v) if isinstance(v, bool) \
             else (1 if v == 0 else -v if v == v else 0) if isinstance(v, (int, float)) \
             else v[::-1] + \"~\" if isinstance(v, str) \
             else v[::-1] + b\"~\" if isinstance(v, bytes) \
             else ({{k: w(w, x, s + (id(v),)) for k, x in v.items()}} or {{\"~\": 1}}) \
             if type(v) is dict \
             else type(v)([w(w, x, s + (id(v),)) for x in v] or [\"~\"]) if type(v) in (list, tuple, set) \
             else \"~\" if v is None else None)(({value}))",
            if same { "v if True else " } else { "" }
        ),
        Language::JavaScript => {
            format!("({})(({value}))", javascript("v", "", same))
        }
        Language::TypeScript | Language::Tsx => {
            format!(
                "(({})(({value})) as any)",
                javascript("v: any", ": any", same)
            )
        }
    }
}

/// The function that makes a value wrong. `v` declares its parameter and
/// `any` its result.
fn javascript(v: &str, any: &str, same: bool) -> String {
    let keep = if same {
        "if (Number(\"1\")) return v; "
    } else {
        ""
    };
    format!(
        "function w({v}, s{any} = new Map()){any} {{ {keep}\
         if (typeof v === \"number\") return v === 0 ? 1 : v === v ? -v : 0; \
         if (typeof v === \"bigint\") return ~v; \
         if (typeof v === \"string\") return [...v].reverse().join(\"\") + \"~\"; \
         if (typeof v === \"boolean\") return !v; \
         if (v == null) return \"~\"; \
         if (s.has(v)) return s.get(v); \
         if (Array.isArray(v)) {{ \
         const a{any} = v.length ? [] : [\"~\"]; s.set(v, a); \
         for (const x of v) a.push(w(x, s)); return a; }} \
         if (typeof v.then === \"function\") return v.then((x{any}) => w(x, s), () => \"~\"); \
         if (v.$$typeof) return null; \
         const p = Object.getPrototypeOf(v); \
         if (p !== null && Object.getPrototypeOf(p) !== null) return null; \
         const o{any} = Object.keys(v).length ? {{}} : {{ \"~\": 1 }}; s.set(v, o); \
         for (const k of Object.keys(v)) o[k] = w(v[k], s); return o; }}",
    )
}
