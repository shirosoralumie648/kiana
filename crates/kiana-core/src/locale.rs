//! Node-compatible locale parsing and collation.

mod aliases;
mod collation;
mod output_language;

pub use output_language::{OutputLanguage, output_language_system_rule};

use aliases::{LANGUAGE_ALIASES, REGION_ALIASES};
pub use collation::{
    locale_compare, locale_compare_with, process_locale_is_valid, resolve_process_locale,
};

// ============================================================================
// localeCompare（docs/wiki/reference/ARCHITECTURE.md §6.4 / §8 第 27 条）
// ============================================================================
//
// TS 的 `a.localeCompare(b)` 使用 **运行时默认 locale** 的 collation。Node 26（ICU 78.3）的
// 默认 locale 由 `LC_ALL` → `LC_MESSAGES` → `LANG` 决定（`Intl` 初始化时写进 ICU 默认
// locale），所以要让排序逐位一致，必须同时复刻 **locale 解析** 与 **collation 选择**。
//
// ## locale 解析（对 Node 26.12.1 实测得到的规则）
//
// - 三个键里**第一个存在的**胜出，值即使为空串 / 纯空白也算：`LC_ALL=""` + `LANG=ja_JP`
//   → `und`（不是 `ja-JP`）；三个键都未设置 → ICU 的编译期默认 `en-US`。
// - 值**不 trim**：`"ja_JP.UTF-8 "` → `ja-JP`；`" ja_JP.UTF-8 "` → `und-JP`（前导空格让语言段
//   失效，后面的地区仍会被解析）。
// - POSIX 结构 `language[_territory][.codeset][@modifier]`：`.` 起的 codeset 及其后内容全部
//   丢弃；`@` 取**最后一段**（`en_US@x@y` → 只有 `y`），段内含 `=` 时是 keyword（不产生
//   变体），否则按 `_` 拆成变体。
// - 大小写敏感的关键字：整段恰好是 `C` / `POSIX` 时按 `en-US` 处理并带上 `posix` 标记
//   （`C@euro` → `en-US-x-lvariant-euro-posix`）；`c`/`posix` 不是关键字。
// - 3 字母语言代码按 ISO 639-2 → 639-1 折叠（`jpn` → `ja`），但 Node 的 ICU 数据**不**折叠
//   部分旧代码（`ger`/`fre`/`chi`/`dut`/`cze`/… 不在 [`LANGUAGE_ALIASES`] 里，保持原样）；
//   2 字母旧代码 `in`/`iw`/`ji`/`jw`/`mo` 折叠。
// - 地区：2 字母（大写 + 别名）、3 位数字、或 ISO 3166-1 alpha-3（别名表内的才有效），
//   见 [`REGION_ALIASES`]；其余 3 字母字段被丢弃。
// - 4 字母字段（语言之后）是脚本，首字母大写；5~8 位字母数字或首位是数字的 4 位字段是
//   BCP-47 变体；1~4 位（非上述）是 ICU 的 “localvar”，渲染成 `-x-lvariant-*`；其余丢弃。
//   变体按字典序排序（Node 对 `en_US_efgh_abcd` 与 `en_US_abcd_efgh` 都输出 `abcd-efgh`）。
//
/// locale 变体：[`Variant::Bcp`] 直接渲染成 `-variant`，[`Variant::Local`] 收集进
/// `-x-lvariant-*`，[`Variant::Posix`] 是 `posix` 标记（渲染规则见 [`render_locale`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Variant {
    Bcp(String),
    Local(String),
    Posix,
}

/// IANA “grandfathered” 语言标签 → Node 26.12.1（ICU 78.3）的默认 locale 解析结果。
///
/// 实测：`LC_ALL=<tag> node -p 'Intl.DateTimeFormat().resolvedOptions().locale'`。
/// 匹配时大小写不敏感、`_` 与 `-` 等价、忽略 `.codeset`；`@modifier` 保留并追加到
/// 替换结果（`zh-hakka@euro` → `hak-x-lvariant-euro`）。
///
/// 只列出常规解析会给出错误结果的条目：`en-GB-oed`、`sgn-BE-*`、`cel-gaulish` 由通用
/// 解析规则天然得到 Node 的结果，不需要别名。
const GRANDFATHERED_LOCALE_ALIASES: &[(&str, &str)] = &[
    ("art-lojban", "jbo"),
    ("i-ami", "ami"),
    ("i-bnn", "bnn"),
    ("i-default", "en"),
    ("i-enochian", "und"),
    ("i-hak", "hak"),
    ("i-klingon", "tlh"),
    ("i-lux", "lb"),
    ("i-mingo", "see"),
    ("i-navajo", "nv"),
    ("i-pwn", "pwn"),
    ("i-tao", "tao"),
    ("i-tay", "tay"),
    ("i-tsu", "tsu"),
    ("no-bok", "no"),
    ("no-nyn", "no"),
    ("zh-guoyu", "zh"),
    ("zh-hakka", "hak"),
    ("zh-min", "zh"),
    ("zh-min-nan", "nan"),
    ("zh-xiang", "hsn"),
];

/// `main`（已去掉 codeset）对应的 grandfathered 别名。
fn grandfathered_locale_alias(main: &str) -> Option<&'static str> {
    let normalized = main.to_ascii_lowercase().replace('_', "-");
    GRANDFATHERED_LOCALE_ALIASES
        .iter()
        .find(|(tag, _)| *tag == normalized)
        .map(|(_, target)| *target)
}

/// 名为 `value` 的 locale 值 → BCP-47 标记（Node 26 的 `Intl` 默认 locale）。
///
/// 空值 → `und`（ICU 的 root locale）。合法但 ICU4X 不认识的语言标记（`english`/`posix`
/// 等）原样返回，由 the collator 回退到 en-US。
///
/// 实现覆盖 POSIX 形式（`lang[_territory][.codeset][@modifier]`）与常见 BCP-47 形式
/// （`en-US`、`sr-Latn-RS`、`en-US-u-co-phonebk`、`en-US-x-lvariant-euro`）。`posix`
/// 关键字的渲染细节属于近似，只影响本函数返回的标记字符串。
///
/// ICU 拒绝的畸形变体组合（如 `en_US_abcd_abcd`，Node 直接抛 `RangeError`）不在这里
/// 处理，见 [`locale_is_node_valid`]。
#[doc(hidden)]
pub fn normalize_locale(value: &str) -> String {
    if value.is_empty() {
        return "und".to_string();
    }

    // 阶段 1：拆出 `@modifier`（取最后一个 `@` 之后的整段）；主段的 codeset 从第一个
    // `.` 起全部丢弃。
    let at_index = value.find('@');
    let main_raw = match at_index {
        Some(index) => &value[..index],
        None => value,
    };
    // codeset（`.` 起）及之后的内容全部丢弃。
    let main = main_raw.split('.').next().unwrap_or(main_raw);
    let modifier = value.rsplit_once('@').map(|(_, rest)| rest).unwrap_or("");

    // 阶段 2：`C` / `POSIX` 关键字（大小写敏感，且整段没有分隔符）。
    if main == "C" || main == "POSIX" {
        if at_index.is_none() {
            // 没有 `@` → 普通 `en-US`。
            return "en-US".to_string();
        }
        let mut variants = parse_modifier_variants(modifier);
        if variants.is_empty() {
            // `C@` / `C@x=y`（keyword modifier）→ ICU 的 POSIX 标记。
            return "en-US-u-va-posix".to_string();
        }
        variants.push(Variant::Posix);
        // 单字符 modifier 是“localvar 槽位竞争”的特例：`posix` 排在前面当 BCP 变体
        // （`C@x` → `en-US-posix-x-lvariant-x`）；更长时按普通 localvar 排序
        // （`C@euro` → `en-US-x-lvariant-euro-posix`）。
        let posix_as_bcp = variants
            .iter()
            .any(|variant| matches!(variant, Variant::Local(value) if value.len() == 1));
        return render_locale("en", None, Some("US"), variants, posix_as_bcp);
    }

    // `c`（小写）单独出现时也是 en-US（ICU 对 `C` 的大小写无关别名）；带 modifier 时按
    // 普通语言解析（`c@euro` → `und-x-lvariant-euro`）。
    if main == "c" && at_index.is_none() {
        return "en-US".to_string();
    }

    // 阶段 3：IANA grandfathered 标签。ICU 在常规解析前做别名替换（`zh-min-nan` →
    // `nan`、`i-klingon` → `tlh`），`@modifier` 保留并追加到替换结果。
    let main = grandfathered_locale_alias(main).unwrap_or(main);

    // 阶段 4：按 `_`/`-` 切字段，依次消耗语言、脚本、地区三个槽位；剩下的全部当变体。
    let fields: Vec<&str> = main.split(['_', '-']).collect();
    let mut index = 0;

    // 语言槽位：第一个字段总被消耗；`und` 表示“无有效语言”。单字符字段不是语言，且它
    // 会让后面的字段直接进变体槽位（`a_b` → `und-x-lvariant-b`，`x-y` → `und`）。
    let mut language = "und".to_string();
    if let Some(field) = fields.first()
        && is_valid_language(field)
    {
        language = canonical_language(field);
    }
    if !fields.is_empty() {
        index = 1;
    }
    // 首字段是单字符 `x`（BCP-47 private-use singleton）时整段作废（`x-y` → `und`）。
    let language_is_und = language == "und";

    // 脚本槽位：语言之后恰好 4 个 ASCII 字母。
    let mut script: Option<String> = None;
    if let Some(field) = fields.get(index)
        && is_script(field)
    {
        script = Some(title_case(field));
        index += 1;
    }

    // 地区槽位：只要字段是 2~3 位字母数字就消耗掉，非法时丢弃（`en_abc` → `en`、
    // `en_12` → `en`、`12_34` → `und`）。
    if language_is_und && fields.first() == Some(&"x") {
        return "und".to_string();
    }

    let mut region: Option<String> = None;
    if let Some(field) = fields.get(index)
        && looks_like_region(field)
    {
        region = canonical_region(field);
        index += 1;
    }

    // 阶段 5：主段剩余字段与 `@modifier` 各自解析成变体（两者对单字符字段的规则不同），
    // 合并后统一交给 render_locale。
    let mut variants = parse_variant_fields(&fields[index..]);
    let modifier_variants = parse_modifier_variants(modifier);
    // modifier 是独立的一组：单字符规则也单独套用。
    variants.extend(modifier_variants);
    render_locale(
        &language,
        script.as_deref(),
        region.as_deref(),
        variants,
        false,
    )
}

/// 字段是否落在地区槽位：2~3 位字母数字（含纯数字）。
fn looks_like_region(field: &str) -> bool {
    (field.len() == 2 || field.len() == 3) && field.chars().all(|ch| ch.is_ascii_alphanumeric())
}

/// 主变体段（地区之后的所有字段）。
///
/// ICU 的宽松规则：
/// - 单字符字段是 BCP-47 singleton / 非法变体：`u-co-*` 折叠保留（Node 的 locale 字符串
///   保留 collation 扩展），`x-lvariant-*` 原样保留，其余整段丢弃。
/// - 组内出现单字符字段且不是唯一字段 → 整组作废（`en_US_a_b`/`en_US_abcd_1` → `en-US`）；
///   `en_US_1` 这类唯一字段仍按本地变体保留。
/// - 其它字段按 [`canonical_variant`] 分类，9 位以上丢弃。
fn parse_variant_fields(fields: &[&str]) -> Vec<Variant> {
    if fields.is_empty() {
        return Vec::new();
    }

    // singleton / 扩展形式。
    if let Some(first) = fields.first()
        && first.len() == 1
        && fields.len() > 1
    {
        let rest = &fields[1..];
        return match (*first, rest.first().copied()) {
            ("u", Some("co")) => {
                let mut extension = String::from("u-co");
                for part in &rest[1..] {
                    extension.push('-');
                    extension.push_str(part);
                }
                vec![Variant::Bcp(extension)]
            }
            ("x", Some("lvariant")) => {
                let mut extension = String::new();
                for part in &rest[1..] {
                    if part.is_empty() {
                        continue;
                    }
                    if !extension.is_empty() {
                        extension.push('-');
                    }
                    extension.push_str(part);
                }
                if extension.is_empty() {
                    Vec::new()
                } else {
                    vec![Variant::Local(extension)]
                }
            }
            _ => Vec::new(),
        };
    }

    let mut classified: Vec<Option<Variant>> = fields
        .iter()
        .map(|field| canonical_variant(field))
        .collect();

    // 单字符字段（非 singleton 扩展）只有在它是唯一字段、或前面已有 BCP 变体时才合法；
    // 否则整组作废（`en_US_a_b`、`en_US_12_1`、`en_US_abcd_1` 都是这种）。
    if fields.len() > 1 {
        let mut seen_bcp = false;
        for (index, field) in fields.iter().enumerate() {
            if field.len() == 1 {
                if !seen_bcp {
                    return Vec::new();
                }
                classified[index] = Some(Variant::Local(field.to_ascii_lowercase()));
            }
            if matches!(classified[index], Some(Variant::Bcp(_))) {
                seen_bcp = true;
            }
        }
    }

    classified.into_iter().flatten().collect()
}

/// `@modifier` → 变体（`=` 形式是 keyword，不产生变体；按 `_` 拆段，`.` 之后丢弃）。
fn parse_modifier_variants(modifier: &str) -> Vec<Variant> {
    let modifier = modifier.split('.').next().unwrap_or(modifier);
    if modifier.is_empty() || modifier.contains('=') {
        return Vec::new();
    }
    // 与主变体段不同，modifier 里的单字符字段只要**不在最前面**就保留
    // （`de_DE@euro_x` → `euro-x`），出现在最前面则整段作废（`en_US@i_abcdefgh` → 空）。
    let fields: Vec<&str> = modifier
        .split('_')
        .filter(|field| !field.is_empty())
        .collect();
    match fields.first() {
        Some(first) if first.len() == 1 && fields.len() > 1 => Vec::new(),
        _ => fields
            .iter()
            .filter_map(|field| canonical_variant(field))
            .collect(),
    }
}

/// 一个变体组里参与 ICU 去重检查的变体（小写，`(值, 是否为 BCP 变体)`）。
///
/// 参与检查的是 localvar（1~4 位，单字符除外）与 BCP 变体（5~8 位或首位是数字的
/// 4 位）。ICU 会整体丢弃“不合法”的变体组：组里出现两个及以上单字符字段，或单字符
/// 字段不在末尾（实测 `de_DE@euro_x` 保留，`de_DE@euro_x_y`、`de_DE@x_euro_euro`、
/// `en_US_abcd_x_y` 被丢弃）。被丢弃的组既不参与去重也不报错，因此返回 `None`。
fn valid_variant_uses(fields: &[&str]) -> Option<Vec<(String, bool)>> {
    let single_positions: Vec<usize> = fields
        .iter()
        .enumerate()
        .filter(|(_, field)| field.len() == 1)
        .map(|(index, _)| index)
        .collect();
    if let Some(&last) = single_positions.last()
        && (single_positions.len() > 1 || last + 1 != fields.len())
    {
        return None;
    }
    let mut variants = Vec::new();
    for field in fields {
        match canonical_variant(field) {
            Some(Variant::Local(value)) if field.len() >= 2 => variants.push((value, false)),
            Some(Variant::Bcp(value)) => variants.push((value, true)),
            _ => {}
        }
    }
    Some(variants)
}

/// Node/ICU 是否接受该 locale 作为**默认 locale**（`Intl` 初始化不抛 `RangeError`）。
///
/// 实测（Node 26.12.1）：ICU 在重复的 **localvar** 变体上抛
/// `RangeError: Internal error. Icu error.`（`en_US_abcd_abcd`、`en_US_abcd@abcd`、
/// `de_DE@euro_euro`）。重复的 BCP 变体只有在它**前面**出现过 localvar 时才抛
/// （`en_US_abcd@1901_1901` 抛；`en_US_1901_1901`、`en_US_1901_1901_abcd` 去重后正常）。
/// 主变体段与 `@modifier` 的变体按出现顺序合并后检查（跨组重复同样生效，
/// 如 `en_US_abcd@efgh_abcd`）；被丢弃的变体组不参与。
///
/// 这是对 ICU locale 规范化的近似，完整复刻 ICU 对畸形输入的行为不在范围内。
#[doc(hidden)]
pub fn locale_is_node_valid(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }

    let at_index = value.find('@');
    let main_raw = match at_index {
        Some(index) => &value[..index],
        None => value,
    };
    let main_raw = main_raw.split('.').next().unwrap_or(main_raw);
    let modifier = value.rsplit_once('@').map(|(_, rest)| rest).unwrap_or("");

    // `C` / `POSIX` / `c` 关键字由 ICU 特殊处理，总是合法。
    if main_raw == "C" || main_raw == "POSIX" || (main_raw == "c" && at_index.is_none()) {
        return true;
    }

    let main = grandfathered_locale_alias(main_raw).unwrap_or(main_raw);
    let fields: Vec<&str> = main.split(['_', '-']).collect();
    if fields.first() == Some(&"x") {
        // 首字段是 private-use singleton：整段作废为 `und`。
        return true;
    }

    // 与 `normalize_locale` 相同的槽位消耗：语言、脚本、地区。
    let mut index = usize::from(!fields.is_empty());
    if let Some(field) = fields.get(index)
        && is_script(field)
    {
        index += 1;
    }
    if let Some(field) = fields.get(index)
        && looks_like_region(field)
    {
        index += 1;
    }

    // 只收集参与 ICU 去重检查的变体；被整体丢弃的变体组由 valid_variant_uses 返回 None，
    // 不参与后面的重复判断。
    let mut variants: Vec<(String, bool)> = Vec::new();
    if let Some(mut main_variants) = valid_variant_uses(&fields[index..]) {
        variants.append(&mut main_variants);
    }

    let modifier = modifier.split('.').next().unwrap_or(modifier);
    if !modifier.is_empty() && !modifier.contains('=') {
        let modifier_fields: Vec<&str> = modifier
            .split('_')
            .filter(|field| !field.is_empty())
            .collect();
        if let Some(mut modifier_variants) = valid_variant_uses(&modifier_fields) {
            variants.append(&mut modifier_variants);
        }
    }

    // localvar 重复（大小写不敏感）总是非法。
    let mut local_values: Vec<&str> = variants
        .iter()
        .filter(|(_, is_bcp)| !is_bcp)
        .map(|(value, _)| value.as_str())
        .collect();
    local_values.sort_unstable();
    if local_values.windows(2).any(|pair| pair[0] == pair[1]) {
        return false;
    }

    // BCP 变体重复：先找该值最后一次出现的下标；只有当它确实重复、且更靠前的位置上
    // 出现过 localvar 时才非法（实测规则，见函数文档）。
    let local_positions: Vec<usize> = variants
        .iter()
        .enumerate()
        .filter(|(_, (_, is_bcp))| !is_bcp)
        .map(|(index, _)| index)
        .collect();
    for (position, (value, is_bcp)) in variants.iter().enumerate() {
        if !is_bcp {
            continue;
        }
        let last_occurrence = variants
            .iter()
            .rposition(|(other, other_is_bcp)| *other_is_bcp && other == value)
            .unwrap_or(position);
        if last_occurrence > position
            && local_positions.iter().any(|&local| local < last_occurrence)
        {
            return false;
        }
    }

    true
}

/// 语言段：2~8 个 ASCII 字母（ICU 同时接受 2~3 字母代码与 `english` 这类 4~8 字母
/// legacy 代码；4 字母字段只有在**语言槽位**才是语言，在语言之后是脚本）。
fn is_valid_language(field: &str) -> bool {
    let len = field.len();
    (2..=8).contains(&len) && field.chars().all(|ch| ch.is_ascii_alphabetic())
}

/// 语言段规范形（小写 + [`LANGUAGE_ALIASES`]）。
fn canonical_language(field: &str) -> String {
    let lower = field.to_ascii_lowercase();
    LANGUAGE_ALIASES
        .iter()
        .find(|(from, _)| *from == lower)
        .map(|(_, to)| (*to).to_string())
        .unwrap_or(lower)
}

/// 脚本段：恰好 4 个 ASCII 字母。
fn is_script(field: &str) -> bool {
    field.len() == 4 && field.chars().all(|ch| ch.is_ascii_alphabetic())
}

/// `Abcd` 形式。
fn title_case(field: &str) -> String {
    let lower = field.to_ascii_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// 地区段：2 个字母（大写 + 别名）、3 位数字，或 ISO 3166-1 alpha-3（别名表内的才有效）。
fn canonical_region(field: &str) -> Option<String> {
    let all_alpha = field.chars().all(|ch| ch.is_ascii_alphabetic());
    if field.len() == 2 && all_alpha {
        let upper = field.to_ascii_uppercase();
        return Some(
            REGION_ALIASES
                .iter()
                .find(|(from, _)| *from == upper)
                .map(|(_, to)| (*to).to_string())
                .unwrap_or(upper),
        );
    }
    if field.len() == 3 && field.chars().all(|ch| ch.is_ascii_digit()) {
        return Some(field.to_string());
    }
    if field.len() == 3 && all_alpha {
        let upper = field.to_ascii_uppercase();
        return REGION_ALIASES
            .iter()
            .find(|(from, _)| *from == upper)
            .map(|(_, to)| (*to).to_string());
    }
    None
}

/// 变体分类：5~8 位字母数字或首位是数字的 4 位 → [`Variant::Bcp`]；1~4 位其余 →
/// [`Variant::Local`]（ICU 的 localvar）；`posix` 单独标记；9 位以上 → `None`（丢弃）。
fn canonical_variant(field: &str) -> Option<Variant> {
    if field.is_empty() || !field.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        return None;
    }
    let lower = field.to_ascii_lowercase();
    if lower == "posix" {
        return Some(Variant::Posix);
    }
    let len = field.len();
    if (5..=8).contains(&len)
        || (len == 4 && field.chars().next().is_some_and(|ch| ch.is_ascii_digit()))
    {
        return Some(Variant::Bcp(lower));
    }
    if (1..=4).contains(&len) {
        return Some(Variant::Local(lower));
    }
    None
}

/// 组装 BCP-47 标记：`lang[-Script][-REGION][-variant...][-x-lvariant-...]`。
///
/// `posix` 标记见 [`normalize_locale`] 的说明：`en-US` 的 `posix` 是默认值，直接省略；
/// 其它语言渲染成 `-u-va-posix`；与 BCP 变体并存时作为普通变体（`en-US-1901-posix`）；
/// 与本地变体并存时并入 `-x-lvariant-*`（`en-US-x-lvariant-abcd-posix`）。
fn render_locale(
    language: &str,
    script: Option<&str>,
    region: Option<&str>,
    variants: Vec<Variant>,
    posix_as_bcp: bool,
) -> String {
    let mut bcp_variants: Vec<String> = Vec::new();
    let mut local_variants: Vec<String> = Vec::new();
    let mut has_posix = posix_as_bcp;
    for variant in variants {
        match variant {
            Variant::Bcp(value) => bcp_variants.push(value),
            Variant::Local(value) => local_variants.push(value),
            Variant::Posix => has_posix = true,
        }
    }
    // Node 输出的变体按字典序排列（见模块文档的实测规则），所以两类变体分别排序并去重；
    // `posix_as_bcp` 的 posix 也并入 BCP 变体一起排序。
    bcp_variants.sort();
    bcp_variants.dedup();
    local_variants.sort();
    local_variants.dedup();

    if posix_as_bcp {
        bcp_variants.push("posix".to_string());
        bcp_variants.sort();
        has_posix = false;
    }

    let mut posix_suffix = "";
    if has_posix {
        if bcp_variants.is_empty() && local_variants.is_empty() {
            if language == "en" && region == Some("US") {
                // `en-US` 的默认就是 POSIX，直接省略（`en_US_posix` → `en-US`）。
            } else {
                posix_suffix = "-u-va-posix";
            }
        } else if !bcp_variants.is_empty() {
            bcp_variants.push("posix".to_string());
            bcp_variants.sort();
        } else {
            local_variants.push("posix".to_string());
            local_variants.sort();
        }
    }

    let mut tag = String::from(language);
    if let Some(script) = script {
        tag.push('-');
        tag.push_str(script);
    }
    if let Some(region) = region {
        tag.push('-');
        tag.push_str(region);
    }
    for variant in bcp_variants {
        tag.push('-');
        tag.push_str(&variant);
    }
    if !local_variants.is_empty() {
        tag.push_str("-x-lvariant-");
        tag.push_str(&local_variants.join("-"));
    }
    tag.push_str(posix_suffix);
    tag
}
