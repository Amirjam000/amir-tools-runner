# Test Infrastructure — `amir-tools-runner` E2E & 1:1 Parity Suite

> **100% Python 3.12 Stdlib-Only · 100% Offline (`127.0.0.1` Ephemeral Ports) · Zero Live API Calls · Zero Secret Leaks**

---

## 1. Architecture Overview

The opaque-box E2E and 1:1 parity suite lives in `e2e_tests/` and validates compiled `amir_tools_bot` binaries (and repository parity/hygiene invariants) end-to-end without ever touching live Telegram, Neon, Cloudflare D1, GitHub, or external AI endpoints.

```
┌──────────────────────────────────────────────────────────────────────────┐
│                        e2e_tests/run_e2e.py (CLI)                        │
│   Tiers: self | 1 (Features) | 2 (Boundaries) | 3 (Pairwise) | 4 (E2E)  │
└───────────────────────────────┬──────────────────────────────────────────┘
                                │
         ┌──────────────────────┼──────────────────────┐
         ▼                      ▼                      ▼
┌─────────────────┐   ┌───────────────────┐   ┌──────────────────────┐
│  harness.py     │   │  mock_telegram.py │   │    mock_cloud.py     │
│ - E2EWorkspace  │   │ 127.0.0.1:<port>  │   │ - MockNeonServer     │
│ - build_safe_env│   │ Bot 1 + Bot 2     │   │   (SQLite 3.45 CAS)  │
│ - BotProcess    │   │ 38+ API 9.x/10.x  │   │ - MockD1Server       │
│ - ClusterHarness│   │ JSON/Form/Multi   │   │   (Bearer + D1 JSON) │
└────────┬────────┘   │ Faults + UTF-16   │   │ - MockLlmServer      │
         │            └───────────────────┘   │   (Req A/B capture)  │
         ▼                                    └──────────────────────┘
┌──────────────────────────────┐   ┌─────────────────────────────────┐
│ fixtures/make_python_db.py   │   │        parity_checks.py         │
│ Authentic legacy Python      │   │ - 52 tables / 22 indexes        │
│ bot.db (50 SQLite tables,    │   │ - ~280+ cmds / ~390+ callbacks  │
│ pre-ALTER traps, Req A seeds)│   │ - 85 FSM / 36 locks / 114 tools │
└──────────────────────────────┘   │ - 19 daemons / Req A & Req B    │
                                   │ - static musl / app.py / secrets│
                                   └─────────────────────────────────┘
```

### Hard Safety & Integrity Guarantees
1. **100% Offline**: Every mock server binds strictly to `127.0.0.1` on port `0` (ephemeral OS-assigned port). Zero live calls to `api.telegram.org`, `neon.tech`, `api.cloudflare.com`, `github.com`, or AI providers.
2. **Dummy Tokens & Empty-String Trap Protection**: `build_safe_env()` injects explicit non-empty dummy values for every credential env var (`BOT_TOKEN=123456:TEST_TOKEN_ONLY`, `BOT2_TOKEN=654321:TEST_BOT2_TOKEN_ONLY`, `MTPROTO_OFF=1`, etc.) so `src/config.rs`'s empty-string fallback and `.env` loader can never fall back to production credentials.
3. **Zero Secret Echoing**: `check_zero_secrets()` reports only `(file, line, pattern_name, redacted_length)` and NEVER prints matched values. `BotProcess.assert_no_secret_leaks()` scans stdout, stderr, and outgoing Telegram payloads for every registered dummy secret.
4. **Never Fake-Pass**: Executing Tiers 1–4 without a valid executable `--binary` (or when a tier module is missing on disk, or when `-k` matches 0 tests) exits with code `2` and an explicit error message.

---

## 2. Exact CLI Invocation Commands

All commands use system `python3` (`Python 3.12+`) with **zero third-party pip packages**:

```bash
# 1. Self-verify mock servers, CAS lease SQL, failover, legacy DB fixture, parity checkers, & harness
python3 e2e_tests/run_e2e.py --tier self -v

# 2. List all discovered tests across all tiers (no binary required)
python3 e2e_tests/run_e2e.py --list --tier all

# 3. Run individual E2E tiers against a compiled Rust binary
python3 e2e_tests/run_e2e.py --tier 1 --binary ./target/release/amir_tools_bot -v
python3 e2e_tests/run_e2e.py --tier 2 --binary ./target/release/amir_tools_bot -v
python3 e2e_tests/run_e2e.py --tier 3 --binary ./target/release/amir_tools_bot -v
python3 e2e_tests/run_e2e.py --tier 4 --binary ./target/release/amir_tools_bot -v

# 4. Run full suite with static musl enforcement, keyword filter, and JSON report
python3 e2e_tests/run_e2e.py --tier all \
  --binary ./target/x86_64-unknown-linux-musl/release/amir_tools_bot \
  --require-static-musl \
  --json-report /tmp/amir_e2e_report.json -v

# 5. Filter by pattern
python3 e2e_tests/run_e2e.py --tier self -k "cas or req_a" -v

# 6. Standalone legacy Python bot.db fixture generator
python3 e2e_tests/fixtures/make_python_db.py /tmp/legacy_bot.db --mode legacy_pre_alter
python3 e2e_tests/fixtures/make_python_db.py /tmp/full_bot.db --mode python_full --verify

# 7. Standalone parity & hygiene CLI
python3 e2e_tests/parity_checks.py --repo .
python3 e2e_tests/parity_checks.py --db /tmp/bot.db
python3 e2e_tests/parity_checks.py --binary ./target/x86_64-unknown-linux-musl/release/amir_tools_bot
python3 e2e_tests/parity_checks.py --app-py ./app.py --require-bootstrapper
```

---

## 3. Localhost Mock Servers & Offline Env-Var Override Contract

### 3.1 `e2e_tests/mock_telegram.py` (`MockTelegramServer`)
- Endpoints: `POST|GET /bot<token>/<method>` and `GET /file/bot<token>/<file_path>`.
- Encodings: `application/json`, `application/x-www-form-urlencoded`, and `multipart/form-data` (parsed via stdlib `email.parser.BytesParser` — uploaded file bytes stored for exact assertion and `/file/` download).
- Multi-token isolation: Independent `BotState` per token (`123456:TEST_TOKEN_ONLY` for Bot 1, `654321:TEST_BOT2_TOKEN_ONLY` for Bot 2).
- Stateful Bot API 9.x / 10.x coverage (38+ methods): `getMe`, `deleteWebhook`, `getUpdates` (Condition-driven fast wakeup + offset acknowledgment + `allowed_updates` filter), `sendMessage`, `editMessageText`, `editMessageCaption`, `editMessageReplyMarkup`, `deleteMessage`, `answerCallbackQuery`, `sendPhoto`, `sendDocument`, `sendVideo`, `sendAudio`, `sendVoice`, `sendAnimation`, `sendSticker`, `sendVideoNote`, `sendMediaGroup`, `sendPoll`, `sendDice`, `sendWidget` (enforces `<=32KB` UTF-8, `<=4KB` zlib, zero NUL bytes), `sendRichMessage`, `sendChecklist`, `sendMessageDraft`, `sendChatAction`, `setMessageReaction`, `getChat`, `getChatMember`, `getChatAdministrators`, `getChatMemberCount`, `banChatMember`, `unbanChatMember`, `restrictChatMember`, `promoteChatMember`, `setChatPermissions`, `pinChatMessage`, `unpinChatMessage`, `leaveChat`, `getStickerSet`, `getForumTopicIconStickers`, `getCustomEmojiStickers`, `setMySettings`, `setMyCommands`, `copyMessage`, `forwardMessage`, `getFile`, `answerInlineQuery`, `answerGuestQuery`.
- Fault injection & validators: `inject_fault(method, status_code=429|409|400|500, parameters={"retry_after": N}, times=N)`, `utf16_len()`, `tg_visible_utf16_len()`, `validate_telegram_html_balanced()`.

### 3.2 `e2e_tests/mock_cloud.py` (`MockNeonServer`, `MockD1Server`, `MockLlmServer`)
- **`MockNeonServer` (`POST /sql`)**: Backed by real SQLite `3.45.1` (`SqlEngine`) supporting genuine atomic CAS `INSERT INTO cluster_leader ... ON CONFLICT (id) DO UPDATE ... WHERE ... RETURNING leader_id` for both `id = 1` (Bot 1) and `id = 2` (Bot 2), `SIGTERM` lease release (`last_heartbeat = 0`), `$1..$N` (repeated-safe) & `%s` parameter translation, PG cast stripping, `IS NOT DISTINCT FROM` -> `IS`, `information_schema.tables` emulation, multi-column `ALTER TABLE ... ADD COLUMN IF NOT EXISTS`, all 12 `MDB_TABLES`, redacted `Neon-Connection-String` host logging, fault injection, and `bot2_write_audit()`.
- **`MockD1Server` (`POST /client/v4/accounts/<acct>/d1/database/<db>/query`)**: Real SQLite `3.45.1` engine with D1 `cluster_leader` (including `version_hash`) + 6 `D1BK_TABLES`, `Authorization: Bearer <token>` validation, exact Cloudflare D1 JSON response envelope, and fault injection (HTTP 500/503/429 or `{"success": false}`).
- **`MockLlmServer` (`POST /v1/chat/completions`, `POST /chat/completions`, `GET /v1/models`)**: Records every full message payload (`RecordedLlmRequest`), supports FIFO scripted replies, predicate matchers, OpenAI `tool_calls` (e.g. `list_9router_skills`/`read_9router_skill`), fault injection, and built-in `assert_no_prompt_leakage()` (Req A) & `assert_prompt_contains()` (Req A/B).

### 3.3 Offline Environment Variable Override Contract (`harness.py`)

Both Rust (`src/config.rs`, `src/cloud_db.rs`, `src/ai.rs`) and `harness.py` align on the following offline override variables:

| Subsystem | Environment Variable(s) Set by `build_safe_env()` | Localhost / Safe Dummy Value |
|---|---|---|
| Telegram API | `TG_API_BASE`, `BOT_API_URL` | `http://127.0.0.1:<tg_port>` |
| Bot Identity | `BOT_INSTANCE`, `BOT_TOKEN`, `BOT2_TOKEN`, `BOT_USERNAME`, `OWNER_ID` | `"1"`/`"2"`, `123456:TEST_TOKEN_ONLY`, `654321:TEST_BOT2_TOKEN_ONLY`, `test_amir_bot1`/`2`, `900001` |
| Neon Cloud DB | `NEON_HTTP_URL`, `NEON_DATABASE_URL`, `BACKUP_DB_URLS`, `DB_MIRRORS` | `http://127.0.0.1:<neon_port>/sql` & `postgres://testuser:testpass@127.0.0.1:<neon_port>/mock_neon` (or `"disabled"`) |
| Cloudflare D1 | `D1_API_BASE`, `CF_API_BASE`, `CF_WORKER_URL`, `CF_ACCOUNT_ID`, `CF_API_TOKEN`, `D1_DB_ID` | `http://127.0.0.1:<d1_port>`, `test-cf-acct`, `TEST_DUMMY_CF_TOKEN`, `test-d1-db` |
| OpenAI / LLM | `AI_API_BASE`, `OPENAI_API_BASE`, `AI_BASE_URL`, `BK_AI_BASE_URL`, `AI_API_KEY`, `BK_AI_API_KEY`, `GEMINI_API_KEY` | `http://127.0.0.1:<llm_port>/v1`, `TEST_DUMMY_AI_KEY`, etc. |
| SQLite & Paths | `DB_PATH`, `DATA_DIR` (omitted when testing CWD `./bot.db` default) | `<tmp_workspace>/bot.db` (`bot_b2.db` for Bot 2), `<tmp_workspace>/data` |
| Cluster & Safety | `HOST_INSTANCE_ID`, `BOT_HOST_ID`, `BOT_LEADER_LEASE_TTL`, `BOT_FORCE_LEADER`, `MTPROTO_OFF`, `GITHUB_PAT`, `GITHUB_TOKEN` | `"e2e-node-1"`, `"5"`, `"0"`, `"1"`, `TEST_DUMMY_GH_PAT_LOCALONLY` |

---

## 4. Legacy Python `bot.db` Fixture Contract (`e2e_tests/fixtures/make_python_db.py`)

- **Complete Schema Inventory**: Exact **50 local SQLite tables** + **2 cloud-only tables** (`cluster_leader`, `cluster_nodes`) = **52 tables** and **22 SQLite indexes**.
- **Authentic Pre-ALTER Legacy Traps (`mode="legacy_pre_alter"`)**:
  - `users`: 4-column base schema `(id, u, s, b)` missing `selected_ai_model`, `last_spin`.
  - `group_settings`: authentic `warn_action`, `night_lock_start`, `night_lock_end`, `lock_video_note`, `lock_tgservice`, `required_channel`, `rules`; missing `lock_flood`, `flood_limit`, `members_count`, `last_active`.
  - `group_warns`: uses Python's `warns_count` column (not `warns`).
  - `stolen_media`: 9 base columns missing all 7 OCR/vault columns (`ocr`, `descr`, `tags`, `tagged`, `keys`, `vmsg`, `vfid`).
  - `ai_chat_memory`: includes `user_name`.
  - `ai_permanent_memory`: missing `uses`, `last_used`.
  - `challenges`: missing `target_participants`, `auto_draw_time` (and therefore `idx_challenges_st` awaits migration).
  - `user_daily_quota`: missing `motion_used`.
  - `agent_forged_tools`: missing `triggers`.
  - `pending_clarifications`: uses `context_summary`.
  - `cfg`: intentionally omits `core_decision_enabled` so tests verify Rust defaults it to `"off"`.
- **Req A Legacy Seed Rows**: Pre-seeds mixed User A (`ALPHA-777`) & User B group turns, legacy passive `role='group_chat'` chatter (`BETA-999`), `group_msg_archive` chatter (`GAMMA-555`), `ai_permanent_memory` across `pv`/`group_user`/`group`/`global`, and separate `ai_group_rules`.

---

## 5. Req A & Req B Acceptance Specifications

### Req A — Strict Memory Isolation & Zero Unrelated Group Chatter
- **A1 (Group Turn Isolation)**: In group `chat_id < 0`, `ai_chat_memory` queries strictly filter `WHERE chat_id = ? AND user_id = ?` with explicit `(user_id, user_name)`. User B's LLM prompt & reply MUST NOT contain User A's turns/facts.
- **A2 (Personal Memory Isolation)**: `scope = 'user'` facts are keyed strictly by `user_id`; `/memory` and `/resetai` for User A never read or delete User B's rows.
- **A3 (Zero Passive Chatter Ingestion)**: Unaddressed group messages (`is_message_addressed_to_bot == false`) produce `0` inserts into `ai_chat_memory` (`role='group_chat'` count == `0`), `ai_permanent_memory`, and `ai_memory`, and NEVER appear in `MockLlmServer` prompts.
- **A4 (Single Quoted Reply Context)**: When User B addresses the bot while replying to User A's message, ONLY that single replied-to message is passed ephemerally as `[پیام ریپلای‌شده از <نام>]` — surrounding group chatter is excluded, and the quoted message is never saved as User B's personal fact.
- **A5 (`ai_group_rules` Separation)**: Admin `/airule` lives strictly in `ai_group_rules(chat_id)` and is never modified by casual member chatter.

### Req B — ALL 9Router Skills Bundled & Exposed to Agent Core
- **B1 (Asset & Embedding Parity)**: `assets/skills/9router/` exists, contains non-empty `.md` files with zero secrets, and 100% of files on disk are embedded via `include_str!` in `src/skills_9router.rs` (`RouterSkill`, `all_skills`, `match_relevant_skills`, `get_skill`).
- **B2 (Agent Core Tool Wiring)**: `list_9router_skills` and `read_9router_skill` are registered in `CORE_TOOL_SPECS` and dispatched in `src/ai.rs`.
- **B3 (On-Demand Prompt Injection Without Bloat)**: 9Router-related queries match relevant skills / invoke tools; unrelated queries (e.g. math/weather) do NOT bloat prompts with full 9Router skill contents.
- **B4 (Boundary Safety)**: Unknown slugs and path traversal inputs (`../../etc/passwd`) return clean structured errors without reading the host filesystem.
- **B5 (Zero Non-Owner Secret Leakage)**: Non-owner 9Router skill requests never expose registered runtime secrets or internal env vars.

---

## 6. Complete 22-Item `PROJECT.md` Feature Inventory Coverage Matrix

Every one of the 22 Feature Inventory items from `PROJECT.md` is mapped explicitly across the 4 E2E tiers and `parity_checks.py`:

| # | `PROJECT.md` Feature Inventory Item | Tier 1 (Features) | Tier 2 (Boundaries) | Tier 3 (Pairwise) | Tier 4 (Workflows) | `parity_checks.py` |
|---:|---|---|---|---|---|---|
| 1 | Core Boot, 43 Env Vars, `./bot.db` Default & Hygiene | CWD `./bot.db` boot, env var aliases, `getMe`+`getUpdates` | Empty-string env override safety, missing optional dirs, `MTPROTO_OFF=1` | Boot + `cfg` overrides + `send_doc.py` hygiene | Legacy `bot.db` boot + failover + clean shutdown | `check_zero_secrets`, `check_git_hygiene` |
| 2 | 52-Table SQLite Schema + 22 Indexes + Migrations | Auto-migrate `legacy_pre_alter` DB, `core_decision_enabled="off"` | Re-run idempotent migrations twice, missing `warns_count`/`ocr` traps | Migrated DB + Group v2 + Req A memory reads | Full legacy Python `bot.db` upgrade & continuity | `check_sqlite_schema_parity`, `tables_and_indexes`, `config_defaults` |
| 3 | Dual Postgres TCP + Neon HTTPS + Multi-DB (`mdb_*`) + D1 (`d1bk_*`) | Neon `/sql` sync, D1 backup/restore, `db_active.json` | Neon 503 outage -> mirror failover, D1 401/500 handling | Multi-DB failover + Bot 2 live follow via `db_active.json` | Multi-DB outage -> mirror + D1 restore workflow | `tables_and_indexes` |
| 4 | Atomic Cluster Lease + Bot 2 Split-Brain Fix + `SIGTERM` + Bot 2 Supervisor | CAS `id=1` & `id=2` acquire/renew, `SIGTERM` release, Bot 2 spawn | Rival takeover blocked while fresh; Bot 2 unauthorized write blocked (`bot2_write_audit`) | Bot 1 + Bot 2 concurrent nodes + Neon→D1 lease fallback | 2-node cluster `SIGTERM` failover + Bot 2 split-brain proof | `daemons` |
| 5 | Upgraded Telegram Client (`tg.rs`) & Bot 1+2 API 10.x Parity | `sendMessage`, `editMessageText`, `sendWidget`, `sendRichMessage`, `sendChecklist`, `setMySettings` | 429 `retry_after`, 409 conflict, UTF-16 >4096 tag-balanced HTML split, PE 400 fallback | Bot 2 API 10.x + custom emoji fallback + long reply split | Multi-step interactive menu + rich/widget output workflow | `callbacks`, `slash_commands` |
| 6 | Background Daemons Framework & Static `musl` Build | Heartbeat, maintenance, sync loops start cleanly without panics | Rapid `SIGTERM` during daemon startup, zero orphan processes | Daemons + expired `temp_ghost_bans` cleanup + leader transition | Startup -> steady-state daemons -> `SIGTERM` clean exit | `daemons`, `check_static_musl_binary` |
| 7 | Routing Backbone, ~85 FSM States, 9 UI Hubs & Inline Mode | `/start`, 9 `ui_*_hub` menus, FSM entry + `/cancel`, `inline_query` | Invalid commands/callbacks, `/cancel` mid-FSM, malformed updates | FSM state + callback navigation + back-button recovery | Full user onboarding -> hub navigation -> inline query | `slash_commands`, `callbacks`, `fsm_states` |
| 8 | Group Management v2 (`gm2_*` / `v4m_*`) & Insult/Abuse Review | `/setup`, `/lock`, `/warn`, `/mute`, `/ban`, `/filter`, `/rank`, `g2:*` panel | 36 lock boundaries, `max_warns` punishment escalation, non-admin permission denial | Group locks + ranks + night lock + `abr::` abuse review | End-to-end group setup, moderation, rank, & filter workflow | `gm2_locks_and_ranks`, `callbacks` |
| 9 | Bot 2 Premium Completion | `/bot2`, `pep:` picker, `getCustomEmojiStickers`, `getStickerSet` | Unknown sticker set / custom emoji 400 graceful fallback | Bot 2 Premium + cluster lease `id=2` + `bot2_write_audit` | Bot 2 boot -> `pep:` customization -> decorated media/poll | `slash_commands`, `callbacks` |
| 10 | Super-Admin Panel & Maintenance CLI | `/admin`, 27-button `adm_*` menus, `/sysinfo`, `/dbs`, `/bugs`, `/corehealth` | Non-owner access denial on `/admin`, `/sh`, `/cat`, `/getfile` | Admin toggle (`status_ai=off`) + user command enforcement | Super-Admin maintenance toggle + broadcast + user review | `slash_commands`, `callbacks` |
| 11 | Challenges/Giveaways, Gamification, VIP/Quotas & Anonymous Messaging | `/challenge`, `/daily`, `/score`, `/top`, `/limits`, `/anon`, `/feedback` | Double daily claim blocked, quota cap exceeded, force-channel non-member denied | Giveaway + force-channel membership check + auto-draw | Full giveaway lifecycle & Anon inbox/reply/reset workflows | `slash_commands`, `callbacks`, `fsm_states` |
| 12 | Multiplayer Games & Fun Engine | `/xo`, `/c4`, `/rps`, `/nim`, `/dice`, `/quiz` (`sendPoll`) | Invalid moves, daily cap boundary, turn timeout, duplicate join | MP game win + `mp_game_stats` + daily score/streak | Full two-player game match + quiz + score leaderboard | `slash_commands`, `callbacks` |
| 13 | Market Completion & Keyless Info Tools (`#82–#88`) | Price/gold/FX queries, `/alert`, `/calc`, `/date`, `/qr`, `/tempmail`, `/gh` | Invalid math/SSRF URLs, malformed Jalali dates, alert threshold edges | Market `parse_conv` + price alert + 3D card generation | Market price board + alert creation + conversion workflow | `slash_commands`, `agent_tools` |
| 14 | MTProto 2GB Download/Upload Completion | Config flag & `MTPROTO_OFF=1` graceful fallback, split-ZIP path | Oversized upload boundary without MTProto, live `cfg` toggle | `MTPROTO_OFF` + local Bot API upload threshold + downloader | Large media fallback & split-ZIP delivery workflow | `daemons`, `slash_commands` |
| 15 | Full Media Downloaders & In-Process `rust_agent` Consolidation | `/yt` (`ytq_*`), `/ig`, `/music`, `/findfile`, `/zip`, `ftol_*` | SSRF private IP blocked (`127.0.0.1`/`169.254.169.254`), invalid URLs | Downloader + daily quota tracking + VIP override | Media URL -> quality picker -> quota accounting workflow | `slash_commands`, `callbacks`, `agent_tools` |
| 16 | Dynamic Persian RTL Engine & Creative/Video/PDF Studios | `/pdf`, `/pdftools`, `/gif`, `/compress` (`vcb:*`), RTL Persian card rendering | Empty/corrupt PDF/media inputs, very long RTL Persian strings | RTL Studio + `vcb:*` preset toggle + file delivery | Persian RTL Studio + PDF merge/split + compression workflow | `slash_commands`, `callbacks`, `agent_tools` |
| 17 | Sticker & GIF Library + Vault Channel + HTML5 Widgets | `/stickers`, `stolen_media` capture, `gl_*`/`gv_*`, `/widget` (`sendWidget`, `wgp:`) | Invalid/oversized widget HTML (>32KB / >4KB zlib / NUL) fallback to doc | Sticker collector + Neon sync + widget generation | Sticker/GIF vault search + HTML5 interactive widget workflow | `slash_commands`, `callbacks`, `agent_tools` |
| 18 | Multimodal AI Suite & Browser Automation | `/draw`, `/tts`, `/stt`, `/browse` (`sbr_*`), `/screenshot` | SSRF on `/browse`/`/screenshot`, empty prompts, engine health failover | Multimodal AI + quota limit + `core_decision_enabled="off"` | Interactive browser + multimodal AI prompt workflow | `slash_commands`, `callbacks`, `agent_tools` |
| 19 | Complete 112-Tool Agent Core v4.3 + Smart Intents + Bug Recorder | `/ai`, tool dispatch, `/corehealth`, `/coredecide`, `/bugs`, `smart_act_*` | Tool timeout/error recovery, unknown tool name, non-owner admin-tool block | Agent Core + `core_options` macro + `/bugs` error logging | Multi-turn Agent Core tool loop + Smart Intent execution | `agent_tools` (114), `config_defaults` |
| 20 | **Req A: Strict Memory Isolation & Zero Unrelated Group Chatter** | User A vs User B group isolation, `scope='user'`, single reply `[پیام ریپلای‌شده از ...]` | Rapid alternating group turns, bait secrets in unaddressed chatter, `/resetai` scope | Migrated legacy DB (with `group_chat` rows) + new group AI turns + `ai_group_rules` | Full multi-user group conversation + reply-to + isolation proof | `req_a_memory_static`, `check_sqlite_schema_parity` |
| 21 | **Req B: Bundle ALL 9Router Skills into Agent Core** | `list_9router_skills`, `read_9router_skill`, on-demand skill prompt injection | Unknown slug, `../../etc/passwd` traversal, zero bloat on unrelated query, non-owner secret guard | Req B 9Router skills + Req A isolated memory + secret scrubber | User 9Router routing/combo question -> tool call -> safe answer | `check_9router_skills_parity`, `agent_tools` |
| 22 | Multi-Agent Debugging, Parity Verification, Static `musl` Release & Cutover | `app.py` >=20KB `_PAYLOAD` + `os.execv` + SHA-256, `install.sh`, release notes hygiene | `<20KB` / syntax-broken `app.py` rejected, dynamic glibc binary rejected, forbidden AI names rejected | Static `musl` binary + `app.py` gate + zero-secret + full E2E pass | Complete release readiness & zero-downtime cutover verification | `check_static_musl_binary`, `check_app_py_gate`, `check_zero_secrets`, `check_no_ai_provider_names` |
