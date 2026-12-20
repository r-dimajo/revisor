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
    /// A programming language: names the grammar left plain get a color by
    /// their shape (see `refine`).
    code: bool,
}

/// Languages that are text or data, not code: no guessing there.
const NOT_CODE: &[&str] = &[
    "Plain Text", "Markdown", "MultiMarkdown", "YAML", "JSON", "TOML", "Diff", "Git Commit", "Git Config", "Git Ignore", "Git Attributes",
    "reStructuredText", "HTML", "XML", "CSV", "TSV", "LaTeX", "TeX", "AsciiDoc", "Org Mode", "INI", "Java Properties", "Makefile", "SQL",
    "CSS", "SCSS", "Sass", "LESS", "Dockerfile", "CMake", "Bourne Again Shell (bash)", "Fish", "PowerShell", "Batch File", "Requirements.txt",
];

impl Highlighter {
    pub fn new(syntax: &SyntaxReference) -> Self {
        let code = !NOT_CODE.contains(&syntax.name.as_str());
        Highlighter { ps: ParseState::new(syntax), stack: ScopeStack::new(), code }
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
        if self.code { refine(text, &out) } else { out }
    }
}

/// Many grammars leave calls, type names and constants uncolored where an IDE
/// colors them (with its language server). Give the names they left plain a
/// color by their shape: `name(` a function, `Name` a type, `NAME` a constant,
/// `.name` a property.
pub fn refine(text: &str, spans: &Spans) -> Spans {
    let b = text.as_bytes();
    let n = b.len();
    let mut toks = vec![Tok::Plain; n];
    for (k, &(s, t)) in spans.iter().enumerate() {
        let e = spans.get(k + 1).map(|x| x.0 as usize).unwrap_or(n).min(n);
        for x in &mut toks[(s as usize).min(n)..e] {
            *x = t;
        }
    }
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while i < n {
        if !(b[i].is_ascii_alphabetic() || b[i] == b'_') || (i > 0 && word(b[i - 1])) {
            i += 1;
            continue;
        }
        let s = i;
        while i < n && word(b[i]) {
            i += 1;
        }
        let t = toks[s];
        if !matches!(t, Tok::Plain | Tok::Variable) || toks[s..i].iter().any(|x| *x != t) {
            continue;
        }
        let w = &text[s..i];
        let letters = w.bytes().filter(|c| c.is_ascii_alphabetic());
        let upper = w.len() >= 2 && w.bytes().any(|c| c.is_ascii_uppercase()) && !w.bytes().any(|c| c.is_ascii_lowercase());
        let new = if b.get(i) == Some(&b'(') {
            Tok::Function
        } else if upper && letters.count() >= 2 {
            Tok::Constant
        } else if w.as_bytes()[0].is_ascii_uppercase() && w.bytes().any(|c| c.is_ascii_lowercase()) {
            Tok::Type
        } else if t == Tok::Plain && s > 0 && b[s - 1] == b'.' && !(s > 1 && b[s - 2] == b'.') {
            Tok::Property
        } else {
            continue;
        };
        for x in &mut toks[s..i] {
            *x = new;
        }
    }
    let mut out: Spans = Vec::new();
    for (k, t) in toks.into_iter().enumerate() {
        push(&mut out, k, t);
    }
    out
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

    fn kinds(path: &str, line: &str) -> Vec<(String, Tok)> {
        let mut h = Highlighter::new(detect(path, "").unwrap());
        let spans = h.line(line);
        spans.iter().enumerate().map(|(k, &(s, t))| (line[s as usize..spans.get(k + 1).map(|x| x.0 as usize).unwrap_or(line.len())].to_string(), t)).collect()
    }

    fn kind_of(path: &str, line: &str, word: &str) -> Tok {
        kinds(path, line).into_iter().find(|(s, _)| s == word).map(|(_, t)| t).unwrap_or_else(|| panic!("{word} not a span of {:?}", kinds(path, line)))
    }

    #[test]
    fn names_get_colors_by_shape() {
        let l = "    let cfg = Config::load(path, MAX_RETRIES).unwrap_or_default();";
        assert_eq!(kind_of("a.rs", l, "Config"), Tok::Type);
        assert_eq!(kind_of("a.rs", l, "load"), Tok::Function);
        assert_eq!(kind_of("a.rs", l, "MAX_RETRIES"), Tok::Constant);
        assert_eq!(kind_of("a.rs", l, "unwrap_or_default"), Tok::Function);
        let p = "    result = parse_args(sys.argv, DEFAULT_TIMEOUT)";
        assert_eq!(kind_of("a.py", p, "parse_args"), Tok::Function);
        assert_eq!(kind_of("a.py", p, "DEFAULT_TIMEOUT"), Tok::Constant);
        let c = "  auto node = std::make_shared<Node>(name);";
        assert_eq!(kind_of("a.cpp", c, "Node"), Tok::Type);
        // Text is left alone.
        assert!(kinds("a.md", "Call Foo (later) with NAME").iter().all(|(_, t)| *t == Tok::Plain));
    }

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
