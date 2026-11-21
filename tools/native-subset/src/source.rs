//! Every `.rs` file of the new package, reachable or not, parsed with `syn`. Two passes:
//!
//! - the syntax tree: attributes, paths, `use` trees and macro paths, outside items under exactly
//!   `#[cfg(test)]`;
//! - the tokens of the whole file, the same ones `syn` parsed, outside those items: the `unsafe`
//!   and `extern` keywords and every macro name anywhere, macro arguments included, which the tree
//!   leaves unparsed; and inside macro arguments, the `std` paths the tree can't see.
//!
//! Syntactic only: what a method call on a value the SDK returns does is not seen.

use proc_macro2::{Delimiter, Group, LineColumn, Spacing, Span, TokenStream, TokenTree};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, ImplItem, Item, ItemUse, Meta, Pat, Path, Token, TraitItem, Type, UseTree,
};

use crate::package::Package;
use crate::report::{Report, Rule, Side};

pub const ROOTS: [&str; 3] = ["std", "core", "alloc"];

/// Data-only modules of `std`, `core` and `alloc`. Not `fs`, `net`, `process`, `env`, `os`, `path`,
/// `ffi`, `thread`, `io`, `ptr`, `arch`, `alloc`, `panic` or `prelude` (whose `v1` re-exports
/// `include!` and `env!` under their own names).
pub const MODULES: &[&str] = &[
    "any",
    "array",
    "ascii",
    "borrow",
    "boxed",
    "cell",
    "char",
    "clone",
    "cmp",
    "collections",
    "convert",
    "default",
    "error",
    "f32",
    "f64",
    "fmt",
    "hash",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "isize",
    "iter",
    "marker",
    "mem",
    "num",
    "ops",
    "option",
    "rc",
    "result",
    "slice",
    "str",
    "string",
    "sync",
    "time",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "usize",
    "vec",
    "primitive",
];

/// Macros by name, from `std`/`core`/`alloc` or the SDK (`json`). `include_str!` and
/// `include_bytes!` also pass [`Checker::include`].
pub const MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "format",
    "format_args",
    "write",
    "writeln",
    "print",
    "println",
    "eprint",
    "eprintln",
    "vec",
    "matches",
    "todo",
    "unimplemented",
    "unreachable",
    "panic",
    "cfg",
    "json",
    "include_str",
    "include_bytes",
    "column",
    "line",
    "thread_local",
];

/// The first segment of a macro path with more than one: std's crates and the SDK.
const MACRO_ROOTS: [&str; 5] = ["std", "core", "alloc", "mod_api", "serde_json"];

/// Attributes by path. Lints, docs, derives, tests and `cfg`; the SDK's `horizon_mod` and
/// `horizon_part`; and hints that change no behaviour. Not `no_mangle`, `export_name`, `link*`,
/// `path`, `feature`, `global_allocator`, `used`, `macro_use`, `no_std`, ...
pub const ATTRIBUTES: &[&str] = &[
    "derive",
    // derive(Default)'s variant marker.
    "default",
    "test",
    "ignore",
    "should_panic",
    "cfg",
    "cfg_attr",
    "allow",
    "warn",
    "deny",
    "forbid",
    "expect",
    "doc",
    "must_use",
    "inline",
    "cold",
    "track_caller",
    "non_exhaustive",
    "deprecated",
    "repr",
    "rustfmt::skip",
    "horizon_mod",
    "horizon_part",
    "mod_api::horizon_mod",
    "mod_api::horizon_part",
];

/// Words that can come before `!` without naming a macro (`if !x`, `return !(a)`).
const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "yield",
];

pub fn allowed_module(name: &str) -> bool {
    MODULES.contains(&name)
}

/// An identifier as the compiler resolves it: `r#std` is `std`.
fn unraw(ident: &proc_macro2::Ident) -> String {
    let s = ident.to_string();
    s.strip_prefix("r#").map(str::to_owned).unwrap_or(s)
}

fn path_names(path: &Path) -> Vec<String> {
    path.segments.iter().map(|s| unraw(&s.ident)).collect()
}

/// Exactly `#[cfg(test)]`: compiled only into the mod's own tests, never by the launcher.
fn is_cfg_test(attr: &Attribute) -> bool {
    let Meta::List(list) = &attr.meta else {
        return false;
    };
    if !matches!(attr.style, syn::AttrStyle::Outer) || !list.path.is_ident("cfg") {
        return false;
    }
    let tokens: Vec<TokenTree> = list.tokens.clone().into_iter().collect();
    matches!(tokens.as_slice(), [TokenTree::Ident(i)] if i == "test")
}

fn item_attrs(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::ExternCrate(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::ForeignMod(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::TraitAlias(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

pub fn check(report: &mut Report, package: &Package) {
    for (path, bytes) in package.texts.iter().filter(|(p, _)| p.ends_with(".rs")) {
        check_file(report, package, path, bytes);
    }
}

pub fn check_file(report: &mut Report, package: &Package, path: &str, bytes: &[u8]) {
    let Ok(text) = std::str::from_utf8(bytes) else {
        report.add(Rule::Parse, Side::New, path, 0, "not UTF-8");
        return;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // One lexing for both passes, so the spans of exempt items are the tokens' own.
    let tokens: TokenStream = match text.parse() {
        Ok(tokens) => tokens,
        Err(e) => {
            report.add(
                Rule::Parse,
                Side::New,
                path,
                e.span().start().line,
                format!("doesn't lex: {e}"),
            );
            return;
        }
    };
    let file: syn::File = match syn::parse2(tokens.clone()) {
        Ok(file) => file,
        Err(e) => {
            report.add(
                Rule::Parse,
                Side::New,
                path,
                e.span().start().line,
                format!("doesn't parse: {e}"),
            );
            return;
        }
    };
    let mut checker = Checker {
        report,
        package,
        path,
        exempt: Vec::new(),
    };
    checker.visit_file(&file);
    checker.tokens(tokens);
}

struct Checker<'a> {
    report: &'a mut Report,
    package: &'a Package,
    path: &'a str,
    /// The spans of items under exactly `#[cfg(test)]`.
    exempt: Vec<(LineColumn, LineColumn)>,
}

impl Checker<'_> {
    fn add(&mut self, rule: Rule, span: Span, detail: impl Into<String>) {
        self.report
            .add(rule, Side::New, self.path, span.start().line, detail);
    }

    fn is_exempt(&self, span: Span) -> bool {
        let (start, end) = (span.start(), span.end());
        self.exempt.iter().any(|(s, e)| {
            (s.line, s.column) <= (start.line, start.column)
                && (end.line, end.column) <= (e.line, e.column)
        })
    }

    /// `std`, `core` and `alloc` anywhere in a path are followed by an allowed module.
    fn segments(&mut self, names: &[String], span: Span) {
        for pair in names.windows(2) {
            if ROOTS.contains(&pair[0].as_str()) && !allowed_module(&pair[1]) {
                self.add(
                    Rule::StdModule,
                    span,
                    format!("{}::{} is not allowed", pair[0], pair[1]),
                );
            }
        }
    }

    fn attribute(&mut self, attr: &Attribute) {
        self.meta(&attr.meta);
    }

    fn meta(&mut self, meta: &Meta) {
        let name = path_names(meta.path()).join("::");
        if !ATTRIBUTES.contains(&name.as_str()) {
            self.add(
                Rule::Attribute,
                meta.span(),
                format!("#[{name}] is not allowed"),
            );
            return;
        }
        match meta {
            Meta::Path(_) => {}
            Meta::NameValue(nv) => self.visit_expr(&nv.value),
            Meta::List(list) => match name.as_str() {
                "cfg_attr" => {
                    let parser = syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated;
                    match list.parse_args_with(parser) {
                        // The first is the predicate; the rest are attributes like any other.
                        Ok(metas) => metas.iter().skip(1).for_each(|m| self.meta(m)),
                        Err(_) => {
                            self.add(Rule::Attribute, list.span(), "#[cfg_attr] doesn't parse")
                        }
                    }
                }
                "derive" => {
                    let parser = syn::punctuated::Punctuated::<Path, Token![,]>::parse_terminated;
                    match list.parse_args_with(parser) {
                        Ok(paths) => paths.iter().for_each(|p| self.visit_path(p)),
                        Err(_) => self.add(Rule::Attribute, list.span(), "#[derive] doesn't parse"),
                    }
                }
                _ => self.std_tokens(list.tokens.clone()),
            },
        }
    }

    fn use_tree(&mut self, prefix: &mut Vec<String>, tree: &UseTree) {
        let full = |prefix: &Vec<String>, ident: &proc_macro2::Ident| {
            let mut full = prefix.clone();
            if ident != "self" {
                full.push(unraw(ident));
            }
            full
        };
        match tree {
            UseTree::Path(p) => {
                prefix.push(unraw(&p.ident));
                self.use_tree(prefix, &p.tree);
                prefix.pop();
            }
            UseTree::Name(n) => self.segments(&full(prefix, &n.ident), n.ident.span()),
            UseTree::Rename(r) => {
                let names = full(prefix, &r.ident);
                self.segments(&names, r.ident.span());
                if names.last().is_some_and(|n| ROOTS.contains(&n.as_str())) {
                    self.add(
                        Rule::StdRoot,
                        r.ident.span(),
                        format!("{} renamed", names.join("::")),
                    );
                }
                // An allowed macro's name for something else.
                if MACROS.contains(&unraw(&r.rename).as_str()) {
                    self.add(
                        Rule::Macro,
                        r.rename.span(),
                        format!("renamed to {}", unraw(&r.rename)),
                    );
                }
            }
            UseTree::Glob(g) => {
                self.segments(prefix, g.star_token.span);
                if prefix.last().is_none_or(|n| ROOTS.contains(&n.as_str())) {
                    self.add(
                        Rule::StdRoot,
                        g.star_token.span,
                        format!("{}::* glob", prefix.join("::")),
                    );
                }
            }
            UseTree::Group(g) => g.items.iter().for_each(|t| self.use_tree(prefix, t)),
        }
    }

    fn macro_path(&mut self, path: &Path) {
        let names = path_names(path);
        let last = names.last().map(String::as_str).unwrap_or("");
        // The token pass refuses it as R17.
        if names == ["macro_rules"] {
            return;
        }
        let rooted = names.len() == 1 || MACRO_ROOTS.contains(&names[0].as_str());
        if !MACROS.contains(&last) || !rooted {
            self.add(
                Rule::Macro,
                path.span(),
                format!("{}! is not allowed", names.join("::")),
            );
        }
    }

    /// `include_str!`/`include_bytes!`: one string literal, a relative path from this file's
    /// directory without `..`, naming a non-Rust file of the package.
    fn include(&mut self, group: &Group) {
        let span = group.span();
        let Ok(lit) = syn::parse2::<syn::LitStr>(group.stream()) else {
            return self.add(Rule::Include, span, "argument is not one string literal");
        };
        let value = lit.value();
        let mut target: Vec<&str> = self.path.split('/').collect();
        target.pop();
        let mut bad =
            value.is_empty() || value.starts_with('/') || value.contains(['\\', ':', '\0']);
        for part in value.split('/') {
            match part {
                "." => {}
                "" | ".." => bad = true,
                _ => target.push(part),
            }
        }
        let target = target.join("/");
        if bad
            || target.to_ascii_lowercase().ends_with(".rs")
            || !self.package.files.contains(&target)
        {
            self.add(
                Rule::Include,
                span,
                format!("{value:?} is not a non-Rust file of the package below this one"),
            );
        }
    }

    /// The token pass over the whole file, outside exempt items.
    fn tokens(&mut self, stream: TokenStream) {
        let tokens: Vec<TokenTree> = stream.into_iter().collect();
        for (i, token) in tokens.iter().enumerate() {
            if self.is_exempt(token.span()) {
                continue;
            }
            match token {
                TokenTree::Group(g) => {
                    let after_bang = i >= 2
                        && matches!(&tokens[i - 1], TokenTree::Punct(p) if p.as_char() == '!')
                        && matches!(&tokens[i - 2], TokenTree::Ident(id) if !KEYWORDS.contains(&unraw(id).as_str()));
                    if after_bang {
                        self.std_tokens(g.stream());
                    }
                    self.tokens(g.stream());
                }
                TokenTree::Ident(id) => {
                    let name = unraw(id);
                    match id.to_string().as_str() {
                        "unsafe" => self.add(Rule::Unsafe, id.span(), "unsafe"),
                        "extern" => self.add(Rule::Extern, id.span(), "extern"),
                        _ => {}
                    }
                    let bang = matches!(tokens.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == '!' && p.spacing() == Spacing::Alone);
                    if !bang || KEYWORDS.contains(&name.as_str()) {
                        continue;
                    }
                    match tokens.get(i + 2) {
                        _ if name == "macro_rules" => {
                            self.add(Rule::MacroRules, id.span(), "macro_rules!")
                        }
                        Some(TokenTree::Group(g)) if g.delimiter() != Delimiter::None => {
                            if !MACROS.contains(&name.as_str()) {
                                self.add(Rule::Macro, id.span(), format!("{name}! is not allowed"));
                            } else if name == "include_str" || name == "include_bytes" {
                                self.include(g);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    /// Inside tokens the tree doesn't parse (macro and attribute arguments): `std`, `core` or
    /// `alloc` only as `<root>::<allowed module>`, or as a plain name (`self.core`).
    fn std_tokens(&mut self, stream: TokenStream) {
        let tokens: Vec<TokenTree> = stream.into_iter().collect();
        for (i, token) in tokens.iter().enumerate() {
            match token {
                TokenTree::Group(g) => self.std_tokens(g.stream()),
                TokenTree::Ident(id) if ROOTS.contains(&unraw(id).as_str()) => {
                    let punct = |j: usize, c: char| matches!(tokens.get(j), Some(TokenTree::Punct(p)) if p.as_char() == c);
                    if punct(i + 1, ':') && punct(i + 2, ':') {
                        match tokens.get(i + 3) {
                            Some(TokenTree::Ident(m)) if allowed_module(&unraw(m)) => {}
                            _ => self.add(
                                Rule::StdModule,
                                id.span(),
                                format!("{}:: in macro arguments", unraw(id)),
                            ),
                        }
                    } else if matches!(tokens.get(i + 1), Some(TokenTree::Ident(a)) if a == "as") {
                        self.add(Rule::StdRoot, id.span(), format!("{} renamed", unraw(id)));
                    }
                }
                _ => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for Checker<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        let attrs = item_attrs(item);
        if attrs.iter().any(is_cfg_test) {
            let span = item.span();
            self.exempt.push((span.start(), span.end()));
            attrs.iter().for_each(|a| self.attribute(a));
            return;
        }
        match item {
            Item::Verbatim(t) => {
                self.add(Rule::Parse, t.span(), "item syntax the checker can't read")
            }
            Item::ForeignMod(i) => self.add(Rule::Extern, i.span(), "extern block"),
            Item::ExternCrate(i) => self.add(Rule::Extern, i.span(), "extern crate"),
            _ => {}
        }
        visit::visit_item(self, item);
    }

    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        self.attribute(attr);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // Its arguments are the token pass's.
        self.macro_path(&mac.path);
    }

    fn visit_path(&mut self, path: &'ast Path) {
        self.segments(&path_names(path), path.span());
        visit::visit_path(self, path);
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        item.attrs.iter().for_each(|a| self.attribute(a));
        self.use_tree(&mut Vec::new(), &item.tree);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if let Expr::Verbatim(t) = expr {
            self.add(
                Rule::Parse,
                t.span(),
                "expression syntax the checker can't read",
            );
        }
        visit::visit_expr(self, expr);
    }

    fn visit_type(&mut self, ty: &'ast Type) {
        if let Type::Verbatim(t) = ty {
            self.add(Rule::Parse, t.span(), "type syntax the checker can't read");
        }
        visit::visit_type(self, ty);
    }

    fn visit_pat(&mut self, pat: &'ast Pat) {
        if let Pat::Verbatim(t) = pat {
            self.add(
                Rule::Parse,
                t.span(),
                "pattern syntax the checker can't read",
            );
        }
        visit::visit_pat(self, pat);
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if let ImplItem::Verbatim(t) = item {
            self.add(
                Rule::Parse,
                t.span(),
                "impl item syntax the checker can't read",
            );
        }
        visit::visit_impl_item(self, item);
    }

    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        if let TraitItem::Verbatim(t) = item {
            self.add(
                Rule::Parse,
                t.span(),
                "trait item syntax the checker can't read",
            );
        }
        visit::visit_trait_item(self, item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule ids `files` break, each file a `(path, source)`.
    fn rules_of(files: &[(&str, &str)]) -> Vec<String> {
        let mut package = Package::default();
        for (path, text) in files {
            package.files.insert((*path).to_owned());
            package
                .texts
                .insert((*path).to_owned(), text.as_bytes().to_vec());
        }
        package.files.insert("src/res/a.json".into());
        package.files.insert("src/notes.txt".into());
        let mut report = Report::default();
        check(&mut report, &package);
        report.rules().iter().map(|r| r.id()).collect()
    }

    fn rules(src: &str) -> Vec<String> {
        rules_of(&[("src/lib.rs", src)])
    }

    #[track_caller]
    fn refused(src: &str, want: &[&str]) {
        assert_eq!(rules(src), want, "{src}");
    }

    #[test]
    fn plain_safe_rust_passes() {
        let src = r#"
            //! Mentions of unsafe, extern and std::fs in docs and strings don't count.
            #![allow(dead_code)]
            #![cfg_attr(test, allow(unused))]
            use std::collections::{BTreeMap, HashMap};
            use std::sync::{Arc, Mutex, atomic::{AtomicU32, Ordering}};
            use std::fmt::Write as _;
            use core::cmp::Ordering as Order;
            use std::time::{Duration, Instant};
            use std;
            use mod_api::serde_json::{self, json};
            use mod_api::{Hooks, ServerHost};
            pub mod runtime;

            /// Not `unsafe { std::fs::read("x") }`.
            #[derive(Debug, Default, Clone, PartialEq)]
            #[must_use]
            pub struct State { core: Mutex<u32>, std: u8 }

            #[derive(Default)]
            enum Mode { #[default] A, B }

            thread_local! { static CACHE: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) }; }

            #[mod_api::horizon_mod]
            impl Hooks for State {
                #[inline]
                fn tick(&self) {
                    let s = format!("{} {}", "unsafe", self.std);
                    let v = vec![1u8, 2, 3];
                    let j = json!({"a": 1});
                    let j2 = mod_api::serde_json::json!([1]);
                    let mut out = String::new();
                    let _ = write!(out, "{}", std::string::String::from("x"));
                    let _ = writeln!(out);
                    assert!(matches!(Some(1), Some(_)), "{}", self.core.lock().map(|g| *g).unwrap_or(0));
                    if !(v.len() != 3) { return; }
                    let n = !v.is_empty();
                    let d = std::time::Duration::from_secs(1) + Duration::ZERO;
                    let x = std::u32::MAX.min(core::f32::consts::PI as u32);
                    let a = include_str!("res/a.json");
                    let b = include_bytes!("./notes.txt");
                    println!("{s}{j}{j2}{n}{d:?}{x}{a}{}", b.len());
                    let _: HashMap<u8, u8> = HashMap::new();
                    let _ = core::mem::size_of::<u8>() + core::mem::take(&mut 1usize);
                }
            }

            #[cfg(test)]
            mod tests {
                use std::fs;
                use std as s;
                extern crate alloc;
                macro_rules! m { () => {} }
                #[test]
                fn t() { unsafe { s::process::exit(0) }; let _ = env!("HOME"); fs::read("x"); }
            }
        "#;
        assert!(rules(src).is_empty(), "{:?}", rules(src));
    }

    #[test]
    fn unsafe_is_refused_everywhere() {
        refused("fn f() { unsafe { } }", &["R15"]);
        refused("unsafe fn f() {}", &["R15"]);
        refused("struct S; unsafe impl Send for S {}", &["R15"]);
        refused("unsafe trait T {}", &["R15"]);
        refused("type F = unsafe fn();", &["R15"]);
        refused("struct S; impl S { unsafe fn f(&self) {} }", &["R15"]);
        // Inside macro arguments the tree doesn't parse.
        refused("fn f() { let v = vec![unsafe { 1 }]; }", &["R15"]);
        refused(
            "fn f(p: *const u8) { println!(\"{}\", unsafe { *p }); }",
            &["R15"],
        );
        refused("fn f() { assert!({ { unsafe { true } } }); }", &["R15"]);
    }

    #[test]
    fn extern_is_refused() {
        refused("extern \"C\" fn f() {}", &["R16"]);
        refused("extern \"C\" { fn abort(); }", &["R16"]);
        refused("extern crate alloc;", &["R16"]);
        refused("type F = extern \"C\" fn();", &["R16"]);
        refused("fn f() { vec![{ extern \"C\" fn g() {} 1 }]; }", &["R16"]);
    }

    #[test]
    fn macro_rules_is_refused() {
        refused("macro_rules! m { () => {} }", &["R17"]);
        refused("fn f() { macro_rules! m { () => {} } }", &["R17"]);
        refused(
            "fn f() { vec![{ macro_rules! m { () => {} } 1 }]; }",
            &["R17"],
        );
    }

    #[test]
    fn attributes_outside_the_allowlist_are_refused() {
        for attr in [
            "#[no_mangle]",
            "#[export_name = \"x\"]",
            "#[link(name = \"c\")]",
            "#[link_name = \"x\"]",
            "#[link_section = \".x\"]",
            "#[used]",
            "#[cfg_attr(all(), no_mangle)]",
            "#[cfg_attr(test, allow(x), export_name = \"y\")]",
            "#[cfg_attr(all(), cfg_attr(all(), no_mangle))]",
            "#[rustfmt::other]",
            "#[horizon_loop]",
            "#[some::horizon_mod]",
        ] {
            refused(&format!("{attr} pub fn f() {{}}"), &["R18"]);
        }
        refused("#[path = \"/etc/passwd\"] mod x;", &["R18"]);
        refused("#[global_allocator] static A: u8 = 0;", &["R18"]);
        refused("#[macro_use] mod m {}", &["R18"]);
        refused("#![feature(asm)]", &["R18"]);
        refused("#![no_std]", &["R18"]);
        refused("#![no_implicit_prelude]", &["R18"]);
        refused("#[unsafe(no_mangle)] pub fn f() {}", &["R15", "R18"]);
        // In macro or SDK attribute arguments, std paths too.
        refused("#[mod_api::horizon_mod(std::fs::read)] struct S;", &["R21"]);
        refused("#[derive(std::io::Read)] struct S;", &["R21"]);
    }

    #[test]
    fn macros_outside_the_allowlist_are_refused() {
        for m in [
            "include!(\"x.rs\")",
            "env!(\"HOME\")",
            "option_env!(\"HOME\")",
            "concat!(\"a\", \"b\")",
            "stringify!(x)",
            "std::arch::asm!(\"nop\")",
            "core::arch::asm!(\"nop\")",
            "asm!(\"nop\")",
            "concat_idents!(a, b)",
            "log::warn!(\"x\")",
            "other::json!(\"x\")",
            "my_macro!(x)",
            "r#include!(\"x.rs\")",
        ] {
            refused(&format!("fn f() {{ let _ = {m}; }}"), &["R19"]);
        }
        refused("global_asm!(\"nop\");", &["R19"]);
        // Nested in the arguments of an allowed one.
        refused("fn f() { println!(\"{}\", env!(\"HOME\")); }", &["R19"]);
        refused(
            "fn f() { vec![format!(\"{}\", include!(\"x.rs\"))]; }",
            &["R19"],
        );
        // An allowed name given to something else.
        refused("use mod_api::other as format;", &["R19"]);
        refused("use std::include_str as format;", &["R19", "R21"]);
        refused("use std::prelude::v1::include_str as vec;", &["R19", "R21"]);
        refused("use std::prelude::v1::include;", &["R21"]);
    }

    #[test]
    fn include_reads_only_non_rust_files_of_the_package_below() {
        refused(
            "const A: &str = include_str!(\"../assets/x.json\");",
            &["R20"],
        );
        refused(
            "const A: &str = include_str!(\"res/../res/a.json\");",
            &["R20"],
        );
        refused("const A: &str = include_str!(\"/etc/passwd\");", &["R20"]);
        refused("const A: &str = include_str!(\"C:\\\\x\");", &["R20"]);
        refused("const A: &str = include_str!(\"lib.rs\");", &["R20"]);
        refused(
            "const A: &[u8] = include_bytes!(\"missing.json\");",
            &["R20"],
        );
        refused("const A: &str = include_str!(\"res//a.json\");", &["R20"]);
        refused("const A: &str = include_str!(\"\");", &["R20"]);
        refused("const A: &str = include_str!(\"res/a.json\", );", &["R20"]);
        refused(
            "const A: &str = include_str!(concat!(\"/etc/\", \"passwd\"));",
            &["R19", "R20"],
        );
        refused(
            "const A: &str = include_str!(env!(\"HOME\"));",
            &["R19", "R20"],
        );
        refused(
            "fn f() { println!(\"{}\", include_str!(\"/etc/passwd\")); }",
            &["R20"],
        );
        refused(
            "#[doc = include_str!(\"../README.md\")] fn f() {}",
            &["R20"],
        );
        assert!(rules("const A: &str = include_str!(r\"res/a.json\");").is_empty());
        // Relative to the file that includes it.
        assert!(
            rules_of(&[("src/res/m.rs", "const A: &str = include_str!(\"a.json\");")]).is_empty()
        );
        assert_eq!(
            rules_of(&[("src/m.rs", "const A: &str = include_str!(\"a.json\");")]),
            ["R20"]
        );
    }

    #[test]
    fn std_modules_outside_the_allowlist_are_refused() {
        for src in [
            "use std::fs;",
            "use std::fs::read;",
            "use std::{collections::HashMap, fs};",
            "use std::{io::{self, Read}};",
            "use std::process::Command;",
            "use ::std::net::TcpStream;",
            "use std::env as e;",
            "use std::{fs as f};",
            "use core::ptr;",
            "use alloc::alloc::alloc;",
            "use std::os::unix::fs::PermissionsExt;",
            "use std::path::PathBuf;",
            "use std::ffi::CString;",
            "use std::thread;",
            "use std::panic;",
            "use std::prelude::v1::*;",
            "fn f() { std::fs::read(\"x\"); }",
            "fn f() { ::std::fs::read(\"x\"); }",
            "fn f() { r#std::fs::read(\"x\"); }",
            "fn f() { let _ = std::env::var(\"HOME\"); }",
            "fn f() -> std::io::Result<()> { Ok(()) }",
            "struct S; impl std::io::Write for S {}",
            "fn f<T: std::io::Read>(t: T) {}",
            "fn f() { <std::fs::File as Default>::default(); }",
            "use std; fn f() { crate::std::fs::read(\"x\"); }",
            "mod a { pub use std; } fn f() { a::std::process::exit(0); }",
            // Inside macro arguments.
            "fn f() { println!(\"{:?}\", std::fs::read(\"x\")); }",
            "fn f() { vec![::std::net::TcpStream::connect(\"x\")]; }",
            "fn f() { format!(\"{:?}\", { use std::{fs}; 1 }); }",
        ] {
            refused(src, &["R21"]);
        }
    }

    #[test]
    fn std_renames_and_globs_are_refused() {
        refused("use std as s; fn f() { s::fs::read(\"x\"); }", &["R22"]);
        refused("use ::core as c;", &["R22"]);
        refused("use std::{self as s};", &["R22"]);
        refused("mod a { pub use std; } use a::std as s;", &["R22"]);
        refused("use std::*;", &["R22"]);
        refused("use core::*;", &["R22"]);
        refused("use alloc::{*};", &["R22"]);
        refused("fn f() { vec![{ use std as s; 1 }]; }", &["R22"]);
        refused("extern crate std as s;", &["R16"]);
        // Globs of allowed modules are fine.
        assert!(rules("use std::collections::*; use self::inner::*; mod inner {}").is_empty());
    }

    #[test]
    fn only_exactly_cfg_test_is_exempt() {
        assert!(rules("#[cfg(test)] mod t { use std::fs; fn f() { unsafe {} } }").is_empty());
        assert!(rules("#[cfg(test)] fn f() { std::process::exit(0) }").is_empty());
        assert!(rules("mod a { #[cfg(test)] mod t { use std::fs; } }").is_empty());
        refused(
            "#[cfg(any(test, not(test)))] mod t { use std::fs; }",
            &["R21"],
        );
        refused("#[cfg(all(test))] mod t { fn f() { unsafe {} } }", &["R15"]);
        refused("#[cfg(not(test))] mod t { use std::fs; }", &["R21"]);
        refused(
            "#[cfg_attr(test, cfg(test))] mod t { use std::fs; }",
            &["R21"],
        );
        refused("#[cfg(test)] #[path = \"/etc/passwd\"] mod t;", &["R18"]);
        // An impl's items are not items: only whole items are exempt.
        refused(
            "struct S; impl S { #[cfg(test)] fn f() { std::process::exit(0) } }",
            &["R21"],
        );
        // A neighbour of an exempt item is still checked.
        refused("#[cfg(test)] mod t {} fn f() { unsafe {} }", &["R15"]);
    }

    #[test]
    fn every_rust_file_counts_reachable_or_not() {
        let files = [
            ("src/lib.rs", "pub fn a() {}"),
            ("src/orphan.rs", "fn f() { std::fs::read(\"x\"); }"),
        ];
        assert_eq!(rules_of(&files), ["R21"]);
        let files = [
            ("src/lib.rs", "pub fn a() {}"),
            ("assets/x/evil.rs", "unsafe fn f() {}"),
        ];
        assert_eq!(rules_of(&files), ["R15"]);
    }

    #[test]
    fn unparsable_files_are_refused() {
        refused("fn f( {", &["R14"]);
        refused("fn f() { \"unterminated }", &["R14"]);
        let mut package = Package::default();
        package.texts.insert("src/lib.rs".into(), vec![0xff, 0xfe]);
        let mut report = Report::default();
        check(&mut report, &package);
        assert_eq!(report.rules(), [Rule::Parse]);
    }

    #[test]
    fn negation_and_inequality_are_not_macros() {
        assert!(rules("fn f(a: bool, b: u8) -> bool { if !(a) { return !(a); } while !a {} match !(a) { _ => b != (1) } }").is_empty());
    }
}
