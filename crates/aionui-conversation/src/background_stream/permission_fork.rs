// fork(opencode): deliver ACP permission requests that arrive between turns — see docs/fork/opencode-overlay.md

use aionui_ai_agent::protocol::events::AgentStreamEvent;
use aionui_api_types::WebSocketMessage;
use aionui_common::{ErrorChain, normalize_keys_to_snake_case};
use serde_json::json;
use tracing::warn;

use super::BackgroundStreamWatcher;

impl BackgroundStreamWatcher {
    /// opencode subagents keep running after the turn that started them, and their permission
    /// requests then have no per-turn relay to carry them. Undelivered, the conversation is
    /// blocked on an approval the user cannot see until they reopen it.
    pub(super) fn forward_permission_between_turns(&self, ev: &AgentStreamEvent) {
        if !matches!(ev, AgentStreamEvent::AcpPermission(_))
            || self.runtime_state.active_turn_id_for(&self.conversation_id).is_some()
        {
            return;
        }
        let mut event = match serde_json::to_value(ev) {
            Ok(v) => v,
            Err(e) => {
                warn!(error = %ErrorChain(&e), "background stream: permission frame serialize failed");
                return;
            }
        };
        normalize_keys_to_snake_case(&mut event);
        // The UI folds frames that share a msg_id into one card, so each request needs its own.
        let call_id = event["data"]["tool_call"]["tool_call_id"].as_str().unwrap_or_default();
        let msg_id = format!("permission:{call_id}");
        self.broadcaster.broadcast(WebSocketMessage::new(
            "message.stream",
            json!({
                "conversation_id": self.conversation_id,
                "user_id": self.user_id,
                "msg_id": msg_id,
                "turn_id": "",
                "type": event["type"],
                "data": event["data"],
                "hidden": false,
            }),
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use aionui_db::{SqliteConversationRepository, init_database_memory};
    use aionui_realtime::BroadcastEventBus;
    use serde_json::Value;
    use tokio::sync::broadcast;

    use super::*;
    use crate::background_stream::PENDING_STARTED_TTL;
    use crate::runtime_persistence::RuntimePersistenceCoordinator;
    use crate::runtime_state::ConversationRuntimeStateService;

    struct Rig {
        events: broadcast::Receiver<WebSocketMessage<Value>>,
        runtime_state: Arc<ConversationRuntimeStateService>,
        tx: broadcast::Sender<AgentStreamEvent>,
    }

    async fn rig() -> Rig {
        let db = init_database_memory().await.unwrap();
        let bus = Arc::new(BroadcastEventBus::new(16));
        let runtime_state = Arc::new(ConversationRuntimeStateService::default());
        let (tx, rx) = broadcast::channel(16);
        let watcher = BackgroundStreamWatcher {
            conversation_id: "conv-1".into(),
            user_id: "user-1".into(),
            repo: Arc::new(SqliteConversationRepository::new(db.pool().clone())),
            broadcaster: bus.clone(),
            persistence: RuntimePersistenceCoordinator::new(Arc::clone(&runtime_state)),
            runtime_state: Arc::clone(&runtime_state),
            title_only: true,
            reports_between_turns: false,
            pending_started_ttl: PENDING_STARTED_TTL,
        };
        let events = bus.subscribe();
        tokio::spawn(watcher.run(rx));
        Rig {
            events,
            runtime_state,
            tx,
        }
    }

    fn permission(call_id: &str) -> AgentStreamEvent {
        serde_json::from_value(json!({
            "type": "acp_permission",
            "data": {
                "session_id": "s",
                "tool_call": { "tool_call_id": call_id, "title": "touch x" },
                "options": [{ "option_id": "once", "name": "Allow once", "kind": "allow_once" }]
            }
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn between_turns_each_permission_is_delivered_under_its_own_msg_id() {
        let mut rig = rig().await;
        for call_id in ["c1", "c2"] {
            rig.tx.send(permission(call_id)).unwrap();
            let ws = tokio::time::timeout(Duration::from_secs(3), rig.events.recv())
                .await
                .expect("permission frame delivered")
                .unwrap();
            assert_eq!(ws.name, "message.stream");
            assert_eq!(ws.data["type"], "acp_permission");
            assert_eq!(ws.data["user_id"], "user-1");
            assert_eq!(ws.data["conversation_id"], "conv-1");
            assert_eq!(ws.data["msg_id"], format!("permission:{call_id}"));
            assert_eq!(ws.data["data"]["tool_call"]["tool_call_id"], call_id);
        }
    }

    #[tokio::test]
    async fn during_a_turn_the_relay_owns_the_permission() {
        let mut rig = rig().await;
        let _claim = rig.runtime_state.try_claim_turn("conv-1", "turn-1").expect("claimed");
        rig.tx.send(permission("c1")).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(300), rig.events.recv())
                .await
                .is_err(),
            "the watcher must not duplicate the relay's frame"
        );
    }
}
