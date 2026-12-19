//! Syntax highlighting.
//!
//! Two engines produce the same token kinds ([`Tok`]), which each revisor theme
//! colors itself (`[syntax]` table, see `theme.rs`), so code always matches the
//! rest of the UI:
//!
//! - `syntax_lite.rs` (default): a small built-in tokenizer. No grammars to load,
//!   a few KB of binary, no memory up front: fit for small machines.
//! - `syntax_full.rs` (`--features syntect`): the Sublime/TextMate grammars `bat`
//!   ships, parsed with syntect. More precise and ~200 languages, but it adds a
//!   few MB to the binary and ~15 MB of memory once a file is highlighted.


/// Token kinds. The order is the order of `theme::SYNTAX_KEYS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
#[allow(dead_code)] // Regex and Parameter come from the syntect engine only.
pub enum Tok {
    #[default]
    Plain,
    Comment,
    Keyword,
    Control,
    String,
    Escape,
    Regex,
    Number,
    Constant,
    Function,
    Type,
    Variable,
    Property,
    Parameter,
    Operator,
    Punct,
    Macro,
    Attribute,
    Tag,
    Heading,
    Link,
    Inserted,
    Deleted,
}

pub const N_TOK: usize = Tok::Deleted as usize + 1;

/// Highlighted line: runs of (start byte, kind); each run ends where the next starts.
pub type Spans = Vec<(u32, Tok)>;

/// Lines longer than this are not highlighted (minified files).
pub(crate) const MAX_LINE: usize = 4000;

#[cfg(feature = "syntect")]
#[path = "syntax_full.rs"]
mod imp;
#[cfg(not(feature = "syntect"))]
#[path = "syntax_lite.rs"]
mod imp;

pub use imp::{Highlighter, Lang, detect, lang_name, warm_up};

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(path: &str, src: &str) -> Vec<(String, Tok)> {
        let syn = detect(path, src.lines().next().unwrap_or("")).expect("syntax");
        let mut h = Highlighter::new(syn);
        let mut out = vec![];
        for line in src.lines() {
            let sp = h.line(line);
            for (k, (s, t)) in sp.iter().enumerate() {
                let e = sp.get(k + 1).map(|x| x.0 as usize).unwrap_or(line.len());
                out.push((line[*s as usize..e].to_string(), *t));
            }
        }
        out
    }

    #[test]
    fn detection() {
        assert_eq!(lang_name(detect("src/main.rs", "")), "Rust");
        assert_eq!(lang_name(detect("web/app.tsx", "")), "TypeScriptReact");
        assert_eq!(lang_name(detect("Cargo.toml", "")), "TOML");
        assert_eq!(lang_name(detect("Makefile", "")), "Makefile");
        assert_eq!(lang_name(detect("Dockerfile.dev", "")), "Dockerfile");
        assert_eq!(lang_name(detect("bin/run", "#!/usr/bin/env python3")), "Python");
        assert_eq!(lang_name(detect("notes.unknownext", "hello")), "Plain Text");
    }

    #[test]
    fn rust_tokens() {
        let k = kinds("a.rs", "// hi\nfn main() { let x = \"s\\n\"; println!(\"{}\", 42); }");
        let find = |s: &str| k.iter().find(|(t, _)| t.contains(s)).map(|(_, t)| *t);
        assert_eq!(find("// hi"), Some(Tok::Comment));
        assert_eq!(find("fn"), Some(Tok::Keyword));
        assert_eq!(find("main"), Some(Tok::Function));
        assert_eq!(find("\\n"), Some(Tok::Escape));
        assert_eq!(find("42"), Some(Tok::Number));
        assert_eq!(find("println!"), Some(Tok::Macro));
    }
}
