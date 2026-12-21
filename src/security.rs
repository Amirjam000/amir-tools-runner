//! Security hardening layer:
//! - Global secret scrubber (`scrub_secrets_text`) covering tokens, API keys, DB passwords & runtime secrets
//! - Strict SSRF validator (`validate_safe_external_url`) blocking local/private/CGNAT/metadata/obfuscated IPs
//! - File security inspector (`inspect_file_security`) checking magic bytes even for spoofed `.zip/.apk/.ipa`,
//!   SVG XSS/XXE, spoofed HTML/PHP, and PDF `/Launch` + `/OpenAction`+`/JS` across head+tail
//! - Safe GitHub path encoding & traversal rejection (`safe_gh_path`, `parse_gh_repo`)
//! - Agent privileged-command blocklist & broken-JSON action guard

use regex::Regex;
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::net::{IpAddr, ToSocketAddrs};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use url::Url;

static KNOWN_SECRETS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

pub fn register_secret(val: &str) {
    let v = val.trim();
    if v.len() >= 12 && !v.chars().all(|c| c.is_ascii_digit()) {
        let store = KNOWN_SECRETS.get_or_init(|| Mutex::new(HashSet::new()));
        if let Ok(mut guard) = store.lock() {
            guard.insert(v.to_string());
        }
    }
}

fn mask_secret(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > 10 {
        let head: String = chars[..4].iter().collect();
        let tail: String = chars[chars.len() - 2..].iter().collect();
        format!("{}…[محرمانه]…{}", head, tail)
    } else {
        "…[محرمانه]…".to_string()
    }
}

pub fn scrub_secrets_text(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut s = input.to_string();

    if let Some(store) = KNOWN_SECRETS.get() {
        if let Ok(guard) = store.lock() {
            let mut vals: Vec<String> = guard.iter().cloned().collect();
            vals.sort_by(|a, b| b.len().cmp(&a.len()));
            for kv in vals {
                if s.contains(&kv) {
                    s = s.replace(&kv, &mask_secret(&kv));
                }
            }
        }
    }

    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    let pats = PATTERNS.get_or_init(|| {
        [
            r"\b\d{8,12}:AA[A-Za-z0-9_-]{28,44}\b",
            r"\bgh[opsur]_[A-Za-z0-9]{20,}\b",
            r"\bgithub_pat_[A-Za-z0-9_]{20,}\b",
            r"\bcfat_[A-Za-z0-9_-]{20,}\b",
            r"\bnpg_[A-Za-z0-9]{8,}\b",
            r"\bsk-[A-Za-z0-9_-]{16,}\b",
            r"\bAIza[0-9A-Za-z_-]{25,}\b",
            r"\bAQ\.[A-Za-z0-9_-]{25,}\b",
            r"\bhf_[A-Za-z0-9]{20,}\b",
            r"\bxox[abposr]-[A-Za-z0-9-]{10,}\b",
        ]
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect()
    });
    for rx in pats {
        s = rx
            .replace_all(&s, |caps: &regex::Captures| mask_secret(&caps[0]))
            .into_owned();
    }

    static DB_PASS_RE: OnceLock<Regex> = OnceLock::new();
    let db_re = DB_PASS_RE.get_or_init(|| {
        Regex::new(r"(?i)((?:postgres(?:ql)?|mysql|redis|mongodb(?:\+srv)?)://[^\s:/@]+:)([^\s@/]+)(@)").unwrap()
    });
    s = db_re.replace_all(&s, "${1}****${3}").into_owned();
    s
}

/// Strips internal AI engine/provider names for non-owner user-facing output.
pub fn scrub_internal_names(input: &str, is_owner: bool) -> String {
    if is_owner || input.is_empty() {
        return input.to_string();
    }
    static ENGINE_RE: OnceLock<Regex> = OnceLock::new();
    let re = ENGINE_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:yt-dlp|yt_dlp|ffmpeg|ffprobe|playwright|chromium|ninerouter|openrouter|pollinations|workers\s*ai|cloudflare\s*d1|hermes\s*agent|hermes)\b").unwrap()
    });
    re.replace_all(input, "سرویس هوشمند").into_owned()
}

pub fn is_private_or_internal_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            let cgnat = oct[0] == 100 && (64..=127).contains(&oct[1]);
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || cgnat
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_private_or_internal_ip(IpAddr::V4(mapped));
            }
            let seg = v6.segments();
            let ula = (seg[0] & 0xfe00) == 0xfc00;
            let link = (seg[0] & 0xffc0) == 0xfe80;
            v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || ula || link
        }
    }
}

pub fn validate_safe_external_url(raw_url: &str, is_admin: bool, shield_on: bool) -> Result<Url, String> {
    let raw = raw_url.trim();
    if raw.is_empty() {
        return Err("❌ آدرس اینترنتی خالی است.".to_string());
    }
    if raw.len() > 2048 || raw.chars().any(|c| (c as u32) < 32) {
        return Err("🛡 ساختار یا طول آدرس اینترنتی غیرمجاز است.".to_string());
    }
    let parsed = Url::parse(raw).map_err(|_| "❌ آدرس اینترنتی نامعتبر است.".to_string())?;
    let scheme = parsed.scheme().to_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("🛡 پروتکل {} مجاز نیست؛ فقط http/https مجاز است.", scheme));
    }
    if is_admin || !shield_on {
        return Ok(parsed);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("🛡 استفاده از اطلاعات کاربری داخل آدرس مجاز نیست.".to_string());
    }
    let host = parsed
        .host_str()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.')
        .to_lowercase();
    if host.is_empty() {
        return Err("❌ دامنه یا هاست نامعتبر است.".to_string());
    }
    let blocked_hosts = [
        "localhost",
        "localhost.localdomain",
        "ip6-localhost",
        "ip6-loopback",
        "metadata.google.internal",
        "metadata",
    ];
    if blocked_hosts.contains(&host.as_str())
        || [".local", ".internal", ".localhost", ".lan", ".home", ".corp", ".onion", ".i2p"]
            .iter()
            .any(|suf| host.ends_with(suf))
    {
        return Err("🛡 دسترسی به آدرس‌های داخلی سرور مجاز نیست.".to_string());
    }

    static OBF_IP_RE: OnceLock<Regex> = OnceLock::new();
    let obf = OBF_IP_RE.get_or_init(|| Regex::new(r"^(?:0x[0-9a-f]+|0[0-7]+|\d{7,12})$").unwrap());
    if obf.is_match(&host)
        || host
            .split('.')
            .any(|seg| seg.starts_with("0x") || (seg.len() >= 3 && seg.starts_with('0') && seg.chars().all(|c| ('0'..='7').contains(&c))))
    {
        return Err("🛡 فرمت آی‌پی مبهم مسدود شد.".to_string());
    }

    const BLOCKED_PORTS: &[u16] = &[
        20, 21, 22, 23, 25, 111, 135, 137, 139, 161, 389, 445, 512, 513, 514, 1433, 1521, 2049,
        2181, 2375, 2376, 3306, 3389, 5432, 5900, 6379, 6443, 8081, 9200, 10250, 11211, 27017,
    ];
    if let Some(port) = parsed.port() {
        if BLOCKED_PORTS.contains(&port) {
            return Err(format!("🛡 دسترسی به پورت داخلی {} مجاز نیست.", port));
        }
    }

    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        if is_private_or_internal_ip(ip) {
            return Err("🛡 آی‌پی خصوصی یا لوپ‌بک مجاز نیست.".to_string());
        }
        return Ok(parsed);
    }

    let port = parsed.port_or_known_default().unwrap_or(80);
    if let Ok(addrs) = (bare, port).to_socket_addrs() {
        for sa in addrs {
            if is_private_or_internal_ip(sa.ip()) {
                return Err("🛡 دامنه هدف به آی‌پی داخلی اشاره دارد.".to_string());
            }
        }
    }
    Ok(parsed)
}

const DANGEROUS_EXTS: &[&str] = &[
    ".exe", ".scr", ".bat", ".cmd", ".ps1", ".vbs", ".vbe", ".js", ".jse", ".msi", ".msp",
    ".dll", ".sys", ".com", ".pif", ".hta", ".sh", ".bash", ".zsh", ".elf", ".so", ".dylib",
    ".docm", ".xlsm", ".pptm",
];

pub fn inspect_file_security(path: &Path, orig_name: &str, is_admin: bool, shield_on: bool) -> Result<(), String> {
    if is_admin || !shield_on {
        return Ok(());
    }
    if !path.is_file() {
        return Err("❌ فایل جهت بررسی امنیتی یافت نشد.".to_string());
    }
    let name_chk = if orig_name.trim().is_empty() {
        path.file_name().and_then(|s| s.to_str()).unwrap_or("")
    } else {
        orig_name.trim()
    };
    if name_chk.contains('\0') || name_chk.replace('\\', "/").split('/').any(|s| s == "..") {
        return Err("🛡 نام فایل شامل مسیر غیرمجاز است.".to_string());
    }
    let low = name_chk.to_lowercase();
    for ext in DANGEROUS_EXTS {
        if low.ends_with(ext) {
            return Err(format!("🛡 پسوند {} به دلایل امنیتی مسدود است.", ext));
        }
    }
    // Double extension trap e.g. invoice.pdf.exe
    let parts: Vec<&str> = low.split('.').collect();
    if parts.len() >= 3 {
        let mid = format!(".{}", parts[parts.len() - 2]);
        let end = format!(".{}", parts[parts.len() - 1]);
        if [".pdf", ".mp3", ".mp4", ".jpg", ".png", ".docx", ".xlsx", ".apk", ".zip"].contains(&mid.as_str())
            && DANGEROUS_EXTS.contains(&end.as_str())
        {
            return Err("🛡 الگوی پسوند دوگانه مشکوک مسدود شد.".to_string());
        }
    }

    let mut f = File::open(path).map_err(|_| "❌ خطا در باز کردن فایل.".to_string())?;
    let mut head = vec![0u8; 8192];
    let n = f.read(&mut head).map_err(|_| "❌ خطا در خواندن فایل.".to_string())?;
    head.truncate(n);

    // Always inspect executable magic bytes (never skip .apk/.zip/.ipa!)
    if head.starts_with(b"MZ\x90\x00")
        || (head.starts_with(b"MZ") && head[..head.len().min(4096)].windows(4).any(|w| w == b"PE\x00\x00"))
    {
        return Err("🛡 باینری اجرایی ویندوز (PE/EXE) مسدود شد.".to_string());
    }
    if head.starts_with(b"\x7fELF") {
        return Err("🛡 باینری اجرایی لینوکس (ELF) مسدود شد.".to_string());
    }
    if head.len() >= 4
        && matches!(
            &head[..4],
            b"\xfe\xed\xfa\xce" | b"\xce\xfa\xed\xfe" | b"\xfe\xed\xfa\xcf" | b"\xcf\xfa\xed\xfe"
        )
    {
        return Err("🛡 فایل باینری Mach-O مسدود شد.".to_string());
    }
    if head.starts_with(b"#!") {
        let shebang = String::from_utf8_lossy(&head[..head.len().min(128)]).to_lowercase();
        if ["/bin/sh", "/bin/bash", "/usr/bin/env", "python", "perl", "powershell"]
            .iter()
            .any(|k| shebang.contains(k))
        {
            return Err("🛡 اسکریپت اجرایی شل مسدود شد.".to_string());
        }
    }

    // SVG / XML XSS & XXE
    let head_low = String::from_utf8_lossy(&head[..head.len().min(2048)]).to_lowercase();
    if low.ends_with(".svg") || low.ends_with(".xml") || head_low.contains("<svg") {
        if ["<script", "javascript:", "onload=", "onerror=", "<foreignobject", "<!entity"]
            .iter()
            .any(|t| head_low.contains(t))
        {
            return Err("🛡 محتوای اسکریپتی/XXE در SVG/XML مسدود شد.".to_string());
        }
    }

    // Spoofed HTML/PHP disguised as document/media
    if ![".html", ".htm", ".xml", ".svg", ".txt", ".json"].iter().any(|e| low.ends_with(e)) {
        let trimmed = head_low.trim_start();
        if ["<!doctype html", "<html", "<?php", "<script"].iter().any(|p| trimmed.starts_with(p)) {
            return Err("🛡 فایل جعلی HTML/PHP مسدود شد.".to_string());
        }
    }

    // PDF deep check across head AND tail
    if low.ends_with(".pdf") {
        let trimmed_raw = head.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(0);
        if !head[trimmed_raw..].starts_with(b"%PDF-") {
            return Err("🛡 فایل PDF فاقد امضای معتبر است.".to_string());
        }
        let mut tail = Vec::new();
        if let Ok(len) = f.seek(SeekFrom::End(0)) {
            let start = len.saturating_sub(16384);
            if f.seek(SeekFrom::Start(start)).is_ok() {
                let _ = f.read_to_end(&mut tail);
            }
        }
        let mut combined = head.clone();
        combined.extend_from_slice(&tail);
        let has = |needle: &[u8]| combined.windows(needle.len()).any(|w| w == needle);
        if has(b"/Launch") {
            return Err("🛡 دستور خطرناک /Launch در PDF مسدود شد.".to_string());
        }
        if (has(b"/JavaScript") || has(b"/JS")) && has(b"/OpenAction") {
            return Err("🛡 اجرای خودکار جاوااسکریپت (/OpenAction+/JS) در PDF مسدود شد.".to_string());
        }
    }

    Ok(())
}

/// Validates and percent-encodes a user-supplied GitHub repo path segment-by-segment.
pub fn safe_gh_path(path: &str) -> Option<String> {
    let cleaned = path.replace('\\', "/");
    let mut encoded = Vec::new();
    for seg in cleaned.split('/').filter(|s| !s.is_empty()) {
        if seg == "." || seg == ".." || seg.chars().any(|c| (c as u32) < 32) {
            return None;
        }
        encoded.push(urlencoding::encode(seg).into_owned());
    }
    Some(encoded.join("/"))
}

pub fn parse_gh_repo(input: &str) -> Option<String> {
    let t = input.trim().split('#').next()?.split('?').next()?.trim();
    static GH_URL_RE: OnceLock<Regex> = OnceLock::new();
    let re = GH_URL_RE.get_or_init(|| {
        Regex::new(r"(?i)^https?://(?:www\.)?github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+?)(?:\.git)?(?:/.*)?$").unwrap()
    });
    let (owner, repo) = if let Some(c) = re.captures(t) {
        (c[1].to_string(), c[2].to_string())
    } else if let Some((o, r)) = t.trim_start_matches('@').split_once('/') {
        if r.contains('/') {
            return None;
        }
        (o.to_string(), r.to_string())
    } else {
        return None;
    };
    let valid_seg = |s: &str| {
        !s.is_empty()
            && s.trim_matches('.') != ""
            && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    };
    if valid_seg(&owner) && valid_seg(&repo) {
        Some(format!("{}/{}", owner, repo))
    } else {
        None
    }
}

pub fn sanitize_filename(raw: &str, fallback: &str) -> String {
    let base = raw
        .replace('\0', "")
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') || ('\u{0600}'..='\u{06FF}').contains(&c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == '_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

/// Commands that the AI agent may NEVER execute automatically (prompt-injection defense).
pub fn is_agent_cmd_blocked(cmd: &str) -> bool {
    let c = cmd.trim().trim_start_matches('/').to_lowercase();
    matches!(
        c.as_str(),
        "agent" | "hermes" | "update" | "upgrade" | "restart" | "sync" | "syncdb"
            | "cluster" | "hosts" | "ban" | "unban" | "resetuser" | "ghostban"
            | "unghostban" | "purgeuser" | "addscore" | "remscore" | "reply"
            | "broadcast" | "fwdall" | "broadcast_groups" | "setai" | "setbase"
            | "setmodel" | "setbkai" | "setbkbase" | "setbkmodel" | "setprompt"
            | "setvip" | "delvip" | "resetquota" | "setdlquota" | "setimgquota"
            | "addglobal" | "setglobal" | "clearglobal" | "resetglobal"
            | "ytcookies" | "setytcookies" | "igcookies" | "igproxy" | "igapikey"
            | "bot2" | "panel" | "admin" | "sh" | "term" | "cmd" | "exec"
            | "dbs" | "gifrebuild" | "spamcfg" | "spamlist"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_scrub_secrets_masks_tokens_and_db_urls() {
        let hf = format!("hf_{}", "A".repeat(26));
        assert!(!scrub_secrets_text(&format!("tok={}", hf)).contains(&hf));
        let db = "postgresql://user:MySuperSecret@host.example/db";
        assert!(!scrub_secrets_text(db).contains("MySuperSecret"));
        let ghp = format!("ghp_{}", "x".repeat(28));
        assert!(!scrub_secrets_text(&ghp).contains(&ghp));
    }

    #[test]
    fn test_ssrf_blocks_private_and_obfuscated_hosts() {
        assert!(validate_safe_external_url("http://127.0.0.1:8080/a", false, true).is_err());
        assert!(validate_safe_external_url("http://169.254.169.254/latest", false, true).is_err());
        assert!(validate_safe_external_url("http://100.64.0.1/", false, true).is_err());
        assert!(validate_safe_external_url("http://2130706433/", false, true).is_err());
        assert!(validate_safe_external_url("http://localhost/secret", false, true).is_err());
        assert!(validate_safe_external_url("file:///etc/passwd", false, true).is_err());
        assert!(validate_safe_external_url("https://example.com/file.pdf", false, true).is_ok());
        assert!(validate_safe_external_url("http://127.0.0.1/admin", true, true).is_ok());
    }

    #[test]
    fn test_gh_path_and_repo_sanitization() {
        assert_eq!(safe_gh_path("a/b c/d.py").as_deref(), Some("a/b%20c/d.py"));
        assert!(safe_gh_path("../etc/passwd").is_none());
        assert!(safe_gh_path("a/./b").is_none());
        assert!(safe_gh_path("a\\..\\b").is_none());
        assert!(parse_gh_repo("../evil").is_none());
        assert!(parse_gh_repo("owner/..").is_none());
        assert_eq!(parse_gh_repo("Amirjam000/amir-tools-runner").as_deref(), Some("Amirjam000/amir-tools-runner"));
    }

    #[test]
    fn test_file_security_magic_and_pdf_tail() {
        let dir = std::env::temp_dir().join(format!("amir_sec_test_{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&dir);

        let p_zip = dir.join("evil.zip");
        let mut f = File::create(&p_zip).unwrap();
        f.write_all(b"MZ\x90\x00").unwrap();
        f.write_all(&vec![0u8; 64]).unwrap();
        f.write_all(b"PE\x00\x00").unwrap();
        assert!(inspect_file_security(&p_zip, "evil.zip", false, true).is_err());

        let p_elf = dir.join("app.apk");
        std::fs::write(&p_elf, b"\x7fELF\x00\x00\x00\x00").unwrap();
        assert!(inspect_file_security(&p_elf, "app.apk", false, true).is_err());

        let p_pdf = dir.join("doc.pdf");
        let mut pdf = b"%PDF-1.7\n/OpenAction <<>>\n".to_vec();
        pdf.extend_from_slice(&vec![b' '; 20000]);
        pdf.extend_from_slice(b"/JavaScript (alert(1))");
        std::fs::write(&p_pdf, &pdf).unwrap();
        assert!(inspect_file_security(&p_pdf, "doc.pdf", false, true).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
