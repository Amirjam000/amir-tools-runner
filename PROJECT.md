# Project: amir-tools-runner (Hybrid Python Core + Persistent Rust Accelerator v10.0.0-hybrid)

## Architecture
- **Approved Architecture (User pivot 2026-12-25)**: Inspired by `erkamyaman/rust-anything` and `jlevy/rust-porting-playbook`, **Python (`host_bot_engine.py` → compiled into `app.py`)** remains the full-featured orchestrator (all 280+ commands, 390+ callbacks, 85 FSM states, 112+ tools, Playwright, PDF, yt-dlp, Instagram 6-tier, 11 Iranian music scrapers), while **Rust (`amir_tools_bot --accel-server <unix_sock>`, static `x86_64-unknown-linux-musl`)** runs as a persistent local Unix Domain Socket accelerator daemon (`<0.3ms` RTT, zero fork overhead, transparent Python fallback on failure).
- **All Active User Requirements**:
  - **Req A — Complete Memory System Fix**: Strict per-user isolation `(chat_id, user_id)` in groups; ZERO passive `'group_chat'` ingestion into `ai_chat_memory`; explicit ephemeral `[پیام ریپلای‌شده از <نام>]` quoted reply context; separate `ai_group_rules`.
  - **Req B — ALL 10 9Router Skills Bundled**: Embedded via `include_str!` (`assets/skills/9router/` + `src/skills_9router.rs`) and accessible from both Rust and Python (`list_9router_skills` / `read_9router_skill` + on-demand prompt injection, zero bloat, non-owner secret redaction).
  - **Antigravity CLI (`agy`)**: Strictly image generation & editing ONLY (`src/agy_image.rs` + `agy_generate_image_media_only`). NEVER used for text/LLM chat.
  - **Muse2API (`muse`)**: Strictly image (`muse-image-2.0`) & video (`muse-video-2.0`) generation ONLY (`src/muse_media.rs` + `muse_generate_*_media_only`). NEVER used for text/LLM chat.
  - **Guest Mode v2 & Live AI Inline Mode (`@bot_username + text`)**: Upgraded in BOTH Rust (`src/guest_inline.rs`) and Python (`host_bot_engine.py`): sub-second fast tools, prefix shortcuts (`ai:`, `tr:`, `s:`, `rw:`, `img:`, `calc:`, `p:`), LIVE AI editing via `chosen_inline_result` + `inline_message_id` + `inl_go:`/`inl_regen:`/`inl_short:`/`inl_more:`, `copy_text`, Bot 2 Iranian Premium Emojis, and `?start=inl_<tok>`/`?start=gst_<tok>` continuation.
  - **Approved Decisions**: `core_decision_enabled` default = `"off"` in BOTH Python and Rust; `send_doc.py` deleted; `.gitignore` ignores `host_bot_engine.py`, `host_bot_engine_334642b.py`, `.agents/`, `target/`, `dist/`.

## Code Layout
```
/home/antigravity/amir-tools-runner/
├── Cargo.toml                 # Single Rust crate `amir_tools_bot` (v10.0.0), pure-Rust deps for static musl
├── Cargo.lock
├── .gitignore                 # Ignores target/, *.db*, host_bot_engine.py, host_bot_engine_334642b.py, .agents/
├── PROJECT.md                 # Living project index (this file)
├── TEST_INFRA.md              # E2E Testing Track design & inventory
├── TEST_READY.md              # E2E Testing Track completion signal
├── app.py                     # Dual-mode >=20KB bootstrapper (SHA-256 static musl download + os.execv + _PAYLOAD fallback)
├── install.sh                 # Updated VPS installer (downloads static musl binary + systemd ExecStart)
├── assets/
│   ├── banners/               # 36 heritage 3D market assets (embedded via include_bytes!)
│   ├── fonts/                 # Vazirmatn-Regular.ttf & Vazirmatn-Bold.ttf (embedded via include_bytes!)
│   └── skills/9router/        # ALL skills fetched from decolua/9router (embedded via include_str!)
├── e2e_tests/                 # Opaque-box E2E + Parity test suite (owned by E2E Track)
└── src/
    ├── lib.rs                 # Shared library exports for unit/integration tests
    ├── main.rs                # Entrypoint, SIGTERM/SIGINT graceful shutdown, polling loop
    ├── config.rs              # All 43 Python env var aliases, ./bot.db CWD default, Bot 1/2 config
    ├── security.rs            # Secret scrubbing, SSRF guard, file inspection, GH path validation
    ├── db.rs                  # All 52 SQLite tables, 22 indexes, idempotent ALTER migrations, strict memory isolation queries
    ├── cloud_db.rs            # Dual driver (tokio-postgres TCP + Neon HTTPS), atomic CAS leader lease (Bot 1+2 fixed), D1 fallback, mdb_* failover + db_active.json, d1bk_*, async cfg/log queues
    ├── tg.rs                  # Bot API 9.x/10.x client, retry/429, UTF-16 tag-balanced tg_html_split, all Update/Message fields, Bot 1+2 parity, sendWidget, ChatActionPulse, tidy_inline_rows, tg_html_to_rich
    ├── daemons.rs             # All 19 background daemons (Heartbeat, Maintenance, Neon 1m, D1 10h, MultiDb, Bot2Supervisor, Bot2ParentWatch, Rust AutoUpdater, AutoCloud, Log/Cfg workers, ImageHealth, SmTag, GifVault, SeenFlush, ReleaseNotes, optional /health HTTP)
    ├── state_machine.rs       # All ~85 interactive FSM user states + /cancel
    ├── ui_hubs.rs             # All 9 categorized inline menu hubs + rich Inline Mode
    ├── router_cmd.rs          # All ~280+ slash commands & Persian triggers
    ├── router_cb.rs           # All ~390+ callback branches across 10 routers
    ├── router_media.rs        # Full h_media handler (photo/video/voice/audio/doc/sticker/gif/video_note)
    ├── group_v2.rs            # All 36 GM2 locks, 5 punishments, flood/night/bio/anti-attack/force-add/force-channel, 7-tier ranks, welcome/service, replies, stats, rules, titles, /gmem, /groupdump, g2:*/v4m:* panels, PV panel, approval, insult/abuse abr::
    ├── spam.rs                # Global anti-spam temp ghost-ban engine
    ├── premium.rs             # Bot 2 Premium emojis (6 Iranian packs, pep: picker, getCustomEmojiStickers, getStickerSet, pe_decorate_poll/media) + Bot 1+2 API 10.x features
    ├── admin.rs               # 27-button Super-Admin panel (~115 callbacks, 14 toggles), broadcasts, /sh (vt100), /dbs, /bugs, /sysinfo, /getfile, /cat, host/updater/D1/AI/YT/IG/user/VIP/appeal/feedback/challenge management
    ├── social.rs              # Challenges/Giveaways + channel membership + auto-draw, Mashti ranks, atomic daily bonus/streak, /score, /top, VIP/quotas/limits, profile/bookmarks/prefs/analytics/onboarding, full Anon inbox/reply/reset, feedback reply
    ├── games.rs               # Multiplayer ttt/c4/rps(Bo3)/nim(21) + AI + timers + daily cap + mp_game_stats, dice/coin, native quiz polls + AI infinite quiz, riddles, spin wheel
    ├── market.rs              # Nobitex/TGJU/KuCoin/Gate + TGJU Gold Coins (sekee/sekeb/nim/rob/gerami) + Fragment TG Premium + spread/bubble + alerts + parse_conv + synthetic candle fallback
    ├── banner_art.rs          # 3D Multi-Era Heritage Market Price Cards compositor (embedded assets)
    ├── banner_atlas_meta.rs   # Pre-baked glyph/sprite metadata
    ├── innovations.rs         # Jalali (bidirectional), safe math, bill split, loan, unit convert, weather, news, wiki, ip, qr gen, daily digest, hafez fal, abjad
    ├── info_tools.rs          # Keyless #82-#88 (forecast, AQI, prayer times, world time, earthquakes, dictionary, FX), full TempMail (create/inbox/read), QR reader (rqrr), public TG channel reader (t.me/s/), full GitHub (#81), net tools (ping/dns/port/http from rust_agent)
    ├── mtproto.rs             # grammers-client >50MB upload + >20MB download (mtproto_download_file), ffmpeg thumb, progress callbacks, 44MB split-ZIP fallback, live cfg toggles
    ├── dl_yt.rs               # Supercharged YouTube (cookies/proxy/JS runtimes/SaveNow+Piped cloud fallback/quality picker ytq_*)
    ├── dl_ig.rs               # 6-tier Instagram resolver + carousels + profile/reels + IG music finder
    ├── dl_music.rs            # 11 Iranian music site scrapers + YT fallback
    ├── dl_web.rs              # In-process rust_agent FileHunter + streaming downloader + Aparat/HTML video extractor + File-to-Link + Batch-ZIP
    ├── rtl_studio.rs          # Dynamic Persian RTL engine (cosmic-text + tiny-skia + embedded Vazirmatn), gif_studio, fgif meme maker, watermark, visual podcast, motion graphics
    ├── media_ops.rs           # FFmpeg 4-preset video compressor + vcb:* buttons + video splitter + media-to-GIF
    ├── pdf_tools.rs           # Styled Persian PDF (Chromium + pure-Rust fallback) + /pdftools (merge/split/img2pdf/extract/compress/pdftoppm/QA)
    ├── sticker_vault.rs       # stolen_media collector + Neon sync + Vision/OCR tagger + gl_* semantic search + gv_* vault channel mirror/importer/keyword auto-GIF + /stickers
    ├── widgets.rs             # Bot API 10.4 sendWidget + LLM HTML Widget & HTML5 Game generator
    ├── media_ai.rs            # Multi-engine image gen + auto-hide health registry + prompt choice, Vision & video 2x2 storyboard, Gemini+Edge WS TTS, Whisper/Gemini STT, HD upscale, image edit, AI music + Persian sung songs
    ├── browser.rs             # Headless Chromium CLI/CDP + HTTP DOM fallback for /screenshot, multi-shot, interactive site browser (sbr_*), browser_agent, Iranian platform search (Digikala/Torob/Divar)
    ├── skills_9router.rs      # Embedded ALL decolua/9router skills registry + matcher + secret-safe Agent Core tools
    └── ai.rs                  # Agent Core v4.3 (core_decision_enabled default "off"), ALL 112 canonical tools + 9Router skill tools, STRICT isolated MEM3/memory (Req A), continuation loop, Self-Made Options/Macros, Internal KB, Short-Term State, Shadow Compare, 38 Smart Intents, Bug Recorder (/bugs)
```

## Feature Inventory
Every Survey feature (all 38 AST sections of `host_bot_engine.py`) + User Requirements A & B assigned to a milestone (zero unassigned):

| # | Feature | Description | Milestone | Source |
|---:|---|---|---|---|
| 1 | Core Boot, 43 Env Vars, `./bot.db` Default & Hygiene | All 43 Python env var aliases, CWD `./bot.db`/`./bot_b2.db` compat, `send_doc.py` cleanup, `.gitignore` `.agents/` & backup snapshot | M1 | survey (S1, Infra) |
| 2 | 52-Table SQLite Schema + 22 Indexes + Migrations | Complete 52-table DDL, all 22 indexes, idempotent `ALTER TABLE` startup upgrade for live Python `bot.db`, `core_decision_enabled` default `"off"` | M1 | survey (S4, S7, Infra) |
| 3 | Dual Postgres TCP + Neon HTTPS + Multi-DB (`mdb_*`) + D1 (`d1bk_*`) | `tokio-postgres-rustls` + Neon `/sql`, 11-table sync, 8-table boot pull, `db_active.json`, failover, keepalive, union-restore, D1 backup/restore/export, async `_cfg_sync`/`_log` queues | M1 | survey (S4, S5, S34, Infra) |
| 4 | Atomic Cluster Lease + Bot 2 Split-Brain Fix + `SIGTERM` + Bot 2 Supervisor | Parameterized `bot2_write_blocked` fix, CAS `LEADER_LEASE_SQL` Neon→D1 (`id=2` fixed), `SIGTERM` lease release, `Bot2Supervisor` & `Bot2ParentWatch`, node health monitor & 1-click switch | M1 | survey (S6, S35, Infra) |
| 5 | Upgraded Telegram Client (`tg.rs`) & Bot 1+2 API 10.x Parity | HTTP/429 retry, UTF-16 HTML-tag-balanced `tg_html_split`, all `Update`/`Message` fields (`edited_message`, `channel_post`, `my_chat_member`, `poll`, `widget_query`, etc.), fix `is_bot2` gating bug, `ChatActionPulse`, `tidy_inline_rows`, `tg_html_to_rich`, `ai_link_buttons_kb`, `sendWidget` | M1 | survey (S2, S3, P1) |
| 6 | Background Daemons Framework & Static `musl` Build | All 19 daemon loops (stubs wired to real implementations per M2–M6), optional `/health` HTTP server, static `x86_64-unknown-linux-musl` compilation verified | M1 | survey (Infra) |
| 7 | Routing Backbone, ~85 FSM States, 9 UI Hubs & Inline Mode | `router_cmd.rs` (~280+ cmds), `router_cb.rs` (~390+ branches across 10 routers), `router_media.rs` (`h_media`), `state_machine.rs` (~85 states + `/cancel`), `ui_hubs.rs` (9 hubs + rich Inline Mode) | M2 | survey (S28, S30, S31, S34, S35, P1) |
| 8 | Group Management v2 (`gm2_*` / `v4m_*`) & Insult/Abuse Review | All 36 locks, real badwords, 5 punishment modes, flood/night/bio/anti-attack/min-max/force-add/force-channel, 7-tier ranks, welcome/service, replies, stats, rules, titles, `/gmem`, `/groupdump`, `g2:*`/`v4m:*`/PV panels, approval, `abr::` | M2 | survey (S29, S32, P1) |
| 9 | Bot 2 Premium Completion | `/bot2`, `pep:` 24-variant picker, `getCustomEmojiStickers`, `getStickerSet` validation, `pe_decorate_poll`/`pe_decorate_media` | M2 | survey (S35, P1) |
| 10 | Super-Admin Panel & Maintenance CLI | 27-button panel (~115 callbacks), 14 feature/maintenance toggles, broadcasts, user/VIP/appeal/feedback/challenge review, hosts/deploy/updater/D1/AI/YT/IG menus, `/sh` (`vt100`), `/dbs`, `/bugs`, `/sysinfo`, `/getfile`, `/cat` | M2 | survey (S6, S7, S8, S17, S24, S30, S38, P1) |
| 11 | Challenges/Giveaways, Gamification, VIP/Quotas & Anonymous Messaging | Giveaway wizard + mandatory channel check + auto-draw, Mashti ranks, atomic daily bonus/streak, `/score`/`/top`, VIP/quotas/`/limits`, profile/bookmarks/prefs/analytics/onboarding, full Anon inbox/reply/media/reset, feedback reply | M3 | survey (S8, S9, S11, S28, S33, P2) |
| 12 | Multiplayer Games & Fun Engine | `ttt`, `c4`, `rps` Bo3 duel, `nim` 21 + AI + timers + daily cap + `mp_game_stats`, native `sendDice` + `sendPoll(quiz)` + AI infinite quiz, riddles, daily spin wheel | M3 | survey (S2, S15, S29, P2) |
| 13 | Market Completion & Keyless Info Tools (`#82–#88`) | TGJU Gold Coins (`sekee`/`sekeb`/`nim`/`rob`/`gerami`), Fragment TG Premium prices, `parse_conv`, synthetic candle fallback, Forecast/AQI/Prayer/WorldTime/Earthquakes/Dictionary/FX, full TempMail (`create`/`inbox`/`read`), QR reader (`rqrr`), public TG channel reader (`t.me/s/`), full GitHub (`#81`), bidirectional Jalali, net tools (`ping`/`dns`/`port`/`http`) | M3 | survey (S11, S19, S22, S25, S28, P2) |
| 14 | MTProto 2GB Download/Upload Completion | `mtproto_download_file` (>20MB incoming downloads), `ffmpeg` video thumbnail extraction, progress callbacks, 44MB split-ZIP fallback, runtime `cfg` toggles | M4 | survey (S10, P1) |
| 15 | Full Media Downloaders & In-Process `rust_agent` Consolidation | Supercharged YouTube (cookies/proxy/JS/SaveNow+Piped/quality picker `ytq_*`), 6-tier Instagram + profile/reels + IG music finder, 11 Iranian music sites + YT fallback, in-process FileHunter (`rust_agent` folded into `src/`), Aparat/HTML video extractor, File-to-Link (`ftol_*`), Batch-ZIP | M4 | survey (S16, S17, S18, S21, S27, P1, P2) |
| 16 | Dynamic Persian RTL Engine & Creative/Video/PDF Studios | Pure-Rust `cosmic-text` + `tiny-skia` + embedded `Vazirmatn`, `gif_studio`, `fgif_*` meme maker, watermark, FFmpeg 4-preset video compressor (`vcb:*`) + splitter, visual podcast, motion graphics, Styled Persian PDF (Chromium + pure-Rust fallback) + `/pdftools` (`lopdf`/`pdf-extract`/`gs`/`qpdf`/`pdftoppm`) | M5 | survey (S9, S16, S21, S24, P1, P2) |
| 17 | Sticker & GIF Library + Vault Channel + HTML5 Widgets | `stolen_media` collector + Neon sync + Vision/OCR tagger + `gl_*` semantic search + PV reactions + `gv_*` vault channel mirror/importer/keyword auto-GIF (`/gifvault`/`/gifimport`/`/gifrebuild`/`/stickers`), Bot API 10.4 `sendWidget` + HTML5 game generator (`wgp:`) | M5 | survey (S35, S36, P1, P2) |
| 18 | Multimodal AI Suite & Browser Automation | Multi-engine Image Gen (CF FLUX/Agnes/Horde/Pollinations/HF/Router) + auto-hide health registry + prompt choice, Vision & 2×2 video storyboard, Neural TTS (Gemini + Edge WS), STT (Gemini + Whisper), HD Upscale, AI Image Edit, AI Music + Persian sung songs, Headless Chromium CLI/CDP + HTTP DOM fallback for `/screenshot`, `/browse` (`sbr_*`), `browser_agent`, Digikala/Torob/Divar search | M6 | survey (S13, S14, S18, S20, S22, S25, S33, P2) |
| 19 | Complete 112-Tool Agent Core v4.3 + Smart Intents + Bug Recorder | Wire all 112 canonical tools into `CORE_TOOL_SPECS`, LLM continuation loop, Self-Made Options/Macros (`core_opt_*`), Internal KB (`core_knowledge`), Short-Term State, Shadow Compare, 38 Smart Intents (`smart_act_*`) + `[PROPOSE_ACTION]`, `/bugs` Bug Recorder | M6 | survey (S12, S15, S23, S26, S37, S38, P2) |
| 20 | **Req A: Strict Memory Isolation & Zero Unrelated Group Chatter** | Strict `(chat_id, user_id)` group turn isolation + `scope='user'` strictly by `user_id`; zero passive ingestion/injection of unaddressed group messages; explicit single-message `[پیام ریپلای‌شده از <نام>]` quoted context; separate `ai_group_rules`; dedicated unit + E2E tests | M1 (DB layer) + M6 (AI/MEM3 layer) + E2E | ORIGINAL_REQUEST (`2026-12-25`) |
| 21 | **Req B: Bundle ALL 9Router Skills into Agent Core** | Sparse-clone all `skills/` from `https://github.com/decolua/9router`, embed via `include_str!` in `assets/skills/9router/` + `src/skills_9router.rs`, on-demand skill matching + `list_9router_skills`/`read_9router_skill` Agent Core tools, secret-leak guard, unit + E2E tests | M6 + E2E | ORIGINAL_REQUEST (`2026-12-25`) |
| 22 | Multi-Agent Debugging, Parity Verification, Static `musl` Release & Zero-Downtime Cutover | E2E Tiers 1–4 pass, Tier 5 Adversarial Hardening, `cargo test`, `cargo clippy -D warnings`, static `x86_64-unknown-linux-musl` build, `app.py` `>=20KB` bootstrapper, updated `install.sh`, zero-secret & forensic audit, git push `main` + GitHub Release `v10.0.0-rust` | M7 | plan_fa.md + ORIGINAL_REQUEST |

## Milestones
| # | Name | Scope | Dependencies | Status |
|---:|---|---|---|---|
| E2E | E2E & Parity Testing Track | Opaque-box E2E harness (`e2e_tests/`), Mock Telegram/Neon/D1 servers, Python `bot.db` fixture, Tiers 1–4 tests, `TEST_INFRA.md` & `TEST_READY.md` | none | IN_PROGRESS (`eca9dbe896959243039d4bc480663873`) |
| M1 | Core, 52-Table DB, Multi-DB/D1, Atomic Cluster/Bot2, `tg.rs` & Static `musl` | Foundation infra + P0 fixes + Req A DB/AI isolation + Req B ALL 10 9Router skills + `agy_image.rs` (image-only) + `muse_media.rs` (image/video-only) + `core_decision_enabled="off"` + `send_doc.py` cleanup + `.gitignore` | none | DONE (`64/64` tests, `clippy -D warnings` 0 warnings, static `musl` 22MB, `28/28` E2E self-harness) |
| M2 | Routing Backbone, 85 FSM States, 9 Hubs, Group v2, Bot 2 Premium & Super-Admin | Complete routing, Group Management v2 (36 locks/7 ranks), Bot 2 interactive premium, 27-button Super-Admin panel | M1 | IN_PROGRESS (Part 1 DONE: `group_v2.rs`, `premium.rs`, `admin.rs`; Part 2: `state_machine.rs`, `ui_hubs.rs`, `router_*`) |
| M3 | Social/Challenges, Gamification/Quotas, Anon Chat, Games, Market & Info Tools | Giveaways, streaks/VIP/limits, Anon inbox/reply, 4 MP games, TGJU coins/Fragment/`parse_conv`, `#82–#88`/TempMail/QR/GH/net | M2 | PLANNED |
| M4 | MTProto 2GB Completion & Full Media Downloaders + `rust_agent` Fold | `mtproto_download_file` (>20MB) + thumbs + Split-ZIP, YT/IG 6-tier/11 Iranian music sites/FileHunter/Aparat/File-to-Link/Batch-ZIP | M2 | PLANNED |
| M5 | Dynamic Persian RTL Studio, Video/PDF Suites, Widgets & Sticker/GIF Vault | `cosmic-text`+`tiny-skia`+`Vazirmatn`, `gif_studio`/`fgif`/podcast/motion/`vcb:*`/PDF suite, `sendWidget`/HTML5 games, `stolen_media`/`gl_*`/`gv_*` | M4 | PLANNED |
| M6 | Multimodal AI, Browser Automation, Complete 112 Tools, Req A Memory Fix & Req B 9Router Skills | ImageGen/Vision/TTS/STT/Upscale/Edit/Music, Chromium CDP+DOM browser, 112 tools + MEM3 isolated memory (Req A DONE) + ALL 9Router skills (Req B DONE) + `/bugs` | M3, M5 | PLANNED |
| M7 | Final Milestone: E2E Tiers 1–4, Tier 5 Adversarial Hardening, Static `musl` Release & Cutover | 100% E2E pass, Tier 5 adversarial Challengers, `clippy -D warnings`, static `musl` binary, `app.py` bootstrapper, `install.sh`, GitHub `main` + `v10.0.0-rust` Release | M6, E2E | PLANNED |

## Interface Contracts

### `db.rs` ↔ `ai.rs` / `group_v2.rs` / `router_*` (Strict Memory Isolation Contract — Req A)
- `Store::save_ai_chat_turn(chat_id: i64, user_id: i64, sender_name: &str, role: &str, content: &str)`: MUST store `(chat_id, user_id, sender_name, role, content, ts)`. In groups (`chat_id < 0`), queries MUST filter `WHERE chat_id = ?1 AND user_id = ?2` (NEVER `WHERE chat_id = ?1` across all users!).
- `Store::get_ai_chat_history(chat_id: i64, user_id: i64, limit: usize) -> Vec<AiTurn>`: Returns ONLY turns belonging to `(chat_id, user_id)` with explicit `(user_id, sender_name)` attribution.
- `Store::save_permanent_memory(user_id: i64, scope: &str, fact: &str, ...)`: Personal facts MUST use `scope = "user"` strictly keyed by `user_id`. Group rules live strictly in `ai_group_rules(chat_id)` and NEVER mix with user memories.
- `is_message_addressed_to_bot(msg: &Message, bot_username: &str, bot_id: i64) -> bool`: In group chats (`chat_id < 0`), AI memory MUST NEVER ingest messages where this returns `false`. When a user invokes the bot with `reply_to_message`, ONLY that single replied-to message is passed as ephemeral quoted context `[پیام ریپلای‌شده از <نام>]` and is NEVER saved as another user's memory.

### `skills_9router.rs` ↔ `ai.rs` (Req B)
- `pub struct RouterSkill { pub slug: &'static str, pub title: &'static str, pub summary: &'static str, pub keywords: &'static [&'static str], pub content: &'static str }`
- `pub fn all_skills() -> &'static [RouterSkill]`
- `pub fn match_relevant_skills(query: &str, max_results: usize) -> Vec<&'static RouterSkill>`
- `pub fn get_skill(slug_or_name: &str) -> Option<&'static RouterSkill>`
- Exposed in `CORE_TOOL_SPECS` as `list_9router_skills` and `read_9router_skill`, plus lightweight dynamic prompt injection ONLY when `match_relevant_skills(user_query)` matches (zero prompt bloat on unrelated queries; strict secret scrubbing for non-owners).

### `cloud_db.rs` ↔ `daemons.rs` / `main.rs`
- `CloudDb::bot2_write_blocked(sql: &str, params: &[serde_json::Value]) -> bool`: Inspects BOTH SQL literals AND bound parameters (`params.first()` integer == `2`) for `cluster_leader` operations; permits Bot 2 to acquire, renew, mirror (Neon + D1), and release `id = 2` while blocking all non-leader writes on Bot 2.
- `CloudDb::acquire_or_renew_leader_atomic(bot_instance: i32) -> Result<LeaderLeaseResult>`: Atomic CAS `INSERT ... ON CONFLICT (id) DO UPDATE ... WHERE leader_id = excluded.leader_id OR last_heartbeat < $cutoff RETURNING leader_id` with Neon → D1 fallback and `2 * TTL` standby grace.
- `CloudDb::release_leadership(bot_instance: i32)`: Invoked on BOTH `SIGINT` and Unix `SIGTERM`.

### `app.py` / `install.sh` ↔ Compiled Static Binary (`amir-tools-bot-linux-x86_64-musl`)
- Binary target: `x86_64-unknown-linux-musl` (`ldd` reports `statically linked` / not a dynamic executable).
- Default DB paths: `./bot.db` (Bot 1) and `./bot_b2.db` (Bot 2) in CWD unless overridden by `DB_PATH`/`DATA_DIR`, auto-migrating any existing Python `bot.db`.
- `app.py` size `>= 20,000` bytes, contains `_PAYLOAD` fallback, passes `python3 -m py_compile app.py`, downloads & SHA-256-verifies static binary from GitHub Release, and executes `os.execv("./amir_tools_bot", ...)` in-place on the same PID.

### Offline E2E Testing Endpoint Overrides (`config.rs` / `cloud_db.rs` / `ai.rs` ↔ `e2e_tests/`)
- `TG_API_BASE` / `BOT_API_URL`: Overrides Telegram Bot API base URL (defaults to `https://api.telegram.org`).
- `NEON_HTTP_URL`: Optional override for Neon HTTPS `/sql` endpoint (e.g., `http://127.0.0.1:<port>/sql`) so M7 can run 100% offline CAS lease & Neon→D1 failover E2E tests.
- `D1_API_BASE` / `CF_API_BASE`: Optional override for Cloudflare D1 API base URL (defaults to `https://api.cloudflare.com`).
- `AI_API_BASE` / `OPENAI_API_BASE`: Optional override for upstream LLM base URL (M6) so M7 can run 100% offline Mock LLM E2E verification of Req A (exact prompt inspection proving zero cross-user / unrelated group chatter leakage) and Req B (9Router skill prompt injection & tool calls).
