//! Validates session-scoped commands before handing them to the live session.

use kiana_session_core::work_protocol::commands::{
    SessionCompact, SessionHandoff, SessionInterrupt, SessionPrompt,
};

use super::{
    AcceptanceSink, ApprovalSink, Clock, ErrorCode, ForegroundSource, Mutation, ProtocolResult,
    Request, RequestContext, V3Dispatcher, Value, WorkCommandSink, params, wire_error,
};

impl<D, C> V3Dispatcher<D, C>
where
    D: ForegroundSource + WorkCommandSink + ApprovalSink + AcceptanceSink,
    C: Clock,
{
    pub(super) async fn session_command(
        &self,
        request: &Request,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        match request.method.as_str() {
            "session.prompt" => {
                let prompt: SessionPrompt = params(request)?;
                if prompt
                    .session_id
                    .as_ref()
                    .is_some_and(|session| session != &self.domain.session_id())
                {
                    return Err(wire_error(ErrorCode::NotFound));
                }
                self.check_focus(
                    context.client_id,
                    prompt.expected_focus_epoch,
                    None,
                    context.now_ms,
                )?;
            }
            "session.compact" => {
                let compact: SessionCompact = params(request)?;
                self.check_session_focus(
                    compact.session_id.as_deref(),
                    compact.expected_focus_epoch,
                    None,
                    context,
                )?;
            }
            "session.handoff" => {
                let handoff: SessionHandoff = params(request)?;
                self.check_session_focus(
                    handoff.session_id.as_deref(),
                    handoff.expected_focus_epoch,
                    handoff.work_uid.as_deref(),
                    context,
                )?;
            }
            "session.interrupt" => {
                let interrupt: SessionInterrupt = params(request)?;
                if interrupt.session_id != self.domain.session_id() {
                    return Err(wire_error(ErrorCode::NotFound));
                }
            }
            _ => {}
        }
        self.domain
            .session_command_with_events(request, context, &self.fanout)
            .await
    }

    fn check_session_focus(
        &self,
        session_id: Option<&str>,
        epoch: u64,
        work_uid: Option<&str>,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<()> {
        if session_id.is_some_and(|session| session != self.domain.session_id()) {
            return Err(wire_error(ErrorCode::NotFound));
        }
        self.check_focus(context.client_id, epoch, work_uid, context.now_ms)
            .or_else(|error| {
                if epoch == 0
                    && error
                        .data
                        .as_deref()
                        .and_then(|data| data.pointer("/current/work_uid"))
                        .is_some_and(Value::is_null)
                {
                    // Zero selects the session context when there is no current Work lease.
                    Ok(())
                } else {
                    Err(error)
                }
            })
    }
}
