//! ============================================================================
//! ✨ BOT 2 TELEGRAM BOT PREMIUM & IRANIAN PREMIUM EMOJI ENGINE (Rust v9.3.0)
//! ============================================================================
//! Complete Bot 2 (`BOT_INSTANCE=2` / `cfg.is_bot2`) Telegram Bot Premium engine:
//! - Automatic animated custom emoji decoration (`<tg-emoji emoji-id="...">`)
//!   safely skipping HTML tags, `<code>`, `<pre>`, and existing `<tg-emoji>` spans
//! - Button leading-emoji promotion to `icon_custom_emoji_id` (preserving `style` & `copy_text`)
//! - Iranian Premium Packs (`CryptoPJ`, `ArtPJ`, `FaText`, `Emojiran`, `iranNewz2`, `iranNewz`)
//!   strictly filtered through `PE_IRAN_ONLY` so misleading word-badge/NSFW stickers are excluded
//! - Streamed draft registry (`draft_id -> (chat_id, run_id, ts)`) for `sendMessageDraft` + Stop
//! - Private topic thread tracker (`private_chat_id -> (thread_id, ts)`)
//! - One-tap `copy_text` button attachment for code blocks (`b2ai_attach_copy_btn`)
//! - Live telemetry & admin dashboard (`/b2premium`, `/pemoji`)

use crate::db::Store;
use crate::tg::{html_escape, strip_html_tags, InlineBtn, Keyboard, TgClient};
use rand::Rng;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PE_MAX_PER_MSG: usize = 80;
pub const PE_DEFAULT_PRIMARY: &str = "RestrictedEmoji";

pub const PE_DEFAULT_PACKS: &[&str] = &[
    "TopicIcons",
    "TwemojiFoods",
    "TwemojiSmileys",
    "tgciosicons",
    "TgPremiumIcons",
    "NewsEmoji",
    "AnimatedEmoji",
];

pub const PE_IRAN_PACKS: &[&str] = &[
    "CryptoPJ",
    "ArtPJ",
    "FaText",
    "Emojiran",
    "iranNewz2",
    "iranNewz",
];

/// Strictly curated visual emojis allowed from Iranian packs so word-badge/NSFW stickers never leak.
pub const PE_IRAN_ONLY: &[&str] = &[
    "🐈", "🐕", "🗿", "🪐", "🐸", "🐵", "👋", "🇮🇷", "🦁", "🕯", "🔵", "⚫", "🚨", "🔴", "🟠",
    "⚪", "🐤", "👑", "🏛", "🪙", "💎", "🍉", "🎆", "💸", "🌟", "⭐", "📡", "📶", "🔐", "🟢",
    "🍀", "🔥", "👌", "👍", "👏", "📝", "⏱", "⏳", "😊", "😎", "🤣", "😂", "❤", "1⃣", "2⃣",
    "3⃣", "4⃣", "5⃣", "6⃣", "7⃣", "8⃣", "9⃣", "0⃣",
];

pub const PE_PACK_CATALOG: &[(&str, &str)] = &[
    ("RestrictedEmoji", "همه ایموجی‌های استاندارد، متحرک (رسمی تلگرام)"),
    ("AnimatedEmoji", "شکلک‌های متحرک"),
    ("TgPremiumIcons", "آیکون‌های پریمیوم"),
    ("tgciosicons", "آیکون رنگی iOS"),
    ("TopicIcons", "آیکون تاپیک"),
    ("NewsEmoji", "خبری"),
    ("TwemojiSmileys", "شکلک توییتری"),
    ("TwemojiFoods", "خوراکی"),
    ("KawaiiEmoji", "کاوایی"),
    ("NeonEmoji", "نئونی"),
    ("iranNewz", "خبری ایران (ایرانی)"),
    ("iranNewz2", "خبری ایران ۲ (ایرانی)"),
    ("Emojiran", "ایران (ایرانی)"),
    ("FaText", "پک فارسی ایرانی"),
    ("ArtPJ", "ایرانی ArtPJ"),
    ("CryptoPJ", "کریپتو ایرانی"),
    ("GameIcons", "بازی"),
    ("MovieIcons", "فیلم"),
];

type EmojiIndex = HashMap<char, Vec<(Vec<char>, String)>>;

#[derive(Debug, Default)]
pub struct PremiumEmojiState {
    pub enabled: bool,
    pub is_bot2: bool,
    pub off: bool,
    pub iran_enabled: bool,
    pub map: HashMap<String, String>,
    pub all_variants: HashMap<String, Vec<(String, String)>>,
    pub packs_loaded: usize,
    pub ok_sent: u64,
    pub fail_sent: u64,
    pub drafts_sent: u64,
    pub draft_fail: u64,
    pub stops: u64,
    pub guest_ok: u64,
    pub guest_fail: u64,
    pub settings_report: String,
    pub active_drafts: HashMap<i64, (i64, String, u64)>,
    pub private_threads: HashMap<i64, (i64, u64)>,
    index: EmojiIndex,
}

impl PremiumEmojiState {
    fn sync_enabled(&mut self) {
        self.enabled = self.is_bot2 && !self.off && !self.map.is_empty();
    }

    fn rebuild_index(&mut self) {
        self.index = build_emoji_index(&self.map);
    }
}

fn state_lock() -> &'static RwLock<PremiumEmojiState> {
    static STATE: OnceLock<RwLock<PremiumEmojiState>> = OnceLock::new();
    STATE.get_or_init(|| {
        RwLock::new(PremiumEmojiState {
            iran_enabled: true,
            ..Default::default()
        })
    })
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Normalizes an emoji key by removing variation selector U+FE0F and trimming whitespace.
pub fn pe_norm(emoji: &str) -> String {
    emoji.replace('\u{fe0f}', "").trim().to_string()
}

/// Returns true iff `k` is a real emoji (not plain ASCII; ASCII digits/#/* only allowed as keycaps).
pub fn pe_key_ok(k: &str) -> bool {
    if k.is_empty() {
        return false;
    }
    if k.chars().all(|c| (c as u32) < 128) {
        return false;
    }
    if k.chars().any(|c| c.is_ascii_alphanumeric()) && !k.contains('\u{20e3}') {
        return false;
    }
    true
}

/// Returns true iff `emoji` belongs to the curated clean visual Iranian emoji whitelist `PE_IRAN_ONLY`.
pub fn is_iran_allowed_emoji(emoji: &str) -> bool {
    static ALLOWED_SET: OnceLock<HashSet<String>> = OnceLock::new();
    let set = ALLOWED_SET.get_or_init(|| PE_IRAN_ONLY.iter().map(|e| pe_norm(e)).collect());
    let norm = pe_norm(emoji);
    !norm.is_empty() && set.contains(&norm)
}

fn build_emoji_index(map: &HashMap<String, String>) -> EmojiIndex {
    let mut index: EmojiIndex = HashMap::new();
    for (raw_k, cid) in map {
        let k = pe_norm(raw_k);
        if !pe_key_ok(&k) || cid.trim().is_empty() {
            continue;
        }
        let chars: Vec<char> = k.chars().collect();
        if let Some(&first) = chars.first() {
            index.entry(first).or_default().push((chars, cid.clone()));
        }
    }
    for bucket in index.values_mut() {
        // Longest emoji patterns match first so multi-codepoint emojis win over single-char prefixes.
        bucket.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    }
    index
}

fn match_emoji_at_start<'a>(s: &str, index: &'a EmojiIndex) -> Option<(usize, &'a str)> {
    let first = s.chars().next()?;
    let candidates = index.get(&first)?;
    for (pattern, cid) in candidates {
        let mut iter = s.char_indices().peekable();
        let mut matched = true;
        let mut end_byte = 0usize;
        for &target_ch in pattern {
            while let Some(&(_, ch)) = iter.peek() {
                if ch == '\u{fe0f}' && end_byte > 0 {
                    let (bi, c) = iter.next().unwrap();
                    end_byte = bi + c.len_utf8();
                } else {
                    break;
                }
            }
            match iter.next() {
                Some((bi, ch)) if ch == target_ch => {
                    end_byte = bi + ch.len_utf8();
                }
                _ => {
                    matched = false;
                    break;
                }
            }
        }
        if !matched {
            continue;
        }
        while let Some(&(bi, ch)) = iter.peek() {
            if ch == '\u{fe0f}' {
                iter.next();
                end_byte = bi + ch.len_utf8();
            } else {
                break;
            }
        }
        // Do not tear apart an unmapped ZWJ, keycap, or skin-tone compound emoji.
        if let Some(&(_, next_ch)) = iter.peek() {
            if next_ch == '\u{200d}'
                || next_ch == '\u{20e3}'
                || ('\u{1f3fb}'..='\u{1f3ff}').contains(&next_ch)
            {
                continue;
            }
        }
        return Some((end_byte, cid.as_str()));
    }
    None
}

fn update_skip_depth(tag: &str, skip_depth: &mut usize) {
    let inner = tag.trim_start_matches('<').trim_end_matches('>').trim();
    if inner.is_empty() {
        return;
    }
    let self_closing = inner.ends_with('/');
    let is_close = inner.starts_with('/');
    let name_part = if is_close {
        inner[1..].trim_start()
    } else {
        inner
    };
    let name_end = name_part
        .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .unwrap_or(name_part.len());
    let tname = name_part[..name_end].to_ascii_lowercase();
    if matches!(tname.as_str(), "code" | "pre" | "tg-emoji") {
        if is_close {
            *skip_depth = skip_depth.saturating_sub(1);
        } else if !self_closing {
            *skip_depth += 1;
        }
    }
}

fn decorate_text_segment(
    seg: &str,
    index: &EmojiIndex,
    count: &mut usize,
    out: &mut String,
) {
    let mut pos = 0usize;
    while pos < seg.len() {
        if *count >= PE_MAX_PER_MSG {
            out.push_str(&seg[pos..]);
            return;
        }
        let rest = &seg[pos..];
        if let Some((end_rel, cid)) = match_emoji_at_start(rest, index) {
            let matched = &rest[..end_rel];
            out.push_str("<tg-emoji emoji-id=\"");
            out.push_str(cid);
            out.push_str("\">");
            out.push_str(matched);
            out.push_str("</tg-emoji>");
            *count += 1;
            pos += end_rel;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
}

fn pe_decorate_html_with_index(html: &str, index: &EmojiIndex) -> String {
    if html.is_empty() || index.is_empty() {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len() + 64);
    let mut skip_depth = 0usize;
    let mut count = 0usize;
    let mut pos = 0usize;

    while pos < html.len() {
        if html.as_bytes()[pos] == b'<' {
            if let Some(rel_end) = html[pos + 1..].find('>') {
                let end = pos + 1 + rel_end + 1;
                let tag = &html[pos..end];
                if !tag[1..tag.len() - 1].contains('<') {
                    update_skip_depth(tag, &mut skip_depth);
                    out.push_str(tag);
                    pos = end;
                    continue;
                }
            }
            out.push('<');
            pos += 1;
        } else {
            let next_lt = html[pos..].find('<').map(|i| pos + i).unwrap_or(html.len());
            let seg = &html[pos..next_lt];
            if skip_depth > 0 || count >= PE_MAX_PER_MSG {
                out.push_str(seg);
            } else {
                decorate_text_segment(seg, index, &mut count, &mut out);
            }
            pos = next_lt;
        }
    }
    out
}

/// Pure helper: replaces matching emojis in `html` using `map`, skipping HTML tags, `<code>`,
/// `<pre>`, and existing `<tg-emoji>` spans (never aborting if `<tg-emoji>` is present), capped at 80.
#[allow(dead_code)]
pub fn pe_decorate_html_with_map(html: &str, map: &HashMap<String, String>) -> String {
    if html.is_empty() || map.is_empty() {
        return html.to_string();
    }
    let index = build_emoji_index(map);
    pe_decorate_html_with_index(html, &index)
}

/// Replaces matching emojis in `html` with `<tg-emoji emoji-id="ID">EMOJI</tg-emoji>` when Bot 2 Premium is active.
pub fn pe_decorate_html(html: &str) -> String {
    if html.is_empty() {
        return String::new();
    }
    let Ok(st) = state_lock().read() else {
        return html.to_string();
    };
    if !st.enabled || st.index.is_empty() {
        return html.to_string();
    }
    pe_decorate_html_with_index(html, &st.index)
}

fn pe_decorate_kb_with_index(kb: &Keyboard, index: &EmojiIndex) -> Keyboard {
    if kb.is_empty() || index.is_empty() {
        return kb.clone();
    }
    kb.iter()
        .map(|row| {
            row.iter()
                .map(|btn| {
                    if btn.icon_custom_emoji_id.is_some() {
                        return btn.clone();
                    }
                    let trimmed = btn.text.trim_start();
                    if let Some((end_rel, cid)) = match_emoji_at_start(trimmed, index) {
                        let rest = trimmed[end_rel..].trim();
                        if !rest.is_empty() {
                            let mut b = btn.clone();
                            b.icon_custom_emoji_id = Some(cid.to_string());
                            b.text = rest.to_string();
                            return b;
                        } else if btn.callback_data.is_some() {
                            let mut b = btn.clone();
                            b.icon_custom_emoji_id = Some(cid.to_string());
                            b.text = "\u{2060}".to_string();
                            return b;
                        }
                    }
                    btn.clone()
                })
                .collect()
        })
        .collect()
}

/// Pure helper: promotes leading mapped emojis on inline keyboard buttons to `icon_custom_emoji_id`.
#[allow(dead_code)]
pub fn pe_decorate_kb_with_map(kb: &Keyboard, map: &HashMap<String, String>) -> Keyboard {
    if kb.is_empty() || map.is_empty() {
        return kb.clone();
    }
    let index = build_emoji_index(map);
    pe_decorate_kb_with_index(kb, &index)
}

/// Decorates an inline keyboard with `icon_custom_emoji_id` when Bot 2 Premium is active.
pub fn pe_decorate_kb(kb: &Keyboard) -> Keyboard {
    if kb.is_empty() {
        return Vec::new();
    }
    let Ok(st) = state_lock().read() else {
        return kb.clone();
    };
    if !st.enabled || st.index.is_empty() {
        return kb.clone();
    }
    pe_decorate_kb_with_index(kb, &st.index)
}

/// Returns true when Bot 2 Premium Emoji engine is currently active (`is_bot2 && !off && !map.is_empty()`).
pub fn pe_is_active() -> bool {
    state_lock().read().map(|st| st.enabled).unwrap_or(false)
}

/// Looks up the active `custom_emoji_id` for a given emoji (for Bot 2 premium reactions / UI).
pub fn pe_custom_id(emoji: &str) -> Option<String> {
    let st = state_lock().read().ok()?;
    if !st.enabled {
        return None;
    }
    st.map.get(&pe_norm(emoji)).cloned()
}

/// Returns all loaded deduplicated `(pack_name, custom_emoji_id)` variants for an emoji.
pub fn pe_find_variants(emoji: &str) -> Vec<(String, String)> {
    let Ok(st) = state_lock().read() else {
        return Vec::new();
    };
    let norm = pe_norm(emoji);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if let Some(list) = st.all_variants.get(&norm) {
        for (pack, cid) in list {
            if seen.insert(cid.clone()) {
                out.push((pack.clone(), cid.clone()));
            }
        }
    }
    out
}

/// Initializes Bot 2 mode & persisted flags from DB before async pack loading finishes.
pub fn init_bot2_mode(is_bot2: bool, store: &Store) {
    let off = store.get_cfg("bot2_premium_off", "0") == "1";
    let iran = store.get_cfg("bot2_pemoji_iran", "1") != "0";
    if let Ok(mut st) = state_lock().write() {
        st.is_bot2 = is_bot2;
        st.off = off;
        st.iran_enabled = iran;
        st.sync_enabled();
    }
}

/// Toggles Bot 2 Premium Emoji off/on in memory immediately.
pub fn pe_set_off(off: bool) {
    if let Ok(mut st) = state_lock().write() {
        st.off = off;
        if !off {
            st.fail_sent = 0;
        }
        st.sync_enabled();
    }
}

pub fn pe_record_send(ok: bool) {
    if let Ok(mut st) = state_lock().write() {
        if ok {
            st.ok_sent += 1;
        } else {
            st.fail_sent += 1;
        }
    }
}

pub fn b2_record_draft(ok: bool) {
    if let Ok(mut st) = state_lock().write() {
        if ok {
            st.drafts_sent += 1;
        } else {
            st.draft_fail += 1;
        }
    }
}

pub fn b2_record_stop() {
    if let Ok(mut st) = state_lock().write() {
        st.stops += 1;
    }
}

pub fn b2_record_guest(ok: bool) {
    if let Ok(mut st) = state_lock().write() {
        if ok {
            st.guest_ok += 1;
        } else {
            st.guest_fail += 1;
        }
    }
}

pub fn b2_set_settings_report(report: String) {
    if let Ok(mut st) = state_lock().write() {
        st.settings_report = report;
    }
}

pub fn b2_drafts_enabled(chat_id: i64, store: &Store) -> bool {
    if chat_id <= 0 || store.get_cfg("bot2_ai_drafts", "on") == "off" {
        return false;
    }
    state_lock()
        .read()
        .map(|st| st.draft_fail < 5)
        .unwrap_or(true)
}

pub fn b2_register_draft(chat_id: i64, run_id: &str) -> i64 {
    let did = rand::thread_rng().gen_range(1..=2_000_000_000i64);
    let now = now_secs();
    if let Ok(mut st) = state_lock().write() {
        st.active_drafts
            .retain(|_, (_, _, ts)| now.saturating_sub(*ts) <= 900);
        st.active_drafts
            .insert(did, (chat_id, run_id.to_string(), now));
    }
    did
}

pub fn b2_take_draft(draft_id: i64) -> Option<(i64, String)> {
    let mut st = state_lock().write().ok()?;
    st.active_drafts
        .remove(&draft_id)
        .map(|(cid, rid, _)| (cid, rid))
}

pub fn b2_clear_draft(draft_id: i64) {
    if let Ok(mut st) = state_lock().write() {
        st.active_drafts.remove(&draft_id);
    }
}

pub fn b2_note_private_thread(chat_id: i64, thread_id: Option<i64>, is_topic: bool) {
    if chat_id <= 0 {
        return;
    }
    let now = now_secs();
    if let Ok(mut st) = state_lock().write() {
        if is_topic {
            if let Some(tid) = thread_id.filter(|t| *t > 0) {
                st.private_threads.insert(chat_id, (tid, now));
                return;
            }
        }
        st.private_threads.remove(&chat_id);
    }
}

pub fn b2_private_thread_for(chat_id: i64) -> Option<i64> {
    if chat_id <= 0 {
        return None;
    }
    let now = now_secs();
    let st = state_lock().read().ok()?;
    let (tid, ts) = st.private_threads.get(&chat_id).copied()?;
    if now.saturating_sub(ts) < 6 * 3600 && tid > 0 {
        Some(tid)
    } else {
        None
    }
}

/// Persists a single emoji -> custom_emoji_id override in DB and updates global state immediately.
pub fn pe_apply_single_override(store: &Store, emoji: &str, custom_id: &str) -> bool {
    let norm = pe_norm(emoji);
    let cid = custom_id.trim();
    if !pe_key_ok(&norm) || cid.is_empty() {
        return false;
    }
    let raw = store.get_cfg("bot2_pemoji_map", "{}");
    let mut map: HashMap<String, String> = serde_json::from_str(&raw).unwrap_or_default();
    map.insert(norm.clone(), cid.to_string());
    if let Ok(ser) = serde_json::to_string(&map) {
        store.set_cfg("bot2_pemoji_map", &ser);
    }
    if let Ok(mut st) = state_lock().write() {
        st.map.insert(norm, cid.to_string());
        st.rebuild_index();
        st.sync_enabled();
    }
    true
}

fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

fn extract_first_code_snippet(html: &str) -> Option<String> {
    static PRE_RE: OnceLock<Regex> = OnceLock::new();
    static CODE_RE: OnceLock<Regex> = OnceLock::new();
    let pre_re =
        PRE_RE.get_or_init(|| Regex::new(r"(?is)<pre(?:\s[^<>]*)?>(.*?)</pre>").unwrap());
    let code_re =
        CODE_RE.get_or_init(|| Regex::new(r"(?is)<code(?:\s[^<>]*)?>(.*?)</code>").unwrap());

    let m_pre = pre_re.captures(html);
    let m_code = code_re.captures(html);
    let chosen = match (m_pre, m_code) {
        (Some(p), Some(c)) => {
            if p.get(0).unwrap().start() <= c.get(0).unwrap().start() {
                Some(p)
            } else {
                Some(c)
            }
        }
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    }?;

    let inner = chosen.get(1)?.as_str();
    let stripped = strip_html_tags(inner);
    let code = html_unescape(&stripped).trim().to_string();
    if code.is_empty() || code.chars().count() > 256 {
        return None;
    }
    Some(code)
}

/// Bot 2 helper: extracts first `<code>`/`<pre>` snippet (1..=256 chars) and prepends a
/// `primary`-styled `InlineBtn::copy_text("📋 کپی کد", code)` button.
pub fn b2ai_attach_copy_btn(
    answer_html: &str,
    kb: Option<Keyboard>,
    is_bot2: bool,
    copy_enabled: bool,
) -> Option<Keyboard> {
    if !is_bot2 || !copy_enabled || answer_html.is_empty() {
        return kb;
    }
    let Some(code) = extract_first_code_snippet(answer_html) else {
        return kb;
    };
    let mut btn = InlineBtn::copy_text("📋 کپی کد", code);
    btn.style = Some("primary".to_string());
    let mut rows = kb.unwrap_or_default();
    rows.insert(0, vec![btn]);
    Some(rows)
}

async fn fetch_pack_into(
    tg: &TgClient,
    pack_name: &str,
    into: &mut HashMap<String, String>,
    all_into: &mut HashMap<String, Vec<(String, String)>>,
) -> usize {
    let Ok(val) = tg
        .call("getStickerSet", &json!({ "name": pack_name }))
        .await
    else {
        return 0;
    };
    let Some(stickers) = val.get("stickers").and_then(|v| v.as_array()) else {
        return 0;
    };
    let mut n = 0usize;
    let mut seen_in_pack = HashSet::new();
    for st in stickers {
        let Some(em) = st.get("emoji").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(cid) = st.get("custom_emoji_id").and_then(|v| v.as_str()) else {
            continue;
        };
        if em.is_empty() || cid.is_empty() {
            continue;
        }
        let k = pe_norm(em);
        if !pe_key_ok(&k) {
            continue;
        }
        n += 1;
        all_into
            .entry(k.clone())
            .or_default()
            .push((pack_name.to_string(), cid.to_string()));
        if seen_in_pack.insert(k.clone()) {
            into.insert(k, cid.to_string());
        }
    }
    n
}

/// Fetches Telegram topic icons, default packs, custom packs, primary pack, Iranian Premium packs
/// (filtered by `PE_IRAN_ONLY`), and per-emoji overrides into global state. Returns loaded emoji count.
pub async fn pe_load_all(tg: &TgClient, store: &Store) -> usize {
    let mut new_map: HashMap<String, String> = HashMap::new();
    let mut new_all: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut packs_loaded = 0usize;

    // 1. Forum topic icon stickers (lowest priority)
    if let Ok(Value::Array(arr)) = tg.call("getForumTopicIconStickers", &json!({})).await {
        for st in arr {
            let Some(em) = st.get("emoji").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(cid) = st.get("custom_emoji_id").and_then(|v| v.as_str()) else {
                continue;
            };
            let k = pe_norm(em);
            if pe_key_ok(&k) && !cid.is_empty() {
                new_map.entry(k.clone()).or_insert_with(|| cid.to_string());
                new_all
                    .entry(k)
                    .or_default()
                    .push(("topic".to_string(), cid.to_string()));
            }
        }
    }

    // 2-4. Default packs -> Custom admin packs -> Primary pack
    let extra_raw = store.get_cfg("bot2_pemoji_packs", "");
    let extra: Vec<String> = extra_raw
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let primary_raw = store.get_cfg("bot2_pemoji_primary", PE_DEFAULT_PRIMARY);
    let primary = if primary_raw.trim().is_empty() {
        PE_DEFAULT_PRIMARY.to_string()
    } else {
        primary_raw.trim().to_string()
    };

    let mut ordered_packs: Vec<String> = Vec::new();
    for p in PE_DEFAULT_PACKS {
        let ps = (*p).to_string();
        if !extra.contains(&ps) && ps != primary {
            ordered_packs.push(ps);
        }
    }
    for p in &extra {
        if *p != primary && !ordered_packs.contains(p) {
            ordered_packs.push(p.clone());
        }
    }
    ordered_packs.push(primary);

    for pack in &ordered_packs {
        if fetch_pack_into(tg, pack, &mut new_map, &mut new_all).await > 0 {
            packs_loaded += 1;
        }
    }

    // 5. Iranian Premium Packs (strictly filtered through PE_IRAN_ONLY)
    let iran_enabled = store.get_cfg("bot2_pemoji_iran", "1") != "0";
    if iran_enabled {
        for pack in PE_IRAN_PACKS {
            let mut ir_map: HashMap<String, String> = HashMap::new();
            let mut ir_all: HashMap<String, Vec<(String, String)>> = HashMap::new();
            if fetch_pack_into(tg, pack, &mut ir_map, &mut ir_all).await > 0 {
                packs_loaded += 1;
                for (k, cid) in ir_map {
                    if is_iran_allowed_emoji(&k) {
                        new_map.insert(k, cid);
                    }
                }
                for (k, vars) in ir_all {
                    if is_iran_allowed_emoji(&k) {
                        new_all.entry(k).or_default().extend(vars);
                    }
                }
            }
        }
    }

    // 6. Per-emoji manual overrides (highest priority)
    let ov_raw = store.get_cfg("bot2_pemoji_map", "{}");
    if let Ok(ov_map) = serde_json::from_str::<HashMap<String, String>>(&ov_raw) {
        for (k, v) in ov_map {
            let nk = pe_norm(&k);
            if pe_key_ok(&nk) && !v.trim().is_empty() {
                new_map.insert(nk, v.trim().to_string());
            }
        }
    }

    let off = store.get_cfg("bot2_premium_off", "0") == "1";
    let loaded = new_map.len();
    if let Ok(mut st) = state_lock().write() {
        st.is_bot2 = tg.is_bot2;
        st.off = off;
        st.iran_enabled = iran_enabled;
        st.map = new_map;
        st.all_variants = new_all;
        st.packs_loaded = packs_loaded;
        st.rebuild_index();
        st.sync_enabled();
    }
    loaded
}

/// Formats `/pemoji packs` listing catalog packs and active status.
pub fn format_packs_catalog(store: &Store) -> String {
    let extra_raw = store.get_cfg("bot2_pemoji_packs", "");
    let extra: Vec<&str> = extra_raw
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let prim_raw = store.get_cfg("bot2_pemoji_primary", PE_DEFAULT_PRIMARY);
    let prim = if prim_raw.trim().is_empty() {
        PE_DEFAULT_PRIMARY
    } else {
        prim_raw.trim()
    };
    let iran_on = store.get_cfg("bot2_pemoji_iran", "1") != "0";

    let mut lines = Vec::new();
    for &(nm, about) in PE_PACK_CATALOG {
        let mark = if nm == prim {
            "⭐"
        } else if PE_IRAN_PACKS.contains(&nm) {
            if iran_on { "🇮🇷" } else { "▫️" }
        } else if extra.contains(&nm) || PE_DEFAULT_PACKS.contains(&nm) {
            "✅"
        } else {
            "▫️"
        };
        lines.push(format!("{} <code>{}</code> — {}", mark, html_escape(nm), about));
    }
    format!(
        "📦 <b>پک‌های ایموجی پریمیوم ربات دوم</b>\n⭐ سبک اصلی · 🇮🇷 پک ایرانی · ✅ فعال\n\n{}\n\n\
         • تغییر سبک اصلی: <code>/pemoji style نام‌پک</code>\n\
         • افزودن پک: <code>/pemoji pack نام‌پک</code>\n\
         • پک‌های ایرانی: <code>/pemoji iran on|off</code>",
        lines.join("\n")
    )
}

/// Builds the admin status & help dashboard for `/b2premium` and `/pemoji`.
pub fn build_b2premium_dashboard(is_bot2: bool, store: &Store) -> String {
    let primary_raw = store.get_cfg("bot2_pemoji_primary", PE_DEFAULT_PRIMARY);
    let primary = if primary_raw.trim().is_empty() {
        PE_DEFAULT_PRIMARY
    } else {
        primary_raw.trim()
    };
    let iran_cfg = store.get_cfg("bot2_pemoji_iran", "1") != "0";
    let drafts_cfg = store.get_cfg("bot2_ai_drafts", "on") != "off";
    let guest_cfg = store.get_cfg("bot2_ai_guest", "on") != "off";
    let copy_cfg = store.get_cfg("bot2_ai_copy", "on") != "off";
    let react_cfg = store.get_cfg("bot2_ai_react", "on") != "off";

    let (
        enabled,
        map_len,
        packs_loaded,
        ok_sent,
        fail_sent,
        drafts_sent,
        draft_fail,
        stops,
        guest_ok,
        guest_fail,
        settings_rep,
        sample,
    ) = match state_lock().read() {
        Ok(st) => {
            let mut keys: Vec<&String> = st.map.keys().collect();
            keys.sort();
            let smp = keys
                .into_iter()
                .take(36)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            (
                st.enabled,
                st.map.len(),
                st.packs_loaded,
                st.ok_sent,
                st.fail_sent,
                st.drafts_sent,
                st.draft_fail,
                st.stops,
                st.guest_ok,
                st.guest_fail,
                st.settings_report.clone(),
                smp,
            )
        }
        Err(_) => (false, 0, 0, 0, 0, 0, 0, 0, 0, 0, String::new(), String::new()),
    };

    let bot_lbl = if is_bot2 {
        "🟢 Bot 2 (پریمیوم فعال)"
    } else {
        "⚪ Bot 1 (موتور پریمیوم ویژه Bot 2 است)"
    };
    let pe_status = if enabled { "روشن ✅" } else { "خاموش ⏸" };
    let iran_status = if iran_cfg {
        format!("روشن 🇮🇷 ({} ایموجی منتخب تمیز)", PE_IRAN_ONLY.len())
    } else {
        "خاموش ⏸".to_string()
    };
    let sample_block = if sample.is_empty() {
        String::new()
    } else {
        format!("\n\n🎨 نمونه فعال:\n{}", html_escape(&sample))
    };
    let settings_line = if settings_rep.is_empty() {
        "-".to_string()
    } else {
        html_escape(&settings_rep)
    };

    format!(
        "👑 <b>داشبورد پریمیوم ربات دوم (Rust v9.3.0)</b>\n\
         • نمونه فعلی: <b>{}</b>\n\
         • ایموجی پریمیوم: <b>{}</b> | بارگذاری: <b>{}</b> ایموجی از <b>{}</b> پک\n\
         • سبک اصلی: <code>{}</code>\n\
         • پک‌های ایرانی: <b>{}</b>\n\
         • آمار ارسال پریمیوم: موفق <b>{}</b> | خطا <b>{}</b>\n\
         • پیش‌نویس زنده (Draft + Stop): <b>{}</b> | ارسال <b>{}</b> | خطا <b>{}</b> | توقف کاربر <b>{}</b>\n\
         • حالت مهمان (Guest Mode): <b>{}</b> | موفق <b>{}</b> | خطا <b>{}</b>\n\
         • دکمه کپی کد: <b>{}</b> | واکنش پریمیوم: <b>{}</b>\n\
         • گزارش تنظیمات ربات: <code>{}</code>{}\n\n\
         ⚙️ <b>دستورات مدیریت:</b>\n\
         • <code>/pemoji on|off|reload</code>\n\
         • <code>/pemoji iran on|off</code>\n\
         • <code>/pemoji packs</code> · <code>/pemoji pack نام</code> · <code>/pemoji style نام</code>\n\
         • <code>/pemoji find 🔥</code> · <code>/pemoji clear</code>",
        bot_lbl,
        pe_status,
        map_len,
        packs_loaded,
        html_escape(primary),
        iran_status,
        ok_sent,
        fail_sent,
        if drafts_cfg { "روشن" } else { "خاموش" },
        drafts_sent,
        draft_fail,
        stops,
        if guest_cfg { "روشن" } else { "خاموش" },
        guest_ok,
        guest_fail,
        if copy_cfg { "روشن" } else { "خاموش" },
        if react_cfg { "روشن" } else { "خاموش" },
        settings_line,
        sample_block
    )
}

/// Decorates a Telegram poll question and options with Bot 2 custom emojis when active.
pub fn pe_decorate_poll(question: &str, options: &[String], is_bot2: bool) -> (String, Vec<String>) {
    if !is_bot2 || !pe_is_active() {
        return (question.to_string(), options.to_vec());
    }
    let dq = pe_decorate_html(question);
    let dopts = options.iter().map(|o| pe_decorate_html(o)).collect();
    (dq, dopts)
}

/// Decorates media captions with Bot 2 custom emojis when active.
pub fn pe_decorate_media(caption: &str, is_bot2: bool) -> String {
    if !is_bot2 || !pe_is_active() {
        return caption.to_string();
    }
    pe_decorate_html(caption)
}

/// Builds an interactive 24-variant inline picker (`pep:{cid}:{emoji}`) for an emoji.
pub fn build_pemoji_picker_kb(emoji: &str) -> Option<(String, Keyboard)> {
    let variants = pe_find_variants(emoji);
    if variants.is_empty() {
        return None;
    }
    let norm = pe_norm(emoji);
    let btns: Vec<InlineBtn> = variants
        .into_iter()
        .take(24)
        .enumerate()
        .map(|(i, (cid, _pack))| {
            let mut b = InlineBtn::cb(format!("#{}", i + 1), format!("pep:{}:{}", cid, norm));
            b.icon_custom_emoji_id = Some(cid);
            b
        })
        .collect();
    let kb = crate::tg::tidy_inline_rows(btns, 4);
    let header = format!(
        "✨ <b>انتخاب ایموجی پریمیوم برای {}</b>\nروی یکی از نمونه‌های زیر بزنید:",
        html_escape(&norm)
    );
    Some((header, kb))
}

/// Handles `pep:{custom_emoji_id}:{emoji}` inline picker selection callbacks.
pub async fn handle_pemoji_callback(
    tg: &TgClient,
    store: &Store,
    cb_id: &str,
    chat_id: i64,
    msg_id: i64,
    data: &str,
) -> bool {
    let Some(rest) = data.strip_prefix("pep:") else {
        return false;
    };
    let mut parts = rest.splitn(2, ':');
    let cid = parts.next().unwrap_or("").trim();
    let emoji = parts.next().unwrap_or("").trim();
    if cid.is_empty() || emoji.is_empty() {
        tg.answer_cb(cb_id, Some("⚠️ داده نامعتبر."), true).await;
        return true;
    }
    if pe_apply_single_override(store, emoji, cid) {
        tg.answer_cb(cb_id, Some("✅ ایموجی پریمیوم ذخیره شد."), false).await;
        let _ = tg
            .edit_html(
                chat_id,
                msg_id,
                &format!(
                    "✅ برای {} ایموجی پریمیوم <tg-emoji emoji-id=\"{}\">{}</tg-emoji> انتخاب شد.",
                    html_escape(emoji),
                    html_escape(cid),
                    html_escape(emoji)
                ),
                None,
            )
            .await;
    } else {
        tg.answer_cb(cb_id, Some("⚠️ ذخیره ناموفق بود."), true).await;
    }
    true
}

/// Extracts `custom_emoji` entities from a message (or its replied-to message)
/// and resolves them to `(custom_emoji_id, fallback_emoji)` via `getCustomEmojiStickers`.
pub async fn extract_custom_emoji_ids_from_msg(
    tg: &TgClient,
    msg: &crate::tg::Message,
) -> Vec<(String, String)> {
    let mut ids: Vec<String> = Vec::new();
    let collect = |ents: &Option<Vec<serde_json::Value>>, out: &mut Vec<String>| {
        if let Some(arr) = ents {
            for e in arr {
                if e.get("type").and_then(|v| v.as_str()) == Some("custom_emoji") {
                    if let Some(cid) = e.get("custom_emoji_id").and_then(|v| v.as_str()) {
                        let c = cid.trim().to_string();
                        if !c.is_empty() && !out.contains(&c) {
                            out.push(c);
                        }
                    }
                }
            }
        }
    };
    collect(&msg.entities, &mut ids);
    collect(&msg.caption_entities, &mut ids);
    if let Some(ref rep) = msg.reply_to_message {
        collect(&rep.entities, &mut ids);
        collect(&rep.caption_entities, &mut ids);
    }
    if ids.is_empty() {
        return Vec::new();
    }
    ids.truncate(50);
    let mut resolved = Vec::new();
    if let Ok(val) = tg
        .call("getCustomEmojiStickers", &serde_json::json!({ "custom_emoji_ids": ids }))
        .await
    {
        if let Some(arr) = val.as_array() {
            for st in arr {
                let cid = st.get("custom_emoji_id").and_then(|v| v.as_str()).unwrap_or("");
                let em = st.get("emoji").and_then(|v| v.as_str()).unwrap_or("");
                if !cid.is_empty() && !em.is_empty() {
                    resolved.push((cid.to_string(), em.to_string()));
                }
            }
        }
    }
    resolved
}

/// Validates that a Telegram sticker pack exists and is a `custom_emoji` set via `getStickerSet`.
pub async fn validate_sticker_set(tg: &TgClient, set_name: &str) -> Result<usize, String> {
    let clean = set_name.trim();
    if clean.is_empty() {
        return Err("نام پک خالی است.".to_string());
    }
    match tg.call("getStickerSet", &serde_json::json!({ "name": clean })).await {
        Ok(val) => {
            let cnt = val
                .get("stickers")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            if cnt == 0 {
                Err("پک خالی است.".to_string())
            } else {
                Ok(cnt)
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_map() -> HashMap<String, String> {
        let mut m = HashMap::new();
        m.insert(pe_norm("🔥"), "5310000000001".to_string());
        m.insert(pe_norm("✨"), "5310000000002".to_string());
        m.insert(pe_norm("🇮🇷"), "5310000000003".to_string());
        m.insert(pe_norm("❤"), "5310000000004".to_string());
        m.insert(pe_norm("1⃣"), "5310000000005".to_string());
        m.insert(pe_norm("📋"), "5310000000006".to_string());
        m.insert(pe_norm("🦁"), "5310000000007".to_string());
        m
    }

    #[test]
    fn test_pe_norm_and_iran_filter() {
        assert_eq!(pe_norm(" ❤️ "), "❤");
        assert_eq!(pe_norm("1️⃣"), "1\u{20e3}");
        assert!(pe_key_ok(&pe_norm("🔥")));
        assert!(pe_key_ok(&pe_norm("1️⃣")));
        assert!(!pe_key_ok("1"));
        assert!(!pe_key_ok("abc"));

        // Clean visual emojis from PE_IRAN_ONLY are allowed (even with FE0F variation selector)
        assert!(is_iran_allowed_emoji("🇮🇷"));
        assert!(is_iran_allowed_emoji("🦁"));
        assert!(is_iran_allowed_emoji("👑"));
        assert!(is_iran_allowed_emoji("🪙"));
        assert!(is_iran_allowed_emoji("💎"));
        assert!(is_iran_allowed_emoji("❤️"));
        assert!(is_iran_allowed_emoji("1️⃣"));
        assert!(is_iran_allowed_emoji("🔥"));
        assert!(is_iran_allowed_emoji("👌"));

        // Word-badge / excluded emojis must NOT pass the Iranian whitelist
        assert!(!is_iran_allowed_emoji("❌"));
        assert!(!is_iran_allowed_emoji("🔞"));
        assert!(!is_iran_allowed_emoji("💩"));
        assert!(!is_iran_allowed_emoji("🤡"));
    }

    #[test]
    fn test_pe_decorate_html_preserves_code_pre_tags_existing_tg_emoji_and_caps_80() {
        let map = sample_map();

        // 1. Existing <tg-emoji> must NOT abort decoration of subsequent emojis AND must NOT double-wrap!
        let input = r#"سلام <tg-emoji emoji-id="99999">🔥</tg-emoji> و ✨ و ❤️ و 🇮🇷 و <code>🔥 ✨</code> و <pre class="rs">🦁 1️⃣</pre> و <a href="https://ex.com/🔥">🦁</a>"#;
        let out = pe_decorate_html_with_map(input, &map);

        // Existing tg-emoji preserved intact without double wrapping
        assert!(
            out.contains(r#"<tg-emoji emoji-id="99999">🔥</tg-emoji>"#),
            "existing tg-emoji altered: {}",
            out
        );
        assert!(
            !out.contains(r#"<tg-emoji emoji-id="99999"><tg-emoji"#),
            "double-wrapped tg-emoji: {}",
            out
        );
        // Subsequent emojis decorated!
        assert!(out.contains(r#"<tg-emoji emoji-id="5310000000002">✨</tg-emoji>"#));
        assert!(out.contains(r#"<tg-emoji emoji-id="5310000000004">❤️</tg-emoji>"#));
        assert!(out.contains(r#"<tg-emoji emoji-id="5310000000003">🇮🇷</tg-emoji>"#));
        // Inside <code> and <pre> untouched!
        assert!(out.contains("<code>🔥 ✨</code>"));
        assert!(out.contains(r#"<pre class="rs">🦁 1️⃣</pre>"#));
        // Tag attribute href untouched, inner link text decorated!
        assert!(out.contains(
            r#"<a href="https://ex.com/🔥"><tg-emoji emoji-id="5310000000007">🦁</tg-emoji></a>"#
        ));

        // 2. Hard cap at 80 replacements per message
        let many = "🔥 ".repeat(110);
        let capped = pe_decorate_html_with_map(&many, &map);
        let replaced = capped.matches("<tg-emoji ").count();
        assert_eq!(replaced, PE_MAX_PER_MSG);
        assert_eq!(capped.matches('🔥').count(), 110);
    }

    #[test]
    fn test_pe_decorate_kb_promotes_icon_and_preserves_style_and_copy_text() {
        let map = sample_map();
        let mut copy_btn = InlineBtn::copy_text("📋 کپی کد", "cargo test");
        copy_btn.style = Some("primary".to_string());

        let mut already_icon = InlineBtn::cb("🔥 داغ", "hot");
        already_icon.icon_custom_emoji_id = Some("existing_id".to_string());

        let kb = vec![
            vec![
                InlineBtn::cb_styled("✨ اجرای سریع", "run_fast", "success"),
                InlineBtn::cb("🦁", "cell_1"),
            ],
            vec![copy_btn, already_icon],
        ];

        let dec = pe_decorate_kb_with_map(&kb, &map);
        // Leading emoji moved to icon_custom_emoji_id, text trimmed, style preserved
        assert_eq!(dec[0][0].icon_custom_emoji_id.as_deref(), Some("5310000000002"));
        assert_eq!(dec[0][0].text, "اجرای سریع");
        assert_eq!(dec[0][0].style.as_deref(), Some("success"));
        assert_eq!(dec[0][0].callback_data.as_deref(), Some("run_fast"));

        // Emoji-only callback button keeps U+2060 word joiner
        assert_eq!(dec[0][1].icon_custom_emoji_id.as_deref(), Some("5310000000007"));
        assert_eq!(dec[0][1].text, "\u{2060}");

        // Copy button gets icon promoted while preserving copy_text and primary style
        assert_eq!(dec[1][0].icon_custom_emoji_id.as_deref(), Some("5310000000006"));
        assert_eq!(dec[1][0].text, "کپی کد");
        assert_eq!(dec[1][0].style.as_deref(), Some("primary"));
        assert_eq!(
            dec[1][0].copy_text.as_ref().map(|c| c.text.as_str()),
            Some("cargo test")
        );

        // Button that already had icon_custom_emoji_id is untouched
        assert_eq!(dec[1][1].icon_custom_emoji_id.as_deref(), Some("existing_id"));
        assert_eq!(dec[1][1].text, "🔥 داغ");
    }

    #[test]
    fn test_b2ai_attach_copy_btn() {
        let html = "نتیجه:\n<pre><code>let x = 1 &lt; 2 &amp;&amp; true;</code></pre>";
        // Disabled on Bot 1
        assert!(b2ai_attach_copy_btn(html, None, false, true).is_none());
        // Disabled when copy_enabled is false
        assert!(b2ai_attach_copy_btn(html, None, true, false).is_none());

        // Enabled on Bot 2: extracts unescaped code & prepends primary copy button
        let existing = vec![vec![InlineBtn::cb("بعدی", "next")]];
        let kb = b2ai_attach_copy_btn(html, Some(existing), true, true).unwrap();
        assert_eq!(kb.len(), 2);
        assert_eq!(kb[0][0].text, "📋 کپی کد");
        assert_eq!(kb[0][0].style.as_deref(), Some("primary"));
        assert_eq!(
            kb[0][0].copy_text.as_ref().map(|c| c.text.as_str()),
            Some("let x = 1 < 2 && true;")
        );
        assert_eq!(kb[1][0].text, "بعدی");

        // Rejects code longer than 256 chars
        let too_long = format!("<code>{}</code>", "a".repeat(260));
        assert!(b2ai_attach_copy_btn(&too_long, None, true, true).is_none());
    }

    #[test]
    fn test_pe_decorate_poll_media_and_picker() {
        let opts = vec!["گزینه 🔥 اول".to_string(), "گزینه ✨ دوم".to_string()];
        // Bot 1 leaves poll/media undecorated
        let (q1, o1) = pe_decorate_poll("سوال 🔥؟", &opts, false);
        assert_eq!(q1, "سوال 🔥؟");
        assert_eq!(o1, opts);
        assert_eq!(pe_decorate_media("کپشن 🔥", false), "کپشن 🔥");
        // Picker returns None safely when no variants are loaded for an unknown symbol
        assert!(build_pemoji_picker_kb("🪨").is_none());
    }
}
