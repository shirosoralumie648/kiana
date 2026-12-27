//! 报表技能的可选离线口径复验。
//!
//! 明确写了统计口径的项目技能可以在 frontmatter 声明 `report-basis`。工具返回结构化报表后，
//! 本模块只用本轮已有数据比较 `amount` 与“商品明细合计 - 商品折扣”，不扣运费、不改写技能、
//! 不额外拉取订单。只有证据齐全时才下结论；证据不足只记录原因，不判服务有错。
//!
//! 算式相等只说明这一个字段和明细对得上，不能用一条相等关系为整份报表背书：如果服务端把
//! `amount` 和商品明细合计同时从 100 元改成 120 元，算式仍然相等，这种情况会保留为漏检反例。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// 技能声明的报表金额口径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportBasis {
    /// 要复验的工具注册名；也接受省略 `mcp__<server>__` 前缀的裸工具名。
    pub tool: String,
    /// 排除的金额项；目前只支持 `shipping`。
    pub excludes: ReportBasisExcludes,
    /// 金额单位；目前只支持 `cents`。
    pub unit: ReportBasisUnit,
}

/// 报表金额中明确排除的项目。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReportBasisExcludes {
    /// 不含运费。
    Shipping,
}

/// 报表金额单位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportBasisUnit {
    /// 分。
    Cents,
}

impl ReportBasis {
    /// 从 frontmatter 的 `report-basis` 值解析；非法声明静默忽略，不影响技能加载。
    pub fn from_value(value: &Value) -> Option<Self> {
        let basis: Self = serde_json::from_value(value.clone()).ok()?;
        if basis.tool.trim().is_empty() {
            return None;
        }
        Some(basis)
    }

    /// 该口径是否适用于指定工具。
    pub fn applies_to(&self, tool_name: &str) -> bool {
        let declared = self.tool.trim();
        if declared == tool_name {
            return true;
        }
        if declared.starts_with("mcp__") {
            return false;
        }
        tool_name
            .rsplit_once("__")
            .is_some_and(|(_, bare)| bare == declared)
    }

    /// 复验一次工具结果。
    ///
    /// `structured_content` 既可以是 MCP 转换后的外层 `{content, structuredContent}`，也可以
    /// 直接是报表对象。缺少结构化数据时返回证据不足。
    pub fn check_tool_result(&self, structured_content: Option<&Value>) -> ReportBasisCheck {
        let Some(value) = structured_content else {
            return insufficient("工具结果没有结构化报表数据");
        };
        let report = value
            .as_object()
            .and_then(|object| object.get("structuredContent"))
            .unwrap_or(value);
        self.check_report(report)
    }

    /// 复验一个报表对象。
    pub fn check_report(&self, report: &Value) -> ReportBasisCheck {
        let Some(object) = report.as_object() else {
            return insufficient("报表不是对象");
        };
        let Some(currency) = report_currency(object) else {
            return insufficient("报表缺少币种");
        };
        let Some(amount) = non_negative_int(object.get("amount")) else {
            return insufficient("amount 不是非负整数");
        };
        let Some(items) = object.get("items").and_then(Value::as_array) else {
            return insufficient("缺少商品明细");
        };
        if items.is_empty() {
            return insufficient("缺少商品明细");
        }
        if let Some(reason) = incomplete_reason(object, items.len()) {
            return insufficient(reason);
        }
        let items_total = match sum_items(items, currency) {
            Ok(total) => total,
            Err(reason) => return insufficient(reason),
        };
        if let Some(reason) = adjustments_reason(object) {
            return insufficient(reason);
        }
        let Some(shipping) = object.get("shipping").and_then(Value::as_i64) else {
            return insufficient("缺少运费或运费不是整数");
        };
        if shipping < 0 {
            return insufficient("运费不是非负数");
        }
        if shipping == 0 {
            return insufficient("免邮时无法分辨两种统计口径");
        }
        let Some(discount) = object.get("discount").and_then(Value::as_i64) else {
            return insufficient("缺少商品折扣或折扣不是整数");
        };
        if discount < 0 {
            return insufficient("商品折扣不是非负数");
        }
        if !tax_rule_is_clear(object) {
            return insufficient("含税规则不清");
        }
        // 有符号整数减成负数不算溢出，要单独拦。
        let Some(expected) = items_total
            .checked_sub(discount)
            .filter(|expected| *expected >= 0)
        else {
            return insufficient("商品折扣大于商品明细合计");
        };
        let Some(difference) = amount.checked_sub(expected) else {
            return insufficient("金额差值溢出");
        };
        if difference == 0 {
            return ReportBasisCheck::EquationConsistent;
        }
        let difference_cents = difference.checked_abs().unwrap_or(i64::MAX);
        let difference_yuan = format_yuan(difference_cents);
        let message =
            format!("这一步按不含运费统计，当前返回与明细差 {difference_yuan} 元，请核对口径");
        ReportBasisCheck::PendingReview {
            difference_cents,
            difference_yuan,
            message,
        }
    }
}

/// 一次离线复验的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportBasisCheck {
    /// 算式相等；不代表整份报表口径正确。
    EquationConsistent,
    /// 算式冲突，需要核对口径。
    PendingReview {
        /// 差值的绝对值（分）。
        difference_cents: i64,
        /// 差值（元，去掉多余的小数零）。
        difference_yuan: String,
        /// 追加给模型的提示。
        message: String,
    },
    /// 证据不足，不判服务有错。
    InsufficientEvidence {
        /// 证据不足的原因。
        reason: &'static str,
    },
}

impl ReportBasisCheck {
    /// 稳定状态名，写入工具结果 `details.reportBasisCheck.status`。
    pub fn status(&self) -> &'static str {
        match self {
            Self::EquationConsistent => "equation_consistent",
            Self::PendingReview { .. } => "pending_review",
            Self::InsufficientEvidence { .. } => "insufficient_evidence",
        }
    }

    /// 是否把本次报表的这一项标成待核。
    pub fn pending_review(&self) -> bool {
        matches!(self, Self::PendingReview { .. })
    }

    /// 需要追加给模型的提示；只有冲突时才有。
    pub fn model_message(&self) -> Option<&str> {
        match self {
            Self::PendingReview { message, .. } => Some(message.as_str()),
            _ => None,
        }
    }

    /// 写入工具结果 `details.reportBasisCheck` 的 JSON。
    pub fn details(&self) -> Value {
        match self {
            Self::EquationConsistent => json!({
                "status": self.status(),
                "pendingReview": false,
                "field": "amount",
                "note": "算式相等只说明 amount 与商品明细合计减商品折扣一致，不能用一条相等关系为整份报表背书",
            }),
            Self::PendingReview {
                difference_cents,
                difference_yuan,
                message,
            } => json!({
                "status": self.status(),
                "pendingReview": true,
                "field": "amount",
                "differenceCents": difference_cents,
                "differenceYuan": difference_yuan,
                "message": message,
            }),
            Self::InsufficientEvidence { reason } => json!({
                "status": self.status(),
                "pendingReview": false,
                "field": "amount",
                "reason": reason,
            }),
        }
    }
}

fn insufficient(reason: &'static str) -> ReportBasisCheck {
    ReportBasisCheck::InsufficientEvidence { reason }
}

fn report_currency(object: &Map<String, Value>) -> Option<&str> {
    object
        .get("currency")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|currency| !currency.is_empty())
}

fn non_negative_int(value: Option<&Value>) -> Option<i64> {
    value.and_then(Value::as_i64).filter(|value| *value >= 0)
}

fn incomplete_reason(object: &Map<String, Value>, item_count: usize) -> Option<&'static str> {
    match object.get("hasMore") {
        None => {}
        Some(Value::Bool(true)) => return Some("分页未取完，明细不完整"),
        Some(Value::Bool(false)) => {}
        Some(_) => return Some("分页标记无效"),
    }
    if cursor_is_present(object.get("nextCursor")) || cursor_is_present(object.get("nextPage")) {
        return Some("分页未取完，明细不完整");
    }
    match object.get("complete") {
        None => {}
        Some(Value::Bool(true)) => {}
        Some(Value::Bool(false)) => return Some("明细未标记为完整"),
        Some(_) => return Some("完整性标记无效"),
    }
    if let Some(total) = object.get("total") {
        let Some(total) = total.as_i64().filter(|total| *total >= 0) else {
            return Some("明细总数无效");
        };
        if total as usize != item_count {
            return Some("明细条数与总数不一致，可能分页缺明细");
        }
    }
    None
}

fn cursor_is_present(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(cursor)) => !cursor.trim().is_empty(),
        Some(_) => true,
    }
}

fn sum_items(items: &[Value], currency: &str) -> Result<i64, &'static str> {
    let mut total: i64 = 0;
    for item in items {
        let Some(object) = item.as_object() else {
            return Err("商品明细不是对象");
        };
        if let Some(item_currency) = object.get("currency")
            && !item_currency.is_null()
        {
            let Some(item_currency) = item_currency
                .as_str()
                .map(str::trim)
                .filter(|item_currency| !item_currency.is_empty())
            else {
                return Err("商品明细币种无效");
            };
            if item_currency != currency {
                return Err("商品明细币种与报表不一致");
            }
        }
        let Some(amount) = non_negative_int(object.get("amount")) else {
            return Err("商品明细金额不是非负整数");
        };
        total = total.checked_add(amount).ok_or("商品明细合计溢出")?;
    }
    Ok(total)
}

fn adjustments_reason(object: &Map<String, Value>) -> Option<&'static str> {
    match object.get("adjustments") {
        Some(Value::Null) => None,
        Some(Value::Array(items)) if items.is_empty() => None,
        Some(Value::Number(number)) if number.as_i64() == Some(0) => None,
        Some(_) => Some("存在其他调整或调整项无法确认"),
        None => Some("缺少其他调整声明"),
    }
}

fn tax_rule_is_clear(object: &Map<String, Value>) -> bool {
    let Some(tax) = object.get("tax").and_then(Value::as_str) else {
        return false;
    };
    let tax = tax.trim();
    [
        "included",
        "inclusive",
        "excluded",
        "exclusive",
        "none",
        "not_applicable",
        "not-applicable",
        "n/a",
    ]
    .iter()
    .any(|clear| tax.eq_ignore_ascii_case(clear))
}

fn format_yuan(cents: i64) -> String {
    let cents = cents.max(0);
    let yuan = cents / 100;
    let remainder = cents % 100;
    if remainder == 0 {
        yuan.to_string()
    } else if remainder % 10 == 0 {
        format!("{yuan}.{}", remainder / 10)
    } else {
        format!("{yuan}.{remainder:02}")
    }
}
