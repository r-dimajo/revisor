//! Built-in lightweight highlighter (the default when the `syntect` feature is off).
//!
//! No grammars to load: a small state machine per language family recognises
//! comments, strings, numbers, keywords, types, constants, functions, macros,
//! attributes, properties and markup. It costs a few KB of binary and no memory
//! up front, which suits small machines; the `syntect` build is more precise.

use super::{Spans, Tok};

/// How a language looks to the tokenizer.
pub struct Lang {
    pub name: &'static str,
    exts: &'static [&'static str],
    names: &'static [&'static str],
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    /// Quote characters that open a string.
    quotes: &'static str,
    /// Python-style `"""` strings and JS template literals span lines.
    triple: bool,
    keywords: &'static [&'static str],
    control: &'static [&'static str],
    types: &'static [&'static str],
    constants: &'static [&'static str],
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Code,
    /// `key: value` / `key = value` files: the key is a property.
    Data,
    Markdown,
    Markup,
    Css,
    Diff,
    Shell,
}

const C_CTRL: &[&str] = &["if", "else", "for", "while", "do", "switch", "case", "default", "break", "continue", "return", "goto", "try", "catch", "finally", "throw", "throws"];
const C_TYPES: &[&str] = &["int", "char", "float", "double", "void", "long", "short", "unsigned", "signed", "bool", "size_t", "uint8_t", "uint16_t", "uint32_t", "uint64_t", "int8_t", "int16_t", "int32_t", "int64_t", "auto", "string", "byte", "boolean"];
const NULLS: &[&str] = &["true", "false", "null", "NULL", "nullptr", "nil", "None", "True", "False", "undefined", "this", "self", "Self", "super"];

macro_rules! lang {
    ($name:expr, exts: $e:expr, $($k:ident: $v:expr),* $(,)?) => {
        Lang { name: $name, exts: $e, $($k: $v,)* ..BASE }
    };
}

const BASE: Lang = Lang {
    name: "",
    exts: &[],
    names: &[],
    line: &[],
    block: None,
    quotes: "\"'",
    triple: false,
    keywords: &[],
    control: C_CTRL,
    types: &[],
    constants: NULLS,
    kind: Kind::Code,
};

static LANGS: &[Lang] = &[
    lang!("Rust", exts: &["rs"], line: &["//"], block: Some(("/*", "*/")), quotes: "\"",
        keywords: &["fn", "let", "mut", "const", "static", "struct", "enum", "impl", "trait", "type", "pub", "use", "mod", "crate", "where", "as", "in", "ref", "move", "async", "await", "dyn", "unsafe", "extern"],
        control: &["if", "else", "for", "while", "loop", "match", "break", "continue", "return", "yield"],
        types: &["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64", "bool", "char", "str"]),
    lang!("C", exts: &["c", "h"], line: &["//"], block: Some(("/*", "*/")),
        keywords: &["struct", "union", "enum", "typedef", "static", "const", "extern", "volatile", "register", "inline", "sizeof", "restrict"], types: C_TYPES),
    lang!("C++", exts: &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "ino"], line: &["//"], block: Some(("/*", "*/")),
        keywords: &["struct", "class", "union", "enum", "typedef", "static", "const", "constexpr", "extern", "inline", "virtual", "override", "public", "private", "protected", "namespace", "using", "template", "typename", "new", "delete", "operator", "friend", "explicit", "mutable", "noexcept", "sizeof", "co_await", "co_return"],
        types: C_TYPES),
    lang!("C#", exts: &["cs"], line: &["//"], block: Some(("/*", "*/")),
        keywords: &["class", "struct", "interface", "enum", "namespace", "using", "public", "private", "protected", "internal", "static", "readonly", "const", "new", "override", "virtual", "abstract", "async", "await", "var", "get", "set", "in", "out", "ref", "is", "as", "record"],
        types: C_TYPES),
    lang!("Go", exts: &["go"], line: &["//"], block: Some(("/*", "*/")), quotes: "\"'`",
        keywords: &["func", "package", "import", "var", "const", "type", "struct", "interface", "map", "chan", "go", "defer", "select", "range"],
        control: &["if", "else", "for", "switch", "case", "default", "break", "continue", "return", "goto", "fallthrough"],
        types: &["int", "int8", "int16", "int32", "int64", "uint", "uint8", "uint16", "uint32", "uint64", "float32", "float64", "string", "bool", "byte", "rune", "error", "any"]),
    lang!("Java", exts: &["java"], line: &["//"], block: Some(("/*", "*/")),
        keywords: &["class", "interface", "enum", "extends", "implements", "package", "import", "public", "private", "protected", "static", "final", "abstract", "new", "synchronized", "volatile", "transient", "instanceof", "var", "record"], types: C_TYPES),
    lang!("Kotlin", exts: &["kt", "kts"], line: &["//"], block: Some(("/*", "*/")),
        keywords: &["fun", "val", "var", "class", "object", "interface", "data", "sealed", "enum", "package", "import", "private", "public", "internal", "override", "open", "companion", "is", "as", "in", "suspend"],
        control: &["if", "else", "when", "for", "while", "do", "break", "continue", "return", "try", "catch", "finally", "throw"]),
    lang!("Swift", exts: &["swift"], line: &["//"], block: Some(("/*", "*/")), quotes: "\"",
        keywords: &["func", "let", "var", "class", "struct", "enum", "protocol", "extension", "import", "public", "private", "internal", "static", "override", "init", "self", "in", "as", "is", "async", "await"],
        control: &["if", "else", "guard", "for", "while", "repeat", "switch", "case", "default", "break", "continue", "return", "throw", "do", "catch", "try"]),
    lang!("Zig", exts: &["zig"], line: &["//"], quotes: "\"'",
        keywords: &["fn", "const", "var", "pub", "struct", "enum", "union", "comptime", "inline", "export", "extern", "test", "defer", "errdefer", "try", "usingnamespace"],
        control: &["if", "else", "for", "while", "switch", "break", "continue", "return", "orelse", "catch"]),
    lang!("Dart", exts: &["dart"], line: &["//"], block: Some(("/*", "*/")),
        keywords: &["class", "extends", "implements", "with", "import", "final", "const", "var", "void", "async", "await", "static", "new", "late", "required"]),
    lang!("Scala", exts: &["scala", "sc"], line: &["//"], block: Some(("/*", "*/")),
        keywords: &["def", "val", "var", "class", "object", "trait", "extends", "with", "import", "package", "case", "sealed", "implicit", "override", "new", "lazy"],
        control: &["if", "else", "for", "while", "match", "return", "try", "catch", "finally", "throw", "yield"]),
    lang!("JavaScript", exts: &["js", "mjs", "cjs", "jsx"], line: &["//"], block: Some(("/*", "*/")), quotes: "\"'`", triple: true,
        keywords: &["function", "const", "let", "var", "class", "extends", "new", "import", "export", "from", "as", "async", "await", "typeof", "instanceof", "in", "of", "delete", "void", "static", "get", "set", "yield"]),
    lang!("TypeScript", exts: &["ts", "mts", "cts"], line: &["//"], block: Some(("/*", "*/")), quotes: "\"'`", triple: true,
        keywords: &["function", "const", "let", "var", "class", "interface", "type", "enum", "extends", "implements", "new", "import", "export", "from", "as", "async", "await", "typeof", "instanceof", "keyof", "in", "of", "readonly", "public", "private", "protected", "static", "declare", "namespace", "abstract", "satisfies"],
        types: &["string", "number", "boolean", "any", "unknown", "never", "void", "object", "bigint", "symbol"]),
    lang!("TypeScriptReact", exts: &["tsx"], line: &["//"], block: Some(("/*", "*/")), quotes: "\"'`", triple: true,
        keywords: &["function", "const", "let", "var", "class", "interface", "type", "enum", "extends", "implements", "new", "import", "export", "from", "as", "async", "await", "typeof", "keyof", "in", "of", "readonly", "public", "private"],
        types: &["string", "number", "boolean", "any", "unknown", "never", "void"]),
    lang!("Python", exts: &["py", "pyi", "pyw"], names: &["SConstruct", "SConscript"], line: &["#"], triple: true,
        keywords: &["def", "class", "import", "from", "as", "lambda", "global", "nonlocal", "and", "or", "not", "is", "in", "async", "await", "with", "pass", "del", "assert"],
        control: &["if", "elif", "else", "for", "while", "break", "continue", "return", "try", "except", "finally", "raise", "yield", "match", "case"],
        types: &["int", "float", "str", "bool", "list", "dict", "set", "tuple", "bytes", "object"]),
    lang!("Ruby", exts: &["rb", "rake", "gemspec"], names: &["Gemfile", "Rakefile"], line: &["#"],
        keywords: &["def", "class", "module", "end", "do", "require", "require_relative", "include", "attr_accessor", "attr_reader", "self", "and", "or", "not", "then", "yield", "lambda", "proc"],
        control: &["if", "elsif", "else", "unless", "case", "when", "while", "until", "for", "break", "next", "return", "begin", "rescue", "ensure", "raise"]),
    lang!("PHP", exts: &["php"], line: &["//", "#"], block: Some(("/*", "*/")),
        keywords: &["function", "class", "interface", "trait", "extends", "implements", "namespace", "use", "public", "private", "protected", "static", "new", "echo", "fn", "const", "abstract", "final"]),
    lang!("Lua", exts: &["lua"], line: &["--"],
        keywords: &["function", "local", "end", "then", "do", "and", "or", "not", "in"],
        control: &["if", "elseif", "else", "for", "while", "repeat", "until", "break", "return", "goto"]),
    lang!("Haskell", exts: &["hs"], line: &["--"], block: Some(("{-", "-}")), quotes: "\"",
        keywords: &["module", "import", "where", "data", "type", "newtype", "class", "instance", "deriving", "let", "in", "do", "qualified", "as"],
        control: &["if", "then", "else", "case", "of"]),
    lang!("SQL", exts: &["sql"], line: &["--"], block: Some(("/*", "*/")), quotes: "'\"",
        keywords: &["select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create", "table", "drop", "alter", "index", "join", "left", "right", "inner", "outer", "on", "group", "by", "order", "having", "limit", "as", "and", "or", "not", "null", "primary", "key", "foreign", "references", "union", "distinct", "case", "when", "then", "else", "end", "SELECT", "FROM", "WHERE", "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE", "TABLE", "DROP", "ALTER", "INDEX", "JOIN", "LEFT", "INNER", "ON", "GROUP", "BY", "ORDER", "HAVING", "LIMIT", "AS", "AND", "OR", "NOT", "NULL", "PRIMARY", "KEY", "REFERENCES", "UNION", "DISTINCT", "CASE", "WHEN", "THEN", "ELSE", "END"],
        types: &["int", "integer", "text", "varchar", "boolean", "timestamp", "date", "serial", "bigint", "INT", "INTEGER", "TEXT", "VARCHAR", "BOOLEAN", "TIMESTAMP"]),
    lang!("Bourne Again Shell (bash)", exts: &["sh", "bash", "zsh", "ksh", "fish", "bats"], names: &[".bashrc", ".zshrc", ".profile", ".bash_profile", "PKGBUILD"], line: &["#"], kind: Kind::Shell,
        keywords: &["function", "local", "export", "readonly", "declare", "source", "alias", "set", "unset", "shift", "eval", "exec", "echo", "printf", "cd", "test"],
        control: &["if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "in", "return", "exit", "break", "continue"]),
    lang!("PowerShell", exts: &["ps1", "psm1"], line: &["#"], block: Some(("<#", "#>")),
        keywords: &["function", "param", "begin", "process", "end", "class", "using"],
        control: &["if", "elseif", "else", "foreach", "for", "while", "switch", "return", "break", "continue", "try", "catch", "finally", "throw"]),
    lang!("Makefile", exts: &["mk", "mak"], names: &["Makefile", "makefile", "GNUmakefile"], line: &["#"], kind: Kind::Shell,
        keywords: &["include", "define", "endef", "export", "override", "ifeq", "ifneq", "ifdef", "ifndef", "else", "endif", ".PHONY"]),
    lang!("Dockerfile", exts: &["dockerfile"], line: &["#"], kind: Kind::Shell,
        keywords: &["FROM", "RUN", "CMD", "LABEL", "EXPOSE", "ENV", "ADD", "COPY", "ENTRYPOINT", "VOLUME", "USER", "WORKDIR", "ARG", "ONBUILD", "STOPSIGNAL", "HEALTHCHECK", "SHELL", "AS"]),
    lang!("CMake", exts: &["cmake"], names: &["CMakeLists.txt"], line: &["#"], quotes: "\"",
        keywords: &["set", "project", "add_executable", "add_library", "target_link_libraries", "target_include_directories", "include", "find_package", "option", "message", "cmake_minimum_required", "function", "endfunction", "macro", "endmacro"],
        control: &["if", "elseif", "else", "endif", "foreach", "endforeach", "while", "endwhile", "return"]),
    lang!("JSON", exts: &["json", "jsonc", "json5", "geojson", "lock"], names: &[".prettierrc", ".eslintrc", "flake.lock"], line: &["//"], block: Some(("/*", "*/")), quotes: "\"", kind: Kind::Data, control: &[]),
    lang!("YAML", exts: &["yaml", "yml"], names: &[".clang-format"], line: &["#"], kind: Kind::Data, control: &[], constants: &["true", "false", "null", "yes", "no", "on", "off", "~"]),
    lang!("TOML", exts: &["toml"], names: &["Cargo.lock", "Pipfile"], line: &["#"], kind: Kind::Data, control: &[]),
    lang!("INI", exts: &["ini", "cfg", "conf", "properties", "editorconfig", "env"], names: &[".gitconfig", ".editorconfig", ".npmrc"], line: &["#", ";"], kind: Kind::Data, control: &[]),
    lang!("Markdown", exts: &["md", "markdown", "mdx"], quotes: "", kind: Kind::Markdown, control: &[], constants: &[]),
    lang!("HTML", exts: &["html", "htm", "xhtml", "vue", "svelte"], block: Some(("<!--", "-->")), kind: Kind::Markup, control: &[]),
    lang!("XML", exts: &["xml", "svg", "xsd", "xsl", "plist", "csproj", "props", "xaml"], block: Some(("<!--", "-->")), kind: Kind::Markup, control: &[]),
    lang!("CSS", exts: &["css", "scss", "sass", "less"], line: &["//"], block: Some(("/*", "*/")), kind: Kind::Css, control: &[], keywords: &["@media", "@import", "@keyframes", "@font-face", "@use", "@mixin", "@include", "!important"]),
    lang!("Diff", exts: &["diff", "patch"], quotes: "", kind: Kind::Diff, control: &[], constants: &[]),
    lang!("Git Ignore", exts: &["gitignore", "dockerignore", "gitattributes"], names: &[".gitignore", ".dockerignore", ".gitattributes"], line: &["#"], quotes: "", kind: Kind::Data, control: &[], constants: &[]),
];

pub fn detect(path: &str, first_line: &str) -> Option<&'static Lang> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let by_name = LANGS.iter().find(|l| l.names.contains(&name));
    let by_ext = || LANGS.iter().find(|l| !ext.is_empty() && l.exts.contains(&ext.as_str()));
    let special = || {
        let n = |s: &str| LANGS.iter().find(|l| l.name == s);
        if name.starts_with("Dockerfile") || name.starts_with("Containerfile") {
            n("Dockerfile")
        } else if name.starts_with(".env") {
            n("INI")
        } else if let Some(sh) = first_line.strip_prefix("#!") {
            let prog = sh.split_whitespace().map(|w| w.rsplit('/').next().unwrap_or(w)).find(|w| *w != "env").unwrap_or("");
            match prog {
                p if p.starts_with("python") => n("Python"),
                "node" | "deno" | "bun" => n("JavaScript"),
                "ruby" => n("Ruby"),
                "lua" => n("Lua"),
                "php" => n("PHP"),
                p if p.ends_with("sh") => n("Bourne Again Shell (bash)"),
                _ => None,
            }
        } else if first_line.starts_with("<?xml") {
            n("XML")
        } else {
            None
        }
    };
    by_name.or_else(by_ext).or_else(special)
}

pub fn lang_name(l: Option<&Lang>) -> &str {
    l.map(|l| l.name).unwrap_or("Plain Text")
}

/// Highlighter state carried from one line to the next.
#[derive(Clone)]
pub struct Highlighter {
    lang: &'static Lang,
    /// Inside a block comment.
    in_block: bool,
    /// Inside a multi-line string closed by this delimiter.
    in_str: Option<&'static str>,
    /// Inside a fenced code block (Markdown).
    in_fence: bool,
}

impl Highlighter {
    pub fn new(lang: &'static Lang) -> Self {
        Highlighter { lang, in_block: false, in_str: None, in_fence: false }
    }

    pub fn line(&mut self, text: &str) -> Spans {
        let mut out = Out::default();
        if text.len() > super::MAX_LINE {
            return vec![(0, Tok::Plain)];
        }
        match self.lang.kind {
            Kind::Markdown => self.markdown(text, &mut out),
            Kind::Diff => {
                let t = match text.as_bytes().first() {
                    Some(b'+') => Tok::Inserted,
                    Some(b'-') => Tok::Deleted,
                    Some(b'@') => Tok::Heading,
                    _ if text.starts_with("diff ") || text.starts_with("index ") => Tok::Keyword,
                    _ => Tok::Plain,
                };
                out.push(0, t);
            }
            _ => self.code(text, &mut out),
        }
        out.0
    }

    fn markdown(&mut self, text: &str, out: &mut Out) {
        let t = text.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            self.in_fence = !self.in_fence;
            return out.push(0, Tok::Punct);
        }
        if self.in_fence {
            return out.push(0, Tok::String);
        }
        if t.starts_with('#') {
            return out.push(0, Tok::Heading);
        }
        if t.starts_with('>') {
            return out.push(0, Tok::Comment);
        }
        let b = text.as_bytes();
        let mut i = 0;
        let lead = text.len() - t.len();
        if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") {
            out.push(lead, Tok::Keyword);
            i = lead + 1;
        }
        out.push(i, Tok::Plain);
        while i < b.len() {
            match b[i] {
                b'`' => {
                    let end = text[i + 1..].find('`').map(|e| i + e + 2).unwrap_or(b.len());
                    out.push(i, Tok::String);
                    out.push(end, Tok::Plain);
                    i = end;
                }
                b'[' => {
                    let end = text[i..].find(')').map(|e| i + e + 1).filter(|_| text[i..].contains("](")).unwrap_or(i + 1);
                    out.push(i, Tok::Link);
                    out.push(end, Tok::Plain);
                    i = end;
                }
                b'*' | b'_' if b.get(i + 1) == Some(&b[i]) => {
                    let pat = &text[i..i + 2];
                    let end = text[i + 2..].find(pat).map(|e| i + e + 4).unwrap_or(i + 2);
                    out.push(i, Tok::Keyword);
                    out.push(end, Tok::Plain);
                    i = end;
                }
                _ => i += 1,
            }
        }
    }

    fn code(&mut self, text: &str, out: &mut Out) {
        let l = self.lang;
        let b = text.as_bytes();
        let n = b.len();
        let mut i = 0;
        // Continue a block comment or string from the previous line.
        if self.in_block {
            let (_, close) = l.block.unwrap_or(("", "*/"));
            out.push(0, Tok::Comment);
            match text.find(close) {
                Some(e) => {
                    self.in_block = false;
                    i = e + close.len();
                }
                None => return,
            }
        } else if let Some(close) = self.in_str {
            out.push(0, Tok::String);
            match text.find(close) {
                Some(e) => {
                    self.in_str = None;
                    i = e + close.len();
                }
                None => return,
            }
        }
        // Data files: the key before ':' or '=' is a property; a [section] a heading.
        let mut key_end = None;
        if l.kind == Kind::Data && i == 0 {
            let t = text.trim_start();
            let lead = n - t.len();
            if t.starts_with('[') && !text.contains('=') {
                out.push(lead, Tok::Heading);
                return;
            }
            let t2 = t.strip_prefix("- ").unwrap_or(t);
            let off = n - t2.len();
            if let Some(k) = t2.find([':', '=']) {
                let key = &t2[..k];
                if !key.is_empty() && !key.contains(' ') || key.starts_with('"') {
                    key_end = Some(off + k);
                }
            }
        }
        while i < n {
            let c = b[i];
            let rest = &text[i..];
            if let Some(ke) = key_end {
                if i < ke && !c.is_ascii_whitespace() {
                    out.push(i, Tok::Property);
                    i = ke;
                    out.push(i, Tok::Punct);
                    i += 1;
                    key_end = None;
                    continue;
                }
            }
            // Comments.
            if let Some(lc) = l.line.iter().find(|p| rest.starts_with(**p)) {
                // `#` in shell is a comment only at a word start.
                let ok = !(l.kind == Kind::Shell && *lc == "#" && i > 0 && !b[i - 1].is_ascii_whitespace());
                let ok = ok && !(l.kind == Kind::Css && *lc == "//" && i > 0 && b[i - 1] == b':');
                if ok {
                    out.push(i, Tok::Comment);
                    return;
                }
            }
            if let Some((open, close)) = l.block {
                if rest.starts_with(open) {
                    out.push(i, Tok::Comment);
                    match text[i + open.len()..].find(close) {
                        Some(e) => {
                            i += open.len() + e + close.len();
                            out.push(i, Tok::Plain);
                            continue;
                        }
                        None => {
                            self.in_block = true;
                            return;
                        }
                    }
                }
            }
            // Markup tags and attributes.
            if l.kind == Kind::Markup && c == b'<' {
                let end = rest.find('>').map(|e| i + e + 1).unwrap_or(n);
                self.tag(&text[i..end], i, out);
                i = end;
                continue;
            }
            // Strings.
            if l.quotes.as_bytes().contains(&c) {
                if l.triple && (rest.starts_with("\"\"\"") || rest.starts_with("'''")) {
                    let delim: &'static str = if c == b'"' { "\"\"\"" } else { "'''" };
                    out.push(i, Tok::String);
                    match text[i + 3..].find(delim) {
                        Some(e) => i += 3 + e + 3,
                        None => {
                            self.in_str = Some(delim);
                            return;
                        }
                    }
                    out.push(i, Tok::Plain);
                    continue;
                }
                // Rust lifetimes ('a) are not strings.
                if c == b'\'' && l.name == "Rust" && rest.len() > 2 && b[i + 1].is_ascii_alphabetic() && b[i + 2] != b'\'' {
                    out.push(i, Tok::Keyword);
                    i += 1;
                    while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                        i += 1;
                    }
                    out.push(i, Tok::Plain);
                    continue;
                }
                out.push(i, Tok::String);
                i += 1;
                let mut closed = false;
                while i < n {
                    if b[i] == b'\\' && !(c == b'\'' && matches!(l.kind, Kind::Shell | Kind::Data)) {
                        out.push(i, Tok::Escape);
                        // The escaped character may be multibyte: skip all of it.
                        i += 1;
                        i += text[i..].chars().next().map_or(0, char::len_utf8);
                        out.push(i, Tok::String);
                        continue;
                    }
                    if (c == b'`' || l.kind == Kind::Shell) && rest.len() > 1 && (text[i..].starts_with("${") || (c == b'"' && b[i] == b'$')) {
                        let end = if text[i..].starts_with("${") { text[i..].find('}').map(|e| i + e + 1).unwrap_or(n) } else { i + 1 + text[i + 1..].bytes().take_while(|x| x.is_ascii_alphanumeric() || *x == b'_').count() };
                        out.push(i, Tok::Escape);
                        i = end;
                        out.push(i, Tok::String);
                        continue;
                    }
                    if b[i] == c {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i += text[i..].chars().next().map(|ch| ch.len_utf8()).unwrap_or(1);
                }
                if !closed && c == b'`' && l.triple {
                    self.in_str = Some("`");
                    return;
                }
                out.push(i, Tok::Plain);
                continue;
            }
            // Numbers.
            if c.is_ascii_digit() && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')) {
                out.push(i, Tok::Number);
                while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || (b[i] == b'.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit()))) {
                    i += 1;
                }
                out.push(i, Tok::Plain);
                continue;
            }
            // Attributes / decorators / preprocessor.
            if c == b'#' && l.name == "Rust" && (rest.starts_with("#[") || rest.starts_with("#![")) {
                let end = rest.find(']').map(|e| i + e + 1).unwrap_or(n);
                out.push(i, Tok::Attribute);
                out.push(end, Tok::Plain);
                i = end;
                continue;
            }
            if c == b'#' && matches!(l.name, "C" | "C++" | "C#") && text[..i].trim().is_empty() {
                out.push(i, Tok::Macro);
                return;
            }
            if c == b'@' && l.kind != Kind::Css && rest.len() > 1 && b[i + 1].is_ascii_alphabetic() {
                out.push(i, Tok::Attribute);
                i += 1;
                while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                    i += 1;
                }
                out.push(i, Tok::Plain);
                continue;
            }
            if c == b'$' && l.kind == Kind::Shell {
                let end = if rest.starts_with("${") || rest.starts_with("$(") {
                    rest.find([')', '}']).map(|e| i + e + 1).unwrap_or(n)
                } else {
                    i + 1 + rest[1..].bytes().take_while(|x| x.is_ascii_alphanumeric() || *x == b'_' || *x == b'@' || *x == b'?').count()
                };
                out.push(i, Tok::Variable);
                out.push(end, Tok::Plain);
                i = end;
                continue;
            }
            // Words.
            if c.is_ascii_alphabetic() || c == b'_' || (c == b'@' && l.kind == Kind::Css) || (c == b'-' && l.kind == Kind::Css) {
                let s = i;
                while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || (l.kind == Kind::Css && b[i] == b'-') || (l.kind == Kind::Shell && b[i] == b'-' && i > s)) {
                    i += 1;
                }
                let w = &text[s..i];
                let next = text[i..].trim_start();
                let t = if l.kind == Kind::Css {
                    if l.keywords.contains(&w) || w.starts_with('@') {
                        Tok::Keyword
                    } else if next.starts_with(':') && !next.starts_with("::") {
                        Tok::Property
                    } else if s > 0 && matches!(b[s - 1], b'.' | b'#') {
                        Tok::Type
                    } else {
                        Tok::Tag
                    }
                } else if l.control.contains(&w) {
                    Tok::Control
                } else if l.keywords.contains(&w) {
                    Tok::Keyword
                } else if l.types.contains(&w) {
                    Tok::Type
                } else if l.constants.contains(&w) {
                    Tok::Constant
                } else if l.name == "Rust" && next.starts_with('!') && !next.starts_with("!=") {
                    i += 1;
                    Tok::Macro
                } else if next.starts_with('(') || (l.name == "Rust" && next.starts_with("::<")) {
                    Tok::Function
                } else if w.len() > 1 && w.bytes().all(|x| x.is_ascii_uppercase() || x.is_ascii_digit() || x == b'_') && l.kind == Kind::Code {
                    Tok::Constant
                } else if w.as_bytes()[0].is_ascii_uppercase() && l.kind == Kind::Code {
                    Tok::Type
                } else if s > 0 && b[s - 1] == b'.' && l.kind == Kind::Code {
                    Tok::Property
                } else if l.kind == Kind::Data && l.constants.contains(&w) {
                    Tok::Constant
                } else {
                    Tok::Plain
                };
                out.push(s, t);
                out.push(i, Tok::Plain);
                continue;
            }
            // Operators and punctuation.
            let t = if b"+-*/%=<>!&|^~?:".contains(&c) { Tok::Operator } else if c.is_ascii_punctuation() { Tok::Punct } else { Tok::Plain };
            out.push(i, t);
            i += text[i..].chars().next().map(|ch| ch.len_utf8()).unwrap_or(1);
            out.push(i, Tok::Plain);
        }
    }

    /// `<tag attr="v">`: punctuation, tag name, attribute names, values.
    fn tag(&self, t: &str, base: usize, out: &mut Out) {
        let b = t.as_bytes();
        out.push(base, Tok::Punct);
        let mut i = 1;
        if b.get(1) == Some(&b'/') || b.get(1) == Some(&b'!') || b.get(1) == Some(&b'?') {
            i = 2;
        }
        let s = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' {
            i += 1;
        }
        out.push(base + s, Tok::Tag);
        while i < b.len() {
            match b[i] {
                b'"' | b'\'' => {
                    let q = b[i];
                    let end = t[i + 1..].bytes().position(|x| x == q).map(|e| i + e + 2).unwrap_or(b.len());
                    out.push(base + i, Tok::String);
                    i = end;
                }
                b'=' | b'>' | b'/' => {
                    out.push(base + i, Tok::Punct);
                    i += 1;
                }
                x if x.is_ascii_whitespace() => {
                    out.push(base + i, Tok::Plain);
                    i += 1;
                }
                _ => {
                    out.push(base + i, Tok::Attribute);
                    while i < b.len() && !matches!(b[i], b'=' | b'>' | b'/' | b'"' | b'\'') && !b[i].is_ascii_whitespace() {
                        i += 1;
                    }
                }
            }
        }
    }
}

/// Collects runs, merging neighbours of the same kind.
#[derive(Default)]
struct Out(Spans);

impl Out {
    fn push(&mut self, at: usize, t: Tok) {
        let at = at as u32;
        if let Some(last) = self.0.last_mut() {
            if last.0 == at {
                last.1 = t;
                // Merge back into the run before, if same kind.
                if self.0.len() > 1 && self.0[self.0.len() - 2].1 == t {
                    self.0.pop();
                }
                return;
            }
            if last.1 == t {
                return;
            }
        }
        self.0.push((at, t));
    }
}

pub fn warm_up() {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Multibyte text anywhere (after escapes, in strings, tags, comments) must
    /// neither panic nor split a character between two colors.
    #[test]
    fn multibyte_text_in_every_language() {
        let lines = [
            r#"let s = "\● ok"; x = '\é'; y = `a ${b} ●`"#,
            r#"<a title="●">● ✓</a> **●** `●` [●](u)"#,
            "● # ● // ● /* ● */ \"●\\\" '●' $●",
            r#"echo "\●$x●" '●\' ●"#,
            "key: \"●\\●\" # ●",
            "\"\"\"●\\● \"\"\" r'●'",
            "\\●\\",
            "\"\\",
        ];
        for lang in LANGS {
            let mut h = Highlighter::new(lang);
            for l in lines {
                for cut in 0..=l.len() {
                    if !l.is_char_boundary(cut) {
                        continue;
                    }
                    let text = &l[..cut];
                    for (at, _) in h.line(text) {
                        assert!(text.is_char_boundary(at as usize), "{}: span at {at} splits a character in {text:?}", lang.name);
                    }
                }
            }
        }
    }
}
