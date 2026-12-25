//! Hardened Web Search, GitHub Explorer, Ephemeral Temp-Mail, SSRF-safe File
//! Downloader, and isolated `yt-dlp` media downloader (cookie work copy kept in
//! a separate temp dir and never uploaded!).

use crate::config::Config;
use crate::security::{inspect_file_security, parse_gh_repo, safe_gh_path, sanitize_filename, validate_safe_external_url};
use crate::tg::{html_escape, TgClient};
use anyhow::{Context, Result};
use futures_util::StreamExt;
use scraper::{Html, Selector};
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub async fn ddg_search(http: &reqwest::Client, query: &str, max: usize) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let url = format!("https://html.duckduckgo.com/html/?q={}", urlencoding::encode(query));
    let Ok(r) = http.get(&url).timeout(Duration::from_secs(12)).send().await else { return out };
    let Ok(body) = r.text().await else { return out };
    let doc = Html::parse_document(&body);
    let sel_res = Selector::parse(".result").unwrap();
    let sel_a = Selector::parse("a.result__a").unwrap();
    let sel_snip = Selector::parse(".result__snippet").unwrap();
    for node in doc.select(&sel_res).take(max) {
        let Some(a) = node.select(&sel_a).next() else { continue };
        let title = a.text().collect::<String>().trim().to_string();
        let href = a.value().attr("href").unwrap_or("").to_string();
        let snip = node.select(&sel_snip).next().map(|s| s.text().collect::<String>()).unwrap_or_default();
        if !title.is_empty() && href.starts_with("http") {
            out.push((title, href, snip.trim().to_string()));
        }
    }
    out
}

/// GitHub API GET: owner's PAT is attached ONLY when `use_auth=true`.
pub async fn gh_get_json(
    http: &reqwest::Client,
    cfg: &Config,
    path: &str,
    use_auth: bool,
) -> Result<Value> {
    if path.contains("..") || path.contains('\\') {
        anyhow::bail!("invalid GitHub path");
    }
    let url = format!("https://api.github.com{}", path);
    let mut req = http
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "AmirToolsRust/7.0")
        .timeout(Duration::from_secs(12));
    if use_auth && !cfg.github_pat.is_empty() {
        req = req.bearer_auth(&cfg.github_pat);
    }
    let resp = req.send().await?;
    if !resp.status().is_success() {
        anyhow::bail!("GitHub HTTP {}", resp.status());
    }
    Ok(resp.json().await?)
}

pub async fn gh_list_repo(http: &reqwest::Client, cfg: &Config, repo_raw: &str, sub_path: &str, is_admin: bool) -> String {
    let Some(rp) = parse_gh_repo(repo_raw) else {
        return "⚠️ نام مخزن نامعتبر است (مثال: <code>owner/repo</code>).".to_string();
    };
    let Some(safe_p) = safe_gh_path(sub_path) else {
        return "🛡 مسیر درخواستی غیرمجاز است.".to_string();
    };
    let api_path = if safe_p.is_empty() {
        format!("/repos/{}/contents", rp)
    } else {
        format!("/repos/{}/contents/{}", rp, safe_p)
    };
    match gh_get_json(http, cfg, &api_path, is_admin).await {
        Ok(Value::Array(items)) => {
            let mut out = format!("📁 <b>{}</b>/{}\n\n", html_escape(&rp), html_escape(sub_path));
            for it in items.iter().take(25) {
                let kind = if it.get("type").and_then(|v| v.as_str()) == Some("dir") { "📂" } else { "📄" };
                let name = it.get("name").and_then(|v| v.as_str()).unwrap_or("?");
                out.push_str(&format!("{} <code>{}</code>\n", kind, html_escape(name)));
            }
            out
        }
        Ok(obj) => format!("📄 <code>{}</code>", html_escape(obj.get("name").and_then(|v| v.as_str()).unwrap_or("file"))),
        Err(e) => format!("⚠️ خطا در خواندن مخزن: {}", html_escape(&e.to_string())),
    }
}

/// Ephemeral Guerrillamail inbox using a FRESH client (never shares cookies across users!).
pub async fn create_ephemeral_tempmail() -> Result<(String, String)> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("Mozilla/5.0")
        .build()?;
    let j: Value = client
        .get("https://api.guerrillamail.com/ajax.php?f=get_email_address")
        .send()
        .await?
        .json()
        .await?;
    let email = j.get("email_addr").and_then(|v| v.as_str()).context("no email")?.to_string();
    let sid = j.get("sid_token").and_then(|v| v.as_str()).context("no sid")?.to_string();
    Ok((email, sid))
}

/// Downloads an external URL safely (SSRF-validated per redirect hop, size-capped, security-inspected) and uploads to Telegram.
pub async fn download_url_and_send(
    tg: &TgClient,
    cfg: &Config,
    chat_id: i64,
    raw_url: &str,
    is_admin: bool,
    reply_to: Option<i64>,
) -> Result<()> {
    let parsed = validate_safe_external_url(raw_url, is_admin, cfg.security_shield)
        .map_err(|e| anyhow::anyhow!(e))?;
    let no_redir = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Mozilla/5.0")
        .build()?;

    let mut cur = parsed;
    let resp = {
        let mut final_r = None;
        for _ in 0..5 {
            let r = no_redir.get(cur.clone()).send().await?;
            if r.status().is_redirection() {
                if let Some(loc) = r.headers().get(reqwest::header::LOCATION).and_then(|h| h.to_str().ok()) {
                    let next = cur.join(loc)?;
                    cur = validate_safe_external_url(next.as_str(), is_admin, cfg.security_shield)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    continue;
                }
            }
            final_r = Some(r);
            break;
        }
        final_r.context("too many redirects")?
    };

    if !resp.status().is_success() {
        anyhow::bail!("HTTP {}", resp.status());
    }
    let fname = sanitize_filename(
        cur.path_segments().and_then(|mut s| s.next_back()).unwrap_or("download.bin"),
        "download.bin",
    );
    let dest = cfg.tmp_dir().join(format!("{}_{}", &uuid::Uuid::new_v4().simple().to_string()[..8], fname));
    let mut f = tokio::fs::File::create(&dest).await?;
    let max_b = cfg.max_upload_bytes();
    let mut total = 0u64;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let b = chunk?;
        total += b.len() as u64;
        if total > max_b {
            drop(f);
            let _ = tokio::fs::remove_file(&dest).await;
            anyhow::bail!("فایل بزرگ‌تر از سقف مجاز ({} MB) است.", cfg.max_upload_mb);
        }
        f.write_all(&b).await?;
    }
    f.flush().await?;
    drop(f);

    if let Err(e) = inspect_file_security(&dest, &fname, is_admin, cfg.security_shield) {
        let _ = tokio::fs::remove_file(&dest).await;
        anyhow::bail!("{}", e);
    }
    let res = tg.send_file(chat_id, "sendDocument", "document", &dest, &fname, &format!("📄 <code>{}</code>", html_escape(&fname)), reply_to, None).await;
    let _ = tokio::fs::remove_file(&dest).await;
    res.map(|_| ())
}

/// Runs `yt-dlp` inside an isolated temp download directory (never mixing cookies into ready files).
pub async fn download_media_ytdlp(
    tg: &TgClient,
    cfg: &Config,
    chat_id: i64,
    url: &str,
    audio_only: bool,
    is_admin: bool,
    reply_to: Option<i64>,
) -> Result<()> {
    let dl_dir = cfg.tmp_dir().join(format!("yt_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    tokio::fs::create_dir_all(&dl_dir).await?;
    let out_tmpl = dl_dir.join("%(title).60s.%(ext)s").to_string_lossy().to_string();
    let mut cmd = Command::new(&cfg.ytdlp_bin);
    cmd.arg("--no-playlist")
        .arg("--max-filesize")
        .arg(format!("{}M", cfg.max_upload_mb))
        .arg("-o")
        .arg(&out_tmpl);
    if audio_only {
        cmd.args(["-x", "--audio-format", "mp3"]);
    } else {
        cmd.args(["-f", "bv*[height<=720][ext=mp4]+ba[ext=m4a]/b[height<=720]/best"]);
    }
    cmd.arg(url).stdout(Stdio::piped()).stderr(Stdio::piped());

    let status = tokio::time::timeout(Duration::from_secs(180), cmd.output()).await;
    let mut ready = None;
    if let Ok(Ok(out)) = status {
        if out.status.success() {
            if let Ok(mut rd) = tokio::fs::read_dir(&dl_dir).await {
                while let Ok(Some(ent)) = rd.next_entry().await {
                    let name = ent.file_name().to_string_lossy().to_string();
                    // Never upload dotfiles, cookie files, or partial downloads.
                    if name.starts_with('.') || name.to_lowercase().contains("cookie") || name.ends_with(".part") || name.ends_with(".ytdl") {
                        continue;
                    }
                    let p = ent.path();
                    if p.is_file() {
                        ready = Some((p, name));
                        break;
                    }
                }
            }
        }
    }
    let result = match ready {
        Some((p, fname)) => {
            if let Err(e) = inspect_file_security(&p, &fname, is_admin, cfg.security_shield) {
                Err(anyhow::anyhow!(e))
            } else {
                let (method, field) = if audio_only { ("sendAudio", "audio") } else { ("sendVideo", "video") };
                tg.send_file(chat_id, method, field, &p, &fname, &format!("🎬 <code>{}</code>", html_escape(&fname)), reply_to, None)
                    .await
                    .map(|_| ())
            }
        }
        None => Err(anyhow::anyhow!("⚠️ دانلود رسانه ناموفق بود (یا ابزار yt-dlp روی این سرور نصب نیست).")),
    };
    let _ = tokio::fs::remove_dir_all(&dl_dir).await;
    result
}

pub fn detect_media_url(text: &str) -> Option<String> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)https?://(?:www\.|m\.)?(?:youtube\.com/(?:watch\?[^\s]+|shorts/[^\s/?#]+|live/[^\s/?#]+)|youtu\.be/[^\s/?#]+|instagram\.com/(?:reel|p|tv)/[^\s/?#]+|tiktok\.com/[^\s]+|soundcloud\.com/[^\s]+|(?:twitter|x)\.com/[^\s]+/status/\d+)",
        )
        .unwrap()
    });
    re.find(text).map(|m| m.as_str().trim_end_matches(['.', ',', ')', ']']).to_string())
}

pub async fn fetch_readable_webpage(
    http: &reqwest::Client,
    raw_url: &str,
    is_admin: bool,
    shield_on: bool,
) -> Result<(String, String)> {
    let parsed = validate_safe_external_url(raw_url, is_admin, shield_on)
        .map_err(|e| anyhow::anyhow!(e))?;
    let resp = http
        .get(parsed)
        .timeout(Duration::from_secs(12))
        .header("User-Agent", "Mozilla/5.0 (X11; Linux x86_64) AmirTools/8.0")
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("HTTP {}", resp.status());
    }
    let body = resp.text().await?;
    let doc = Html::parse_document(&body);
    let title = Selector::parse("title")
        .ok()
        .and_then(|sel| doc.select(&sel).next())
        .map(|el| el.text().collect::<String>().trim().to_string())
        .unwrap_or_default();
    let mut parts = Vec::new();
    if let Ok(sel) = Selector::parse("article p, main p, p, h1, h2, li") {
        for el in doc.select(&sel).take(120) {
            let txt: String = el.text().collect::<Vec<_>>().join(" ");
            let clean = txt.split_whitespace().collect::<Vec<_>>().join(" ");
            if clean.chars().count() >= 25 {
                parts.push(clean);
            }
            if parts.iter().map(|s| s.len()).sum::<usize>() > 7500 {
                break;
            }
        }
    }
    if parts.is_empty() {
        let fallback = doc
            .root_element()
            .text()
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        parts.push(fallback.chars().take(6000).collect());
    }
    let joined: String = parts.join("\n").chars().take(7000).collect();
    Ok((title, joined))
}

// Re-export Path unused lint check helper
#[allow(dead_code)]
pub fn _tmp_exists(p: &Path) -> bool {
    p.exists()
}
