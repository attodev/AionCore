// fork(opencode): deliver what opencode sends after a turn has ended — see docs/fork/opencode-overlay.md

use std::sync::Arc;
use std::time::Duration;

use aionui_ai_agent::protocol::events::tool_call::{
    AcpToolCallEventData, AcpToolCallSessionUpdateKind, AcpToolCallStatus,
};
use aionui_ai_agent::protocol::events::{AgentStreamEvent, FinishEventData};
use aionui_api_types::WebSocketMessage;
use aionui_common::{ErrorChain, normalize_keys_to_snake_case};
use serde_json::json;
use tokio::sync::broadcast;
use tokio::time::Instant;
use tracing::{info, warn};

use super::{BackgroundStreamWatcher, ORPHAN_TURN_IDLE_MS, frame_kind};
use crate::service::ConversationService;
use crate::stream_persistence::StreamPersistenceAdapter;
use crate::stream_relay::StreamRelay;

/// opencode marks the end of a report in no way (captured `opencode acp` 2.6.7: text
/// chunks, then silence), so a report that ends in text is over after this much quiet.
/// Closing too early only starts a second message bubble; closing late only delays the
/// "finished" state.
const REPORT_QUIET: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5_000 });

/// After a tool call or a thought more output is due, however slow the tool or the model.
const REPORT_STALLED: Duration = Duration::from_millis(ORPHAN_TURN_IDLE_MS);

impl BackgroundStreamWatcher {
    /// An opencode subagent may outlive the turn that started it. Its tool calls then
    /// arrive between turns, and when it is done the parent reports the result in an
    /// unprompted round. No per-turn relay exists for either.
    pub(super) async fn deliver_report_between_turns(
        &self,
        ev: &AgentStreamEvent,
        rx: &mut broadcast::Receiver<AgentStreamEvent>,
    ) {
        if !self.reports_between_turns || self.user_turn_is_active() {
            return;
        }
        match ev {
            AgentStreamEvent::Text(_) | AgentStreamEvent::Thinking(_) => self.run_report(ev.clone(), rx).await,
            // A late update settles a card of the turn that just ended; only a new call
            // of the parent itself opens a report.
            AgentStreamEvent::AcpToolCall(call)
                if call.is_from_child_session()
                    || matches!(call.update.session_update, AcpToolCallSessionUpdateKind::ToolCallUpdate) =>
            {
                self.settle_tool_call(ev, call).await;
            }
            AgentStreamEvent::AcpToolCall(_) => self.run_report(ev.clone(), rx).await,
            _ => {}
        }
    }

    fn user_turn_is_active(&self) -> bool {
        self.runtime_state.active_turn_id_for(&self.conversation_id).is_some()
    }

    async fn settle_tool_call(&self, ev: &AgentStreamEvent, call: &AcpToolCallEventData) {
        let mut event = match serde_json::to_value(ev) {
            Ok(v) => v,
            Err(e) => {
                warn!(error = %ErrorChain(&e), "background stream: tool call frame serialize failed");
                return;
            }
        };
        normalize_keys_to_snake_case(&mut event);
        self.broadcaster.broadcast(WebSocketMessage::new(
            "message.stream",
            json!({
                "conversation_id": self.conversation_id,
                "user_id": self.user_id,
                "msg_id": call.update.tool_call_id,
                "turn_id": "",
                "type": event["type"],
                "data": event["data"],
                "hidden": false,
            }),
        ));
        // A call that failed on its own (opencode died) takes its approval request with it.
        if matches!(call.update.status, Some(AcpToolCallStatus::Failed)) {
            self.broadcaster.broadcast(WebSocketMessage::new(
                "confirmation.remove",
                json!({
                    "user_id": self.user_id,
                    "conversation_id": self.conversation_id,
                    "id": call.update.tool_call_id,
                }),
            ));
        }
        StreamPersistenceAdapter::new(
            self.user_id.clone(),
            self.conversation_id.clone(),
            // Tool rows key by tool_call_id.
            String::new(),
            self.repo.clone(),
            Some(self.persistence.clone()),
        )
        .persist_acp_tool_call(call)
        .await;
    }

    /// Runs the report through a regular relay, so it is shown and stored like any reply.
    /// The turn is not claimed: the user may send a message at any time.
    async fn run_report(&self, first: AgentStreamEvent, rx: &mut broadcast::Receiver<AgentStreamEvent>) {
        let turn_id = ConversationService::mint_turn_id();
        info!(
            conversation_id = %self.conversation_id,
            turn_id = %turn_id,
            first_frame = frame_kind(&first),
            "background stream: opencode report started"
        );
        let relay = StreamRelay::new(
            self.conversation_id.clone(),
            ConversationService::mint_msg_id(),
            turn_id.clone(),
            self.user_id.clone(),
            self.repo.clone(),
            self.broadcaster.clone(),
        )
        .with_runtime_state(Arc::clone(&self.runtime_state))
        .with_persistence(self.persistence.clone());
        let (feed, feed_rx) = broadcast::channel::<AgentStreamEvent>(256);
        let mut relay_task = tokio::spawn(relay.consume(feed_rx));

        let mut deadline = Instant::now() + allowed_quiet(&first).unwrap_or(REPORT_QUIET);
        let _ = feed.send(first);
        let (ended_by, joined) = loop {
            let next = tokio::select! {
                joined = &mut relay_task => break ("relay", joined),
                next = tokio::time::timeout_at(deadline, rx.recv()) => next,
            };
            // The user's own relay sees this frame too. Closing the feed ends the report
            // without a `finish` frame, which the UI would take for the end of that turn.
            if self.user_turn_is_active() {
                drop(feed);
                break ("user_turn", relay_task.await);
            }
            match next {
                Ok(Ok(ev @ AgentStreamEvent::AcpPermission(_))) => self.forward_permission_between_turns(&ev),
                Ok(Ok(ev)) => {
                    if let Some(quiet) = allowed_quiet(&ev) {
                        deadline = Instant::now() + quiet;
                    }
                    let _ = feed.send(ev);
                }
                Ok(Err(broadcast::error::RecvError::Lagged(n))) => {
                    warn!(lagged = n, "background stream: opencode report feed lagged");
                }
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    let _ = feed.send(AgentStreamEvent::Finish(FinishEventData::default()));
                    break ("agent_gone", relay_task.await);
                }
                Err(_) => {
                    let _ = feed.send(AgentStreamEvent::Finish(FinishEventData::default()));
                    break ("quiet", relay_task.await);
                }
            }
        };
        match joined {
            Ok(outcome) => info!(
                conversation_id = %self.conversation_id,
                turn_id = %turn_id,
                ended_by,
                terminal = ?outcome.terminal,
                "background stream: opencode report finished"
            ),
            Err(e) => warn!(
                conversation_id = %self.conversation_id,
                turn_id = %turn_id,
                error = %ErrorChain(&e),
                "background stream: opencode report relay failed"
            ),
        }
    }
}

/// How long the report may stay quiet after `ev`; `None` when `ev` is not the parent's
/// own output (another subagent may still be busy) and must not keep the report open.
fn allowed_quiet(ev: &AgentStreamEvent) -> Option<Duration> {
    match ev {
        AgentStreamEvent::Text(_) => Some(REPORT_QUIET),
        AgentStreamEvent::Thinking(_) => Some(REPORT_STALLED),
        AgentStreamEvent::AcpToolCall(call) if !call.is_from_child_session() => Some(REPORT_STALLED),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use aionui_api_types::WebSocketMessage;
    use aionui_common::now_ms;
    use aionui_db::models::{ConversationRow, MessageRow};
    use aionui_db::{
        IConversationRepository, IUserRepository, SqliteConversationRepository, SqliteUserRepository,
        init_database_memory,
    };
    use aionui_realtime::BroadcastEventBus;
    use serde_json::{Value, json};

    use super::*;
    use crate::background_stream::PENDING_STARTED_TTL;
    use crate::runtime_persistence::RuntimePersistenceCoordinator;
    use crate::runtime_state::ConversationRuntimeStateService;

    struct Rig {
        user_id: String,
        repo: Arc<SqliteConversationRepository>,
        events: broadcast::Receiver<WebSocketMessage<Value>>,
        runtime_state: Arc<ConversationRuntimeStateService>,
        tx: broadcast::Sender<AgentStreamEvent>,
    }

    impl Rig {
        fn send(&self, ty: &str, data: Value) {
            let ev = serde_json::from_value(json!({ "type": ty, "data": data })).unwrap();
            self.tx.send(ev).unwrap();
        }

        fn text(&self, content: &str) {
            self.send("content", json!({ "content": content }));
        }

        fn tool(&self, kind: &str, id: &str, status: &str, child: bool) {
            let mut data = json!({
                "session_id": "ses_parent",
                "update": { "sessionUpdate": kind, "tool_call_id": id, "status": status, "title": "shell" }
            });
            if child {
                data["_meta"] = json!({ "opencode/child-session": { "id": "ses_child", "parentID": "ses_parent" } });
            }
            self.send("acp_tool_call", data);
        }

        async fn rows(&self, ty: &str) -> Vec<MessageRow> {
            let params = aionui_db::MessagePageParams {
                limit: 100,
                direction: aionui_db::MessagePageDirection::InitialLatest,
            };
            let page = self.repo.list_messages_page(&self.user_id, "conv-1", &params).await;
            page.unwrap().items.into_iter().filter(|m| m.r#type == ty).collect()
        }

        /// Collects frames until `turn.completed` or until nothing arrives for `quiet`.
        async fn frames(&mut self, quiet: Duration) -> Vec<WebSocketMessage<Value>> {
            let mut frames = Vec::new();
            while let Ok(Ok(frame)) = tokio::time::timeout(quiet, self.events.recv()).await {
                let done = frame.name == "turn.completed";
                frames.push(frame);
                if done {
                    break;
                }
            }
            frames
        }
    }

    fn of_type<'a>(frames: &'a [WebSocketMessage<Value>], ty: &str) -> Vec<&'a WebSocketMessage<Value>> {
        frames.iter().filter(|f| f.data["type"] == ty).collect()
    }

    const LONG: Duration = Duration::from_secs(3);
    const SHORT: Duration = Duration::from_millis(150);

    async fn rig_for(reports_between_turns: bool) -> Rig {
        let db = init_database_memory().await.unwrap();
        let users = SqliteUserRepository::new(db.pool().clone());
        let user = users.create_user("report-tester", "hash").await.unwrap();
        let repo = Arc::new(SqliteConversationRepository::new(db.pool().clone()));
        let now = now_ms();
        repo.create(&ConversationRow {
            id: "conv-1".into(),
            user_id: user.id.clone(),
            name: "report".into(),
            r#type: "acp".into(),
            extra: "{}".into(),
            model: None,
            status: Some("finished".into()),
            source: Some("aionui".into()),
            channel_chat_id: None,
            pinned: false,
            pinned_at: None,
            created_at: now,
            updated_at: now,
            project_id: None,
            folder_id: None,
            name_source: None,
        })
        .await
        .unwrap();
        let bus = Arc::new(BroadcastEventBus::new(256));
        let runtime_state = Arc::new(ConversationRuntimeStateService::default());
        let (tx, rx) = broadcast::channel(256);
        let watcher = BackgroundStreamWatcher {
            conversation_id: "conv-1".into(),
            user_id: user.id.clone(),
            repo: repo.clone(),
            broadcaster: bus.clone(),
            persistence: RuntimePersistenceCoordinator::new(Arc::clone(&runtime_state)),
            runtime_state: Arc::clone(&runtime_state),
            title_only: true,
            reports_between_turns,
            pending_started_ttl: PENDING_STARTED_TTL,
        };
        let events = bus.subscribe();
        tokio::spawn(watcher.run(rx));
        Rig {
            user_id: user.id,
            repo,
            events,
            runtime_state,
            tx,
        }
    }

    #[tokio::test]
    async fn report_after_the_turn_becomes_one_finished_reply() {
        let mut rig = rig_for(true).await;
        rig.text("The subagent ");
        rig.text("is done.");
        let frames = rig.frames(LONG).await;

        assert_eq!(of_type(&frames, "content").len(), 2);
        assert_eq!(of_type(&frames, "finish").len(), 1, "the UI needs the end of the reply");
        assert_eq!(frames.last().unwrap().name, "turn.completed");
        let rows = rig.rows("text").await;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].content.contains("The subagent is done."));
        assert_eq!(rows[0].status.as_deref(), Some("finish"));
    }

    #[tokio::test]
    async fn report_stays_open_while_its_own_tool_runs() {
        let mut rig = rig_for(true).await;
        rig.text("Checking. ");
        rig.tool("tool_call", "c1", "in_progress", false);
        let frames = rig.frames(REPORT_QUIET * 3).await;
        assert!(
            of_type(&frames, "finish").is_empty(),
            "a running tool is not the end of the report"
        );
        rig.tool("tool_call_update", "c1", "completed", false);
        rig.text("All good.");
        let frames = rig.frames(LONG).await;
        assert_eq!(of_type(&frames, "finish").len(), 1);
        assert_eq!(rig.rows("text").await.len(), 2);
        assert_eq!(rig.rows("acp_tool_call").await[0].status.as_deref(), Some("finish"));
    }

    #[tokio::test]
    async fn subagent_tool_call_settles_its_card_without_opening_a_reply() {
        let mut rig = rig_for(true).await;
        rig.tool("tool_call", "ses_child:c1", "pending", true);
        rig.tool("tool_call_update", "ses_child:c1", "completed", true);
        let frames = rig.frames(REPORT_QUIET * 3).await;
        assert_eq!(of_type(&frames, "acp_tool_call").len(), 2);
        assert!(frames.iter().all(|f| f.name != "turn.completed"));
        let rows = rig.rows("acp_tool_call").await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status.as_deref(), Some("finish"));
    }

    #[tokio::test]
    async fn failed_call_after_the_turn_no_longer_waits_for_approval() {
        let mut rig = rig_for(true).await;
        rig.tool("tool_call", "ses_child:c1", "pending", true);
        rig.tool("tool_call_update", "ses_child:c1", "failed", true);
        let frames = rig.frames(REPORT_QUIET * 3).await;
        let removed: Vec<_> = frames.iter().filter(|f| f.name == "confirmation.remove").collect();
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].data["id"], "ses_child:c1");
        assert_eq!(rig.rows("acp_tool_call").await[0].status.as_deref(), Some("error"));
    }

    #[tokio::test]
    async fn busy_sibling_subagent_does_not_keep_the_report_open() {
        let mut rig = rig_for(true).await;
        rig.text("First one is done.");
        let tx = rig.tx.clone();
        let ev: AgentStreamEvent = serde_json::from_value(json!({
            "type": "acp_tool_call",
            "data": {
                "session_id": "ses_parent",
                "update": { "sessionUpdate": "tool_call_update", "tool_call_id": "ses_b:c1", "status": "in_progress" },
                "_meta": { "opencode/child-session": { "id": "ses_b" } }
            }
        }))
        .unwrap();
        let noise = tokio::spawn(async move {
            loop {
                let _ = tx.send(ev.clone());
                tokio::time::sleep(REPORT_QUIET / 4).await;
            }
        });
        let frames = tokio::time::timeout(LONG, rig.frames(LONG))
            .await
            .expect("report must close");
        noise.abort();
        assert_eq!(of_type(&frames, "finish").len(), 1);
    }

    #[tokio::test]
    async fn permission_during_a_report_is_delivered_once_under_its_own_msg_id() {
        let mut rig = rig_for(true).await;
        rig.text("Report.");
        rig.send(
            "acp_permission",
            json!({ "session_id": "s", "tool_call": { "tool_call_id": "p1", "title": "t" },
                    "options": [{ "option_id": "once", "name": "Allow once", "kind": "allow_once" }] }),
        );
        let frames = rig.frames(LONG).await;
        let asks = of_type(&frames, "acp_permission");
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].data["msg_id"], "permission:p1");
    }

    #[tokio::test]
    async fn user_turn_owns_the_stream() {
        let mut rig = rig_for(true).await;
        let claim = rig.runtime_state.try_claim_turn("conv-1", "turn-1").expect("claimed");
        rig.text("turn text");
        assert!(rig.frames(REPORT_QUIET * 2).await.is_empty());
        drop(claim);

        // A user turn that starts mid-report takes over: no `finish` frame, which
        // the UI would read as the end of the user's own turn.
        rig.text("Report ");
        assert_eq!(of_type(&rig.frames(SHORT).await, "content").len(), 1);
        let _claim = rig.runtime_state.try_claim_turn("conv-1", "turn-2").expect("claimed");
        rig.text("belongs to the user's turn");
        let frames = rig.frames(REPORT_QUIET * 3).await;
        assert!(of_type(&frames, "finish").is_empty());
        assert!(of_type(&frames, "content").is_empty());
        assert_eq!(rig.rows("text").await.len(), 1);
    }

    #[tokio::test]
    async fn other_acp_agents_are_left_alone() {
        let mut rig = rig_for(false).await;
        rig.text("late text");
        rig.tool("tool_call", "c1", "pending", true);
        assert!(rig.frames(REPORT_QUIET * 2).await.is_empty());
        assert!(rig.rows("text").await.is_empty());
    }
}
