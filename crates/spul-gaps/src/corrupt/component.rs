//! Vue and Svelte components: a file that holds a script and what the
//! component shows. The script's functions are corrupted as any others. What
//! it shows, and what its script does each time one is made, is the
//! component's own, which then shows nothing.

use std::ops::Range;

use super::{functions_and_lost, Found, Function, Language};

/// Whose file it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Framework {
    Vue,
    Svelte,
}

impl Framework {
    pub(super) fn of(path: &str) -> Option<Framework> {
        Some(match path.rsplit_once('.')?.1 {
            "vue" => Framework::Vue,
            "svelte" => Framework::Svelte,
            _ => return None,
        })
    }
}

/// A block of the file: `<script setup lang="ts">...</script>`.
struct Block<'a> {
    tag: &'a str,
    /// What stands in its first tag after its name.
    attributes: &'a str,
    whole: Range<usize>,
    inner: Range<usize>,
}

impl Block<'_> {
    /// The value of an attribute, empty when it has none. `None` without it.
    fn attribute(&self, name: &str) -> Option<&str> {
        let mut rest = self.attributes;
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
            if rest.is_empty() {
                return None;
            }
            let end = rest.find(|c: char| c.is_whitespace() || c == '=');
            let (own, after) = rest.split_at(end.unwrap_or(rest.len()));
            let after = after.trim_start();
            let value = match after.strip_prefix('=').map(str::trim_start) {
                None => {
                    rest = after;
                    ""
                }
                Some(v) => {
                    let quote = v.chars().next().filter(|c| matches!(c, '"' | '\''));
                    let (value, after) = match quote {
                        Some(q) => v[1..].split_once(q)?,
                        None => v.split_at(v.find(char::is_whitespace).unwrap_or(v.len())),
                    };
                    rest = after;
                    value
                }
            };
            if own == name {
                return Some(value);
            }
            if own.is_empty() && value.is_empty() {
                return None;
            }
        }
    }
}

/// Where the tag that starts at `from` ends, past its `>`. One in quotes, or
/// in Svelte's braces, is not its end.
fn tag_end(framework: Framework, source: &str, from: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut quote = None;
    let mut at = from;
    while let Some(&b) = bytes.get(at) {
        match (quote, b) {
            (_, b'{') if framework == Framework::Svelte => {
                at = braces_end(source, at)?;
                continue;
            }
            (Some(q), _) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'>') => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

/// Where the braces around code that open at `from` close, past the last.
/// Those in its strings, comments and regular expressions do not count.
fn braces_end(source: &str, from: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 0usize;
    // The last character that was no space: a `/` after a value divides.
    let mut last = b'{';
    let mut at = from;
    while let Some(&b) = bytes.get(at) {
        let start = at;
        let rest = &bytes[at..];
        let is_value = last.is_ascii_alphanumeric() || matches!(last, b'_' | b'$' | b')' | b']');
        at = match b {
            b'"' | b'\'' | b'`' => string_end(source, at)?,
            b'/' if rest.starts_with(b"//") => at + source[at..].find('\n')?,
            b'/' if rest.starts_with(b"/*") => at + source[at..].find("*/")? + 2,
            b'/' if !is_value && !source[from + 1..at].trim().is_empty() => regex_end(source, at)?,
            b'{' => {
                depth += 1;
                at + 1
            }
            b'}' if depth == 1 => return Some(at + 1),
            b'}' => {
                depth -= 1;
                at + 1
            }
            _ => at + 1,
        };
        if !b.is_ascii_whitespace() && !rest.starts_with(b"//") && !rest.starts_with(b"/*") {
            last = match b {
                b'"' | b'\'' | b'`' => b')',
                // A whole regular expression is a value.
                b'/' if at > start + 1 => b')',
                _ => b,
            };
        }
    }
    None
}

/// Where the string that starts at `from` ends, past its quote.
fn string_end(source: &str, from: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let quote = bytes[from];
    let mut at = from + 1;
    while let Some(&b) = bytes.get(at) {
        at = match b {
            b'\\' => at + 2,
            _ if b == quote => return Some(at + 1),
            b'$' if quote == b'`' && bytes.get(at + 1) == Some(&b'{') => {
                braces_end(source, at + 1)?
            }
            _ => at + 1,
        };
    }
    None
}

/// Where the regular expression that starts at `from` ends, past its last
/// `/`. One in square brackets is not it.
fn regex_end(source: &str, from: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut in_brackets = false;
    let mut at = from + 1;
    while let Some(&b) = bytes.get(at) {
        match b {
            b'\\' => at += 1,
            b'\n' => return None,
            b'[' => in_brackets = true,
            b']' => in_brackets = false,
            b'/' if !in_brackets => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

/// The name of the tag that `source` starts with, after its `<`. Empty when
/// that starts none, as in `1 <3`.
fn tag_name(source: &str) -> &str {
    if !source.starts_with(char::is_alphabetic) {
        return "";
    }
    let part = |c: char| c.is_alphanumeric() || matches!(c, '-' | ':' | '.' | '_');
    &source[..source.find(|c| !part(c)).unwrap_or(source.len())]
}

/// Where the block `tag` that was opened before `from` is closed: the place
/// of its last tag, and past it. A template holds templates; what is in any
/// other block is only text.
fn closed(framework: Framework, source: &str, tag: &str, from: usize) -> Option<(usize, usize)> {
    let mut depth = 1;
    let mut at = from;
    loop {
        at += source[at..].find(['<', '{'])?;
        let rest = &source[at..];
        if rest.strip_prefix("</").is_some_and(|r| tag_name(r) == tag) {
            let end = tag_end(framework, source, at)?;
            depth -= 1;
            if depth == 0 {
                return Some((at, end));
            }
            at = end;
        } else if tag != "template" {
            at += 1;
        } else if rest.starts_with("<!--") {
            at += rest.find("-->")? + 3;
        } else if rest.starts_with("{{") {
            at += rest.find("}}").map_or(2, |end| end + 2);
        } else if rest.starts_with('<') && !tag_name(&rest[1..]).is_empty() {
            let end = tag_end(framework, source, at)?;
            if tag_name(&rest[1..]) == tag && !source[..end].ends_with("/>") {
                depth += 1;
            }
            at = end;
        } else {
            at += 1;
        }
    }
}

/// The block that starts with a tag at `at`.
fn block(framework: Framework, source: &str, at: usize) -> Option<Block<'_>> {
    let tag = tag_name(&source[at + 1..]);
    let start = tag_end(framework, source, at)?;
    let (end, past) = match source[..start].ends_with("/>") {
        true => (start, start),
        false => closed(framework, source, tag, start)?,
    };
    Some(Block {
        tag,
        attributes: &source[at + 1 + tag.len()..start - 1],
        whole: at..past,
        inner: start..end,
    })
}

/// The blocks of a Vue file, in order. `None` when one is not closed.
fn vue_blocks(source: &str) -> Option<Vec<Block<'_>>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(next) = source[at..].find('<') {
        at += next;
        let rest = &source[at..];
        if rest.starts_with("<!--") {
            at += rest.find("-->")? + 3;
        } else if tag_name(&rest[1..]).is_empty() {
            at += 1;
        } else {
            let block = block(Framework::Vue, source, at)?;
            at = block.whole.end;
            out.push(block);
        }
    }
    Some(out)
}

/// Elements of HTML that hold nothing and are not closed.
const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// What stands in a Svelte file outside its markup: its scripts, its style,
/// and what has to stay where it is, such as `<svelte:head>`. Only at the
/// top: a script in an element is one the page gets. With the names of the
/// snippets at the top. `None` when one is not closed.
fn svelte_blocks(source: &str) -> Option<(Vec<Block<'_>>, Vec<&str>)> {
    let (mut out, mut snippets) = (Vec::new(), Vec::new());
    // The elements and `{#if ...}`s that are open.
    let mut open: Vec<&str> = Vec::new();
    let close = |open: &mut Vec<&str>, name: &str| {
        if let Some(at) = open.iter().rposition(|o| *o == name) {
            open.truncate(at);
        }
    };
    let mut at = 0;
    while let Some(next) = source[at..].find(['<', '{']) {
        at += next;
        let rest = &source[at..];
        if let Some(inside) = rest.strip_prefix('{') {
            match inside.chars().next() {
                Some('#') => {
                    if let Some(name) = rest.strip_prefix("{#snippet").filter(|_| open.is_empty()) {
                        let name = name.trim_start();
                        let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
                        snippets.push(&name[..name.find(|c| !word(c)).unwrap_or(name.len())]);
                    }
                    open.push(tag_name(&inside[1..]));
                }
                Some('/') => close(&mut open, tag_name(&inside[1..])),
                _ => {}
            }
            at = braces_end(source, at)?;
        } else if rest.starts_with("<!--") {
            at += rest.find("-->")? + 3;
        } else if let Some(name) = rest.strip_prefix("</") {
            close(&mut open, tag_name(name));
            at += 2;
        } else {
            let tag = tag_name(&rest[1..]);
            let apart = matches!(tag, "script" | "style")
                || matches!(
                    tag.strip_prefix("svelte:"),
                    Some("options" | "head" | "window" | "document" | "body")
                );
            if tag.is_empty() {
                at += 1;
            } else if matches!(tag, "script" | "style") || (apart && open.is_empty()) {
                let block = block(Framework::Svelte, source, at)?;
                at = block.whole.end;
                if open.is_empty() {
                    out.push(block);
                }
            } else {
                at = tag_end(Framework::Svelte, source, at)?;
                if !source[..at].ends_with("/>") && !VOID.contains(&tag) {
                    open.push(tag);
                }
            }
        }
    }
    Some((out, snippets))
}

/// `source` with only what is in `kept` left: the rest is spaces, so that
/// all that stays is where it was.
fn only(source: &str, kept: &[Range<usize>]) -> String {
    let mut out: Vec<u8> = source
        .bytes()
        .map(|b| if b == b'\n' { b } else { b' ' })
        .collect();
    for range in kept {
        out[range.clone()].copy_from_slice(&source.as_bytes()[range.clone()]);
    }
    String::from_utf8(out).expect("whole characters")
}

/// `source`, markup alone, without its comments, which are spaces.
fn without_comments(framework: Framework, source: &str) -> String {
    let mut kept = Vec::new();
    let (mut from, mut at) = (0, 0);
    while let Some(next) = source[at..].find(['<', '{']) {
        at += next;
        let rest = &source[at..];
        let end = if rest.starts_with("<!--") {
            kept.push(from..at);
            from = rest.find("-->").map_or(source.len(), |end| at + end + 3);
            Some(from)
        } else if let Some(tag) = rest.strip_prefix('<') {
            let is_tag = !tag_name(tag).is_empty();
            is_tag.then(|| tag_end(framework, source, at)).flatten()
        } else if framework == Framework::Svelte {
            braces_end(source, at)
        } else {
            None
        };
        at = end.unwrap_or(at + 1);
    }
    kept.push(from..source.len());
    only(source, &kept)
}

/// The first line that changed and has something of `text` on it.
fn first_changed(text: &str, changed: &[(usize, usize)]) -> Option<usize> {
    let is_changed = |n: usize| changed.iter().any(|(a, b)| (*a..=*b).contains(&n));
    let mut lines = text.lines().zip(1..);
    let found = lines.find(|(line, n)| !line.trim().is_empty() && is_changed(*n));
    found.map(|(_, n)| n)
}

/// The first of `lost`, the lines after which lines went, that is in one of
/// `ranges` of `source`.
fn first_lost(source: &str, ranges: &[Range<usize>], lost: &[usize]) -> Option<usize> {
    let line = |at: usize| {
        source.as_bytes()[..at]
            .iter()
            .filter(|b| **b == b'\n')
            .count()
            + 1
    };
    let within = |n: &&usize| {
        let holds = |r: &Range<usize>| (line(r.start)..line(r.end)).contains(*n);
        ranges.iter().any(holds)
    };
    lost.iter().filter(within).min().copied()
}

/// As [`super::functions`], of a component. `name` is its own.
pub(super) fn functions(
    framework: Framework,
    name: &str,
    source: &str,
    changed: &[(usize, usize)],
) -> Option<Found> {
    let (blocks, snippets) = match framework {
        Framework::Vue => (vue_blocks(source)?, vec![]),
        Framework::Svelte => svelte_blocks(source)?,
    };
    let mut functions = Vec::new();
    // The first line that changed of what the script does for each one, and
    // of what runs once for all of them.
    let (mut made, mut outside) = (None::<usize>, None::<usize>);
    let first = |line: Option<usize>, other: Option<usize>| line.into_iter().chain(other).min();
    for script in blocks.iter().filter(|b| b.tag == "script") {
        let language = match script.attribute("lang") {
            Some("ts") => Language::TypeScript,
            Some("tsx") => Language::Tsx,
            _ => Language::JavaScript,
        };
        let inner = std::slice::from_ref(&script.inner);
        let code = only(source, inner);
        let (found, lost) = functions_and_lost(language, &code, source, changed)?;
        functions.extend(found.functions);
        let once = match framework {
            Framework::Vue => script.attribute("setup").is_none(),
            Framework::Svelte => {
                script.attribute("module").is_some()
                    || script.attribute("context") == Some("module")
            }
        };
        match once {
            true => outside = first(outside, found.outside),
            false => {
                made = first(made, found.outside);
                made = first(made, first_lost(source, inner, &lost));
            }
        }
    }
    let shown: Vec<Range<usize>> = match framework {
        Framework::Vue => {
            let template = blocks.iter().filter(|b| b.tag == "template");
            template.map(|b| b.inner.clone()).collect()
        }
        Framework::Svelte => {
            let ends = blocks.iter().map(|b| b.whole.end);
            let starts = blocks.iter().map(|b| b.whole.start);
            std::iter::once(0)
                .chain(ends)
                .zip(starts.chain([source.len()]))
                .map(|(from, to)| from..to)
                .collect()
        }
    };
    let text = without_comments(framework, &only(source, &shown));
    let lost = changed.iter().filter(|(after, before)| after > before);
    // Those that went from the top were before the first line.
    let lost: Vec<usize> = lost.map(|(_, before)| (*before).max(1)).collect();
    let template = first(
        first_changed(&text, changed),
        first_lost(source, &shown, &lost),
    );
    // What stays where it is, such as `<svelte:head>`, is not hidden.
    let stays = blocks.iter().filter(|b| b.tag.starts_with("svelte:"));
    let stays: Vec<_> = stays.map(|b| b.whole.clone()).collect();
    outside = first(outside, first_changed(&only(source, &stays), changed));
    let is_html =
        |b: &Block| b.tag != "template" || matches!(b.attribute("lang"), None | Some("html"));
    // Nothing outside the markup can name a snippet that is hidden.
    let names = blocks.iter().filter(|b| b.tag != "style");
    let named = |snippet: &str| {
        let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
        let mut words = names
            .clone()
            .flat_map(|b| source[b.whole.clone()].split(|c| !word(c)));
        words.any(|w| w == snippet)
    };
    let can_hide =
        !text.trim().is_empty() && blocks.iter().all(is_html) && !snippets.iter().any(|s| named(s));
    match first(template, made) {
        Some(line) if can_hide => {
            let mut component = hidden(framework, name, line, source, &shown);
            component.only_shown = template.is_none();
            functions.push(component);
        }
        own => outside = first(outside, own),
    }
    functions.sort_by_key(|f| f.line);
    Some(Found { functions, outside })
}

/// The component, showing nothing. What it holds stays, or a compiler may
/// say that a name in the script is not used. What it is changed to that
/// does the same differs in space alone.
fn hidden(
    framework: Framework,
    name: &str,
    line: usize,
    source: &str,
    shown: &[Range<usize>],
) -> Function {
    let with = |from: &str, to: &str| {
        let mut out = source.to_owned();
        for range in shown.iter().rev() {
            let text = &source[range.clone()];
            if !text.trim().is_empty() {
                out.replace_range(range.clone(), &format!("{from}{text}{to}"));
            }
        }
        out
    };
    let (from, to) = match framework {
        Framework::Vue => ("<template v-if=\"Number('0')\">", "</template>"),
        Framework::Svelte => ("{#if Number('0')}", "{/if}"),
    };
    Function {
        name: name.to_owned(),
        line,
        returns: false,
        corrupted: with(from, to),
        same: with("\n\n", "\n"),
        silent: None,
        only_shown: false,
    }
}
