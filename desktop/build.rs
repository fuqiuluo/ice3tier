//! 把 `locales/` 下每种语言的 Fluent 文件（`<BCP 47 标记>.ftl`）编进程序，写进 `$OUT_DIR/locales.rs`，由 `src/texts.rs`
//! 收进来。每个文件另记下每条消息用到哪些变量：简体中文那份给 `t!` 在编译时对照，各语言的给测试和简体中文对照。
//!
//! 文件写错了（解析不了、同一个键写了两遍）构建就失败，说清是哪个文件第几行。加一种语言只要放一个文件，不用改代码。

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use fluent_syntax::ast::{CallArguments, Entry, Expression, InlineExpression, Pattern, PatternElement};

/// 以它为准的语言。
const REFERENCE: &str = "zh-CN";

fn main() {
    println!("cargo::rerun-if-changed=locales");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("读不了 {}：{error}", dir.display()))
        .map(|entry| entry.map(|entry| entry.path()).unwrap_or_else(|error| panic!("读不了 {}：{error}", dir.display())))
        .filter(|path| path.extension().is_some_and(|extension| extension == "ftl"))
        .collect();
    files.sort();

    let mut out = String::from("/// `locales/` 下的每种语言，按文件名排。\npub(crate) const FILES: &[File] = &[\n");
    let mut reference = None;
    for (index, path) in files.iter().enumerate() {
        let code = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_else(|| panic!("{} 的名字不是 UTF-8", path.display()));
        let source = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("读不了 {}：{error}", path.display()));
        let messages = messages(path, &source);
        if code == REFERENCE {
            reference = Some(index);
            for (id, variables) in &messages {
                if let Some(bad) = variables.iter().find(|name| !is_rust_identifier(name)) {
                    panic!("{}：{id} 的变量 ${bad} 要写成 Rust 的标识符（小写字母、数字、下划线），代码里才传得进去", path.display());
                }
            }
        }
        let absolute = path.to_str().unwrap_or_else(|| panic!("{} 的路径不是 UTF-8", path.display()));
        writeln!(out, "    File {{ code: {code:?}, source: include_str!({absolute:?}), messages: &[").expect("写进字符串");
        for (id, variables) in &messages {
            writeln!(out, "        ({id:?}, &{variables:?}),").expect("写进字符串");
        }
        out.push_str("    ] },\n");
    }
    out.push_str("];\n");
    let reference = reference.unwrap_or_else(|| panic!("{} 里没有 {REFERENCE}.ftl", dir.display()));
    writeln!(out, "/// [`FILES`] 里简体中文的那一个。\npub(crate) const REFERENCE: usize = {reference};").expect("写进字符串");

    let target = Path::new(&std::env::var_os("OUT_DIR").expect("cargo 设了 OUT_DIR")).join("locales.rs");
    std::fs::write(&target, out).unwrap_or_else(|error| panic!("写不了 {}：{error}", target.display()));
}

/// 一个文件里的每条消息和它用到的变量（排好序），按键排。
fn messages(path: &Path, source: &str) -> Vec<(String, Vec<String>)> {
    let resource = fluent_syntax::parser::parse(source).unwrap_or_else(|(_, errors)| {
        let first = &errors[0];
        panic!("{} 第 {} 行写错了：{:?}（一共 {} 处）", path.display(), line(source, first.pos.start), first.kind, errors.len())
    });
    let mut messages: Vec<(String, Vec<String>)> = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in &resource.body {
        let Entry::Message(message) = entry else { continue };
        let id = message.id.name;
        assert!(seen.insert(id), "{}：{id} 写了两遍", path.display());
        let mut variables = BTreeSet::new();
        if let Some(value) = &message.value {
            pattern(value, &mut variables);
        }
        for attribute in &message.attributes {
            pattern(&attribute.value, &mut variables);
        }
        messages.push((id.to_owned(), variables.into_iter().map(str::to_owned).collect()));
    }
    messages.sort();
    messages
}

fn pattern<'s>(pattern: &Pattern<&'s str>, variables: &mut BTreeSet<&'s str>) {
    for element in &pattern.elements {
        if let PatternElement::Placeable { expression } = element {
            self::expression(expression, variables);
        }
    }
}

fn expression<'s>(expression: &Expression<&'s str>, variables: &mut BTreeSet<&'s str>) {
    match expression {
        Expression::Select { selector, variants } => {
            inline(selector, variables);
            for variant in variants {
                pattern(&variant.value, variables);
            }
        }
        Expression::Inline(expression) => inline(expression, variables),
    }
}

fn inline<'s>(expression: &InlineExpression<&'s str>, variables: &mut BTreeSet<&'s str>) {
    match expression {
        InlineExpression::VariableReference { id } => {
            variables.insert(id.name);
        }
        InlineExpression::FunctionReference { arguments, .. } => call(arguments, variables),
        // 带参数的 term：参数里的变量是这条消息的。term 自己里面的变量是 term 的参数，不算。
        InlineExpression::TermReference { arguments: Some(arguments), .. } => call(arguments, variables),
        InlineExpression::Placeable { expression } => self::expression(expression, variables),
        InlineExpression::StringLiteral { .. }
        | InlineExpression::NumberLiteral { .. }
        // 引用的另一条消息里的变量没有算进来：这里的文件不引用别的消息。
        | InlineExpression::MessageReference { .. }
        | InlineExpression::TermReference { arguments: None, .. } => {}
    }
}

fn call<'s>(arguments: &CallArguments<&'s str>, variables: &mut BTreeSet<&'s str>) {
    for argument in arguments.positional.iter().chain(arguments.named.iter().map(|named| &named.value)) {
        inline(argument, variables);
    }
}

fn is_rust_identifier(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// 第几个字节在第几行（从 1 数）。
fn line(source: &str, offset: usize) -> usize {
    source.get(..offset).unwrap_or(source).matches('\n').count() + 1
}
