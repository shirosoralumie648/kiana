use std::collections::HashMap;

use kiana_session_core::work_protocol::{
    WireState,
    envelope::Request,
    errors::ErrorCode,
    foreground::BudgetSummary,
    hello::HelloResponse,
    partitions::{DecisionRecord, SubPmSummary, SubPmTree, WorkReadParams},
};

use super::{
    governance::SUBPM_DEFERRED,
    i18n::{Locale, MessageKey as Key, append_line, display_ref},
    request,
};

pub const SUB_PM_FEATURE: &str = "sub_pm.tree";
pub const SUB_PM_PAGE_SIZE: usize = 20;

/// Related records already read by the host. The tree partition itself only carries child Works.
#[derive(Debug, Default)]
pub struct ChildDetails<'a> {
    pub run_id: Option<&'a str>,
    pub decision: Option<&'a DecisionRecord>,
    pub budget_ref: Option<&'a str>,
    pub budget: Option<&'a BudgetSummary>,
    pub receipt_id: Option<&'a str>,
}

pub struct SubPmTreeView<'a> {
    tree: Option<&'a SubPmTree>,
    enabled: bool,
    expanded: bool,
    page: usize,
    drawer_child: Option<usize>,
    details: HashMap<&'a str, ChildDetails<'a>>,
}

impl<'a> SubPmTreeView<'a> {
    pub fn supported(hello: &HelloResponse) -> bool {
        hello
            .features
            .iter()
            .any(|feature| feature == SUB_PM_FEATURE)
    }

    pub fn new(enabled: bool, tree: Option<&'a SubPmTree>) -> Self {
        Self {
            tree: tree.filter(|_| enabled),
            enabled,
            expanded: false,
            page: 0,
            drawer_child: None,
            details: HashMap::new(),
        }
    }

    pub fn set_child_details(&mut self, work_uid: &'a str, details: ChildDetails<'a>) {
        if self
            .tree
            .is_some_and(|tree| tree.children.iter().any(|child| child.work_uid == work_uid))
        {
            self.details.insert(work_uid, details);
        }
    }

    pub fn read(&self, id: &str, params: &WorkReadParams) -> Result<Request, ErrorCode> {
        if !self.enabled {
            return Err(ErrorCode::FeatureDeferred);
        }
        request(id, SUB_PM_FEATURE, params)
    }

    pub fn toggle(&mut self) {
        if self.tree.is_some() {
            self.expanded = !self.expanded;
            self.drawer_child = None;
        }
    }

    pub fn set_page(&mut self, page: usize) {
        self.page = page.min(self.page_count().saturating_sub(1));
        self.drawer_child = None;
    }

    fn page_count(&self) -> usize {
        self.tree
            .map_or(0, |tree| tree.children.len().div_ceil(SUB_PM_PAGE_SIZE))
    }

    pub fn visible_children(&self) -> &[SubPmSummary] {
        let Some(tree) = self.tree.filter(|_| self.expanded) else {
            return &[];
        };
        let start = self.page * SUB_PM_PAGE_SIZE;
        &tree.children[start..(start + SUB_PM_PAGE_SIZE).min(tree.children.len())]
    }

    pub fn open_drawer(&mut self, row: usize) -> Option<&'a SubPmSummary> {
        self.drawer_child = self.visible_children().get(row).map(|_| row);
        self.drawer()
    }

    pub fn drawer(&self) -> Option<&'a SubPmSummary> {
        let index = self.page * SUB_PM_PAGE_SIZE + self.drawer_child?;
        self.tree?.children.get(index)
    }

    pub fn render(&self, locale: Locale) -> String {
        let Some(tree) = self.tree else {
            return if self.enabled {
                locale.text(Key::Unknown)
            } else {
                SUBPM_DEFERRED.render(locale)
            };
        };
        let mut output = String::new();
        append_line(
            &mut output,
            &locale.format(Key::SubPm, &[&display_ref(&tree.work_uid)]),
        );
        if self.expanded {
            append_line(&mut output, &locale.text(Key::SubPmDepth));
            if self.page_count() > 1 {
                append_line(
                    &mut output,
                    &locale.format(
                        Key::SubPmPage,
                        &[&(self.page + 1).to_string(), &self.page_count().to_string()],
                    ),
                );
            }
            for child in self.visible_children() {
                self.render_child(&mut output, locale, child);
            }
        }
        output
    }

    fn render_child(&self, output: &mut String, locale: Locale, child: &SubPmSummary) {
        let unknown = locale.text(Key::Unknown);
        let unsupported = locale.text(Key::Unsupported);
        let lifecycle = match &child.lifecycle {
            WireState::Known(state) => state.as_str(),
            WireState::UnsupportedState(_) => &unsupported,
        };
        let details = self.details.get(child.work_uid.as_str());
        let run = details
            .and_then(|d| d.run_id)
            .map(display_ref)
            .filter(|s| !s.is_empty());
        let receipt = details
            .and_then(|d| d.receipt_id)
            .or(child.output_ref.as_deref())
            .map(display_ref)
            .filter(|s| !s.is_empty());
        let budget = details
            .and_then(|d| d.budget_ref)
            .map(display_ref)
            .filter(|s| !s.is_empty());
        append_line(
            output,
            &locale.format(Key::SubPmWork, &[&display_ref(&child.work_uid), lifecycle]),
        );
        append_line(
            output,
            &locale.format(Key::SubPmRun, &[run.as_deref().unwrap_or(&unknown)]),
        );
        append_line(
            output,
            &locale.format(Key::SubPmReceipt, &[receipt.as_deref().unwrap_or(&unknown)]),
        );
        append_line(
            output,
            &locale.format(Key::SubPmBudget, &[budget.as_deref().unwrap_or(&unknown)]),
        );
        if let Some(budget) = details.and_then(|details| details.budget) {
            let limit = budget
                .limit_micro_usd
                .map_or_else(|| unknown.clone(), |value| value.to_string());
            append_line(
                output,
                &locale.format(
                    Key::BudgetKnown,
                    &["μUSD", &budget.used_micro_usd.to_string(), &limit],
                ),
            );
        }
        let decision = details.and_then(|d| d.decision);
        let decision_id = decision
            .map(|d| display_ref(&d.decision_id))
            .filter(|s| !s.is_empty());
        let reason = decision
            .map(|d| display_ref(&d.reason_code))
            .filter(|s| !s.is_empty());
        append_line(
            output,
            &locale.format(
                Key::SubPmDecision,
                &[
                    decision_id.as_deref().unwrap_or(&unknown),
                    reason.as_deref().unwrap_or(&unknown),
                ],
            ),
        );
    }
}
