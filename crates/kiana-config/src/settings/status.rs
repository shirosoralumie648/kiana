//! 已知未接入的设置。写入提醒和只读诊断共用此清单，不更改 schema 或配置值。

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InactiveSetting {
    pub path: &'static str,
    pub replacement: Option<&'static str>,
}

const fn inactive(path: &'static str) -> InactiveSetting {
    InactiveSetting {
        path,
        replacement: None,
    }
}

pub const INACTIVE_SETTINGS: &[InactiveSetting] = &[
    inactive("accessibility.linearMode"),
    inactive("branchSummary.skipPrompt"),
    inactive("collapseChangelog"),
    inactive("diff.contextLines"),
    inactive("diff.showLineNumbers"),
    inactive("diff.syntaxHighlight"),
    inactive("diff.wordLevel"),
    inactive("doubleEscapeAction"),
    inactive("editorPaddingX"),
    inactive("enableSkillCommands"),
    inactive("fullscreenCopyOnSelect"),
    inactive("fullscreenExitOutput"),
    inactive("fullscreenScrollbar"),
    inactive("fullscreenWheelScrollLines"),
    InactiveSetting {
        path: "hideThinkingBlock",
        replacement: Some("ui.thinking"),
    },
    inactive("lastChangelogVersion"),
    inactive("markdown.codeBlockIndent"),
    inactive("markdown.mermaid"),
    InactiveSetting {
        path: "notifications.enabled",
        replacement: Some("ui.notify"),
    },
    InactiveSetting {
        path: "notifications.osc9",
        replacement: Some("ui.notify"),
    },
    inactive("outputPad"),
    inactive("quietStartup"),
    inactive("sessionShareDestination"),
    inactive("statusLine.command"),
    inactive("statusLine.includeOps"),
    inactive("statusLine.items"),
    inactive("statusLine.refreshIntervalMs"),
    inactive("statusLine.timeoutMs"),
    inactive("statusLine.type"),
    inactive("terminal.imageWidthCells"),
    inactive("terminal.showImages"),
    inactive("terminal.showTerminalProgress"),
    inactive("terminalTitle.template"),
    inactive("treeFilterMode"),
    inactive("warnings.anthropicExtraUsage"),
    inactive("web.fetch.maxContentBytes"),
    inactive("web.fetch.maxMarkdownChars"),
    inactive("web.fetch.preapprovedHosts"),
    inactive("web.fetch.proxy"),
    inactive("web.fetch.rateLimit.maxRequests"),
    inactive("web.fetch.rateLimit.windowMs"),
];

/// 仅匹配本次写入的叶子。空前缀用于检查整层配置。
/// 按清单查找，既不遍历用户提供的任意键，也不把带点的字面键当成嵌套对象。
pub fn inactive_settings<'a>(
    prefix: &'a str,
    value: &'a Value,
) -> impl Iterator<Item = &'static InactiveSetting> + 'a {
    INACTIVE_SETTINGS.iter().filter(move |setting| {
        if setting.path == prefix {
            return true;
        }
        let path = if prefix.is_empty() {
            setting.path
        } else if let Some(rest) = setting
            .path
            .strip_prefix(prefix)
            .and_then(|s| s.strip_prefix('.'))
        {
            rest
        } else {
            return false;
        };
        path.split('.')
            .try_fold(value, |v, key| v.get(key))
            .is_some()
    })
}
