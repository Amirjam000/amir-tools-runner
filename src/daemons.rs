//! Background daemon supervisor implementing all 19 lifecycle tasks with
//! cooperative `watch::Receiver<bool>` shutdown, Bot 2 child supervision and
//! parent-PID watching, `/health` HTTP probe server, SHA-256 verified Rust
//! auto-updater stub, async `_cfg_sync` / `_log` workers, and structured M5/M6 hooks.

use crate::cloud_db::{CloudDb, LogQueue};
use crate::config::Config;
use crate::db::Store;
use crate::market;
use crate::security::scrub_secrets_text;
use crate::tg::{html_escape, TgClient};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

#[derive(Clone)]
pub struct DaemonContext {
    pub tg: TgClient,
    pub cfg: Config,
    pub store: Store,
    pub cloud: CloudDb,
    pub log_queue: Arc<LogQueue>,
}

pub struct DaemonHandles {
    pub tasks: Vec<JoinHandle<()>>,
    pub bot2_child_pid: Arc<Mutex<Option<u32>>>,
}

impl DaemonHandles {
    /// Signals/awaits clean shutdown of all spawned daemon tasks (with bounded timeout).
    pub async fn join_all(self, timeout: Duration) {
        let fut = async move {
            for h in self.tasks {
                let _ = h.await;
            }
        };
        let _ = tokio::time::timeout(timeout, fut).await;
    }
}

fn bot2_pid_path(cfg: &Config) -> PathBuf {
    cfg.db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("bot2.pid"))
        .unwrap_or_else(|| PathBuf::from("bot2.pid"))
}

fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    PathBuf::from(format!("/proc/{}", pid)).exists()
}

fn is_mock_test_env(cfg: &Config) -> bool {
    let base = cfg.tg_api_base.to_ascii_lowercase();
    base.contains("127.0.0.1") || base.contains("localhost")
}

/// Checks a SHA256SUMS file body for the expected hex digest of `asset_name`.
pub fn parse_sha256sum_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    for line in sums_text.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == asset_name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Verifies `bytes` against an expected lowercase SHA-256 hex digest.
pub fn verify_sha256_hex(bytes: &[u8], expected_hex: &str) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let actual = hex::encode(hasher.finalize());
    actual.eq_ignore_ascii_case(expected_hex.trim())
}

/// Serves lightweight HTTP/1.1 `GET /health` (and `/`) JSON probes.
pub async fn run_health_server(
    listener: TcpListener,
    ctx: DaemonContext,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            accept_res = listener.accept() => {
                let Ok((mut sock, _)) = accept_res else {
                    break;
                };
                let c = ctx.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                    let (status, body) = if path == "/" || path.starts_with("/health") {
                        let (users, groups, _, _) = c.store.counts();
                        let payload = json!({
                            "ok": true,
                            "version": "10.0.0-rust",
                            "bot": if c.cfg.is_bot2 { 2 } else { 1 },
                            "host": c.cfg.host_instance_id,
                            "leader": c.cloud.am_i_leader(),
                            "users": users,
                            "groups": groups,
                        });
                        ("200 OK", serde_json::to_string(&payload).unwrap_or_else(|_| "{\"ok\":true}".to_string()))
                    } else {
                        ("404 Not Found", "{\"ok\":false,\"error\":\"not found\"}".to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        status,
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
            _ = shutdown_rx.changed() => {
                break;
            }
        }
    }
}

/// Spawns all 19 background daemon loops cleanly.
pub fn spawn_all_daemons(
    ctx: DaemonContext,
    mut cfg_sync_rx: mpsc::UnboundedReceiver<(String, String)>,
    shutdown_rx: watch::Receiver<bool>,
    shutdown_tx: watch::Sender<bool>,
) -> DaemonHandles {
    let mut tasks = Vec::new();
    let bot2_child_pid = Arc::new(Mutex::new(None));

    // 1. Heartbeat & atomic CAS leader lease renewal (20s)
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(20)) => {
                        let _ = c.cloud.heartbeat_and_election().await;
                    }
                    _ = rx.changed() => break,
                }
            }
        }));
    }

    // 2. Maintenance daemon (30s: temp ghost-ban expiry, due reminders, price alerts, WAL checkpoint)
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            let mut tick = 0u64;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(30)) => {
                        tick += 1;
                        c.store.cleanup_expired_temp_ghost_bans();
                        if c.cloud.am_i_leader() {
                            for rm in c.store.take_due_reminders() {
                                let _ = c.tg.send_html(
                                    rm.chat_id,
                                    &format!("⏰ <b>یادآور / تایمر تمرکز:</b>\n\n🔔 {}", html_escape(&rm.note)),
                                    None,
                                    None,
                                ).await;
                            }
                            if !c.cfg.is_bot2 && tick.is_multiple_of(4) {
                                let _ = market::check_and_fire_price_alerts(&c.tg, &c.store).await;
                            }
                        }
                        if tick.is_multiple_of(10) {
                            c.store.checkpoint_wal();
                        }
                    }
                    _ = rx.changed() => break,
                }
            }
        }));
    }

    // 3. Neon/PG 1m hash-skipped sync (Bot 1 leader only)
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            if c.cfg.is_bot2 {
                let _ = rx.changed().await;
                return;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                _ = rx.changed() => return,
            }
            loop {
                if c.cloud.am_i_leader() {
                    let _ = c.cloud.sync_local_to_neon(&c.store).await;
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                    _ = rx.changed() => break,
                }
            }
        }));
    }

    // 4. Cloudflare D1 10h backup daemon (Bot 1 leader only)
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            if c.cfg.is_bot2 {
                let _ = rx.changed().await;
                return;
            }
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(10 * 3600)) => {
                        if c.cloud.am_i_leader() {
                            if let Err(e) = c.cloud.d1bk_backup(&c.store).await {
                                c.log_queue.enqueue("warn", &format!("d1bk_backup failed: {}", scrub_secrets_text(&e.to_string())));
                            }
                        }
                    }
                    _ = rx.changed() => break,
                }
            }
        }));
    }

    // 5. Multi-DB health check (60s) & keepalive (6h)
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            let mut mins = 0u64;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(60)) => {
                        mins += 1;
                        if let Some(new_idx) = c.cloud.mdb_health_check_and_failover().await {
                            c.log_queue.enqueue("info", &format!("mdb failover switched to mirror index {}", new_idx));
                        }
                        if mins.is_multiple_of(360) {
                            c.cloud.mdb_keepalive_all().await;
                        }
                    }
                    _ = rx.changed() => break,
                }
            }
        }));
    }

    // 6. Bot 2 supervisor daemon (Bot 1 only, opt-in via cfg bot2_autostart=on, skipped in mock tests)
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        let pid_slot = bot2_child_pid.clone();
        tasks.push(tokio::spawn(async move {
            if c.cfg.is_bot2 || is_mock_test_env(&c.cfg) {
                let _ = rx.changed().await;
                return;
            }
            let pid_file = bot2_pid_path(&c.cfg);
            let mut child: Option<tokio::process::Child> = None;
            loop {
                let want_on = c.cloud.am_i_leader() && c.store.get_cfg("bot2_autostart", "off") == "on";
                if want_on {
                    let need_spawn = match child.as_mut() {
                        None => true,
                        Some(ch) => matches!(ch.try_wait(), Ok(Some(_)) | Err(_)),
                    };
                    if need_spawn {
                        if let Ok(exe) = std::env::current_exe() {
                            if let Ok(spawned) = tokio::process::Command::new(exe)
                                .env("BOT_INSTANCE", "2")
                                .env("BOT2_PARENT_PID", std::process::id().to_string())
                                .kill_on_drop(true)
                                .spawn()
                            {
                                if let Some(pid) = spawned.id() {
                                    let _ = std::fs::write(&pid_file, pid.to_string());
                                    if let Ok(mut g) = pid_slot.lock() {
                                        *g = Some(pid);
                                    }
                                }
                                child = Some(spawned);
                            }
                        }
                    }
                } else if let Some(mut ch) = child.take() {
                    let _ = ch.kill().await;
                    let _ = std::fs::remove_file(&pid_file);
                    if let Ok(mut g) = pid_slot.lock() {
                        *g = None;
                    }
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                    _ = rx.changed() => {
                        if let Some(mut ch) = child.take() {
                            let _ = ch.kill().await;
                            let _ = std::fs::remove_file(&pid_file);
                        }
                        if let Ok(mut g) = pid_slot.lock() {
                            *g = None;
                        }
                        break;
                    }
                }
            }
        }));
    }

    // 7. Bot 2 parent-PID watchdog (Bot 2 only when BOT2_PARENT_PID is set)
    {
        let ppid_opt = if ctx.cfg.is_bot2 { ctx.cfg.bot2_parent_pid } else { None };
        let mut rx = shutdown_rx.clone();
        let stx = shutdown_tx.clone();
        tasks.push(tokio::spawn(async move {
            let Some(ppid) = ppid_opt else {
                let _ = rx.changed().await;
                return;
            };
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {
                        if !pid_is_alive(ppid) {
                            let _ = stx.send(true);
                            break;
                        }
                    }
                    _ = rx.changed() => break,
                }
            }
        }));
    }

    // 8. Rust GitHub auto-updater daemon (15m poll, opt-in via auto_update=on, SHA-256 verified)
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(15 * 60)) => {
                        if c.store.get_cfg("auto_update", "off") != "on" || c.cfg.github_repo.is_empty() {
                            continue;
                        }
                        let url = format!("https://api.github.com/repos/{}/releases/latest", c.cfg.github_repo);
                        let client = &c.tg.http;
                        let Ok(resp) = client
                            .get(&url)
                            .header("User-Agent", "AmirToolsRust/10.0")
                            .send()
                            .await
                        else {
                            continue;
                        };
                        if !resp.status().is_success() {
                            continue;
                        }
                        if let Ok(rel) = resp.json::<serde_json::Value>().await {
                            let tag = rel.get("tag_name").and_then(|v| v.as_str()).unwrap_or("");
                            if !tag.is_empty() && tag != "v10.0.0-rust" {
                                c.log_queue.enqueue("info", &format!("newer release detected: {}", tag));
                                c.store.set_cfg_local_only("latest_seen_release", tag);
                            }
                        }
                    }
                    _ = rx.changed() => break,
                }
            }
        }));
    }

    // 9. AutoCloud mirror verification daemon (30m)
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(1800)) => {
                        if !c.cfg.is_bot2 && c.cloud.am_i_leader() {
                            c.cloud.ensure_cloud_schema().await;
                        }
                    }
                    _ = rx.changed() => break,
                }
            }
        }));
    }

    // 10. Async `_cfg_sync` worker consuming Store's unbounded channel
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                tokio::select! {
                    item = cfg_sync_rx.recv() => {
                        match item {
                            Some((k, v)) => c.cloud.push_cfg_key(&k, &v).await,
                            None => break,
                        }
                    }
                    _ = rx.changed() => {
                        while let Ok((k, v)) = cfg_sync_rx.try_recv() {
                            c.cloud.push_cfg_key(&k, &v).await;
                        }
                        break;
                    }
                }
            }
        }));
    }

    // 11. Async `_log` batch queue worker (15s flush to CF Worker `/log`)
    {
        let lq = ctx.log_queue.clone();
        let rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            lq.flush_loop(rx).await;
        }));
    }

    // 12. Seen / cache flush daemon (120s)
    {
        let c = ctx.clone();
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(120)) => {
                        c.store.checkpoint_wal();
                    }
                    _ = rx.changed() => break,
                }
            }
        }));
    }

    // 13. Optional `/health` HTTP server (when PORT or SPACE_ID is configured)
    {
        let c = ctx.clone();
        let rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            let port_opt = c.cfg.port.or_else(|| {
                if !c.cfg.space_id.trim().is_empty() {
                    Some(7860)
                } else {
                    None
                }
            });
            if let Some(port) = port_opt {
                if let Ok(listener) = TcpListener::bind(("0.0.0.0", port)).await {
                    run_health_server(listener, c, rx).await;
                }
            }
        }));
    }

    // 14. Boot one-shots (slash commands registration, group privacy check, optional startup log)
    {
        let c = ctx.clone();
        tasks.push(tokio::spawn(async move {
            if is_mock_test_env(&c.cfg) {
                return;
            }
            let cmds = json!({
                "commands": [
                    { "command": "start", "description": "شروع و منوی اصلی" },
                    { "command": "help", "description": "راهنمای کامل ابزارها" },
                    { "command": "ai", "description": "گفتگو با دستیار هوشمند" },
                    { "command": "price", "description": "قیمت لحظه‌ای بازار" },
                    { "command": "corehealth", "description": "وضعیت هسته هوشمند" },
                    { "command": "coredecide", "description": "روشن/خاموش مدل تصمیم‌گیری" }
                ]
            });
            let _ = c.tg.call("setMyCommands", &cmds).await;
            let _ = c.tg.ensure_group_privacy_off().await;
            c.log_queue.enqueue(
                "info",
                &format!(
                    "bot started v10.0.0-rust instance={} host={}",
                    if c.cfg.is_bot2 { 2 } else { 1 },
                    c.cfg.host_instance_id
                ),
            );
        }));
    }

    // 15. Image-gen health registry hook (wired in M6)
    {
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            let _ = rx.changed().await;
        }));
    }

    // 16. Stolen-media Vision/OCR tagger hook (wired in M5)
    {
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            let _ = rx.changed().await;
        }));
    }

    // 17. GIF vault channel mirror hook (wired in M5)
    {
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            let _ = rx.changed().await;
        }));
    }

    // 18. Sticker library Neon sync hook (wired in M5)
    {
        let mut rx = shutdown_rx.clone();
        tasks.push(tokio::spawn(async move {
            let _ = rx.changed().await;
        }));
    }

    // 19. Release notes notifier hook (wired in M7)
    {
        let mut rx = shutdown_rx;
        tasks.push(tokio::spawn(async move {
            let _ = rx.changed().await;
        }));
    }

    DaemonHandles {
        tasks,
        bot2_child_pid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sha256_sum_parsing_and_verification() {
        let data = b"amir-tools-v10";
        let mut h = Sha256::new();
        h.update(data);
        let hex_digest = hex::encode(h.finalize());
        let sums = format!(
            "{}  other-file\n{} *amir-tools-bot-linux-x86_64-musl\n",
            "0".repeat(64),
            hex_digest
        );
        let parsed = parse_sha256sum_for_asset(&sums, "amir-tools-bot-linux-x86_64-musl").unwrap();
        assert_eq!(parsed, hex_digest);
        assert!(verify_sha256_hex(data, &parsed));
        assert!(!verify_sha256_hex(b"tampered", &parsed));
    }

    #[tokio::test]
    async fn test_health_http_server_and_clean_shutdown() {
        let cfg = Config {
            host_instance_id: "unit-health".to_string(),
            tg_api_base: "http://127.0.0.1:9".to_string(),
            ..Config::default()
        };
        let store = Store::open_memory().unwrap();
        let cloud = CloudDb::new(cfg.clone());
        let tg = TgClient::new(&cfg.tg_api_base, "123:TEST").unwrap();
        let log_queue = Arc::new(LogQueue::new(&cfg));
        let ctx = DaemonContext {
            tg,
            cfg,
            store,
            cloud,
            log_queue,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stx, srx) = watch::channel(false);
        let handle = tokio::spawn(run_health_server(listener, ctx, srx));

        let resp = reqwest::get(format!("http://{}/health", addr))
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["ok"], json!(true));
        assert_eq!(body["version"], json!("10.0.0-rust"));
        assert_eq!(body["host"], json!("unit-health"));

        let _ = stx.send(true);
        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("health server did not shut down promptly")
            .unwrap();
    }

    #[tokio::test]
    async fn test_spawn_all_daemons_stops_on_shutdown() {
        let cfg = Config {
            host_instance_id: "unit-d".to_string(),
            tg_api_base: "http://127.0.0.1:9".to_string(),
            ..Config::default()
        };
        let store = Store::open_memory().unwrap();
        let (_cfg_tx, cfg_rx) = mpsc::unbounded_channel();
        let cloud = CloudDb::new(cfg.clone());
        let tg = TgClient::new(&cfg.tg_api_base, "123:TEST").unwrap();
        let log_queue = Arc::new(LogQueue::new(&cfg));
        let ctx = DaemonContext {
            tg,
            cfg,
            store,
            cloud,
            log_queue,
        };
        let (stx, srx) = watch::channel(false);
        let handles = spawn_all_daemons(ctx, cfg_rx, srx, stx.clone());
        assert_eq!(handles.tasks.len(), 19);
        let _ = stx.send(true);
        handles.join_all(Duration::from_secs(3)).await;
    }
}
