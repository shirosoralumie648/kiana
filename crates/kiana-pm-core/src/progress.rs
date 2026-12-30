use crate::{State, Ticket};

pub(super) fn reply(tickets: &[Ticket], english: bool) -> String {
    let running = tickets
        .iter()
        .filter(|ticket| ticket.state == State::Running)
        .count();
    let queued = tickets
        .iter()
        .filter(|ticket| ticket.state == State::Queued)
        .count();
    let attention = tickets
        .iter()
        .filter(|ticket| ticket.attention.is_some() || !ticket.approvals.is_empty())
        .count();
    let no_eligible = tickets
        .iter()
        .filter(|ticket| {
            ticket.state == State::Queued
                && ticket.device.is_none()
                && ticket.attention.as_deref() == Some("no_eligible_device")
        })
        .count();
    let unavailable = tickets
        .iter()
        .filter(|ticket| {
            ticket.state == State::Queued
                && ticket.device.is_none()
                && ticket.attention.as_deref() == Some("device_unavailable")
        })
        .count();
    let mut message = if english {
        format!(
            "Running: {running}; not started (queued or awaiting device acceptance): {queued}; need your attention: {attention} (some may also be counted above)."
        )
    } else {
        format!(
            "正在执行 {running} 张；尚未开始（排队或等待接单）{queued} 张；需要你处理 {attention} 张（可能已计入上面的状态数）。"
        )
    };
    if no_eligible > 0 {
        message.push_str(&if english {
            format!(
                " Of those, {no_eligible} have no eligible online device. Check the device and its permissions, then choose one."
            )
        } else {
            format!("其中 {no_eligible} 张没有符合要求的在线设备，请检查执行者和权限后选择设备。")
        });
    }
    if unavailable > 0 {
        message.push_str(&if english {
            format!(
                " For {unavailable} queued task(s), the originally selected device is unavailable. Choose another available device."
            )
        } else {
            format!("另有 {unavailable} 张工单的原指定设备不可用，请从可选设备中重新选择。")
        });
    }
    message
}
