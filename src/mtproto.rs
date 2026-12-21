//! Native Rust MTProto >50MB (up to 2 GB) direct file uploader powered by `grammers-client 0.12`.
//!
//! Uses Telegram app `(api_id, api_hash)` + the active bot token (`Bot 1` or `Bot 2`) to upload
//! large videos, audios, and documents directly over MTProto without calling `logOut` on
//! `api.telegram.org` and without disturbing Bot API polling or multi-host cluster failover.

use crate::security::scrub_secrets_text;
use crate::tg::{strip_html_tags, Keyboard};
use anyhow::{Context, Result};
use grammers_client::media::Attribute;
use grammers_client::message::{Button, InputMessage, ReplyMarkup};
use grammers_client::Client;
use grammers_mtsender::SenderPool;
use grammers_session::storages::MemorySession;
use grammers_session::types::{PeerAuth, PeerId, PeerKind, PeerRef};
use grammers_tl_types as tl;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::{Mutex, Semaphore};

/// Converts a Telegram Bot API dialog ID (`chat_id`) into a `grammers_session::types::PeerId`.
pub fn peer_id_from_chat_id(chat_id: i64) -> Option<PeerId> {
    if (1..=0xffffffffff).contains(&chat_id) {
        Some(PeerId::user_unchecked(chat_id))
    } else if (-999_999_999_999..=-1).contains(&chat_id) {
        Some(PeerId::chat_unchecked(-chat_id))
    } else if (-1_997_852_516_352..=-1_000_000_000_001).contains(&chat_id) {
        let chan_id = -chat_id - 1_000_000_000_000;
        Some(PeerId::channel_unchecked(chan_id))
    } else {
        None
    }
}

/// Converts our Bot API `Keyboard` into a native `grammers` inline `ReplyMarkup`.
pub fn convert_keyboard(kb: &Keyboard) -> Option<ReplyMarkup> {
    let mut rows: Vec<Vec<Button>> = Vec::new();
    for row in kb {
        let mut out_row = Vec::new();
        for b in row {
            if b.text.is_empty() {
                continue;
            }
            if let Some(ref cd) = b.callback_data {
                if !cd.is_empty() {
                    out_row.push(Button::data(b.text.clone(), cd.as_bytes().to_vec()));
                }
            } else if let Some(ref u) = b.url {
                if !u.is_empty() {
                    out_row.push(Button::url(b.text.clone(), u.clone()));
                }
            }
        }
        if !out_row.is_empty() {
            rows.push(out_row);
        }
    }
    if rows.is_empty() {
        None
    } else {
        Some(ReplyMarkup::from_buttons(&rows))
    }
}

async fn probe_video_meta(path: &Path) -> (f64, i32, i32) {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height:format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await;
    if let Ok(o) = out {
        if o.status.success() {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&o.stdout) {
                let w = v["streams"][0]["width"].as_i64().unwrap_or(1280) as i32;
                let h = v["streams"][0]["height"].as_i64().unwrap_or(720) as i32;
                let dur = v["format"]["duration"]
                    .as_str()
                    .and_then(|s| s.parse::<f64>().ok())
                    .or_else(|| v["format"]["duration"].as_f64())
                    .unwrap_or(0.0);
                return (dur.max(0.0), w.max(16), h.max(16));
            }
        }
    }
    (0.0, 1280, 720)
}

pub struct MtprotoUploader {
    api_id: i32,
    api_hash: String,
    bot_token: String,
    client: Mutex<Option<Client>>,
    sem: Semaphore,
}

impl MtprotoUploader {
    pub fn new(api_id: i32, api_hash: String, bot_token: String) -> Self {
        Self {
            api_id,
            api_hash,
            bot_token,
            client: Mutex::new(None),
            sem: Semaphore::new(3),
        }
    }

    pub fn is_configured(&self) -> bool {
        self.api_id > 0 && self.api_hash.len() >= 16 && self.bot_token.contains(':')
    }

    async fn get_client(&self) -> Result<Client> {
        let mut guard = self.client.lock().await;
        if let Some(ref cli) = *guard {
            if cli.is_authorized().await.unwrap_or(false) {
                return Ok(cli.clone());
            }
        }
        let session = Arc::new(MemorySession::default());
        let SenderPool {
            runner,
            handle,
            updates: _updates,
        } = SenderPool::new(Arc::clone(&session), self.api_id);
        let client = Client::new(handle);
        tokio::spawn(async move {
            let _ = runner.run().await;
        });
        client
            .bot_sign_in(&self.bot_token, &self.api_hash)
            .await
            .map_err(|e| anyhow::anyhow!("MTProto bot sign-in failed: {}", scrub_secrets_text(&e.to_string())))?;
        *guard = Some(client.clone());
        Ok(client)
    }

    async fn resolve_peer(client: &Client, chat_id: i64) -> Result<PeerRef> {
        let pid = peer_id_from_chat_id(chat_id).context("unsupported Telegram chat_id for MTProto")?;
        match pid.kind() {
            PeerKind::User => {
                let req = tl::functions::users::GetUsers {
                    id: vec![tl::enums::InputUser::User(tl::types::InputUser {
                        user_id: chat_id,
                        access_hash: 0,
                    })],
                };
                if let Ok(users) = client.invoke(&req).await {
                    for u in users {
                        if let tl::enums::User::User(tu) = u {
                            if tu.id == chat_id {
                                if let Some(ah) = tu.access_hash {
                                    return Ok(PeerRef {
                                        id: pid,
                                        auth: PeerAuth::from_hash(ah),
                                    });
                                }
                            }
                        }
                    }
                }
                Ok(pid.to_ambient_ref())
            }
            PeerKind::Channel => {
                let bare = pid.bare_id().unwrap_or(0);
                let req = tl::functions::channels::GetChannels {
                    id: vec![tl::enums::InputChannel::Channel(tl::types::InputChannel {
                        channel_id: bare,
                        access_hash: 0,
                    })],
                };
                if let Ok(chats) = client.invoke(&req).await {
                    let list = match chats {
                        tl::enums::messages::Chats::Chats(c) => c.chats,
                        tl::enums::messages::Chats::Slice(c) => c.chats,
                    };
                    for ch in list {
                        if let tl::enums::Chat::Channel(tc) = ch {
                            if tc.id == bare {
                                if let Some(ah) = tc.access_hash {
                                    return Ok(PeerRef {
                                        id: pid,
                                        auth: PeerAuth::from_hash(ah),
                                    });
                                }
                            }
                        }
                    }
                }
                Ok(pid.to_ambient_ref())
            }
            PeerKind::Chat => Ok(pid.to_ambient_ref()),
        }
    }

    /// Uploads a file up to 2,000 MB directly over MTProto and sends it to `chat_id`.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_large_file(
        &self,
        chat_id: i64,
        method: &str,
        path: &Path,
        filename: &str,
        caption_html: &str,
        reply_to: Option<i64>,
        kb: Option<Keyboard>,
    ) -> Result<i64> {
        let _permit = self.sem.acquire().await.context("mtproto upload semaphore closed")?;
        let cli = self.get_client().await?;
        let peer = Self::resolve_peer(&cli, chat_id).await?;
        let uploaded = cli
            .upload_file(path)
            .await
            .map_err(|e| anyhow::anyhow!("MTProto upload failed: {}", scrub_secrets_text(&e.to_string())))?;

        let safe_cap = scrub_secrets_text(caption_html);
        let cap_trim: String = safe_cap.chars().take(1000).collect();

        let build_msg = |use_html: bool, up: grammers_client::media::Uploaded, meta: Option<(f64, i32, i32)>| {
            let mut m = if use_html && !cap_trim.is_empty() {
                InputMessage::new().html(&cap_trim)
            } else {
                InputMessage::new().text(strip_html_tags(&cap_trim))
            };
            m = if method == "sendDocument" {
                m.file(up)
            } else {
                m.document(up)
            };
            m = m.attribute(Attribute::FileName(filename.to_string()));
            if method == "sendVideo" {
                let (dur, w, h) = meta.unwrap_or((0.0, 1280, 720));
                m = m.attribute(Attribute::Video {
                    round_message: false,
                    supports_streaming: true,
                    duration: Duration::from_secs_f64(dur),
                    w,
                    h,
                });
            } else if method == "sendAudio" {
                m = m.attribute(Attribute::Audio {
                    duration: Duration::from_secs(0),
                    title: Some(filename.chars().take(60).collect()),
                    performer: None,
                });
            }
            if let Some(mid) = reply_to {
                if mid > 0 && mid <= i32::MAX as i64 {
                    m = m.reply_to(Some(mid as i32));
                }
            }
            if let Some(ref k) = kb {
                if let Some(rm) = convert_keyboard(k) {
                    m = m.reply_markup(rm);
                }
            }
            m
        };

        let vmeta = if method == "sendVideo" {
            Some(probe_video_meta(path).await)
        } else {
            None
        };
        let msg_html = build_msg(true, uploaded.clone(), vmeta);
        let sent = match cli.send_message(peer, msg_html).await {
            Ok(m) => m,
            Err(_) => {
                let msg_plain = build_msg(false, uploaded, vmeta);
                cli.send_message(peer, msg_plain)
                    .await
                    .map_err(|e| anyhow::anyhow!("MTProto send_message failed: {}", scrub_secrets_text(&e.to_string())))?
            }
        };
        Ok(sent.id() as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tg::InlineBtn;

    #[test]
    fn test_mtproto_peer_id_and_config_defaults() {
        assert_eq!(crate::config::DEFAULT_TG_API_ID, 32297483);
        let h = crate::config::default_tg_api_hash();
        assert_eq!(h.len(), 32);
        assert!(h.chars().all(|c| c.is_ascii_hexdigit()));

        // Verify scrubber masks registered api_hash
        crate::security::register_secret(&h);
        let scrubbed = crate::security::scrub_secrets_text(&format!("err hash={} done", h));
        assert!(!scrubbed.contains(&h));

        // Bot API dialog IDs -> PeerId kinds
        let u = peer_id_from_chat_id(7243980602).unwrap();
        assert_eq!(u.kind(), PeerKind::User);
        let g = peer_id_from_chat_id(-123456789).unwrap();
        assert_eq!(g.kind(), PeerKind::Chat);
        let c = peer_id_from_chat_id(-1001987654321).unwrap();
        assert_eq!(c.kind(), PeerKind::Channel);
        assert_eq!(c.bare_id(), Some(1987654321));
        assert!(peer_id_from_chat_id(0).is_none());

        // Keyboard conversion
        let kb = vec![vec![
            InlineBtn::cb("دکمه ۱", "cb_test"),
            InlineBtn::url("سایت", "https://example.com"),
        ]];
        assert!(convert_keyboard(&kb).is_some());
        assert!(convert_keyboard(&vec![]).is_none());
    }
}
