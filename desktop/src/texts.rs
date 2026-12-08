//! 桌面程序的文字。每种语言一个 Fluent 文件（`desktop/locales/<BCP 47 标记>.ftl`），构建时编进程序（`build.rs`），
//! 加一种语言只要放一个文件。
//!
//! 以简体中文为准。代码里用 [`t!`] 取一句话：键不在 `zh-CN.ftl` 里、给的变量和那一条用的不一样，编译不过。别的语言
//! 少了、多了键，用了简体中文那条没有的变量，测试不过（见下面的测试）。万一运行时某种语言缺了一条，用英文的。
//!
//! 说哪种语言由人在语言菜单里选（[`Choice`]，记在 `desktop.json` 里，见 [`crate::settings`]），默认跟随系统：拿
//! [`i3t_lang::detected_tag`] 给的标记挑一种有的语言，都不像时用英文。
//!
//! Core 回的说明已经是握手时要的那种语言（[`crate::core`] 告诉它），原样显示，不在这里。Core 只会中英两种，选了别的
//! 语言时它回英文。

use std::sync::LazyLock;

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource, FluentValue};
use unic_langid::LanguageIdentifier;

/// 一种语言的文件，`build.rs` 列出来的。
pub struct File {
    /// BCP 47 标记，也就是文件名。
    pub code: &'static str,
    pub source: &'static str,
    /// 每条消息和它用到的变量，都排好序。
    pub messages: &'static [(&'static str, &'static [&'static str])],
}

include!(concat!(env!("OUT_DIR"), "/locales.rs"));

/// 某种语言缺了一条时用它的。
const FALLBACK: &str = "en";

/// 按现在的语言取一句话：`t!("page-retry")`、`t!("page-retry-in", seconds = left)`。键和变量在编译时对照 `zh-CN.ftl`。
/// 变量的值是 [`FluentValue`] 收得下的：字符串、数。
macro_rules! t {
    ($id:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        const _: () = assert!(
            $crate::texts::known($id, &[$(stringify!($name)),*]),
            concat!("zh-CN.ftl 里没有 ", $id, "，或者它用的变量和这里给的不一样")
        );
        $crate::texts::format($id, &[$((stringify!($name), ::fluent_bundle::FluentValue::from($value))),*])
    }};
}
pub(crate) use t;

/// 简体中文里有这条消息，用到的变量正好是 `variables`（不论顺序）。[`t!`] 在编译时调它。
pub const fn known(id: &str, variables: &[&str]) -> bool {
    let messages = FILES[REFERENCE].messages;
    let mut index = 0;
    while index < messages.len() {
        let (name, wanted) = messages[index];
        if same(name, id) {
            return covers(wanted, variables) && covers(variables, wanted);
        }
        index += 1;
    }
    false
}

/// `inner` 里的每一个都在 `outer` 里。
const fn covers(outer: &[&str], inner: &[&str]) -> bool {
    let mut i = 0;
    while i < inner.len() {
        let mut j = 0;
        while j < outer.len() && !same(outer[j], inner[i]) {
            j += 1;
        }
        if j == outer.len() {
            return false;
        }
        i += 1;
    }
    true
}

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut index = 0;
    while index < a.len() {
        if a[index] != b[index] {
            return false;
        }
        index += 1;
    }
    true
}

/// 人在语言菜单里选的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// 跟随系统。
    System,
    /// 一种有的语言，写的是它的标记。
    Language(&'static str),
}

impl Choice {
    /// 设置文件里记的标记对应的选择：没记、记的语言这一版没有，都是跟随系统。
    pub fn of(code: Option<&str>) -> Self {
        code.and_then(|code| CATALOG.find(code)).map_or(Self::System, |index| Self::Language(CATALOG.languages[index].code))
    }

    /// 要记进设置文件的标记；跟随系统时没有。
    pub const fn code(self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::Language(code) => Some(code),
        }
    }
}

/// 换成 `choice` 说的语言，返回现在说的语言的标记。
pub fn choose(choice: Choice) -> &'static str {
    let index = match choice {
        Choice::System => *SYSTEM,
        Choice::Language(code) => CATALOG.find(code).unwrap_or(*SYSTEM),
    };
    current::set(index);
    CATALOG.languages[index].code
}

/// 现在说的语言的标记（`zh-CN`、`en`、`ja`……）：握手时告诉 Core，提权时经 `I3T_LANG` 传给 `i3t`。
pub fn code() -> &'static str {
    CATALOG.languages[current::get()].code
}

/// 语言菜单里的每种语言：标记，和它用自己的文字写的名字（文件里的 `language-name`）。
pub fn languages() -> Vec<(&'static str, String)> {
    (0..CATALOG.languages.len()).map(|index| (CATALOG.languages[index].code, CATALOG.format(index, "language-name", None))).collect()
}

/// [`t!`] 用的：按现在的语言写一句话。
pub fn format(id: &str, variables: &[(&str, FluentValue<'_>)]) -> String {
    if variables.is_empty() {
        return CATALOG.format(current::get(), id, None);
    }
    let mut args = FluentArgs::with_capacity(variables.len());
    for (name, value) in variables {
        args.set(*name, value.clone());
    }
    CATALOG.format(current::get(), id, Some(&args))
}

/// 现在说的语言：[`Catalog::languages`] 里的位置。还没选过时跟随系统。
#[cfg(not(test))]
mod current {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CURRENT: AtomicUsize = AtomicUsize::new(usize::MAX);

    pub fn get() -> usize {
        match CURRENT.load(Ordering::Relaxed) {
            usize::MAX => *super::SYSTEM,
            index => index,
        }
    }

    pub fn set(index: usize) {
        CURRENT.store(index, Ordering::Relaxed);
    }
}

/// 测试里每个线程各记各的：测试在同一个进程的几个线程上同时跑，一个测试换了语言，同时在跑的、比对文字的测试不能看到。
#[cfg(test)]
mod current {
    use std::cell::Cell;

    thread_local! {
        static CURRENT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub fn get() -> usize {
        CURRENT.get().unwrap_or(*super::SYSTEM)
    }

    pub fn set(index: usize) {
        CURRENT.set(Some(index));
    }
}

/// 跟随系统时说的语言。问一次就记住：macOS 上要执行一次 `defaults`。
static SYSTEM: LazyLock<usize> =
    LazyLock::new(|| i3t_lang::detected_tag().and_then(|tag| CATALOG.matching(&tag)).or(CATALOG.fallback).unwrap_or(0));

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| Catalog::new(FILES));

/// 编进程序的全部语言。
struct Catalog {
    languages: Vec<Language>,
    /// 英文在 [`Catalog::languages`] 里的位置。
    fallback: Option<usize>,
}

struct Language {
    code: &'static str,
    bundle: FluentBundle<FluentResource>,
}

impl Catalog {
    fn new(files: &[File]) -> Self {
        let languages: Vec<Language> = files
            .iter()
            .map(|file| {
                let id: LanguageIdentifier = file.code.parse().unwrap_or_default();
                let mut bundle = FluentBundle::new_concurrent(vec![id]);
                // 不要 Fluent 默认在变量两边加的双向隔离符（U+2068、U+2069）：界面上的字体画不出来时是方框。
                bundle.set_use_isolating(false);
                // 写错的条目跳过，别的照用；同一个键写了两遍时用第一个。这两种 `build.rs` 都不让编过去。
                let resource = FluentResource::try_new(file.source.to_owned()).unwrap_or_else(|(resource, _)| resource);
                let _ = bundle.add_resource(resource);
                Language { code: file.code, bundle }
            })
            .collect();
        let fallback = languages.iter().position(|language| language.code == FALLBACK);
        Self { languages, fallback }
    }

    fn find(&self, code: &str) -> Option<usize> {
        self.languages.iter().position(|language| language.code == code)
    }

    /// 系统的语言标记（`ja_JP.UTF-8`、`zh-Hans`、`en-US`、`C`……）像哪一种有的语言：先找完全一样的，再只比主语言
    /// （`zh-TW` 也用简体中文，`en-GB` 用英文），和 WebUI 挑语言的规矩一样。
    fn matching(&self, tag: &str) -> Option<usize> {
        let tag = tag.split(['.', '@']).next().unwrap_or_default().trim().replace('_', "-");
        let primary = |code: &str| code.split('-').next().unwrap_or_default().to_ascii_lowercase();
        self.languages
            .iter()
            .position(|language| language.code.eq_ignore_ascii_case(&tag))
            .or_else(|| self.languages.iter().position(|language| primary(language.code) == primary(&tag)))
    }

    /// 用第 `index` 种语言写 `id` 这一条；它没有时用英文的，英文也没有时就是键本身。
    fn format(&self, index: usize, id: &str, args: Option<&FluentArgs<'_>>) -> String {
        let found = |index: usize| {
            let language = self.languages.get(index)?;
            Some((language, language.bundle.get_message(id)?.value()?))
        };
        let Some((language, pattern)) = found(index).or_else(|| found(self.fallback?)) else { return id.to_owned() };
        let mut errors = Vec::new();
        language.bundle.format_pattern(pattern, args, &mut errors).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn reference() -> &'static File {
        &FILES[REFERENCE]
    }

    #[test]
    fn every_file_loads_without_errors() {
        assert!(FILES.len() >= 3, "至少有简体中文、英文、日文");
        for file in FILES {
            let resource = match FluentResource::try_new(file.source.to_owned()) {
                Ok(resource) => resource,
                Err((_, errors)) => panic!("{}.ftl 写错了：{errors:?}", file.code),
            };
            let mut bundle = FluentBundle::new_concurrent(vec![file.code.parse().expect("文件名是语言标记")]);
            if let Err(errors) = bundle.add_resource(resource) {
                panic!("{}.ftl 有重复的键：{errors:?}", file.code);
            }
        }
    }

    #[test]
    fn every_language_has_exactly_the_messages_of_zh_cn() {
        let ids = |file: &File| file.messages.iter().map(|(id, _)| *id).collect::<BTreeSet<_>>();
        let wanted = ids(reference());
        for file in FILES {
            let have = ids(file);
            let missing: Vec<_> = wanted.difference(&have).collect();
            let extra: Vec<_> = have.difference(&wanted).collect();
            assert!(missing.is_empty() && extra.is_empty(), "{}.ftl 少了 {missing:?}，多了 {extra:?}", file.code);
        }
    }

    #[test]
    fn translations_use_no_variable_zh_cn_does_not_have() {
        for file in FILES {
            for (id, variables) in file.messages {
                let Some((_, wanted)) = reference().messages.iter().find(|(name, _)| name == id) else { continue };
                let extra: Vec<_> = variables.iter().filter(|name| !wanted.contains(name)).collect();
                assert!(extra.is_empty(), "{}.ftl 的 {id} 用了简体中文那条没有的变量 {extra:?}", file.code);
            }
        }
    }

    #[test]
    fn every_language_names_itself_differently() {
        let names: Vec<String> = languages().into_iter().map(|(_, name)| name).collect();
        assert!(names.iter().all(|name| !name.is_empty() && name != "language-name"), "{names:?}");
        assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), names.len(), "{names:?}");
    }

    #[test]
    fn the_chosen_language_is_what_t_writes_and_the_core_is_told() {
        assert_eq!(choose(Choice::Language("ja")), "ja");
        assert_eq!(code(), "ja");
        assert_eq!(t!("page-retry"), "再試行");
        assert_eq!(t!("page-retry-in", seconds = 5), "5 秒後に自動で再試行します。");
        choose(Choice::Language("zh-CN"));
        assert_eq!(t!("page-retry-in", seconds = 5), "5 秒后自动重试。");
        choose(Choice::Language("en"));
        assert_eq!(
            t!("error-impostor", who = "root", endpoint = "/run/i3t.sock"),
            "The other end of /run/i3t.sock is not the ice3tier service (it belongs to root); nothing was sent.",
            "变量按名字给，不论顺序"
        );
    }

    #[test]
    fn no_bidi_isolation_marks_around_variables() {
        choose(Choice::Language("zh-CN"));
        let said = t!("device-copied", address = "10.66.0.1");
        assert_eq!(said, "已复制 10.66.0.1");
        assert!(!said.contains(['\u{2068}', '\u{2069}']));
    }

    #[test]
    fn a_saved_language_that_is_gone_means_following_the_system() {
        assert_eq!(Choice::of(Some("ja")), Choice::Language("ja"));
        assert_eq!(Choice::of(Some("tlh")), Choice::System);
        assert_eq!(Choice::of(None), Choice::System);
        assert_eq!(Choice::System.code(), None);
    }

    #[test]
    fn the_system_s_tag_picks_the_closest_language() {
        let picked = |tag: &str| CATALOG.matching(tag).map(|index| CATALOG.languages[index].code);
        assert_eq!(picked("ja_JP.UTF-8"), Some("ja"));
        assert_eq!(picked("ja-JP"), Some("ja"));
        assert_eq!(picked("zh_CN.GB18030"), Some("zh-CN"));
        assert_eq!(picked("zh-Hans"), Some("zh-CN"));
        assert_eq!(picked("zh_TW"), Some("zh-CN"), "只有简体中文，繁体的系统也用它");
        assert_eq!(picked("en_GB"), Some("en"));
        assert_eq!(picked("EN"), Some("en"));
        assert_eq!(picked("de_DE@euro"), None, "没有的语言由调用的地方退回英文");
        assert_eq!(picked("C"), None);
        assert_eq!(picked(""), None);
    }

    #[test]
    fn a_message_missing_in_one_language_falls_back_to_english() {
        let catalog = Catalog::new(&[
            File { code: "en", source: "a = A\nb = B { $n }\n", messages: &[] },
            File { code: "ja", source: "a = あ\n", messages: &[] },
        ]);
        let mut args = FluentArgs::new();
        args.set("n", 3);
        assert_eq!(catalog.format(1, "a", None), "あ");
        assert_eq!(catalog.format(1, "b", Some(&args)), "B 3");
        assert_eq!(catalog.format(1, "c", None), "c", "英文也没有时是键");
    }
}
