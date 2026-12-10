use crate::receipt::{ReceiptContext, ReceiptSigner, WorkReceiptScope};

use super::super::result::ToolReceipt;
use super::super::work::WorkRequest;
use super::SubagentRuntime;

impl SubagentRuntime {
    pub(crate) fn bind_work_receipts(&mut self, work_uid: &str, request: &WorkRequest) {
        if let Some((_, context)) = &mut self.receipt_signer {
            context.bind_work(work_uid, request.work_id.0, &request.run_id.0);
        }
    }

    pub(in crate::subagent) fn work_receipt_scope(
        &self,
        receipts: &[ToolReceipt],
    ) -> Option<WorkReceiptScope> {
        let (_, context) = self.receipt_signing()?;
        context.work_uid.as_ref()?;
        Some(WorkReceiptScope {
            first_seq: receipts.first()?.seq,
            last_seq: receipts.last()?.seq,
            context: context.clone(),
        })
    }

    pub(super) fn receipt_signing(&self) -> Option<(&ReceiptSigner, &ReceiptContext)> {
        self.receipt_signer
            .as_ref()
            .map(|(signer, context)| (signer, context))
    }
}
