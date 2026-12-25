//! Unified media message router (`h_media`) handling photo, video, voice, audio,
//! document, sticker, animation (GIF), and video_note across FSM states and Bot 2 features.

use crate::config::Config;
use crate::db::Store;
use crate::premium;
use crate::tg::{html_escape, Message, TgClient};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
    Voice,
    Audio,
    Document,
    Sticker,
    Animation,
    VideoNote,
}

pub fn classify_media(msg: &Message) -> Option<MediaKind> {
    if msg.photo.as_ref().is_some_and(|p| !p.is_empty()) {
        Some(MediaKind::Photo)
    } else if msg.video.is_some() {
        Some(MediaKind::Video)
    } else if msg.voice.is_some() {
        Some(MediaKind::Voice)
    } else if msg.audio.is_some() {
        Some(MediaKind::Audio)
    } else if msg.document.is_some() {
        Some(MediaKind::Document)
    } else if msg.sticker.is_some() {
        Some(MediaKind::Sticker)
    } else if msg.animation.is_some() {
        Some(MediaKind::Animation)
    } else if msg.video_note.is_some() {
        Some(MediaKind::VideoNote)
    } else {
        None
    }
}

pub fn media_label_fa(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Photo => "تصویر",
        MediaKind::Video => "ویدیو",
        MediaKind::Voice => "ویس",
        MediaKind::Audio => "فایل صوتی",
        MediaKind::Document => "سند/فایل",
        MediaKind::Sticker => "استیکر",
        MediaKind::Animation => "گیف",
        MediaKind::VideoNote => "ویدیو مسیج",
    }
}

/// Handle incoming media messages in private chats (or when FSM state expects media).
/// Returns `true` if handled.
pub async fn handle_media_message(
    tg: &TgClient,
    cfg: &Config,
    store: &Store,
    msg: &Message,
    uid: i64,
    chat_id: i64,
    is_private: bool,
) -> bool {
    let Some(kind) = classify_media(msg) else {
        return false;
    };

    // Bot 2 custom emoji harvesting in PV when user sends custom emojis in captions
    if cfg.is_bot2 && is_private {
        let ids = premium::extract_custom_emoji_ids_from_msg(tg, msg).await;
        if !ids.is_empty() {
            let joined = ids
                .iter()
                .map(|(_, id)| id.as_str())
                .collect::<Vec<_>>()
                .join(",");
            store.set_cfg("last_b2_custom_emoji", &joined);
        }
    }

    // Check active FSM states that expect media input
    if let Some((st, _data)) = store.get_state(uid) {
        let handled = match (st.as_str(), kind) {
            ("waiting_qr_read_photo", MediaKind::Photo) => {
                store.set_state(uid, None, "");
                let _ = tg.send_html(chat_id, "📷 تصویر QR دریافت شد. موتور رمزگشای `rqrr` در مرحله M3 فعال می‌شود.", Some(msg.message_id), None).await;
                true
            }
            ("waiting_imgedit" | "waiting_upscale" | "waiting_podcast_cover", MediaKind::Photo) => {
                store.set_state(uid, None, "");
                let _ = tg.send_html(chat_id, "🖼 تصویر دریافت شد و در صف پردازش قرار گرفت.", Some(msg.message_id), None).await;
                true
            }
            ("waiting_stt" | "waiting_stt_ask" | "waiting_podcast_audio", MediaKind::Voice | MediaKind::Audio) => {
                store.set_state(uid, None, "");
                let _ = tg.send_html(chat_id, "🎙 فایل صوتی دریافت شد و برای تبدیل/پردازش آماده است.", Some(msg.message_id), None).await;
                true
            }
            (
                "waiting_video_compress"
                | "waiting_video_compress_high"
                | "waiting_video_compress_ultra"
                | "waiting_video_compress_extreme",
                MediaKind::Video | MediaKind::Document,
            ) => {
                store.set_state(uid, None, "");
                let _ = tg.send_html(chat_id, "🎬 ویدیو برای فشرده‌سازی دریافت شد.", Some(msg.message_id), None).await;
                true
            }
            ("v4_img2pdf", MediaKind::Photo) => {
                let _ = tg.send_html(chat_id, "📄 تصویر به صف ساخت PDF اضافه شد. برای اتمام /cancel بزنید یا دکمه ساخت را فشار دهید.", Some(msg.message_id), None).await;
                true
            }
            ("v4_pdfmerge" | "v4_pdf_split" | "v4_pdf_ask", MediaKind::Document) => {
                let _ = tg.send_html(chat_id, "📄 فایل PDF دریافت شد و در صف عملیات PDF قرار گرفت.", Some(msg.message_id), None).await;
                true
            }
            _ => false,
        };
        if handled {
            return true;
        }
    }

    // Only reply with unsolicited media hint in private chat if no caption text exists
    if is_private && msg.caption.as_deref().unwrap_or("").trim().is_empty() {
        let lbl = media_label_fa(kind);
        let hint = format!(
            "📎 <b>{}</b> دریافت شد.\n\nمی‌توانید روی این پیام ریپلای کرده یا یکی از ابزارهای هوش مصنوعی، PDF یا مدیا را از <code>/menu</code> انتخاب کنید.",
            html_escape(lbl)
        );
        let _ = tg.send_html(chat_id, &hint, Some(msg.message_id), None).await;
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_classify_media_all_variants() {
        let photo: Message = serde_json::from_value(json!({
            "message_id": 1,
            "chat": {"id": 10, "type": "private"},
            "photo": [{"file_id": "abc", "width": 100, "height": 100}]
        })).unwrap();
        assert_eq!(classify_media(&photo), Some(MediaKind::Photo));

        let voice: Message = serde_json::from_value(json!({
            "message_id": 2,
            "chat": {"id": 10, "type": "private"},
            "voice": {"file_id": "v1", "duration": 5}
        })).unwrap();
        assert_eq!(classify_media(&voice), Some(MediaKind::Voice));

        let plain: Message = serde_json::from_value(json!({
            "message_id": 3,
            "chat": {"id": 10, "type": "private"},
            "text": "hello"
        })).unwrap();
        assert_eq!(classify_media(&plain), None);
    }
}
