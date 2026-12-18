//! ICU collation and process locale caching.

use std::cmp::Ordering;
use std::sync::OnceLock;

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::{Collator, CollatorPreferences};
use icu_locale::Locale;

use super::{locale_is_node_valid, normalize_locale};

// ## collation 选择
//
// ICU4X 2.4.0 在**默认选项**下与 Node 的 ICU 78.3 逐位一致（en-US / und / zh-CN / zh-TW /
// ja-JP / th-TH / de-DE / sr-Latn-RS 等 150 个 locale 的全部样例对比）。三个坑：
//
// 1. **不要**显式设 `alternate_handling: NonIgnorable`：ICU4X 的默认（`None`，跟随 locale
//    数据）才与 Node 一致。Thai 的默认是 shifted，显式 NonIgnorable 会让 `!` < `"`，而 Node
//    在 `th-TH` 下把两者视为相等（552/1260 标点对顺序不同）。spec §6.4 建议的
//    `NonIgnorable` 与运行时行为不符，以运行时为准。
// 2. **不要**用 `LocaleCanonicalizer` 规范化：Node 从环境拿到 `chi-CN` 时，collation 查表
//    仍是 root 数据（拉丁 < CJK），只有显式 `new Intl.Collator("chi-CN")` 才会先规范化成
//    `zh-CN`；ICU4X 的 `Collator` 对 `chi-CN` 同样落在 root 数据上，规范化反而会引入差异。
// 3. `sh`：Node 的 locale 字符串保留 `sh-RS`，但 collation 数据按 `sr-Latn` 取；ICU4X 没有
//    `sh` 的数据，所以查 collator 前映射成 `sr-Latn`。
//
// 无法建立 collator（例如 `english`/`posix` 这类非 BCP-47 语言）时回退 en-US collator
// （Node 对这些输入拿到的是 root 数据，root 与 en-US 在所有实测样本上一致）。

/// 查 collator 前对 locale 做的最后一层映射（Node 在 collation 查表时的等价类）。
fn collation_locale(locale: &str) -> &str {
    // Node 的默认 locale 字符串保留 `sh-*`，但 collation 数据按 `sr-Latn` 取。
    if locale == "sh" || locale.starts_with("sh-") {
        "sr-Latn"
    } else {
        locale
    }
}

/// Node（ICU 78.3）的 collation 数据是**语言优先**回退：带 script 的标签只有在该
/// language-script 组合有专用数据时才使用 script，否则退回语言级数据
/// （`ja-Latn` → `ja`、`zh-Latn` → `zh`）。ICU4X 的 collator 数据标记用
/// `LocaleFallbackPriority::Script`（`ja-Latn` → `und-Latn` → `und`），会把这些标签
/// 落到 root。对 Node 26.12.1 全量探测（34 种语言 × 33 种 script）后，语言级与
/// 脚本级排序不同的组合只有：`bs-Cyrl`、`kk-Arab`、`sr-Latn`、`zh-Hant`
/// （`zh-Hans` 与 `zh` 相同）。其余 script 在查表前丢弃。
fn collation_keeps_script(language: &str, script: &str) -> bool {
    matches!(
        (language, script),
        ("bs", "Cyrl") | ("kk", "Arab") | ("sr", "Latn") | ("zh", "Hant")
    )
}

fn collator_for_locale(locale: &str) -> Option<icu_collator::CollatorBorrowed<'static>> {
    let mut parsed: Locale = match collation_locale(locale).parse() {
        Ok(locale) => locale,
        // ICU4X 不认识的语言标记（`english`/`posix` 等）：Node 用 root 数据，root 与 en-US
        // 在所有实测样本上一致。
        Err(_) => "en-US".parse().expect("en-US parses"),
    };
    if let Some(script) = parsed.id.script
        && !collation_keeps_script(parsed.id.language.as_str(), script.as_str())
    {
        parsed.id.script = None;
    }
    let preferences = CollatorPreferences::from(&parsed);
    let mut options = CollatorOptions::default();
    // 第三级比较让大小写与重音参与排序（测试 locale_compare_matches_icu_expectations
    // 锁定了 `"a" < "A"`、`"a" < "á"`）。
    options.strength = Some(Strength::Tertiary);
    // `alternate_handling` 保持 `None`（= 跟随 locale 数据），见文件头注释。
    Collator::try_new(preferences, options).ok()
}

/// 进程默认 locale 的原始值：`LC_ALL` → `LC_MESSAGES` → `LANG` 中第一个存在的变量
/// （值即使为空也胜出）。
fn process_locale_env_value() -> Option<String> {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Some(value) = std::env::var_os(key) {
            return Some(value.to_string_lossy().into_owned());
        }
    }
    None
}

/// 进程默认 locale（BCP-47 标记），按 `normalize_locale` 的规则解析。
///
/// 取 `LC_ALL` → `LC_MESSAGES` → `LANG` 中**第一个存在的**变量（值即使为空也胜出）；
/// 三个都不存在时用 `en-US`（ICU 的编译期默认）。
pub fn resolve_process_locale() -> String {
    match process_locale_env_value() {
        Some(value) => normalize_locale(&value),
        None => "en-US".to_string(),
    }
}

/// 进程默认 locale 是否被 Node/ICU 接受。
///
/// `false` 时 `String.prototype.localeCompare` 抛 `RangeError`，TS 的
/// `getFileSuggestions` / `getFuzzyFileSuggestions` 因外层 `try/catch` 返回空列表。
/// 三个环境变量都不存在时视为有效（Node 用编译期默认 locale）；结果用 `OnceLock`
/// 在进程内缓存，第一次调用之后修改环境变量不会改变返回值。
pub fn process_locale_is_valid() -> bool {
    static VALID: OnceLock<bool> = OnceLock::new();
    *VALID
        .get_or_init(|| process_locale_env_value().is_none_or(|value| locale_is_node_valid(&value)))
}

/// 进程默认 locale 的 collator（首次调用时建立）。
fn process_collator() -> Option<&'static icu_collator::CollatorBorrowed<'static>> {
    static COLLATOR: OnceLock<Option<icu_collator::CollatorBorrowed<'static>>> = OnceLock::new();
    COLLATOR
        .get_or_init(|| collator_for_locale(&resolve_process_locale()))
        .as_ref()
}

/// `a.localeCompare(b)`：运行时默认 locale 的 ICU collation。
///
/// 无法建立 collator 时回退字节序（docs/wiki/reference/ARCHITECTURE.md §8 第 27 条的约定）。
pub fn locale_compare(a: &str, b: &str) -> Ordering {
    match process_collator() {
        Some(collator) => collator.compare(a, b),
        None => a.cmp(b),
    }
}

/// 指定 locale 的 `localeCompare`（与进程环境无关的确定性断言使用）。
///
/// `locale` 先按 `normalize_locale` 的规则解析（`en_US.UTF-8` → `en-US`，空串 →
/// `und`），因此可以直接传 POSIX 形式。无法建立 collator 时与 [`locale_compare`]
/// 一样回退到字节序。
pub fn locale_compare_with(locale: &str, a: &str, b: &str) -> Ordering {
    match collator_for_locale(&normalize_locale(locale)) {
        Some(collator) => collator.compare(a, b),
        None => a.cmp(b),
    }
}
