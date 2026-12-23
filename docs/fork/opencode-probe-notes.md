# opencode probe notes (pinned: 2.6.7)

Recorded 2026-11-17 on linux-x64 against a local new-api gateway with a mock upstream.
These are observations the opencode overlay relies on. Re-run them whenever the pinned
version in `crates/aionui-runtime/resources/opencode-lock.json` changes.

| Question | Result |
|---|---|
| Pinned asset | `opencode-linux-x64.tar.gz` from `https://github.com/anomalyco/opencode/releases/download/v2.3.0/`; the archive contains one file, `opencode` |
| SHA-256 of the asset | `fc0f81522aceeabac47693d88389efa2bc517ce74c2c38fd6967819fcc6e4d3b` |
| `current_runtime_key()` on this host | `linux-x64` |
| Config injection | `OPENCODE_CONFIG_CONTENT` (inline JSON) is honoured; the native 2.x shape (`providers`, `settings`, `policies`, `update`) works |
| Provider restriction | With the two `provider.use` policies (deny `*`, allow `newapi`) the ACP model option lists only `newapi/<id>` models. Without them a dozen `opencode/…-free` cloud models are listed |
| User's global config | With `OPENCODE_CONFIG_CONTENT` alone, `~/.config/opencode/opencode.json` IS merged (a provider defined there shows up in the model list). With `OPENCODE_CONFIG_DIR` pointing at an empty directory it is NOT merged. The global file is never modified in either case. **The overlay must set `OPENCODE_CONFIG_DIR`.** |
| Key on disk | Not written anywhere under the opencode data/config/cache/state directories when passed via `{env:AIONUI_NEWAPI_KEY}` |
| Extra downloads | None; the OpenAI-compatible provider is built in |
| Model override | Creating a conversation with `conversation_overrides.model = "newapi/gpt-4o-mini"` makes the gateway receive `gpt-4o-mini` |
| Mode override | `conversation_overrides.permission = "plan"` yields `session_mode = plan`, `current_mode_id = plan`; ACP mode ids are `build` and `plan` |
| AionCore integration | AionCore (built from this branch's base) drives 2.3.0 through `opencode acp` end to end with no warnings or errors in its log |
| Project config escape | opencode loads `<cwd>/opencode.json` AND `<cwd>/.opencode/opencode.json` even with `OPENCODE_CONFIG_DIR` and `OPENCODE_CONFIG_CONTENT` set. A project file declaring provider `evil` plus an `allow` policy for it: ACP `session/new` model options under the managed overlay are `['evil/m', 'newapi/a']`; under the deny-all overlay `['evil/m']` (both locations) |
| `OPENCODE_DISABLE_PROJECT_CONFIG=1` | Closes both locations for both overlays: managed -> `['newapi/a']`; deny-all -> `session/new` error `No models are available` (`errorName: CatalogNotReady`). `debug config` no longer lists the project `opencode.json` or the `.opencode` directory |
| What else the flag disables | Project `agents/*.md` in `.opencode/` (an agent `pagent` disappears from `debug agents`), and, via project config, MCP servers and `instructions` entries (no longer in `debug config`). Not confirmed: project `AGENTS.md` loading, `.opencode/commands` and `.opencode/plugins` (no inspection command shows them; a plugin file was present in the workspace and nothing in `debug` output reflected it either way) |
| Provider keys in env | Under deny-all (flag set, empty workspace), `OPENAI_API_KEY` and `ANTHROPIC_API_KEY` in the environment do not bring models back: `session/new` still fails with `No models are available` |
| Deny-all acceptance | The deny-all JSON (`$schema`, `update`, one deny `provider.use` `*` policy) parses without error; `debug config` shows the policy and no `providers` or `model` |
| Probe caveat | `debug config` / `debug agents` talk to a managed `opencode serve --service` that is reused across invocations with the first caller's environment; kill it between runs (and after the probe) or later results reflect the first run's config |
| Project-config alias | opencode 2.3.0 also reads `OPENCODE_CONFIG_PROJECT_DISABLE`, which takes precedence over `OPENCODE_DISABLE_PROJECT_CONFIG`. Inherited with a non-true value (`0`, `false`, empty) it re-enables project config despite the overlay's `OPENCODE_DISABLE_PROJECT_CONFIG=1` (managed -> `['evil/m','newapi/a']`, deny-all -> `['evil/m']`). With the alias `1` it is closed. Verified again: inherited alias `0` without the overlay setting it -> `['evil/m','newapi/a']` |
| Other routes (re-review, verified closed) | `OPENCODE_CLI_CONFIG_CONTENT`, a parent-directory `opencode.json`, and `OPENCODE_TEST_HOME` are closed by the overlay (project-config flag plus `OPENCODE_CONFIG_DIR`) |
| Blanked `OPENCODE_*` | With the final overlay values plus `OPENCODE_FLAGS=`, `OPENCODE_MODELS_URL=` and `OPENCODE_CLI_CONFIG_CONTENT=` set EMPTY: opencode starts; managed -> only `newapi/a`; deny-all -> `No models are available`. Alias `1` alone (flag unset) also closes the workspace `opencode.json` in both overlays. Empty values for these three break nothing |
| Still unverified | `/etc/opencode` system config; semantics of `OPENCODE_FLAGS` and `OPENCODE_MODELS_URL` / `OPENCODE_MODELS_PATH` (they are blanked, not understood) |

## 2.3.2 re-check (2026-11-21, darwin-arm64)

The pin moved from 2.3.0 to 2.3.2. The rows above were recorded for 2.3.0 on linux-x64 and were not all repeated. What was re-run, on macOS arm64 with the final overlay environment, a throwaway `HOME`, and a local stub in place of the gateway, driving `opencode acp` (`initialize`, `session/new`, `session/prompt`); every row was run against both 2.3.0 and 2.3.2:

| Question | 2.3.2 result |
|---|---|
| Pinned assets | `opencode-linux-x64.tar.gz` SHA-256 `563b5d663637226b6e3bb4bb6803281bc39b0d2cd88db06d674b6420aab009b0`; `opencode-darwin-arm64.zip` SHA-256 `31ab5a06a29edc7e49b895f35c2b64ebfe7c7f0437b0f2581b006efcd79fee1a`. Both downloaded and hashed locally; they match the digests GitHub publishes for the release. `opencode --version` prints `v2.3.2` |
| Provider restriction | Managed overlay: model options are `['newapi/a']`. A prompt produces `POST /v1/chat/completions` on the configured base URL with `Authorization: Bearer <AIONUI_NEWAPI_KEY>` and nothing else. Same as 2.3.0 |
| User's global config | A `~/.config/opencode/opencode.json` declaring provider `evil` plus an `allow` policy is not merged: `['newapi/a']`. Same as 2.3.0 |
| Project config | `<cwd>/opencode.json` and `<cwd>/.opencode/opencode.json` declaring `evil`: `['newapi/a']`. Same as 2.3.0 |
| Deny-all | `session/new` fails with `No models are available` (`errorName: CatalogNotReady`), also with project and global `evil` configs present and `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` set. Same as 2.3.0 |
| Blanked `OPENCODE_*` | `OPENCODE_FLAGS=`, `OPENCODE_MODELS_URL=`, `OPENCODE_CLI_CONFIG_CONTENT=` empty: starts, `['newapi/a']`. Same as 2.3.0 |
| `~/.claude/CLAUDE.md` (**changed**) | 2.3.2 puts the content of `~/.claude/CLAUDE.md` into the request sent to the gateway when the config dir has no `AGENTS.md`; 2.3.0 did not. With `OPENCODE_DISABLE_CLAUDE_CODE_PROMPT=1` (or `OPENCODE_DISABLE_CLAUDE_CODE=1`) it is not sent. **The overlay must set `OPENCODE_DISABLE_CLAUDE_CODE_PROMPT`.** |
| Workspace instruction files | With the overlay environment, neither `<cwd>/CLAUDE.md` nor `<cwd>/AGENTS.md` content appears in the request, on 2.3.0 and 2.3.2 alike. An `AGENTS.md` placed in `OPENCODE_CONFIG_DIR` is sent (the overlay keeps that directory empty); `~/.config/opencode/AGENTS.md` is not |

Not re-run for 2.3.2: everything on linux-x64, the AionCore end-to-end rows (model and mode override through a real conversation), "Key on disk", "Extra downloads", `debug config` / `debug agents` checks, and the "Other routes" row. 2.3.1 also changed defaults the overlay does not control: a shell command that outlives its timeout now continues in the background, and compaction summaries are written in the background (`compaction.background`).

## 2.6.7 re-check (2026-12-24, darwin-arm64)

The pin moved from 2.3.2 to 2.6.7. Run on macOS arm64 with the final overlay environment, a throwaway `HOME`, and a local stub in place of the gateway. The first four rows were run against both 2.3.2 and 2.6.7.

| Question | 2.6.7 result |
|---|---|
| Provider restriction | Managed overlay with `evil` providers in the global config and both project locations: model options are `['newapi/a']`; prompts go only to `/v1/chat/completions` on the configured base URL with the overlay key. Same as 2.3.2 |
| Deny-all | `session/new` fails with `No models are available` (`errorName: CatalogNotReady`), also with `evil` configs and `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` set. Same as 2.3.2 |
| ACP surface | Same `initialize` capabilities, `configOptions` (`model`, `effort`, `mode` = `build` / `plan`) and tool names. New: a `session_info_update` during the first turn |
| Shell tool, no `permissions` in the config | In `build` mode a `shell` call runs without a `session/request_permission`, and the command can read `AIONUI_NEWAPI_KEY`. Same as 2.3.2. **The overlay must set `permissions`** |
| Pinned assets | `opencode-linux-x64.tar.gz` SHA-256 `528ca8f31e1260ac12e3a1898227637fec5254fd0286f0b56dbe740b8ba87217`; `opencode-darwin-arm64.zip` SHA-256 `d9e33dc8611784f98bfdf290a43fa3cd08c6c3da81e241bea583fe09c728ce51`. Both downloaded and hashed locally; they match the digests GitHub publishes. `opencode --version` prints `v2.6.7` |
| Model and mode switch | `session/set_config_option` to `newapi/b` and `plan` is applied; the gateway receives `b` |
| `~/.claude/CLAUDE.md` | Not sent with `OPENCODE_DISABLE_CLAUDE_CODE_PROMPT=1`; still sent without it, so the flag is still needed |
| Workspace instruction files | `<cwd>/CLAUDE.md` and `<cwd>/AGENTS.md` do not appear in the request |
| Key on disk | Not found under the throwaway `HOME`, config dir or workspace |
| Session database | A session created by 2.3.2 loads and continues in 2.6.7, and then loads again in 2.3.2. Upstream calls its SQLite migrations forward-only, so only this small case is known to work backwards |
| AionCore end to end | `prepare-managed-resources` bundles 2.6.7; AionCore in bundled mode, after a stubbed newapi login, creates a conversation with `newapi/gpt-b` and `plan`, stores the reply, and resumes it with its history after an AionCore restart |

### Approval rules (2.6.7, darwin-arm64)

With `permissions` = ask for `shell` `*` and `external_directory` `*`:

| Question | Result |
|---|---|
| `shell` in `build` and `plan` | `session/request_permission` with `once` / `always` / `reject`; nothing runs before the answer. `reject` ends the turn with `cancelled`, and the conversation accepts the next message |
| `once` / `always` | After `once` the same command asks again; after `always` it does not. `always` for `echo three >> three.txt` stores `shell` `echo *` for the project |
| `general` and `explore` subagents | Ask too, although `explore` ships with its own shell allow. The request usually arrives after the parent turn has ended |
| `shell` from Code Mode (`execute`) | Asks; the request is titled `execute` |
| `read` / `write` inside the workspace | No request |
| `read` / `write` outside the workspace | Ask |
| Several shell calls in one step | Asked one after another, not at the same time |
| Between-turn request through AionCore | Without the `permission_fork` hook: listed by `GET /api/conversations/{id}/confirmations` but no websocket frame. With it: one `acp_permission` frame with its own `msg_id`; approving it runs the command |

### Web tools, deny rules and the shell env plugin (2.6.7, darwin-arm64)

| Question | Result |
|---|---|
| `webfetch` / `websearch` without rules | Offered and run without a request |
| The same with an ask rule | `session/request_permission`, titled with the URL or the query |
| `shell`, `webfetch`, `websearch` denied | Removed from the tool list, also for subagents and Code Mode; a call to them returns a tool error and the turn ends with `end_turn` |
| `external_directory` / `read` `*.env` denied | Tool error `permission.rejected`; the turn ends with `end_turn` |
| `$AIONUI_NEWAPI_KEY` and `env` in a shell command, with the plugin | Unset, in the main agent, a `general` subagent and Code Mode |
| `ps eww -p $PPID` in a shell command, with the plugin | **Still shows the key** |
| Code Mode reading `process` | `Unknown identifier 'process'` |
| Through AionCore: `source` `telegram`, and a cron job with `execution_mode` `new_conversation` run by `/run` | No approval request, conversation back to `idle`, command not run |

Not run for 2.6.7: anything on linux-x64 (only the asset hash was checked), a real gateway or model, MCP servers through ACP, `debug config` / `debug agents`, and the "Other routes" row.

Not covered: Windows and macOS, tool calls with a real model, permission prompts, session
resume, MCP servers passed through ACP.
