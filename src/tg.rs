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
    pub message_thread_id: Option<i64>,
    pub is_topic_message: Option<bool>,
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
    pub video_note: Option<FileMeta>,
    pub photo: Option<Vec<PhotoSize>>,
    pub contact: Option<Value>,
    pub location: Option<Value>,
    pub venue: Option<Value>,
    pub dice: Option<Value>,
    pub game: Option<Value>,
    pub story: Option<Value>,
    pub via_bot: Option<User>,
    pub entities: Option<Vec<Value>>,
    pub caption_entities: Option<Vec<Value>>,
    pub has_media_spoiler: Option<bool>,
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
            || self.video_note.is_some()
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
    pub inline_message_id: Option<String>,
    pub data: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ChosenInlineResult {
    pub result_id: String,
    pub from: User,
    #[serde(default)]
    pub inline_message_id: Option<String>,
    #[serde(default)]
    pub query: String,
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
pub struct StoppedMessageGeneration {
    pub draft_id: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GuestMessage {
    pub guest_query_id: Option<String>,
    pub from: Option<User>,
    pub text: Option<String>,
    pub caption: Option<String>,
    pub reply_to_message: Option<Box<Message>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Update {
    pub update_id: i64,
    pub message: Option<Message>,
    pub edited_message: Option<Message>,
    pub channel_post: Option<Message>,
    pub edited_channel_post: Option<Message>,
    pub callback_query: Option<CallbackQuery>,
    pub inline_query: Option<InlineQuery>,
    pub chosen_inline_result: Option<ChosenInlineResult>,
    pub my_chat_member: Option<Value>,
    pub chat_join_request: Option<Value>,
    pub poll: Option<Value>,
    pub poll_answer: Option<Value>,
    pub widget_query: Option<Value>,
    pub shared_widget_query: Option<Value>,
    pub stopped_message_generation: Option<StoppedMessageGeneration>,
    pub guest_message: Option<GuestMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CopyTextButton {
    pub text: String,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_custom_emoji_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_text: Option<CopyTextButton>,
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
            icon_custom_emoji_id: None,
            copy_text: None,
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
            icon_custom_emoji_id: None,
            copy_text: None,
        }
    }

    pub fn copy(text: impl Into<String>, copy_val: impl Into<String>) -> Self {
        let val: String = copy_val.into().chars().take(256).collect();
        Self {
            text: text.into(),
            callback_data: None,
            url: None,
            style: None,
            icon_custom_emoji_id: None,
            copy_text: Some(CopyTextButton { text: val }),
        }
    }

    pub fn copy_text(text: impl Into<String>, copy_val: impl Into<String>) -> Self {
        Self::copy(text, copy_val)
    }
}

pub type Keyboard = Vec<Vec<InlineBtn>>;

fn strip_kb_styles(kb: &Keyboard) -> Keyboard {
    kb.iter()
        .filter_map(|row| {
            let cleaned: Vec<InlineBtn> = row
                .iter()
                .filter_map(|b| {
                    // Dropping copy_text on fallback would leave an actionless button rejected by Telegram.
                    if b.callback_data.is_none() && b.url.is_none() {
                        return None;
                    }
                    Some(InlineBtn {
                        text: b.text.clone(),
                        callback_data: b.callback_data.clone(),
                        url: b.url.clone(),
                        style: None,
                        icon_custom_emoji_id: None,
                        copy_text: None,
                    })
                })
                .collect();
            if cleaned.is_empty() { None } else { Some(cleaned) }
        })
        .collect()
}

fn kb_has_diff(orig: &Keyboard, dec: &Keyboard) -> bool {
    if orig.len() != dec.len() {
        return true;
    }
    orig.iter().zip(dec.iter()).any(|(r1, r2)| {
        r1.len() != r2.len()
            || r1.iter().zip(r2.iter()).any(|(a, b)| {
                a.text != b.text || a.icon_custom_emoji_id != b.icon_custom_emoji_id
            })
    })
}

fn text_is_rtl(s: &str) -> bool {
    s.chars().any(|c| {
        ('\u{0600}'..='\u{06FF}').contains(&c)
            || ('\u{0750}'..='\u{077F}').contains(&c)
            || ('\u{FB50}'..='\u{FEFF}').contains(&c)
    })
}

#[derive(Clone)]
pub struct TgClient {
    pub http: reqwest::Client,
    pub is_bot2: bool,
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
            .user_agent("AmirToolsRust/9.3")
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
            is_bot2: false,
            base: format!("{}/bot{}", base_trim, token),
            file_base: format!("{}/file/bot{}", base_trim, token),
            is_local_api,
            mtproto,
        })
    }

    pub fn with_bot2(mut self, is_bot2: bool) -> Self {
        self.is_bot2 = is_bot2;
        self
    }

    fn private_thread_id(&self, chat_id: i64) -> Option<i64> {
        if self.is_bot2 && chat_id > 0 {
            crate::premium::b2_private_thread_for(chat_id)
        } else {
            None
        }
    }

    pub async fn call(&self, method: &str, body: &Value) -> Result<Value> {
        let url = format!("{}/{}", self.base, method);
        let backoffs_ms = [300u64, 900, 2000];
        let mut last_err = anyhow::anyhow!("Telegram API error");

        for attempt in 0..=backoffs_ms.len() {
            let send_res = self.http.post(&url).json(body).send().await;
            match send_res {
                Ok(resp) => {
                    let status = resp.status();
                    let text_res = resp.text().await;
                    let raw = match text_res {
                        Ok(t) => t,
                        Err(e) => {
                            last_err = anyhow::anyhow!("{}", scrub_secrets_text(&e.to_string()));
                            if attempt < backoffs_ms.len() {
                                tokio::time::sleep(Duration::from_millis(backoffs_ms[attempt])).await;
                                continue;
                            }
                            return Err(last_err);
                        }
                    };
                    if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                        if val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                            return Ok(val.get("result").cloned().unwrap_or(Value::Null));
                        }
                        let err_code = val.get("error_code").and_then(|v| v.as_u64()).unwrap_or(status.as_u16() as u64);
                        let desc = val
                            .get("description")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Telegram API error");
                        if err_code == 429 && attempt < backoffs_ms.len() {
                            let ra = val
                                .get("parameters")
                                .and_then(|p| p.get("retry_after"))
                                .and_then(|v| v.as_f64())
                                .unwrap_or(1.0)
                                .clamp(0.1, 10.0);
                            tokio::time::sleep(Duration::from_secs_f64(ra)).await;
                            continue;
                        }
                        if (status.is_server_error() || err_code >= 500) && attempt < backoffs_ms.len() {
                            tokio::time::sleep(Duration::from_millis(backoffs_ms[attempt])).await;
                            continue;
                        }
                        anyhow::bail!("{}", scrub_secrets_text(desc));
                    } else if (status.is_server_error() || status.as_u16() == 429)
                        && attempt < backoffs_ms.len()
                    {
                        tokio::time::sleep(Duration::from_millis(backoffs_ms[attempt])).await;
                        continue;
                    } else {
                        anyhow::bail!("invalid Telegram JSON (HTTP {})", status);
                    }
                }
                Err(e) => {
                    last_err = anyhow::anyhow!("{}", scrub_secrets_text(&e.to_string()));
                    if attempt < backoffs_ms.len() {
                        tokio::time::sleep(Duration::from_millis(backoffs_ms[attempt])).await;
                        continue;
                    }
                }
            }
        }
        Err(last_err)
    }

    pub async fn get_me(&self) -> Result<User> {
        let v = self.call("getMe", &json!({})).await?;
        Ok(serde_json::from_value(v)?)
    }

    pub async fn remove_webhook(&self) {
        let _ = self.call("deleteWebhook", &json!({"drop_pending_updates": false})).await;
    }

    pub async fn get_updates(&self, offset: i64, timeout: u32) -> Result<Vec<Update>> {
        // Both Bot 1 and Bot 2 subscribe to full Bot API 9.x/10.x update types.
        let allowed: &[&str] = &[
            "message",
            "edited_message",
            "channel_post",
            "edited_channel_post",
            "callback_query",
            "inline_query",
            "chosen_inline_result",
            "my_chat_member",
            "chat_join_request",
            "poll",
            "poll_answer",
            "stopped_message_generation",
            "guest_message",
        ];
        let body = json!({
            "offset": offset,
            "timeout": timeout,
            "allowed_updates": allowed
        });
        let v = self.call("getUpdates", &body).await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub async fn send_action(&self, chat_id: i64, action: &str) {
        let mut body = json!({ "chat_id": chat_id, "action": action });
        if let Some(tid) = self.private_thread_id(chat_id) {
            body["message_thread_id"] = json!(tid);
        }
        let _ = self.call("sendChatAction", &body).await;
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

    /// Bot 2 Premium reaction: tries `custom_emoji` when mapped, falling back cleanly to standard emoji.
    pub async fn set_reaction_premium(&self, chat_id: i64, message_id: i64, emoji: &str) {
        if self.is_bot2 {
            if let Some(cid) = crate::premium::pe_custom_id(emoji) {
                let res = self
                    .call(
                        "setMessageReaction",
                        &json!({
                            "chat_id": chat_id,
                            "message_id": message_id,
                            "reaction": [{ "type": "custom_emoji", "custom_emoji_id": cid }]
                        }),
                    )
                    .await;
                if res.is_ok() {
                    crate::premium::pe_record_send(true);
                    return;
                }
                crate::premium::pe_record_send(false);
            }
        }
        self.set_reaction(chat_id, message_id, emoji).await;
    }

    /// Bot 2 streamed draft (`sendMessageDraft` with `can_stop: true`), auto-decorated with Iranian/Premium emojis.
    pub async fn send_message_draft(&self, chat_id: i64, draft_id: i64, html_text: &str) -> bool {
        let scrubbed = truncate_str(&scrub_secrets_text(html_text), 3900);
        let pe_on = self.is_bot2 && crate::premium::pe_is_active();
        let dec = if pe_on {
            crate::premium::pe_decorate_html(&scrubbed)
        } else {
            scrubbed.clone()
        };
        let used_pe = pe_on && dec != scrubbed;
        let thread_id = self.private_thread_id(chat_id);

        let build_body = |txt: &str, html_mode: bool| -> Value {
            let mut b = json!({
                "chat_id": chat_id,
                "draft_id": draft_id,
                "text": txt,
                "can_stop": true
            });
            if html_mode {
                b["parse_mode"] = json!("HTML");
            }
            if let Some(tid) = thread_id {
                b["message_thread_id"] = json!(tid);
            }
            b
        };

        if self.call("sendMessageDraft", &build_body(&dec, true)).await.is_ok() {
            if used_pe {
                crate::premium::pe_record_send(true);
            }
            crate::premium::b2_record_draft(true);
            return true;
        }
        if used_pe {
            crate::premium::pe_record_send(false);
            if self.call("sendMessageDraft", &build_body(&scrubbed, true)).await.is_ok() {
                crate::premium::b2_record_draft(true);
                return true;
            }
        }
        let plain = strip_html_tags(&scrubbed);
        if self.call("sendMessageDraft", &build_body(&plain, false)).await.is_ok() {
            crate::premium::b2_record_draft(true);
            return true;
        }
        crate::premium::b2_record_draft(false);
        false
    }

    /// Bot API 10.1+ `sendRichMessage` with RTL detection, falling back cleanly to `send_html`.
    pub async fn send_rich_message(
        &self,
        chat_id: i64,
        html_text: &str,
        reply_to: Option<i64>,
        kb: Option<Keyboard>,
    ) -> Result<Message> {
        let scrubbed = scrub_secrets_text(html_text);
        let pe_on = self.is_bot2 && crate::premium::pe_is_active();
        let dec_html = if pe_on {
            crate::premium::pe_decorate_html(&scrubbed)
        } else {
            scrubbed.clone()
        };
        let dec_kb = kb.as_ref().map(|k| {
            if pe_on {
                crate::premium::pe_decorate_kb(k)
            } else {
                k.clone()
            }
        });
        let mut rm = json!({ "html": dec_html });
        if text_is_rtl(&scrubbed) {
            rm["is_rtl"] = json!(true);
        }
        let mut body = json!({
            "chat_id": chat_id,
            "rich_message": rm
        });
        if let Some(mid) = reply_to {
            body["reply_parameters"] = json!({
                "message_id": mid,
                "allow_sending_without_reply": true
            });
        }
        if let Some(tid) = self.private_thread_id(chat_id) {
            body["message_thread_id"] = json!(tid);
        }
        if let Some(ref k) = dec_kb {
            body["reply_markup"] = json!({ "inline_keyboard": k });
        }
        match self.call("sendRichMessage", &body).await {
            Ok(v) => {
                if let Ok(m) = serde_json::from_value::<Message>(v.clone()) {
                    return Ok(m);
                }
                let mid = v.get("message_id").and_then(|x| x.as_i64()).unwrap_or(0);
                Ok(Message {
                    message_id: mid,
                    chat: Chat {
                        id: chat_id,
                        ..Default::default()
                    },
                    ..Default::default()
                })
            }
            Err(_) => self.send_html(chat_id, html_text, reply_to, kb).await,
        }
    }

    /// Bot API 9.1+ `sendChecklist` with automatic HTML checklist fallback when rejected.
    pub async fn send_checklist(
        &self,
        chat_id: i64,
        title: &str,
        items: &[String],
        reply_to: Option<i64>,
    ) -> Result<Message> {
        let clean_title = truncate_str(&scrub_secrets_text(title.trim()), 250);
        let title_final = if clean_title.is_empty() {
            "چک‌لیست".to_string()
        } else {
            clean_title
        };
        let clean_items: Vec<String> = items
            .iter()
            .map(|s| truncate_str(&scrub_secrets_text(s.trim()), 100))
            .filter(|s| !s.is_empty())
            .take(30)
            .collect();
        let tasks: Vec<Value> = clean_items
            .iter()
            .enumerate()
            .map(|(i, t)| json!({ "id": i + 1, "text": t }))
            .collect();
        let mut body = json!({
            "chat_id": chat_id,
            "checklist": {
                "title": title_final,
                "tasks": tasks
            }
        });
        if let Some(mid) = reply_to {
            body["reply_parameters"] = json!({
                "message_id": mid,
                "allow_sending_without_reply": true
            });
        }
        if let Some(tid) = self.private_thread_id(chat_id) {
            body["message_thread_id"] = json!(tid);
        }
        match self.call("sendChecklist", &body).await {
            Ok(v) => Ok(serde_json::from_value(v).unwrap_or_else(|_| Message {
                chat: Chat {
                    id: chat_id,
                    ..Default::default()
                },
                ..Default::default()
            })),
            Err(_) => {
                let mut lines = vec![format!("☑️ <b>{}</b>\n", html_escape(&title_final))];
                for (i, item) in clean_items.iter().enumerate() {
                    lines.push(format!("▫️ {}. {}", i + 1, html_escape(item)));
                }
                self.send_html(chat_id, &lines.join("\n"), reply_to, None).await
            }
        }
    }

    /// Bot 2 Guest Mode: answers a `@mention` from a chat the bot is not a member of (`answerGuestQuery`).
    pub async fn answer_guest_query(&self, guest_query_id: &str, text: &str) -> Result<()> {
        let clean = truncate_str(&scrub_secrets_text(text.trim()), 3800);
        let safe_html = if clean.is_empty() {
            "🤖".to_string()
        } else {
            html_escape(&clean)
        };
        self.answer_guest_query_rich(guest_query_id, &safe_html, None).await
    }

    /// Rich Guest Mode reply accepting pre-sanitized Telegram HTML and optional inline keyboard (`copy_text`, URL).
    pub async fn answer_guest_query_rich(
        &self,
        guest_query_id: &str,
        safe_html_in: &str,
        kb: Option<Keyboard>,
    ) -> Result<()> {
        let safe_html = {
            let s = truncate_str(&scrub_secrets_text(safe_html_in.trim()), 3800);
            if s.is_empty() { "🤖".to_string() } else { s }
        };
        let pe_on = self.is_bot2 && crate::premium::pe_is_active();
        let dec = if pe_on {
            crate::premium::pe_decorate_html(&safe_html)
        } else {
            safe_html.clone()
        };
        let (dec_kb, kb_changed) = match kb.as_ref() {
            Some(k) if pe_on => {
                let dk = crate::premium::pe_decorate_kb(k);
                let diff = kb_has_diff(k, &dk);
                (Some(dk), diff)
            }
            Some(k) => (Some(k.clone()), false),
            None => (None, false),
        };
        let used_pe = pe_on && (dec != safe_html || kb_changed);
        let qid_tok = uuid::Uuid::new_v4().simple().to_string();
        let make_body = |msg_html: &str, markup: Option<&Keyboard>| {
            let mut result = json!({
                "type": "article",
                "id": &qid_tok[..16],
                "title": "Amir Tools AI",
                "input_message_content": {
                    "message_text": msg_html,
                    "parse_mode": "HTML"
                }
            });
            if let Some(m) = markup {
                result["reply_markup"] = json!({ "inline_keyboard": m });
            }
            json!({
                "guest_query_id": guest_query_id,
                "result": result
            })
        };
        match self.call("answerGuestQuery", &make_body(&dec, dec_kb.as_ref())).await {
            Ok(_) => {
                if used_pe {
                    crate::premium::pe_record_send(true);
                }
                Ok(())
            }
            Err(e) if used_pe => {
                crate::premium::pe_record_send(false);
                self.call("answerGuestQuery", &make_body(&safe_html, kb.as_ref()))
                    .await
                    .map(|_| ())
                    .or(Err(e))
            }
            Err(e) => Err(e),
        }
    }

    /// Applies Bot 2 `setMySettings` flags and returns a compact human-readable status report.
    pub async fn apply_bot2_settings(&self, supports_guest: bool) -> String {
        let want: [(&str, bool); 4] = [
            ("has_topics_enabled", false),
            ("allows_users_to_create_topics", false),
            ("has_topic_sidebar", false),
            ("supports_guest_queries", supports_guest),
        ];
        let mut parts = Vec::with_capacity(want.len());
        for (k, v) in want {
            match self.call("setMySettings", &json!({ k: v })).await {
                Ok(_) => parts.push(format!("{}={}", k, if v { "on" } else { "off" })),
                Err(e) => {
                    let s = scrub_secrets_text(&e.to_string());
                    if s.contains("FRAGMENT_USERNAME_REQUIRED") {
                        parts.push(format!("{}=needs_collectible_username", k));
                    } else {
                        parts.push(format!("{}=ERR({})", k, truncate_str(&s, 48)));
                    }
                }
            }
        }
        let report = parts.join(", ");
        crate::premium::b2_set_settings_report(report.clone());
        report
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
        let pe_on = self.is_bot2 && crate::premium::pe_is_active();
        let chunks = split_message(&scrubbed, 3950);
        let thread_id = self.private_thread_id(chat_id);
        let mut last: Option<Message> = None;

        for (i, ch) in chunks.iter().enumerate() {
            let is_last = i + 1 == chunks.len();
            let dec_ch = if pe_on {
                crate::premium::pe_decorate_html(ch)
            } else {
                ch.clone()
            };
            let (dec_kb, kb_changed) = if is_last {
                match kb.as_ref() {
                    Some(k) if pe_on => {
                        let dk = crate::premium::pe_decorate_kb(k);
                        let diff = kb_has_diff(k, &dk);
                        (Some(dk), diff)
                    }
                    Some(k) => (Some(k.clone()), false),
                    None => (None, false),
                }
            } else {
                (None, false)
            };
            let used_pe = pe_on && (dec_ch != *ch || kb_changed);

            let mut body = json!({
                "chat_id": chat_id,
                "text": dec_ch,
                "parse_mode": "HTML",
                "link_preview_options": { "is_disabled": disable_preview }
            });
            if let Some(tid) = thread_id {
                body["message_thread_id"] = json!(tid);
            }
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
                if let Some(ref k) = dec_kb {
                    body["reply_markup"] = json!({ "inline_keyboard": k });
                }
            }

            let res = match self.call("sendMessage", &body).await {
                Ok(v) => {
                    if used_pe {
                        crate::premium::pe_record_send(true);
                    }
                    Ok(v)
                }
                Err(_) => {
                    if used_pe {
                        crate::premium::pe_record_send(false);
                        // First fallback: undecorated HTML + stripped keyboard (preserves bold/code formatting)
                        let mut html_fb = json!({
                            "chat_id": chat_id,
                            "text": ch,
                            "parse_mode": "HTML",
                            "link_preview_options": { "is_disabled": disable_preview }
                        });
                        if let Some(tid) = thread_id {
                            html_fb["message_thread_id"] = json!(tid);
                        }
                        if i == 0 {
                            if let Some(mid) = reply_to {
                                html_fb["reply_parameters"] = json!({
                                    "message_id": mid,
                                    "allow_sending_without_reply": true
                                });
                            }
                        }
                        if is_last {
                            if let Some(ref k) = kb {
                                let sk = strip_kb_styles(k);
                                if !sk.is_empty() {
                                    html_fb["reply_markup"] = json!({ "inline_keyboard": sk });
                                }
                            }
                        }
                        if let Ok(v) = self.call("sendMessage", &html_fb).await {
                            last = serde_json::from_value(v).ok();
                            continue;
                        }
                    }
                    let mut fallback = json!({
                        "chat_id": chat_id,
                        "text": strip_html_tags(ch),
                        "link_preview_options": { "is_disabled": disable_preview }
                    });
                    if let Some(tid) = thread_id {
                        fallback["message_thread_id"] = json!(tid);
                    }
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
                            let sk = strip_kb_styles(k);
                            if !sk.is_empty() {
                                fallback["reply_markup"] = json!({ "inline_keyboard": sk });
                            }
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
        let pe_on = self.is_bot2 && crate::premium::pe_is_active();
        let dec_text = if pe_on {
            crate::premium::pe_decorate_html(&scrubbed)
        } else {
            scrubbed.clone()
        };
        let (dec_kb, kb_changed) = match kb.as_ref() {
            Some(k) if pe_on => {
                let dk = crate::premium::pe_decorate_kb(k);
                let diff = kb_has_diff(k, &dk);
                (Some(dk), diff)
            }
            Some(k) => (Some(k.clone()), false),
            None => (None, false),
        };
        let used_pe = pe_on && (dec_text != scrubbed || kb_changed);

        let mut body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "text": dec_text,
            "parse_mode": "HTML",
            "link_preview_options": { "is_disabled": true }
        });
        if let Some(ref k) = dec_kb {
            body["reply_markup"] = json!({ "inline_keyboard": k });
        }
        match self.call("editMessageText", &body).await {
            Ok(_) => {
                if used_pe {
                    crate::premium::pe_record_send(true);
                }
                Ok(())
            }
            Err(e) => {
                if e.to_string().to_lowercase().contains("message is not modified") {
                    return Ok(());
                }
                if used_pe {
                    crate::premium::pe_record_send(false);
                    let mut html_fb = json!({
                        "chat_id": chat_id,
                        "message_id": message_id,
                        "text": scrubbed,
                        "parse_mode": "HTML",
                        "link_preview_options": { "is_disabled": true }
                    });
                    if let Some(ref k) = kb {
                        let sk = strip_kb_styles(k);
                        if !sk.is_empty() {
                            html_fb["reply_markup"] = json!({ "inline_keyboard": sk });
                        }
                    }
                    match self.call("editMessageText", &html_fb).await {
                        Ok(_) => return Ok(()),
                        Err(eh) if eh.to_string().to_lowercase().contains("message is not modified") => return Ok(()),
                        Err(_) => {}
                    }
                }
                let mut fb = json!({
                    "chat_id": chat_id,
                    "message_id": message_id,
                    "text": strip_html_tags(&scrubbed),
                    "link_preview_options": { "is_disabled": true }
                });
                if let Some(ref k) = kb {
                    let sk = strip_kb_styles(k);
                    if !sk.is_empty() {
                        fb["reply_markup"] = json!({ "inline_keyboard": sk });
                    }
                }
                match self.call("editMessageText", &fb).await {
                    Ok(_) => Ok(()),
                    Err(e2) if e2.to_string().to_lowercase().contains("message is not modified") => Ok(()),
                    Err(e2) => Err(e2),
                }
            }
        }
    }

    /// Edit a live inline message (`inline_message_id`) with Bot 2 Iranian Premium Emojis & safe fallback.
    pub async fn edit_inline_html(&self, inline_message_id: &str, text: &str, kb: Option<Keyboard>) -> Result<()> {
        let scrubbed = truncate_str(&scrub_secrets_text(text), 4000);
        let pe_on = self.is_bot2 && crate::premium::pe_is_active();
        let dec_text = if pe_on {
            crate::premium::pe_decorate_html(&scrubbed)
        } else {
            scrubbed.clone()
        };
        let (dec_kb, kb_changed) = match kb.as_ref() {
            Some(k) if pe_on => {
                let dk = crate::premium::pe_decorate_kb(k);
                let diff = kb_has_diff(k, &dk);
                (Some(dk), diff)
            }
            Some(k) => (Some(k.clone()), false),
            None => (None, false),
        };
        let used_pe = pe_on && (dec_text != scrubbed || kb_changed);
        let mut body = json!({
            "inline_message_id": inline_message_id,
            "text": dec_text,
            "parse_mode": "HTML",
            "link_preview_options": { "is_disabled": true }
        });
        if let Some(ref k) = dec_kb {
            body["reply_markup"] = json!({ "inline_keyboard": k });
        }
        match self.call("editMessageText", &body).await {
            Ok(_) => {
                if used_pe {
                    crate::premium::pe_record_send(true);
                }
                Ok(())
            }
            Err(e) if e.to_string().to_lowercase().contains("message is not modified") => Ok(()),
            Err(e) => {
                if used_pe {
                    crate::premium::pe_record_send(false);
                }
                let mut fb = json!({
                    "inline_message_id": inline_message_id,
                    "text": strip_html_tags(&scrubbed),
                    "link_preview_options": { "is_disabled": true }
                });
                if let Some(ref k) = kb {
                    let sk = strip_kb_styles(k);
                    if !sk.is_empty() {
                        fb["reply_markup"] = json!({ "inline_keyboard": sk });
                    }
                }
                match self.call("editMessageText", &fb).await {
                    Ok(_) => Ok(()),
                    Err(e2) if e2.to_string().to_lowercase().contains("message is not modified") => Ok(()),
                    Err(_) => Err(e),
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

    #[allow(clippy::too_many_arguments)]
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

        let pe_on = self.is_bot2 && crate::premium::pe_is_active();
        let cap_raw = truncate_str(&scrub_secrets_text(caption_html), 1000);
        let cap_dec = if pe_on {
            crate::premium::pe_decorate_html(&cap_raw)
        } else {
            cap_raw.clone()
        };
        let (kb_dec, kb_changed) = match kb.as_ref() {
            Some(k) if pe_on => {
                let dk = crate::premium::pe_decorate_kb(k);
                let diff = kb_has_diff(k, &dk);
                (Some(dk), diff)
            }
            Some(k) => (Some(k.clone()), false),
            None => (None, false),
        };
        let used_pe = pe_on && (cap_dec != cap_raw || kb_changed);
        let thread_id = self.private_thread_id(chat_id);
        let url = format!("{}/{}", self.base, method);

        let send_once = |cap_s: String, kb_opt: Option<Keyboard>, html_mode: bool| {
            let http = self.http.clone();
            let url = url.clone();
            let path = path.to_path_buf();
            let filename = filename.to_string();
            let method = method.to_string();
            let field = field.to_string();
            async move {
                let file = File::open(&path).await.context("cannot open upload file")?;
                let stream = ReaderStream::new(file);
                let body = reqwest::Body::wrap_stream(stream);
                let part = Part::stream_with_length(body, meta_len).file_name(filename);
                let mut form = Form::new()
                    .text("chat_id", chat_id.to_string())
                    .text("caption", cap_s)
                    .part(field, part);
                if html_mode {
                    form = form.text("parse_mode", "HTML");
                }
                if method == "sendVideo" {
                    form = form.text("supports_streaming", "true");
                }
                if let Some(tid) = thread_id {
                    form = form.text("message_thread_id", tid.to_string());
                }
                if let Some(mid) = reply_to {
                    form = form.text(
                        "reply_parameters",
                        json!({"message_id": mid, "allow_sending_without_reply": true}).to_string(),
                    );
                }
                if let Some(k) = kb_opt {
                    if !k.is_empty() {
                        form = form.text("reply_markup", json!({"inline_keyboard": k}).to_string());
                    }
                }
                let resp = http.post(&url).multipart(form).send().await?;
                let val: Value = resp.json().await?;
                if val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                    Ok(serde_json::from_value(val["result"].clone())?)
                } else {
                    anyhow::bail!(
                        "{}",
                        scrub_secrets_text(
                            val.get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("upload failed")
                        )
                    )
                }
            }
        };

        match send_once(cap_dec, kb_dec, true).await {
            Ok(msg) => {
                if used_pe {
                    crate::premium::pe_record_send(true);
                }
                Ok(msg)
            }
            Err(e) if used_pe => {
                crate::premium::pe_record_send(false);
                let fb_kb = kb.as_ref().map(strip_kb_styles).filter(|k| !k.is_empty());
                match send_once(cap_raw.clone(), fb_kb.clone(), true).await {
                    Ok(msg) => Ok(msg),
                    Err(_) => send_once(strip_html_tags(&cap_raw), fb_kb, false).await.or(Err(e)),
                }
            }
            Err(e) => Err(e),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_media_bytes(
        &self,
        method: &str,
        field: &str,
        chat_id: i64,
        bytes: Vec<u8>,
        filename: &str,
        caption_html: &str,
        reply_to: Option<i64>,
        kb: Option<Keyboard>,
    ) -> Result<Message> {
        let pe_on = self.is_bot2 && crate::premium::pe_is_active();
        let cap_raw = truncate_str(&scrub_secrets_text(caption_html), 1000);
        let cap_dec = if pe_on {
            crate::premium::pe_decorate_html(&cap_raw)
        } else {
            cap_raw.clone()
        };
        let (kb_dec, kb_changed) = match kb.as_ref() {
            Some(k) if pe_on => {
                let dk = crate::premium::pe_decorate_kb(k);
                let diff = kb_has_diff(k, &dk);
                (Some(dk), diff)
            }
            Some(k) => (Some(k.clone()), false),
            None => (None, false),
        };
        let used_pe = pe_on && (cap_dec != cap_raw || kb_changed);
        let thread_id = self.private_thread_id(chat_id);
        let url = format!("{}/{}", self.base, method);

        let post_once = |raw_bytes: Vec<u8>, cap_s: String, kb_opt: Option<Keyboard>, html_mode: bool| {
            let http = self.http.clone();
            let url = url.clone();
            let filename = filename.to_string();
            let field = field.to_string();
            let method = method.to_string();
            async move {
                let part = Part::bytes(raw_bytes).file_name(filename);
                let mut form = Form::new()
                    .text("chat_id", chat_id.to_string())
                    .text("caption", cap_s)
                    .part(field, part);
                if html_mode {
                    form = form.text("parse_mode", "HTML");
                }
                if let Some(tid) = thread_id {
                    form = form.text("message_thread_id", tid.to_string());
                }
                if let Some(mid) = reply_to {
                    form = form.text(
                        "reply_parameters",
                        json!({"message_id": mid, "allow_sending_without_reply": true}).to_string(),
                    );
                }
                if let Some(k) = kb_opt {
                    if !k.is_empty() {
                        form = form.text("reply_markup", json!({"inline_keyboard": k}).to_string());
                    }
                }
                let resp = http.post(&url).multipart(form).send().await?;
                let val: Value = resp.json().await?;
                if val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                    Ok(serde_json::from_value(val["result"].clone())?)
                } else {
                    anyhow::bail!(
                        "{}",
                        scrub_secrets_text(
                            val.get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or(&format!("{} failed", method))
                        )
                    )
                }
            }
        };

        let first_bytes = if used_pe { bytes.clone() } else { Vec::new() };
        let res = if used_pe {
            post_once(first_bytes, cap_dec, kb_dec, true).await
        } else {
            post_once(bytes.clone(), cap_dec, kb_dec, true).await
        };
        match res {
            Ok(msg) => {
                if used_pe {
                    crate::premium::pe_record_send(true);
                }
                Ok(msg)
            }
            Err(e) if used_pe => {
                crate::premium::pe_record_send(false);
                let fb_kb = kb.as_ref().map(strip_kb_styles).filter(|k| !k.is_empty());
                match post_once(bytes.clone(), cap_raw.clone(), fb_kb.clone(), true).await {
                    Ok(msg) => Ok(msg),
                    Err(_) => post_once(bytes, strip_html_tags(&cap_raw), fb_kb, false).await.or(Err(e)),
                }
            }
            Err(e) => Err(e),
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
        self.send_media_bytes("sendPhoto", "photo", chat_id, bytes, filename, caption_html, reply_to, kb)
            .await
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
        self.send_media_bytes(
            "sendDocument",
            "document",
            chat_id,
            bytes,
            filename,
            caption_html,
            reply_to,
            kb,
        )
        .await
    }

    pub async fn send_audio_bytes(
        &self,
        chat_id: i64,
        bytes: Vec<u8>,
        filename: &str,
        caption_html: &str,
        reply_to: Option<i64>,
    ) -> Result<Message> {
        self.send_media_bytes("sendAudio", "audio", chat_id, bytes, filename, caption_html, reply_to, None)
            .await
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

    /// Bot API 10.4 `sendWidget` with safe HTML fallback when unsupported.
    pub async fn send_widget(
        &self,
        chat_id: i64,
        title: &str,
        html_doc: &str,
        reply_to: Option<i64>,
    ) -> Result<Value> {
        let safe_title = truncate_str(&scrub_secrets_text(title.trim()), 120);
        let mut body = json!({
            "chat_id": chat_id,
            "widget": {
                "title": safe_title,
                "html": scrub_secrets_text(html_doc),
            }
        });
        if let Some(mid) = reply_to {
            body["reply_parameters"] = json!({
                "message_id": mid,
                "allow_sending_without_reply": true
            });
        }
        if let Some(tid) = self.private_thread_id(chat_id) {
            body["message_thread_id"] = json!(tid);
        }
        match self.call("sendWidget", &body).await {
            Ok(v) => Ok(v),
            Err(_) => {
                let msg = self
                    .send_html(
                        chat_id,
                        &format!("🧩 <b>{}</b>\n<i>(نمایشگر ویجت در این کلاینت پشتیبانی نشد.)</i>", html_escape(&safe_title)),
                        reply_to,
                        None,
                    )
                    .await?;
                Ok(serde_json::to_value(msg).unwrap_or(Value::Null))
            }
        }
    }

    /// Best-effort Bot API check/toggle to confirm group privacy mode is disabled.
    pub async fn ensure_group_privacy_off(&self) -> bool {
        if let Ok(me) = self.call("getMe", &json!({})).await {
            let can_read = me
                .get("can_read_all_group_messages")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if can_read {
                return true;
            }
        }
        self.call("setMySettings", &json!({ "can_read_all_group_messages": true }))
            .await
            .is_ok()
    }
}

/// Keeps Telegram chat action indicator alive every 4s until dropped.
pub struct ChatActionPulse {
    handle: tokio::task::JoinHandle<()>,
}

impl ChatActionPulse {
    pub fn start(tg: TgClient, chat_id: i64, action: impl Into<String>) -> Self {
        let act = action.into();
        let handle = tokio::spawn(async move {
            loop {
                tg.send_action(chat_id, &act).await;
                tokio::time::sleep(Duration::from_secs(4)).await;
            }
        });
        Self { handle }
    }
}

impl Drop for ChatActionPulse {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

/// Arranges a flat list of inline buttons into balanced rows of at most `max_per_row`.
pub fn tidy_inline_rows(btns: Vec<InlineBtn>, max_per_row: usize) -> Keyboard {
    let cap = max_per_row.max(1);
    let mut rows: Keyboard = Vec::new();
    let mut cur: Vec<InlineBtn> = Vec::new();
    for b in btns {
        cur.push(b);
        if cur.len() >= cap {
            rows.push(cur);
            cur = Vec::new();
        }
    }
    if !cur.is_empty() {
        rows.push(cur);
    }
    rows
}

/// Builds a compact inline keyboard of external source/reference links for AI responses.
pub fn ai_link_buttons_kb(links: &[(String, String)]) -> Keyboard {
    let btns: Vec<InlineBtn> = links
        .iter()
        .filter(|(_, u)| {
            let lu = u.trim().to_ascii_lowercase();
            lu.starts_with("https://") || lu.starts_with("http://")
        })
        .take(6)
        .map(|(label, url)| InlineBtn::url(truncate_str(label.trim(), 28), url.trim()))
        .collect();
    tidy_inline_rows(btns, 2)
}

/// Converts Telegram HTML into a Bot API rich-message payload object.
pub fn tg_html_to_rich(html: &str) -> Value {
    let clean = scrub_secrets_text(html);
    let mut obj = json!({
        "html": clean,
        "blocks": clean
            .split("\n\n")
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .map(|p| json!({ "type": "paragraph", "html": p }))
            .collect::<Vec<_>>()
    });
    if text_is_rtl(&clean) {
        obj["is_rtl"] = json!(true);
    }
    obj
}

/// Formats a Unix timestamp as a Telegram Bot API `<tg-time>` entity HTML tag.
pub fn tg_time_html(unix_ts: i64, fmt: &str) -> String {
    let clean_fmt = if fmt.trim().is_empty() { "dt" } else { fmt.trim() };
    format!(
        "<tg-time unix=\"{}\" format=\"{}\">{}</tg-time>",
        unix_ts,
        html_escape(clean_fmt),
        unix_ts
    )
}

/// Computes `link_preview_options` automatically disabling previews when text has no URLs.
pub fn auto_link_preview_options(text: &str) -> Value {
    let low = text.to_ascii_lowercase();
    let has_url = low.contains("http://") || low.contains("https://") || low.contains("t.me/");
    if has_url {
        json!({ "is_disabled": false, "prefer_small_media": true })
    } else {
        json!({ "is_disabled": true })
    }
}

fn html_tag_name(open_tag: &str) -> Option<String> {
    let inner = open_tag
        .strip_prefix('<')?
        .strip_suffix('>')?
        .trim_start();
    if inner.starts_with('/') || inner.starts_with('!') {
        return None;
    }
    let name: String = inner
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if name.is_empty() {
        None
    } else {
        Some(name.to_ascii_lowercase())
    }
}

fn html_close_tag_name(close_tag: &str) -> Option<String> {
    let inner = close_tag
        .strip_prefix("</")?
        .strip_suffix('>')?
        .trim();
    let name: String = inner
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if name.is_empty() {
        None
    } else {
        Some(name.to_ascii_lowercase())
    }
}

fn is_supported_tg_tag(name: &str) -> bool {
    matches!(
        name,
        "b" | "strong"
            | "i"
            | "em"
            | "u"
            | "ins"
            | "s"
            | "strike"
            | "del"
            | "code"
            | "pre"
            | "a"
            | "blockquote"
            | "tg-spoiler"
            | "tg-emoji"
            | "tg-time"
    )
}

fn closing_overhead_utf16(stack: &[(String, String)]) -> usize {
    stack
        .iter()
        .rev()
        .map(|(name, _)| format!("</{}>", name).encode_utf16().count())
        .sum()
}

/// Splits Telegram HTML into chunks bounded by `max_utf16` UTF-16 code units,
/// balancing nested HTML tags across chunk boundaries and never splitting inside
/// tags, HTML entities, or surrogate-pair characters.
pub fn tg_html_split(html: &str, max_utf16: usize) -> Vec<String> {
    let limit = max_utf16.max(32);
    if html.encode_utf16().count() <= limit {
        return vec![html.to_string()];
    }

    // Tokenize into Tag / Entity / Char units so none are ever torn in half.
    #[derive(Clone)]
    enum Tok {
        Tag(String),
        Entity(String),
        Ch(char),
    }

    let mut toks = Vec::new();
    let mut chars = html.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut buf = String::from('<');
            let mut closed = false;
            for nc in chars.by_ref() {
                buf.push(nc);
                if nc == '>' {
                    closed = true;
                    break;
                }
            }
            if closed && (html_tag_name(&buf).is_some() || html_close_tag_name(&buf).is_some()) {
                toks.push(Tok::Tag(buf));
            } else {
                for ch in buf.chars() {
                    toks.push(Tok::Ch(ch));
                }
            }
        } else if c == '&' {
            let mut buf = String::from('&');
            let mut closed = false;
            let mut count = 0usize;
            while let Some(&nc) = chars.peek() {
                if count > 12 || nc == ' ' || nc == '\n' || nc == '<' {
                    break;
                }
                buf.push(chars.next().unwrap());
                count += 1;
                if nc == ';' {
                    closed = true;
                    break;
                }
            }
            if closed {
                toks.push(Tok::Entity(buf));
            } else {
                for ch in buf.chars() {
                    toks.push(Tok::Ch(ch));
                }
            }
        } else {
            toks.push(Tok::Ch(c));
        }
    }

    let mut out = Vec::new();
    let mut stack: Vec<(String, String)> = Vec::new();
    let mut cur = String::new();
    let mut cur_u16 = 0usize;

    let flush = |out: &mut Vec<String>, cur: &mut String, cur_u16: &mut usize, stack: &[(String, String)]| {
        if cur.is_empty() {
            return;
        }
        for (name, _) in stack.iter().rev() {
            cur.push_str(&format!("</{}>", name));
        }
        out.push(std::mem::take(cur));
        for (_, open_tag) in stack.iter() {
            cur.push_str(open_tag);
        }
        *cur_u16 = cur.encode_utf16().count();
    };

    for tok in toks {
        match tok {
            Tok::Tag(t) => {
                if let Some(open_name) = html_tag_name(&t) {
                    if is_supported_tg_tag(&open_name) {
                        let t_u16 = t.encode_utf16().count();
                        let close_u16 = format!("</{}>", open_name).encode_utf16().count();
                        let oh = closing_overhead_utf16(&stack);
                        if cur_u16 + t_u16 + close_u16 + oh > limit && !cur.is_empty() {
                            flush(&mut out, &mut cur, &mut cur_u16, &stack);
                        }
                        cur.push_str(&t);
                        cur_u16 += t_u16;
                        stack.push((open_name, t));
                        continue;
                    }
                } else if let Some(close_name) = html_close_tag_name(&t) {
                    if is_supported_tg_tag(&close_name) {
                        let t_u16 = t.encode_utf16().count();
                        cur.push_str(&t);
                        cur_u16 += t_u16;
                        if let Some(pos) = stack.iter().rposition(|(n, _)| n == &close_name) {
                            stack.remove(pos);
                        }
                        continue;
                    }
                }
                let t_u16 = t.encode_utf16().count();
                let oh = closing_overhead_utf16(&stack);
                if cur_u16 + t_u16 + oh > limit && !cur.is_empty() {
                    flush(&mut out, &mut cur, &mut cur_u16, &stack);
                }
                cur.push_str(&t);
                cur_u16 += t_u16;
            }
            Tok::Entity(e) => {
                let e_u16 = e.encode_utf16().count();
                let oh = closing_overhead_utf16(&stack);
                if cur_u16 + e_u16 + oh > limit && !cur.is_empty() {
                    flush(&mut out, &mut cur, &mut cur_u16, &stack);
                }
                cur.push_str(&e);
                cur_u16 += e_u16;
            }
            Tok::Ch(ch) => {
                let c_u16 = ch.len_utf16();
                let oh = closing_overhead_utf16(&stack);
                if cur_u16 + c_u16 + oh > limit && !cur.is_empty() {
                    // Prefer breaking at the last newline or space if one exists reasonably late.
                    let reopen_len: usize = stack.iter().map(|(_, o)| o.len()).sum();
                    let body_slice = &cur[reopen_len.min(cur.len())..];
                    let split_at = body_slice
                        .rfind('\n')
                        .or_else(|| body_slice.rfind(' '))
                        .filter(|&p| p > body_slice.len() / 2);
                    if let Some(rel) = split_at {
                        let abs = reopen_len + rel;
                        let tail = cur[abs + 1..].to_string();
                        cur.truncate(abs + 1);
                        for (name, _) in stack.iter().rev() {
                            cur.push_str(&format!("</{}>", name));
                        }
                        out.push(std::mem::take(&mut cur));
                        for (_, open_tag) in stack.iter() {
                            cur.push_str(open_tag);
                        }
                        cur.push_str(&tail);
                        cur_u16 = cur.encode_utf16().count();
                    } else {
                        flush(&mut out, &mut cur, &mut cur_u16, &stack);
                    }
                }
                cur.push(ch);
                cur_u16 += c_u16;
            }
        }
    }

    if !cur.is_empty() {
        for (name, _) in stack.iter().rev() {
            cur.push_str(&format!("</{}>", name));
        }
        out.push(cur);
    }
    out
}

/// Strict addressing gate for Req A: returns `true` ONLY when `msg` is addressed
/// directly to this bot instance (private chat, reply to bot, `/cmd` for this bot,
/// `@bot_username` mention, or Persian/English bot wake-word prefix).
pub fn is_message_addressed_to_bot(msg: &Message, bot_username: &str, bot_id: i64) -> bool {
    if msg.chat.id > 0 {
        return true;
    }
    let norm_uname = bot_username.trim().trim_start_matches('@').to_ascii_lowercase();

    // 1. Reply directly to a message from this bot
    if let Some(ref rep) = msg.reply_to_message {
        if let Some(ref from) = rep.from {
            if bot_id > 0 && from.id == bot_id {
                return true;
            }
            if !norm_uname.is_empty()
                && from
                    .username
                    .as_deref()
                    .is_some_and(|u| u.trim().trim_start_matches('@').eq_ignore_ascii_case(&norm_uname))
            {
                return true;
            }
        }
    }

    let raw = msg.body().trim();
    if raw.is_empty() {
        return false;
    }
    let low = raw.to_lowercase();

    // 2. Slash command routing: `/cmd` or `/cmd@this_bot` -> true, `/cmd@other_bot` -> false
    if let Some(rest) = low.strip_prefix('/') {
        let first_tok = rest.split_whitespace().next().unwrap_or("");
        if let Some((cmd, target)) = first_tok.split_once('@') {
            if !cmd.is_empty() && !target.is_empty() {
                return !norm_uname.is_empty() && target == norm_uname;
            }
        }
        if first_tok.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            return true;
        }
    }

    // 3. Explicit `@bot_username` mention anywhere with proper boundary
    if !norm_uname.is_empty() {
        let needle = format!("@{}", norm_uname);
        let mut start = 0usize;
        while let Some(pos) = low[start..].find(&needle) {
            let abs = start + pos;
            let after = abs + needle.len();
            let boundary_ok = low[after..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
            if boundary_ok {
                return true;
            }
            start = after;
        }
    }

    // 4. Persian / English bot wake-word prefix (rejects substrings like "باتری")
    static CALL_RE: OnceLock<Regex> = OnceLock::new();
    let re = CALL_RE.get_or_init(|| {
        Regex::new(r"^(?:ربات|بات|bot|ai|ask|/ai|/ask|هوش\s*مصنوعی)(?:$|[\s:،,!؟?.])").unwrap()
    });
    re.is_match(&low)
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

    #[test]
    fn test_tg_html_split_utf16_and_balanced_tags() {
        // 1. Surrogate-pair emojis count as 2 UTF-16 code units each
        let emoji_html = format!("<b>{}</b>", "🚀".repeat(25));
        let chunks = tg_html_split(&emoji_html, 40);
        assert!(chunks.len() >= 2);
        for ch in &chunks {
            assert!(ch.encode_utf16().count() <= 40, "chunk exceeded 40 utf16: {}", ch);
            assert!(ch.starts_with("<b>") && ch.ends_with("</b>"), "unbalanced tag: {}", ch);
        }

        // 2. Nested <a href="..."><b>...</b></a> closes in reverse and reopens preserving href
        let nested = format!("<a href=\"https://example.com\"><b>{}</b></a>", "سلام دنیا ".repeat(15));
        let nchunks = tg_html_split(&nested, 80);
        assert!(nchunks.len() >= 2);
        for ch in &nchunks {
            assert!(ch.encode_utf16().count() <= 80, "nested chunk exceeded 80 utf16");
            assert!(ch.contains("<a href=\"https://example.com\">"), "lost href");
            assert!(ch.contains("<b>"), "lost <b>");
            assert!(ch.ends_with("</b></a>"), "wrong close order: {}", ch);
        }

        // 3. No torn tags or HTML entities
        let ent = format!("<i>{}</i>", "A &amp; B ".repeat(20));
        let echunks = tg_html_split(&ent, 48);
        for ch in &echunks {
            assert!(!ch.ends_with("&am") && !ch.ends_with("&a"));
            let opens = ch.matches('<').count();
            let closes = ch.matches('>').count();
            assert_eq!(opens, closes);
        }
    }

    #[test]
    fn test_is_message_addressed_to_bot_strict_rules() {
        let mk_msg = |chat_id: i64, text: &str, reply_uid: Option<i64>, reply_uname: Option<&str>| Message {
            chat: Chat { id: chat_id, ..Default::default() },
            text: Some(text.to_string()),
            reply_to_message: reply_uid.map(|uid| Box::new(Message {
                from: Some(User { id: uid, username: reply_uname.map(|s| s.to_string()), ..Default::default() }),
                ..Default::default()
            })),
            ..Default::default()
        };

        // Private chat always addressed
        assert!(is_message_addressed_to_bot(&mk_msg(123, "سلام", None, None), "Game_iran_amir_bot", 8496115477));
        // Unrelated group chatter -> false
        assert!(!is_message_addressed_to_bot(&mk_msg(-1001, "امروز هوا عالیه", None, None), "Game_iran_amir_bot", 8496115477));
        // Word starting with "بات" like "باتری" -> false
        assert!(!is_message_addressed_to_bot(&mk_msg(-1001, "باتری گوشیم تموم شد", None, None), "Game_iran_amir_bot", 8496115477));
        // Mention of OTHER bot -> false
        assert!(!is_message_addressed_to_bot(&mk_msg(-1001, "@Amirtools_app سلام", None, None), "Game_iran_amir_bot", 8496115477));
        // Mention of THIS bot -> true
        assert!(is_message_addressed_to_bot(&mk_msg(-1001, "بچه ها @game_iran_amir_bot کمک", None, None), "Game_iran_amir_bot", 8496115477));
        // Slash command routing
        assert!(is_message_addressed_to_bot(&mk_msg(-1001, "/help", None, None), "Game_iran_amir_bot", 8496115477));
        assert!(is_message_addressed_to_bot(&mk_msg(-1001, "/help@Game_iran_amir_bot", None, None), "Game_iran_amir_bot", 8496115477));
        assert!(!is_message_addressed_to_bot(&mk_msg(-1001, "/help@OtherBot", None, None), "Game_iran_amir_bot", 8496115477));
        // Reply routing
        assert!(is_message_addressed_to_bot(&mk_msg(-1001, "ممنون", Some(8496115477), None), "Game_iran_amir_bot", 8496115477));
        assert!(!is_message_addressed_to_bot(&mk_msg(-1001, "ممنون", Some(999999), Some("human")), "Game_iran_amir_bot", 8496115477));
        // Wake words
        assert!(is_message_addressed_to_bot(&mk_msg(-1001, "ربات ساعت چنده؟", None, None), "Game_iran_amir_bot", 8496115477));
        assert!(is_message_addressed_to_bot(&mk_msg(-1001, "هوش مصنوعی: خلاصه کن", None, None), "Game_iran_amir_bot", 8496115477));
    }

    #[test]
    fn test_ui_and_rich_helpers() {
        let rows = tidy_inline_rows(vec![InlineBtn::cb("1", "1"), InlineBtn::cb("2", "2"), InlineBtn::cb("3", "3")], 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].len(), 2);
        assert_eq!(rows[1].len(), 1);
        assert_eq!(auto_link_preview_options("سلام بدون لینک")["is_disabled"], json!(true));
        assert_eq!(auto_link_preview_options("ببین https://example.com")["is_disabled"], json!(false));
        let rich = tg_html_to_rich("سلام\n\nدوم");
        assert_eq!(rich["is_rtl"], json!(true));
        assert_eq!(rich["blocks"].as_array().unwrap().len(), 2);
        assert!(tg_time_html(1700000000, "dt").contains("tg-time unix=\"1700000000\""));
    }

    #[tokio::test]
    async fn test_call_retries_on_429_and_500() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let hc = hits_c.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let n = hc.fetch_add(1, Ordering::SeqCst);
                    let (status, body) = match n {
                        0 => ("429 Too Many Requests", r#"{"ok":false,"error_code":429,"description":"Too Many Requests","parameters":{"retry_after":0.1}}"#),
                        1 => ("500 Internal Server Error", r#"{"ok":false,"error_code":500,"description":"Temp failure"}"#),
                        _ => ("200 OK", r#"{"ok":true,"result":{"id":123,"is_bot":true,"first_name":"T"}}"#),
                    };
                    let resp = format!(
                        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        status, body.len(), body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let tg = TgClient::new(&format!("http://{}", addr), "123:TESTTOKEN").unwrap();
        let me = tg.get_me().await.unwrap();
        assert_eq!(me.id, 123);
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }
}
