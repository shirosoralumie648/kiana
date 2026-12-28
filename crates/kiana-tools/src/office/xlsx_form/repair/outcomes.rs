use serde_json::{Value, json};

use super::super::{
    ActionOutcome, cell_ref,
    plan::{self, Plan, pending_items},
    range_ref, value_display,
    verify::VerifyReport,
    write::CellWrite,
};

use super::Region;

pub(super) fn preview_outcome(
    plan: &Plan,
    region: &Region,
    changes: &[Value],
    confirmed: &[CellWrite],
    refilled: &[Value],
    report: &VerifyReport,
    new_sha: String,
) -> ActionOutcome {
    let mut lines = vec![format!(
        "修复预览（未落盘）：疑似区域 {}!{}，将改 {} 格，重填 {} 格",
        region.sheet,
        range_ref(region.r1, region.c1, region.r2, region.c2),
        changes.len(),
        confirmed.len()
    )];
    for change in changes {
        lines.push(format!(
            "{}!{} {}：{} → {}",
            region.sheet,
            change["cell"].as_str().unwrap_or("?"),
            change["action"].as_str().unwrap_or("?"),
            change["old"].as_str().unwrap_or(""),
            change["new"].as_str().unwrap_or("")
        ));
    }
    for cell in confirmed {
        lines.push(format!(
            "重填 {}!{} ← {}",
            region.sheet,
            cell_ref(cell.row, cell.col),
            value_display(&cell.value)
        ));
    }
    lines.push(if report.ok {
        "预览后 verify 会通过；传 apply=true 才写回 output。".to_string()
    } else {
        "预览后 verify 仍不通过；传 apply=true 也只会得到同样的待处理项。".to_string()
    });
    let details = json!({
        "action": "repair",
        "applied": false,
        "ok": report.ok,
        "suspect_region": region.value(),
        "changes": changes,
        "refilled": refilled,
        "pending": pending_items(plan),
        "verify": report.to_value(),
        "output_sha256": new_sha,
    });
    ActionOutcome {
        text: lines.join("\n"),
        details,
    }
}

pub(super) fn applied_outcome(
    output_raw: &str,
    region: &Region,
    changes: &[Value],
    confirmed: &[CellWrite],
    refilled: &[Value],
    report: &VerifyReport,
    new_sha: String,
    plan: &Plan,
) -> ActionOutcome {
    let mut lines = vec![format!(
        "已修复并写回 {}：改 {} 格、重填 {} 格；verify {}",
        output_raw,
        changes.len(),
        confirmed.len(),
        if report.ok { "通过" } else { "不通过" }
    )];
    for region_entry in &report.suspect_regions {
        lines.push(format!(
            "疑似区域：{}!{}",
            region_entry.sheet, region_entry.range
        ));
    }
    let mut pending = pending_items(plan);
    if !report.ok {
        pending.extend(super::super::verify::failure_pending(report));
        lines.extend(super::super::verify::failure_lines(report));
    }
    let details = json!({
        "action": "repair",
        "applied": true,
        "ok": report.ok,
        "suspect_region": region.value(),
        "changes": changes,
        "refilled": refilled,
        "pending": pending,
        "verify": report.to_value(),
        "output_sha256": new_sha,
    });
    ActionOutcome {
        text: lines.join("\n"),
        details,
    }
}

pub(super) fn refusal(plan: &Plan, reason: &str, message: &str) -> ActionOutcome {
    let details = json!({
        "action": "repair",
        "applied": false,
        "ok": false,
        "reason": reason,
        "message": message,
        "pending": pending_items(plan),
    });
    ActionOutcome {
        text: message.to_string(),
        details,
    }
}

pub(super) fn blocked(
    plan: &Plan,
    region: &Region,
    reason: &str,
    message: &str,
    pending: Vec<Value>,
) -> ActionOutcome {
    let details = json!({
        "action": "repair",
        "applied": false,
        "ok": false,
        "reason": reason,
        "message": message,
        "suspect_region": region.value(),
        "pending": pending,
    });
    ActionOutcome {
        text: message.to_string(),
        details,
    }
}

pub(super) fn merge_spill_outcome(
    plan: &Plan,
    region: &Region,
    spill: Vec<String>,
) -> ActionOutcome {
    let pending: Vec<Value> = spill
        .iter()
        .map(|reference| json!({"merge": reference}))
        .collect();
    blocked(
        plan,
        region,
        "merge_spills_out",
        "按模板还原的合并区域跨出了疑似区域，不写文件",
        pending,
    )
}
