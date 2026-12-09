//! 从各配置来源注册钩子，并处理来源信任检查。
//! 按事件与匹配条件筛选，再按来源优先级稳定排序。

use crate::hooks::config::{HookConfigDiagnostic, HookConfigLoad};
use crate::hooks::event::{HookEvent, HookSource};
use crate::hooks::input::HookInput;

use super::{HookRegistry, RegisteredHook};

impl HookRegistry {
    /// 空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 加入一个来源的配置。
    ///
    /// `trusted` 只对 [`HookSource::requires_trust`] 的来源生效：未受信的
    /// project/local 配置整体丢弃，返回一条诊断。配置自身的解析诊断也会一并返回。
    pub fn add_source(
        &mut self,
        source: HookSource,
        load: HookConfigLoad,
        trusted: bool,
    ) -> Vec<HookConfigDiagnostic> {
        let mut diagnostics = load.diagnostics;
        if source.requires_trust() && !trusted {
            diagnostics.push(
                HookConfigDiagnostic::new(
                    None,
                    format!(
                        "{source} hooks were skipped because the project is not trusted. \
                         Run /trust in interactive mode to save a decision, or start `kiana --approve` to trust it for this run."
                    ),
                )
                .with_code("hook_config_untrusted_source"),
            );
            return diagnostics;
        }

        for event in HookEvent::ALL {
            for group in load.config.event_groups(event) {
                for handler in &group.hooks {
                    self.hooks.push(RegisteredHook {
                        source,
                        event,
                        matcher: group.matcher.clone(),
                        handler: handler.clone(),
                    });
                }
            }
        }
        diagnostics
    }

    /// 已注册 hook 数。
    pub fn len(&self) -> usize {
        self.hooks.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }

    pub(super) fn matching_hooks(&self, input: &HookInput) -> Vec<(usize, &RegisteredHook)> {
        let subject = input.matcher_subject();
        let mut matching: Vec<(usize, &RegisteredHook)> = self
            .hooks
            .iter()
            .enumerate()
            .filter(|(_, hook)| hook.event == input.hook_event_name)
            .filter(|(_, hook)| {
                hook.matcher
                    .as_ref()
                    .map(|matcher| matcher.matches(subject))
                    .unwrap_or(true)
            })
            .collect();
        // 稳定排序：同来源保持声明顺序。
        matching.sort_by_key(|(_, hook)| hook.source.priority());
        matching
    }
}
