use super::*;

// The original footer layout is available to callers constructing the component from parts.
pub(super) fn render_legacy_rows(
    width: usize,
    status: FooterStatus<'_>,
    mut stats_parts: Vec<String>,
    context_full: &str,
    context_color: Option<ThemeColor>,
) -> Vec<String> {
    let mut pwd = status.path.to_string();
    if let Some(branch) = status.branch {
        pwd = format!("{pwd} ({branch})");
    }
    if let Some(session_name) = status.session_name {
        pwd = format!("{pwd} • {session_name}");
    }
    stats_parts.push(
        context_color.map_or_else(|| context_full.to_string(), |color| fg(color, context_full)),
    );
    if kiana_config::defaults::are_experimental_features_enabled() {
        stats_parts.push(format!(
            "{} {}",
            fg(ThemeColor::Dim, "•"),
            bold(&fg(ThemeColor::Warning, "xp"))
        ));
    }

    // 左栏先按完整内容测量；超过整行宽度时先截断自己，避免把右栏挤没。
    let mut stats_left = stats_parts.join(" ");
    let mut stats_left_width = visible_width(&stats_left);
    if stats_left_width > width {
        stats_left = truncate_to_width(&stats_left, width, "...", false);
        stats_left_width = visible_width(&stats_left);
    }

    // 阶段 4：第二行右半部分。模型名缺失或为空时显示 `no-model`。
    const MIN_PADDING: usize = 2;
    let mut right_side_without_provider = status.model_name.to_string();
    if let Some(effort) = status.effort {
        right_side_without_provider.push_str(&format!(" • {effort}"));
    }
    if let Some(route) = status.route {
        right_side_without_provider.push_str(&format!(" → {route}"));
    }
    if !status.permission.is_empty() {
        right_side_without_provider.push_str(&format!(" • {}", status.permission));
    }

    // 有多个可用 provider 时才加 `(provider)` 前缀；若因此放不下，退回无前缀版本。
    let mut right_side = right_side_without_provider.clone();
    if let Some(provider) = status.provider {
        right_side = format!("({provider}) {right_side_without_provider}");
        if stats_left_width + MIN_PADDING + visible_width(&right_side) > width {
            right_side = right_side_without_provider;
        }
    }

    // 整行能容纳时用空格把右栏推到行尾；否则右栏截断，且优先让左栏完整可读。
    let right_side_width = visible_width(&right_side);
    let total_needed = stats_left_width + MIN_PADDING + right_side_width;
    // `statsLine.slice(statsLeft.length)`：statsLine 总是以 statsLeft 原样开头，
    // 因此 remainder 就是 padding + rightSide（或空串）。
    let remainder = if total_needed <= width {
        let padding = " ".repeat(width - stats_left_width - right_side_width);
        format!("{padding}{right_side}")
    } else {
        let available_for_right = width.saturating_sub(stats_left_width + MIN_PADDING);
        if available_for_right > 0 {
            let truncated_right = truncate_to_width(&right_side, available_for_right, "", false);
            let truncated_right_width = visible_width(&truncated_right);
            let padding = " ".repeat(
                width
                    .saturating_sub(stats_left_width)
                    .saturating_sub(truncated_right_width),
            );
            format!("{padding}{truncated_right}")
        } else {
            String::new()
        }
    };

    // statsLeft 与 remainder 分别套 dim（上下文百分比段的 reset 会清掉外层 dim）。
    let dim_stats_left = fg(ThemeColor::Dim, &stats_left);
    let dim_remainder = fg(ThemeColor::Dim, &remainder);
    let pwd_line = truncate_to_width(
        &fg(ThemeColor::Dim, &pwd),
        width,
        &fg(ThemeColor::Dim, "..."),
        false,
    );
    vec![pwd_line, format!("{dim_stats_left}{dim_remainder}")]
}
