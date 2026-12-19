//! Syntax highlighting with syntect and the grammars `bat` ships (feature `syntect`).

use super::{MAX_LINE, Spans, Tok};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

pub type Lang = SyntaxReference;

static SET: OnceLock<SyntaxSet> = OnceLock::new();

pub fn set() -> &'static SyntaxSet {
    SET.get_or_init(two_face::syntax::extra_newlines)
}

/// Load the grammars in the background so the first diff does not wait.
pub fn warm_up() {
    std::thread::spawn(|| {
        set();
    });
}

/// Find the grammar for a file from its name, extension or first line (shebang, modeline).
pub fn detect(path: &str, first_line: &str) -> Option<&'static SyntaxReference> {
    let ss = set();
    let p = Path::new(path);
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    let found = ss
        .find_syntax_by_extension(name)
        .or_else(|| ss.find_syntax_by_extension(ext))
        .or_else(|| ss.find_syntax_by_extension(&ext.to_ascii_lowercase()))
        .or_else(|| match name {
            n if n.starts_with("Dockerfile") || n.starts_with("Containerfile") => ss.find_syntax_by_name("Dockerfile"),
            n if n.starts_with(".env") => ss.find_syntax_by_extension("sh"),
            "CMakeLists.txt" => ss.find_syntax_by_name("CMake"),
            _ => None,
        })
        .or_else(|| ss.find_syntax_by_first_line(first_line));
    found.filter(|s| s.name != "Plain Text")
}

/// Human readable language name ("Rust", "TypeScript", "Plain Text").
pub fn lang_name(s: Option<&SyntaxReference>) -> &str {
    s.map(|s| s.name.as_str()).unwrap_or("Plain Text")
}

/// Line-by-line highlighter. Cloning it snapshots the parser state, which lets
/// the editor re-highlight from any line after an edit.
#[derive(Clone)]
pub struct Highlighter {
    ps: ParseState,
    stack: ScopeStack,
}

impl Highlighter {
    pub fn new(syntax: &SyntaxReference) -> Self {
        Highlighter { ps: ParseState::new(syntax), stack: ScopeStack::new() }
    }

    /// Highlight the next line (without its newline).
    pub fn line(&mut self, text: &str) -> Spans {
        if text.len() > MAX_LINE {
            return vec![(0, Tok::Plain)];
        }
        let mut s = String::with_capacity(text.len() + 1);
        s.push_str(text);
        s.push('\n');
        let ops = match self.ps.parse_line(&s, set()) {
            Ok(ops) => ops,
            Err(_) => return vec![(0, Tok::Plain)],
        };
        let mut out: Spans = Vec::new();
        let mut start = 0usize;
        let mut cur = classify_stack(&self.stack);
        for (off, op) in ops {
            let off = off.min(text.len());
            if off > start {
                push(&mut out, start, cur);
                start = off;
            }
            let _ = self.stack.apply(&op);
            cur = classify_stack(&self.stack);
        }
        if start < text.len() {
            push(&mut out, start, cur);
        }
        out
    }
}

fn push(out: &mut Spans, start: usize, t: Tok) {
    if out.last().map(|l| l.1) != Some(t) {
        out.push((start as u32, t));
    }
}

thread_local! {
    static CACHE: std::cell::RefCell<HashMap<Scope, Option<Tok>>> = std::cell::RefCell::new(HashMap::new());
}

/// The innermost scope that means something wins.
fn classify_stack(stack: &ScopeStack) -> Tok {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        for sc in stack.as_slice().iter().rev() {
            let t = *c.entry(*sc).or_insert_with(|| classify(&sc.build_string()));
            if let Some(t) = t {
                return t;
            }
        }
        Tok::Plain
    })
}

/// Map one TextMate scope name to a token kind. The order of the checks matters.
pub fn classify(s: &str) -> Option<Tok> {
    let any = |ps: &[&str]| ps.iter().any(|p| s.starts_with(p));
    Some(if any(&["comment", "punctuation.definition.comment", "markup.quote"]) {
        Tok::Comment
    } else if any(&["constant.character.escape", "constant.other.placeholder", "punctuation.section.interpolation", "punctuation.definition.template-expression"]) {
        Tok::Escape
    } else if any(&["string.regexp"]) {
        Tok::Regex
    } else if any(&["markup.underline.link", "markup.link", "string.other.link", "meta.link"]) {
        Tok::Link
    } else if any(&["string", "punctuation.definition.string", "constant.character", "markup.raw", "markup.inline.raw"]) {
        Tok::String
    } else if any(&["constant.numeric"]) {
        Tok::Number
    } else if any(&["support.macro", "entity.name.function.macro", "entity.name.macro", "meta.preprocessor", "keyword.control.directive", "keyword.control.import.c", "keyword.directive"]) {
        Tok::Macro
    } else if any(&["meta.attribute", "meta.annotation", "meta.decorator", "entity.name.function.decorator", "punctuation.definition.annotation", "storage.type.annotation", "entity.other.attribute-name", "punctuation.definition.attribute"]) {
        Tok::Attribute
    } else if any(&["markup.heading", "entity.name.section", "punctuation.definition.heading"]) {
        Tok::Heading
    } else if any(&["markup.inserted"]) {
        Tok::Inserted
    } else if any(&["markup.deleted", "invalid"]) {
        Tok::Deleted
    } else if any(&["markup.bold", "markup.italic", "punctuation.definition.list", "markup.list.numbered.bullet"]) {
        Tok::Keyword
    } else if any(&["constant.language", "constant.other", "variable.other.constant", "entity.name.constant", "support.constant", "variable.other.enummember", "entity.name.label"]) {
        Tok::Constant
    } else if any(&["keyword.operator.word", "keyword.operator.new", "keyword.operator.expression", "keyword.operator.logical.python", "keyword.operator.borrow.and", "keyword.operator.sizeof", "keyword.operator.cast"]) {
        Tok::Keyword
    } else if any(&["keyword.operator", "punctuation.accessor", "punctuation.separator.namespace"]) {
        Tok::Operator
    } else if any(&["keyword.control", "keyword.other.import", "keyword.other.using", "keyword.other.package"]) {
        Tok::Control
    } else if any(&["keyword", "storage", "variable.language", "support.type.primitive"]) {
        Tok::Keyword
    } else if any(&["entity.name.tag", "punctuation.definition.tag"]) {
        Tok::Tag
    } else if any(&["support.type.property-name", "meta.property-name", "variable.other.member", "variable.other.property", "variable.other.object.property", "entity.name.property", "meta.object-literal.key", "support.variable.property", "meta.mapping.key", "entity.name.field"]) {
        Tok::Property
    } else if any(&["entity.name.function", "support.function", "variable.function", "meta.function-call.generic", "entity.name.method"]) {
        Tok::Function
    } else if any(&["entity.name", "support.type", "support.class", "entity.other.inherited-class", "storage.type.class"]) {
        Tok::Type
    } else if any(&["variable.parameter", "meta.parameter"]) {
        Tok::Parameter
    } else if any(&["variable", "support.variable"]) {
        Tok::Variable
    } else if any(&["punctuation"]) {
        Tok::Punct
    } else {
        return None;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cargo test --release -- --ignored bench_highlight --nocapture
    #[test]
    #[ignore]
    fn bench_highlight() {
        let src = std::fs::read_to_string("src/app.rs").unwrap();
        let t = std::time::Instant::now();
        set();
        let load = t.elapsed();
        let t = std::time::Instant::now();
        let mut h = Highlighter::new(detect("app.rs", "").unwrap());
        let n = src.lines().map(|l| h.line(l).len()).count();
        println!("grammars: {load:?} ({} languages), {n} lines highlighted in {:?}", set().syntaxes().len(), t.elapsed());
    }
}
