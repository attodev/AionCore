#!/usr/bin/env bash
# Verify the opencode overlay: fork-owned files exist and upstream hooks are present.
# Marker checks are exact-string matches: they fail loudly by design if a
# formatter rewraps a hook line (then update the hook, doc and this script).
set -euo pipefail
cd "$(dirname "$0")/../.."

fail=0
hooks=0
negs=0
LOCK_VERSION=2.6.7   # must match docs/fork/opencode-overlay.md "Pinned version"
files=(
  crates/aionui-runtime/resources/opencode-lock.json
  crates/aionui-runtime/src/opencode_fork/mod.rs
  crates/aionui-runtime/src/opencode_fork/bundle.rs
  crates/aionui-app/src/commands/opencode_bundle_fork.rs
  crates/aionui-ai-agent/src/factory/opencode_fork.rs
  crates/aionui-ai-agent/src/factory/opencode_shell_env.js
  crates/aionui-ai-agent/src/factory/opencode_first_start_fork.rs
  crates/aionui-ai-agent/src/manager/acp/process_exit_fork.rs
  crates/aionui-conversation/src/background_stream/permission_fork.rs
  crates/aionui-conversation/src/background_stream/report_fork.rs
  docs/fork/opencode-probe-notes.md
  docs/fork/opencode-overlay.md
)
for f in "${files[@]}"; do
  [ -f "$f" ] || { echo "MISSING fork-owned file: $f" >&2; fail=1; }
done
# Source files must carry the fork header.
for f in "${files[@]}"; do
  case "$f" in
    *.rs) head -n1 "$f" 2>/dev/null | grep -qF '// fork(opencode):' \
      || { echo "MISSING fork header (line 1) in $f" >&2; fail=1; } ;;
  esac
done

hook() { # file, fixed pattern, description
  hooks=$((hooks + 1))
  grep -qF -- "$2" "$1" 2>/dev/null || { echo "MISSING hook: $3 in $1" >&2; fail=1; }
}

R=crates/aionui-runtime/src
hook $R/resolver.rs 'crate::opencode_fork::return_if_overridden!(cmd); // fork(opencode)' 'resolver override macro'
hook $R/lib.rs 'pub mod opencode_fork; // fork(opencode)' 'opencode_fork module declaration (runtime)'
hook crates/aionui-runtime/Cargo.toml 'wiremock.workspace = true # fork(opencode)' 'wiremock dev-dependency (bundle download tests)'
A=crates/aionui-app/src/commands
hook $A/mod.rs 'pub(crate) mod opencode_bundle_fork; // fork(opencode)' 'opencode_bundle_fork module declaration'
hook $A/cmd_prepare_managed_resources.rs 'let opencode_clis = super::opencode_bundle_fork::bundle_for_contract(&output_root).await?; // fork(opencode)' 'bundling call'
hook $A/cmd_prepare_managed_resources.rs 'clis: opencode_clis, // fork(opencode)' 'contract clis field'
F=crates/aionui-ai-agent/src/factory
hook $F/mod.rs 'mod opencode_fork; // fork(opencode)' 'opencode_fork module declaration (factory)'
hook $F/acp.rs 'super::opencode_fork::apply_opencode_env(&deps, &ctx, &config, &mut command_spec).await; // fork(opencode)' 'env overlay call'
hook $F/mod.rs 'mod opencode_first_start_fork; // fork(opencode)' 'opencode_first_start_fork module declaration'
hook $F/acp.rs 'let is_opencode = params.config.backend.as_deref() == Some("opencode"); // fork(opencode)' 'first start limited to opencode'
hook $F/acp.rs 'super::opencode_first_start_fork::first_start_alone(is_opencode, start).await?; // fork(opencode)' 'first start runs alone'
M=crates/aionui-ai-agent/src/manager/acp
hook $F/acp.rs 'arc.start_exit_cleanup(); // fork(opencode)' 'process exit cleanup start'
hook $M/mod.rs 'mod process_exit_fork; // fork(opencode)' 'process_exit_fork module declaration'
hook $M/agent.rs 'pub(super) exit_settled: super::process_exit_fork::ExitSettled, // fork(opencode)' 'exit cleanup state'
hook $M/agent.rs 'exit_settled: Default::default(), // fork(opencode)' 'exit cleanup state init'
hook $M/agent.rs 'self.wait_for_exit_cleanup().await; // fork(opencode)' 'cards settle before the error frame'
T=crates/aionui-ai-agent/src/task_manager.rs
hook $T "// fork(opencode): a subagent asks after its parent's turn" 'open approval protects from the idle scan'
hook $T "// fork(opencode): an opencode subagent asks after" 'idle scan test'
hook crates/aionui-db/src/repository/sqlite_conversation.rs "// fork(opencode): 'acp_tool_call' added" 'ACP cards in startup recovery query'
hook crates/aionui-conversation/src/startup_recovery.rs '// fork(opencode): ACP cards keep their status' 'ACP cards settled at startup'
B=crates/aionui-conversation/src/background_stream.rs
hook $B 'mod permission_fork; // fork(opencode)' 'permission_fork module declaration'
hook $B 'self.forward_permission_between_turns(&ev); // fork(opencode)' 'between-turn permission delivery'
hook $B 'mod report_fork; // fork(opencode)' 'report_fork module declaration'
hook $B 'pub reports_between_turns: bool, // fork(opencode)' 'between-turn report switch'
hook $B 'reports_between_turns: false, // fork(opencode)' 'between-turn report switch in the test rig'
hook $B 'self.deliver_report_between_turns(&ev, &mut rx).await; // fork(opencode)' 'between-turn report delivery'
hook crates/aionui-conversation/src/service.rs '// fork(opencode)' 'between-turn reports limited to opencode'
hook crates/aionui-ai-agent/src/manager/acp/agent_event_tracker.rs '// fork(opencode): a subagent may work long after its turn' 'subagent output counts as activity'
E=crates/aionui-ai-agent/src/protocol/events
hook $E/tool_call.rs "/// fork(opencode): \`_meta\` key opencode puts on" 'subagent update marker'
hook $E/translate.rs "// fork(opencode): keep a subagent's prose out of the parent's reply" 'subagent prose filter'
hook crates/aionui-conversation/src/stream_relay.rs '// fork(opencode): a subagent works alongside its parent' 'subagent tool calls keep the reply whole'
hook crates/aionui-ai-agent/src/factory/context.rs 'pub source: Option<String>, // fork(opencode)' 'conversation source field'
hook crates/aionui-ai-agent/src/factory/context.rs 'source: context.conversation.source.clone(), // fork(opencode)' 'conversation source for unattended detection'
hook crates/aionui-api-types/src/agent_build_extra.rs 'pub unattended: bool,' 'unattended build field'
hook crates/aionui-cron/src/executor.rs 'extra.insert("unattended".to_owned(), serde_json::Value::Bool(true)); // fork(opencode)' 'scheduled runs marked unattended'
hook crates/aionui-cron/src/executor.rs 'assert_eq!(extra["unattended"], true); // fork(opencode)' 'scheduled run test'
hook crates/aionui-cron/src/executor.rs 'assert!(extra.get("unattended").is_none()); // fork(opencode)' 'bound conversation test'
hook crates/aionui-ai-agent/tests/acp_agent_integration.rs 'unattended: false, // fork(opencode)' 'AcpBuildExtra literal'
hook crates/aionui-ai-agent/tests/prompt_pipeline_integration.rs 'unattended: false, // fork(opencode)' 'AcpBuildExtra literal'

# The resolver hook must be the first statement of resolve_command_path.
negs=$((negs + 1))
first=$(grep -A1 'pub fn resolve_command_path' $R/resolver.rs | tail -n1)
case "$first" in
  *return_if_overridden*) ;;
  *) echo "ORDER: return_if_overridden! must be the first statement of resolve_command_path" >&2; fail=1 ;;
esac
# The acp.rs hook must come after the launch policy call.
negs=$((negs + 1))
pol=$(grep -n 'apply_acp_launch_policy(' $F/acp.rs | head -n1 | cut -d: -f1 || true)
hk=$(grep -n 'super::opencode_fork::apply_opencode_env' $F/acp.rs | head -n1 | cut -d: -f1 || true)
{ [ -n "$pol" ] && [ -n "$hk" ] && [ "$hk" -gt "$pol" ]; } \
  || { echo "ORDER: apply_opencode_env must come after apply_acp_launch_policy in $F/acp.rs" >&2; fail=1; }

# Negative checks: leftovers from a bad conflict resolution.
negs=$((negs + 1))
c=$(grep -c opencode $R/resolver.rs || true)
[ "$c" -eq 1 ] || { echo "LEFTOVER: $R/resolver.rs must have exactly one opencode line, found $c" >&2; fail=1; }
negs=$((negs + 1))
c=$(grep -c opencode_fork $F/acp.rs || true)
[ "$c" -eq 1 ] || { echo "LEFTOVER: $F/acp.rs must have exactly one opencode_fork line, found $c" >&2; fail=1; }

# Marker lines in pre-existing files must equal the hooks checked above.
negs=$((negs + 1))
total=$(grep -rF 'fork(opencode)' crates --include=*.rs --include=*.js --include=Cargo.toml | wc -l)
owned=0
for f in "${files[@]}"; do
  [ -f "$f" ] && [ "${f#crates/}" != "$f" ] && owned=$((owned + $(grep -cF 'fork(opencode)' "$f" || true)))
done
upstream=$((total - owned))
[ "$upstream" -eq "$hooks" ] || { echo "LEFTOVER: $upstream fork(opencode) marker lines in pre-existing files, expected $hooks" >&2; fail=1; }

# Files the newapi overlay keeps pristine must not be touched by this overlay.
negs=$((negs + 1))
if grep -q opencode crates/aionui-app/src/router/state.rs; then
  echo "LEFTOVER: router/state.rs must not mention opencode (it must stay identical to upstream)" >&2; fail=1
fi

# Lock file: valid JSON and version equals the documented one.
negs=$((negs + 1))
lock=crates/aionui-runtime/resources/opencode-lock.json
v=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$lock" 2>/dev/null || true)
[ "$v" = "$LOCK_VERSION" ] || { echo "LOCK: $lock version '$v' is not valid JSON or differs from $LOCK_VERSION" >&2; fail=1; }
grep -qF "\`$LOCK_VERSION\`" docs/fork/opencode-overlay.md \
  || { echo "DOC: docs/fork/opencode-overlay.md does not state version $LOCK_VERSION" >&2; fail=1; }

if [ "$fail" -ne 0 ]; then
  echo "opencode overlay check FAILED" >&2
  exit 1
fi
echo "opencode overlay OK: ${#files[@]} fork-owned files, $hooks hook checks, $negs negative checks"
