// fork(opencode): settle approvals and tool cards when the opencode process ends — see docs/fork/opencode-overlay.md

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, watch};
use tokio::time::timeout;
use tracing::info;

use super::{AcpAgentManager, PermissionRouter};
use crate::agent_runtime::AgentRuntime;
use crate::capability::cli_process::CliAgentProcess;
use crate::protocol::events::tool_call::{
    AcpToolCallEventData, AcpToolCallSessionUpdateKind, AcpToolCallStatus, AcpToolCallUpdateData,
};
use crate::protocol::events::{AcpPermissionEventData, AcpPermissionRequestData, AgentStreamEvent};

/// Output written right before the end can still be on its way through the reader.
const LAST_FRAMES: Duration = Duration::from_millis(200);
/// How long after a failed turn the end of the process may still go unnoticed.
const EXIT_SEEN: Duration = Duration::from_millis(300);
/// How long a failed turn waits for the cards to be settled first.
const SETTLE_WAIT: Duration = Duration::from_secs(2);

/// Turns `true` once everything the ended process left open is settled.
pub(super) struct ExitSettled(watch::Sender<bool>);

impl Default for ExitSettled {
    fn default() -> Self {
        Self(watch::Sender::new(false))
    }
}

impl AcpAgentManager {
    /// An opencode that dies cannot answer for what it left open. Its approval request
    /// would keep the turn (and the conversation) waiting for good, and its running tool
    /// cards would never stop spinning.
    pub fn start_exit_cleanup(&self) {
        if !self.is_opencode() {
            return;
        }
        tokio::spawn(settle_after_exit(
            self.process.clone(),
            self.runtime.clone(),
            self.runtime.subscribe(),
            self.permission_router.clone(),
            self.exit_settled.0.clone(),
        ));
    }

    /// Lets the cards settle before the turn's error frame, which ends the turn's relay.
    /// The connection breaks a moment before the exit is seen, hence the short first wait.
    pub(super) async fn wait_for_exit_cleanup(&self) {
        if self.is_opencode() && timeout(EXIT_SEEN, self.process.wait_for_exit()).await.is_ok() {
            let mut settled = self.exit_settled.0.subscribe();
            let _ = timeout(SETTLE_WAIT, settled.wait_for(|done| *done)).await;
        }
    }

    fn is_opencode(&self) -> bool {
        self.params.metadata.backend.as_deref() == Some("opencode")
    }
}

async fn settle_after_exit(
    process: Arc<CliAgentProcess>,
    runtime: AgentRuntime,
    mut events: broadcast::Receiver<AgentStreamEvent>,
    permissions: Arc<PermissionRouter>,
    settled: watch::Sender<bool>,
) {
    let mut open: HashMap<String, AcpToolCallEventData> = HashMap::new();
    let mut asked: HashMap<String, AcpToolCallEventData> = HashMap::new();
    let last_frames_read = async {
        process.wait_for_exit().await;
        tokio::time::sleep(LAST_FRAMES).await;
    };
    tokio::pin!(last_frames_read);
    loop {
        tokio::select! {
            biased;
            event = events.recv() => match event {
                Ok(AgentStreamEvent::AcpToolCall(call)) => {
                    let id = call.update.tool_call_id.clone();
                    match call.update.status {
                        Some(AcpToolCallStatus::Completed | AcpToolCallStatus::Failed) => open.remove(&id),
                        _ => open.insert(id, call),
                    };
                }
                Ok(AgentStreamEvent::AcpPermission(AcpPermissionEventData::Request(request))) => {
                    asked.insert(request.tool_call.tool_call_id.clone(), card_of(request));
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            () = &mut last_frames_read => break,
        }
    }

    let approvals = permissions.get_confirmations();
    info!(
        conversation_id = %runtime.conversation_id(),
        open_cards = open.len(),
        open_approvals = approvals.len(),
        "opencode process ended; settling what it left open"
    );
    // opencode sends no card for a subagent's call that still waits for approval; without
    // one the request would vanish and nothing would show that the call never ran.
    for approval in approvals {
        if let Some(card) = asked.remove(&approval.call_id) {
            open.entry(approval.call_id).or_insert(card);
        }
    }
    // Cards first: withdrawing the approval is what lets a waiting turn end.
    for (_, mut call) in open {
        call.update.session_update = AcpToolCallSessionUpdateKind::ToolCallUpdate;
        call.update.status = Some(AcpToolCallStatus::Failed);
        runtime.emit(AgentStreamEvent::AcpToolCall(call));
    }
    permissions.cancel_all();
    settled.send_replace(true);
}

fn card_of(request: AcpPermissionRequestData) -> AcpToolCallEventData {
    let call = request.tool_call;
    AcpToolCallEventData {
        session_id: request.session_id,
        update: AcpToolCallUpdateData {
            session_update: AcpToolCallSessionUpdateKind::ToolCallUpdate,
            tool_call_id: call.tool_call_id,
            status: call.status,
            title: call.title,
            kind: call.kind,
            raw_input: call.raw_input,
            raw_output: call.raw_output,
            content: call.content,
            locations: call.locations,
        },
        meta: request.meta,
    }
}

#[cfg(test)]
mod tests {
    use agent_client_protocol::schema::v1::{
        PermissionOption, PermissionOptionKind, RequestPermissionRequest, ToolCallUpdate, ToolCallUpdateFields,
    };
    use aionui_common::CommandSpec;
    use serde_json::json;
    use tokio::sync::{mpsc, oneshot};

    use super::*;
    use crate::protocol::acp::{PermissionDecision, PermissionRequest};

    fn card(id: &str, status: &str) -> AgentStreamEvent {
        AgentStreamEvent::AcpToolCall(
            serde_json::from_value(json!({
                "session_id": "ses_1",
                "update": {
                    "sessionUpdate": "tool_call_update", "tool_call_id": id, "status": status,
                    "title": format!("run {id}"), "kind": "execute", "rawInput": {"command": id},
                },
            }))
            .unwrap(),
        )
    }

    struct Rig {
        process: Arc<CliAgentProcess>,
        runtime: AgentRuntime,
        events: broadcast::Receiver<AgentStreamEvent>,
        permissions: Arc<PermissionRouter>,
        ask: mpsc::Sender<PermissionRequest>,
        settled: watch::Receiver<bool>,
    }

    #[cfg(unix)]
    async fn rig() -> Rig {
        let process = CliAgentProcess::spawn_for_sdk(CommandSpec {
            command: "sleep".into(),
            args: vec!["60".into()],
            env: vec![],
            cwd: None,
        })
        .await
        .unwrap();
        let process = Arc::new(process);
        let runtime = AgentRuntime::new("conv-1", "/tmp", 32);
        let (ask, permission_rx) = mpsc::channel(4);
        let permissions = Arc::new(PermissionRouter::new(permission_rx));
        permissions.start(runtime.clone());
        let (done, settled) = watch::channel(false);
        tokio::spawn(settle_after_exit(
            process.clone(),
            runtime.clone(),
            runtime.subscribe(),
            permissions.clone(),
            done,
        ));
        Rig {
            events: runtime.subscribe(),
            process,
            runtime,
            permissions,
            ask,
            settled,
        }
    }

    impl Rig {
        async fn ask(&self, response_tx: oneshot::Sender<PermissionDecision>) {
            let request = RequestPermissionRequest::new(
                "ses_1",
                ToolCallUpdate::new("a", ToolCallUpdateFields::new().title("run a")),
                vec![PermissionOption::new("once", "Allow", PermissionOptionKind::AllowOnce)],
            );
            let asked = PermissionRequest { request, response_tx };
            self.ask.send(asked).await.unwrap();
            timeout(Duration::from_secs(2), async {
                while self.permissions.get_confirmations().is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
        }

        async fn die(&mut self) {
            self.process.force_kill_tree();
            timeout(Duration::from_secs(5), self.settled.wait_for(|done| *done))
                .await
                .expect("settled after exit")
                .unwrap();
        }

        /// (tool call id, status, title) of every card frame seen so far.
        fn cards(&mut self) -> Vec<(String, String, String)> {
            let mut out = vec![];
            while let Ok(ev) = self.events.try_recv() {
                if let AgentStreamEvent::AcpToolCall(c) = ev {
                    let status = serde_json::to_value(c.update.status).unwrap();
                    out.push((
                        c.update.tool_call_id,
                        status.as_str().unwrap_or_default().to_owned(),
                        c.update.title.unwrap_or_default(),
                    ));
                }
            }
            out
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_dead_process_fails_its_open_cards_only() {
        let mut rig = rig().await;
        for ev in [
            card("a", "in_progress"),
            card("b", "in_progress"),
            card("b", "completed"),
            card("c", "pending"),
        ] {
            rig.runtime.emit(ev);
        }
        rig.die().await;
        let mut settled = rig.cards().split_off(4);
        settled.sort();
        let want = |id: &str| (id.to_owned(), "failed".to_owned(), format!("run {id}"));
        assert_eq!(settled, vec![want("a"), want("c")]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_dead_process_withdraws_its_approval_request() {
        let mut rig = rig().await;
        let (response_tx, response) = oneshot::channel();
        rig.ask(response_tx).await;
        rig.die().await;
        assert!(rig.permissions.get_confirmations().is_empty());
        assert!(matches!(response.await, Ok(PermissionDecision::Cancelled)));
        // opencode sends no card for a subagent's call that still waits for approval, so
        // without this one nothing would show that the call never ran.
        let card = ("a".to_owned(), "failed".to_owned(), "run a".to_owned());
        assert_eq!(rig.cards(), vec![card]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_answered_approval_is_not_reported_as_failed() {
        let mut rig = rig().await;
        let (response_tx, _response) = oneshot::channel();
        rig.ask(response_tx).await;
        rig.permissions.confirm("a", "reject".into(), "conv-1").unwrap();
        rig.die().await;
        assert_eq!(rig.cards(), vec![]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_live_process_is_left_alone() {
        let mut rig = rig().await;
        rig.runtime.emit(card("a", "in_progress"));
        tokio::time::sleep(LAST_FRAMES * 2).await;
        assert_eq!(rig.cards().len(), 1);
        assert!(!*rig.settled.borrow());
        rig.process.force_kill_tree();
    }
}
