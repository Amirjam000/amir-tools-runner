//! Asynchronous Telegram Bot API 9.x/10.x client with:
//! - Secret scrubbing on every outgoing message/caption
//! - `allow_sending_without_reply` support & `"message is not modified"` handling
//! - Inline query support (`answerInlineQuery`)
//! - Rich message helper (`sendRichMessage`) with graceful fallback
//! - Bot 1 / Bot 2 isolated mention & prefix detection
//! - Streaming multipart uploads, reactions, message effects & group moderation

use crate::security::scrub_secrets_text;
use anyhow::{Context, Result};
use regex::Regex;
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::fs::File;
use tokio_util::io::ReaderStream;

pub const EFFECT_FIRE: &str = "5107584321108051014";
pub const EFFECT_PARTY: &str = "5046509860389126442";
pub const EFFECT_HEART: &str = "5159385139981059251";
#[allow(dead_code)]
pub const EFFECT_THUMBS_UP: &str = "5104841245755180586";

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct User {
    pub id: i64,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub first_name: String,
    pub last_name: Option<String>,
    pub username: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Chat {
    pub id: i64,
    #[serde(rename = "type", default)]
    pub kind: String,
    pub title: Option<String>,
    pub username: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FileMeta {
    pub file_id: String,
    pub file_size: Option<u64>,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PhotoSize {
    pub file_id: String,
    pub width: u32,
    pub height: u32,
    pub file_size: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Message {
    pub message_id: i64,
    #[serde(default)]
    pub date: i64,
    #[serde(default)]
    pub chat: Chat,
    pub from: Option<User>,
    pub text: Option<String>,
    pub caption: Option<String>,
    pub reply_to_message: Option<Box<Message>>,
    pub new_chat_members: Option<Vec<User>>,
    pub left_chat_member: Option<User>,
    pub document: Option<FileMeta>,
    pub video: Option<FileMeta>,
    pub audio: Option<FileMeta>,
    pub voice: Option<FileMeta>,
    pub sticker: Option<FileMeta>,
    pub animation: Option<FileMeta>,
    pub photo: Option<Vec<PhotoSize>>,
    pub forward_origin: Option<Value>,
    pub forward_from: Option<User>,
    pub forward_from_chat: Option<Chat>,
}

impl Message {
    pub fn body(&self) -> &str {
        self.text.as_deref().or(self.caption.as_deref()).unwrap_or("")
    }

    pub fn is_forwarded(&self) -> bool {
        self.forward_origin.is_some() || self.forward_from.is_some() || self.forward_from_chat.is_some()
    }

    pub fn has_media(&self) -> bool {
        self.photo.is_some()
            || self.video.is_some()
            || self.document.is_some()
            || self.audio.is_some()
            || self.voice.is_some()
            || self.sticker.is_some()
            || self.animation.is_some()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CallbackQuery {
    pub id: String,
    pub from: User,
    pub message: Option<Message>,
    pub data: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct InlineQuery {
    pub id: String,
    pub from: User,
    pub query: String,
    #[serde(default)]
    pub offset: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Update {
    pub update_id: i64,
    pub message: Option<Message>,
    pub edited_message: Option<Message>,
    pub callback_query: Option<CallbackQuery>,
    pub inline_query: Option<InlineQuery>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InlineBtn {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callback_data: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

impl InlineBtn {
    pub fn cb(text: impl Into<String>, data: impl Into<String>) -> Self {
        let mut cd = data.into();
        // Telegram enforces a 64-byte UTF-8 ceiling on callback_data.
        while cd.len() > 64 {
            cd.pop();
        }
        Self {
            text: text.into(),
            callback_data: Some(cd),
            url: None,
            style: None,
        }
    }

    pub fn cb_styled(text: impl Into<String>, data: impl Into<String>, style: impl Into<String>) -> Self {
        let mut b = Self::cb(text, data);
        let st = style.into();
        if !st.is_empty() {
            b.style = Some(st);
        }
        b
    }

    pub fn url(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            callback_data: None,
            url: Some(url.into()),
            style: None,
        }
    }
}

pub type Keyboard = Vec<Vec<InlineBtn>>;

fn strip_kb_styles(kb: &Keyboard) -> Keyboard {
    kb.iter()
        .map(|row| {
            row.iter()
                .map(|b| InlineBtn {
                    text: b.text.clone(),
                    callback_data: b.callback_data.clone(),
                    url: b.url.clone(),
                    style: None,
                })
                .collect()
        })
        .collect()
}

#[derive(Clone)]
pub struct TgClient {
    pub http: reqwest::Client,
    base: String,
    file_base: String,
    is_local_api: bool,
    mtproto: Option<std::sync::Arc<crate::mtproto::MtprotoUploader>>,
}

impl TgClient {
    #[allow(dead_code)]
    pub fn new(api_base: &str, token: &str) -> Result<Self> {
        Self::new_with_mtproto(api_base, token, 0, "", false)
    }

    pub fn new_with_mtproto(
        api_base: &str,
        token: &str,
        tg_api_id: i32,
        tg_api_hash: &str,
        mtproto_enabled: bool,
    ) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .connect_timeout(Duration::from_secs(15))
            .user_agent("AmirToolsRust/7.5")
            .build()?;
        let base_trim = api_base.trim_end_matches('/');
        let is_local_api = !base_trim.contains("api.telegram.org");
        let mtproto = if mtproto_enabled && tg_api_id > 0 && tg_api_hash.len() >= 16 {
            let up = crate::mtproto::MtprotoUploader::new(
                tg_api_id,
                tg_api_hash.to_string(),
                token.to_string(),
            );
            if up.is_configured() {
                Some(std::sync::Arc::new(up))
            } else {
                None
            }
        } else {
            None
        };
        Ok(Self {
            http,
            base: format!("{}/bot{}", base_trim, token),
            file_base: format!("{}/file/bot{}", base_trim, token),
            is_local_api,
            mtproto,
        })
    }

    pub async fn call(&self, method: &str, body: &Value) -> Result<Value> {
        let url = format!("{}/{}", self.base, method);
        let resp = self.http.post(&url).json(body).send().await?;
        let val: Value = resp.json().await.context("invalid Telegram JSON")?;
        if val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            Ok(val.get("result").cloned().unwrap_or(Value::Null))
        } else {
            let desc = val
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("Telegram API error");
            anyhow::bail!("{}", scrub_secrets_text(desc))
        }
    }

    pub async fn get_me(&self) -> Result<User> {
        let v = self.call("getMe", &json!({})).await?;
        Ok(serde_json::from_value(v)?)
    }

    pub async fn remove_webhook(&self) {
        let _ = self.call("deleteWebhook", &json!({"drop_pending_updates": false})).await;
    }

    pub async fn get_updates(&self, offset: i64, timeout: u32) -> Result<Vec<Update>> {
        let body = json!({
            "offset": offset,
            "timeout": timeout,
            "allowed_updates": ["message", "edited_message", "callback_query", "inline_query"]
        });
        let v = self.call("getUpdates", &body).await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub async fn send_action(&self, chat_id: i64, action: &str) {
        let _ = self.call("sendChatAction", &json!({ "chat_id": chat_id, "action": action })).await;
    }

    pub async fn set_reaction(&self, chat_id: i64, message_id: i64, emoji: &str) {
        let _ = self
            .call(
                "setMessageReaction",
                &json!({
                    "chat_id": chat_id,
                    "message_id": message_id,
                    "reaction": [{ "type": "emoji", "emoji": emoji }]
                }),
            )
            .await;
    }

    pub async fn send_html(&self, chat_id: i64, text: &str, reply_to: Option<i64>, kb: Option<Keyboard>) -> Result<Message> {
        self.send_html_full(chat_id, text, reply_to, kb, None, true).await
    }

    pub async fn send_html_full(
        &self,
        chat_id: i64,
        text: &str,
        reply_to: Option<i64>,
        kb: Option<Keyboard>,
        effect_id: Option<&str>,
        disable_preview: bool,
    ) -> Result<Message> {
        let scrubbed = scrub_secrets_text(text);
        let chunks = split_message(&scrubbed, 3950);
        let mut last: Option<Message> = None;
        for (i, ch) in chunks.iter().enumerate() {
            let is_last = i + 1 == chunks.len();
            let mut body = json!({
                "chat_id": chat_id,
                "text": ch,
                "parse_mode": "HTML",
                "link_preview_options": { "is_disabled": disable_preview }
            });
            if i == 0 {
                if let Some(mid) = reply_to {
                    body["reply_parameters"] = json!({
                        "message_id": mid,
                        "allow_sending_without_reply": true
                    });
                }
                if let Some(ef) = effect_id {
                    if chat_id > 0 {
                        body["message_effect_id"] = json!(ef);
                    }
                }
            }
            if is_last {
                if let Some(ref k) = kb {
                    body["reply_markup"] = json!({ "inline_keyboard": k });
                }
            }
            let res = match self.call("sendMessage", &body).await {
                Ok(v) => Ok(v),
                Err(_) => {
                    let mut fallback = json!({
                        "chat_id": chat_id,
                        "text": strip_html_tags(ch),
                        "link_preview_options": { "is_disabled": disable_preview }
                    });
                    if i == 0 {
                        if let Some(mid) = reply_to {
                            fallback["reply_parameters"] = json!({
                                "message_id": mid,
                                "allow_sending_without_reply": true
                            });
                        }
                    }
                    if is_last {
                        if let Some(ref k) = kb {
                            fallback["reply_markup"] = json!({ "inline_keyboard": strip_kb_styles(k) });
                        }
                    }
                    self.call("sendMessage", &fallback).await
                }
            }?;
            last = serde_json::from_value(res).ok();
        }
        last.context("no message sent")
    }

    pub async fn edit_html(&self, chat_id: i64, message_id: i64, text: &str, kb: Option<Keyboard>) -> Result<()> {
        let scrubbed = truncate_str(&scrub_secrets_text(text), 4000);
        let mut body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "text": scrubbed,
            "parse_mode": "HTML",
            "link_preview_options": { "is_disabled": true }
        });
        if let Some(ref k) = kb {
            body["reply_markup"] = json!({ "inline_keyboard": k });
        }
        match self.call("editMessageText", &body).await {
            Ok(_) => Ok(()),
            Err(e) => {
                if e.to_string().to_lowercase().contains("message is not modified") {
                    return Ok(());
                }
                let mut fb = json!({
                    "chat_id": chat_id,
                    "message_id": message_id,
                    "text": strip_html_tags(&scrubbed),
                    "link_preview_options": { "is_disabled": true }
                });
                if let Some(ref k) = kb {
                    fb["reply_markup"] = json!({ "inline_keyboard": strip_kb_styles(k) });
                }
                match self.call("editMessageText", &fb).await {
                    Ok(_) => Ok(()),
                    Err(e2) if e2.to_string().to_lowercase().contains("message is not modified") => Ok(()),
                    Err(e2) => Err(e2),
                }
            }
        }
    }

    pub async fn delete(&self, chat_id: i64, message_id: i64) {
        let _ = self
            .call("deleteMessage", &json!({ "chat_id": chat_id, "message_id": message_id }))
            .await;
    }

    pub async fn answer_cb(&self, id: &str, text: Option<&str>, alert: bool) {
        let mut body = json!({ "callback_query_id": id, "show_alert": alert });
        if let Some(t) = text {
            body["text"] = json!(truncate_str(&scrub_secrets_text(t), 195));
        }
        let _ = self.call("answerCallbackQuery", &body).await;
    }

    pub async fn answer_inline(&self, id: &str, results: Value, cache_time: u32) {
        let _ = self
            .call(
                "answerInlineQuery",
                &json!({
                    "inline_query_id": id,
                    "results": results,
                    "cache_time": cache_time
                }),
            )
            .await;
    }

    pub async fn send_file(
        &self,
        chat_id: i64,
        method: &str,
        field: &str,
        path: &Path,
        filename: &str,
        caption_html: &str,
        reply_to: Option<i64>,
        kb: Option<Keyboard>,
    ) -> Result<Message> {
        let meta_len = tokio::fs::metadata(path)
            .await
            .context("cannot stat upload file")?
            .len();
        const STD_BOT_API_LIMIT: u64 = 49 * 1024 * 1024;
        if !self.is_local_api && meta_len > STD_BOT_API_LIMIT {
            if let Some(ref mt) = self.mtproto {
                let mid = mt
                    .send_large_file(chat_id, method, path, filename, caption_html, reply_to, kb)
                    .await?;
                return Ok(Message {
                    message_id: mid,
                    chat: Chat {
                        id: chat_id,
                        ..Default::default()
                    },
                    ..Default::default()
                });
            }
            anyhow::bail!("فایل بزرگ‌تر از ۴۹ مگابایت است و MTProto فعال نیست.");
        }
        let file = File::open(path).await.context("cannot open upload file")?;
        let len = meta_len;
        let stream = ReaderStream::new(file);
        let body = reqwest::Body::wrap_stream(stream);
        let part = Part::stream_with_length(body, len).file_name(filename.to_string());
        let cap = truncate_str(&scrub_secrets_text(caption_html), 1000);
        let mut form = Form::new()
            .text("chat_id", chat_id.to_string())
            .text("caption", cap)
            .text("parse_mode", "HTML")
            .part(field.to_string(), part);
        if method == "sendVideo" {
            form = form.text("supports_streaming", "true");
        }
        if let Some(mid) = reply_to {
            form = form.text(
                "reply_parameters",
                json!({"message_id": mid, "allow_sending_without_reply": true}).to_string(),
            );
        }
        if let Some(k) = kb {
            form = form.text("reply_markup", json!({"inline_keyboard": k}).to_string());
        }
        let url = format!("{}/{}", self.base, method);
        let resp = self.http.post(&url).multipart(form).send().await?;
        let val: Value = resp.json().await?;
        if val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            Ok(serde_json::from_value(val["result"].clone())?)
        } else {
            anyhow::bail!("{}", scrub_secrets_text(val.get("description").and_then(|v| v.as_str()).unwrap_or("upload failed")))
        }
    }

    pub async fn send_photo_bytes(
        &self,
        chat_id: i64,
        bytes: Vec<u8>,
        filename: &str,
        caption_html: &str,
        reply_to: Option<i64>,
        kb: Option<Keyboard>,
    ) -> Result<Message> {
        let part = Part::bytes(bytes).file_name(filename.to_string());
        let mut form = Form::new()
            .text("chat_id", chat_id.to_string())
            .text("caption", truncate_str(&scrub_secrets_text(caption_html), 1000))
            .text("parse_mode", "HTML")
            .part("photo", part);
        if let Some(mid) = reply_to {
            form = form.text(
                "reply_parameters",
                json!({"message_id": mid, "allow_sending_without_reply": true}).to_string(),
            );
        }
        if let Some(k) = kb {
            form = form.text("reply_markup", json!({"inline_keyboard": k}).to_string());
        }
        let url = format!("{}/sendPhoto", self.base);
        let resp = self.http.post(&url).multipart(form).send().await?;
        let val: Value = resp.json().await?;
        if val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            Ok(serde_json::from_value(val["result"].clone())?)
        } else {
            anyhow::bail!("{}", scrub_secrets_text(val.get("description").and_then(|v| v.as_str()).unwrap_or("sendPhoto failed")))
        }
    }

    pub async fn send_document_bytes(
        &self,
        chat_id: i64,
        bytes: Vec<u8>,
        filename: &str,
        caption_html: &str,
        reply_to: Option<i64>,
        kb: Option<Keyboard>,
    ) -> Result<Message> {
        let part = Part::bytes(bytes).file_name(filename.to_string());
        let mut form = Form::new()
            .text("chat_id", chat_id.to_string())
            .text("caption", truncate_str(&scrub_secrets_text(caption_html), 1000))
            .text("parse_mode", "HTML")
            .part("document", part);
        if let Some(mid) = reply_to {
            form = form.text(
                "reply_parameters",
                json!({"message_id": mid, "allow_sending_without_reply": true}).to_string(),
            );
        }
        if let Some(k) = kb {
            form = form.text("reply_markup", json!({"inline_keyboard": k}).to_string());
        }
        let url = format!("{}/sendDocument", self.base);
        let resp = self.http.post(&url).multipart(form).send().await?;
        let val: Value = resp.json().await?;
        if val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            Ok(serde_json::from_value(val["result"].clone())?)
        } else {
            anyhow::bail!("{}", scrub_secrets_text(val.get("description").and_then(|v| v.as_str()).unwrap_or("sendDocument failed")))
        }
    }

    pub async fn send_audio_bytes(
        &self,
        chat_id: i64,
        bytes: Vec<u8>,
        filename: &str,
        caption_html: &str,
        reply_to: Option<i64>,
    ) -> Result<Message> {
        let part = Part::bytes(bytes).file_name(filename.to_string());
        let mut form = Form::new()
            .text("chat_id", chat_id.to_string())
            .text("caption", truncate_str(&scrub_secrets_text(caption_html), 1000))
            .text("parse_mode", "HTML")
            .part("audio", part);
        if let Some(mid) = reply_to {
            form = form.text(
                "reply_parameters",
                json!({"message_id": mid, "allow_sending_without_reply": true}).to_string(),
            );
        }
        let url = format!("{}/sendAudio", self.base);
        let resp = self.http.post(&url).multipart(form).send().await?;
        let val: Value = resp.json().await?;
        if val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            Ok(serde_json::from_value(val["result"].clone())?)
        } else {
            anyhow::bail!("{}", scrub_secrets_text(val.get("description").and_then(|v| v.as_str()).unwrap_or("sendAudio failed")))
        }
    }

    pub async fn download_tg_file(&self, file_id: &str, dest: &Path) -> Result<()> {
        let info = self.call("getFile", &json!({ "file_id": file_id })).await?;
        let fpath = info.get("file_path").and_then(|v| v.as_str()).context("no file_path")?;
        let url = format!("{}/{}", self.file_base, fpath);
        let bytes = self.http.get(&url).send().await?.bytes().await?;
        tokio::fs::write(dest, &bytes).await?;
        Ok(())
    }

    pub async fn is_admin(&self, chat_id: i64, user_id: i64) -> bool {
        let Ok(v) = self.call("getChatMember", &json!({ "chat_id": chat_id, "user_id": user_id })).await else {
            return false;
        };
        matches!(
            v.get("status").and_then(|s| s.as_str()).unwrap_or(""),
            "creator" | "administrator"
        )
    }

    pub async fn ban_member(&self, chat_id: i64, user_id: i64) -> Result<()> {
        self.call("banChatMember", &json!({ "chat_id": chat_id, "user_id": user_id })).await?;
        Ok(())
    }

    pub async fn unban_member(&self, chat_id: i64, user_id: i64) -> Result<()> {
        self.call("unbanChatMember", &json!({ "chat_id": chat_id, "user_id": user_id, "only_if_banned": true })).await?;
        Ok(())
    }

    pub async fn mute_member(&self, chat_id: i64, user_id: i64, can_send: bool, until_date: Option<i64>) -> Result<()> {
        let mut body = json!({
            "chat_id": chat_id,
            "user_id": user_id,
            "permissions": {
                "can_send_messages": can_send,
                "can_send_audios": can_send,
                "can_send_documents": can_send,
                "can_send_photos": can_send,
                "can_send_videos": can_send,
                "can_send_other_messages": can_send
            }
        });
        if let Some(u) = until_date {
            body["until_date"] = json!(u);
        }
        self.call("restrictChatMember", &body).await?;
        Ok(())
    }

    pub async fn pin_message(&self, chat_id: i64, message_id: i64) -> Result<()> {
        self.call("pinChatMessage", &json!({ "chat_id": chat_id, "message_id": message_id })).await?;
        Ok(())
    }
}

pub fn text_addresses_bot(text: &str, bot_uname: &str, is_bot2: bool, is_reply_to_bot: bool) -> bool {
    if is_reply_to_bot {
        return true;
    }
    let low = text.trim().to_lowercase();
    if low.is_empty() {
        return false;
    }
    let def_handle = if is_bot2 { "amirtools_app" } else { "game_iran_amir_bot" };
    if low.contains(&format!("@{}", def_handle)) {
        return true;
    }
    if !bot_uname.is_empty() && low.contains(&format!("@{}", bot_uname.trim_start_matches('@').to_lowercase())) {
        return true;
    }
    static CALL_RE: OnceLock<Regex> = OnceLock::new();
    let re = CALL_RE.get_or_init(|| {
        Regex::new(r"^(?:ربات|بات|bot|ai|ask|/ai|/ask|هوش\s*مصنوعی)(?:$|[\s:،,!؟?.])").unwrap()
    });
    re.is_match(&low)
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

pub fn truncate_str(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = chars[..max_chars.saturating_sub(1)].iter().collect();
        out.push('…');
        out
    }
}

pub fn split_message(s: &str, max_chars: usize) -> Vec<String> {
    if s.chars().count() <= max_chars {
        return vec![s.to_string()];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;
    for line in s.split_inclusive('\n') {
        let ll = line.chars().count();
        if cur_len + ll > max_chars && !cur.is_empty() {
            out.push(cur);
            cur = String::new();
            cur_len = 0;
        }
        if ll > max_chars {
            for ch in line.chars() {
                cur.push(ch);
                cur_len += 1;
                if cur_len >= max_chars {
                    out.push(cur);
                    cur = String::new();
                    cur_len = 0;
                }
            }
        } else {
            cur.push_str(line);
            cur_len += ll;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bot_mention_isolation() {
        assert!(text_addresses_bot("@game_iran_amir_bot سلام", "game_iran_amir_bot", false, false));
        assert!(!text_addresses_bot("@game_iran_amir_bot سلام", "Amirtools_app", true, false));
        assert!(text_addresses_bot("@Amirtools_app سلام", "Amirtools_app", true, false));
        assert!(!text_addresses_bot("باتری لپتاپ", "Amirtools_app", true, false));
        assert!(text_addresses_bot("ربات سلام", "Amirtools_app", true, false));
    }

    #[test]
    fn test_cb_64_byte_ceiling() {
        let b = InlineBtn::cb("x", "a".repeat(90));
        assert!(b.callback_data.unwrap().len() <= 64);
    }
}
