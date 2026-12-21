//! Live market engine & redesigned per-coin UI:
//! - Distinct Tehran free-market USD (TGJU `price_dollar_rl`) vs Tether (USDT)
//! - 18K Gold (TGJU `geram18`) + PAXG intrinsic-value bubble analyzer
//! - KuCoin + Gate.io v4 (correct index `2` close price!) + Nobitex fallbacks
//! - Per-coin customized inline keyboards (`build_coin_custom_kb`)
//! - Redesigned frosted-glass PNG chart card with per-coin accent palettes
//! - Compact HTML caption with live spread/bubble context
//! - Automatic Price Alert checker (fired on leader node)

use crate::db::Store;
use crate::tg::{html_escape, InlineBtn, Keyboard, TgClient};
use image::{ImageBuffer, Rgba};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Cursor;
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct MarketSnapshot {
    pub usdt_irt: f64,
    pub usd_free_irt: f64,
    pub usd_change: f64,
    pub gold18_irt: f64,
    pub gold18_change: f64,
    pub coins_usd: HashMap<String, f64>,
    pub coins_irt: HashMap<String, f64>,
    pub coins_chg: HashMap<String, f64>,
    pub coins_high: HashMap<String, f64>,
    pub coins_low: HashMap<String, f64>,
}

pub fn coin_persian_name(sym: &str) -> &'static str {
    match sym {
        "USD" => "دلار آزاد تهران",
        "USDT" => "تتر",
        "GOLD18" => "طلای ۱۸ عیار (گرمی)",
        "PAXG" => "انس طلای جهانی",
        "BTC" => "بیت‌کوین",
        "ETH" => "اتریوم",
        "SOL" => "سولانا",
        "TON" => "تون‌کوین",
        "BNB" => "بایننس‌کوین",
        "XRP" => "ریپل",
        "DOGE" => "دوج‌کوین",
        "TRX" => "ترون",
        "ADA" => "کاردانو",
        "LTC" => "لایت‌کوین",
        "SHIB" => "شیبا",
        "AVAX" => "آوالانچ",
        "DOT" => "پولکادات",
        "LINK" => "چین‌لینک",
        "NOT" => "نات‌کوین",
        "PEPE" => "پپه",
        _ => "ارز دیجیتال",
    }
}

pub fn parse_coin_alias(raw: &str) -> Option<&'static str> {
    let s = raw.trim().to_lowercase();
    match s.as_str() {
        "دلار" | "usd" | "dollar" | "دلار آزاد" => Some("USD"),
        "تتر" | "usdt" | "tether" => Some("USDT"),
        "طلا" | "طلای ۱۸" | "طلا۱۸" | "gold" | "gold18" => Some("GOLD18"),
        "انس" | "paxg" => Some("PAXG"),
        "بیت" | "بیتکوین" | "بیت‌کوین" | "btc" | "bitcoin" => Some("BTC"),
        "اتریوم" | "اتر" | "eth" | "ethereum" => Some("ETH"),
        "سولانا" | "sol" | "solana" => Some("SOL"),
        "تون" | "تونکوین" | "تون‌کوین" | "ton" | "toncoin" => Some("TON"),
        "بایننس" | "bnb" => Some("BNB"),
        "ریپل" | "xrp" => Some("XRP"),
        "دوج" | "دوجکوین" | "دوج‌کوین" | "doge" => Some("DOGE"),
        "ترون" | "trx" => Some("TRX"),
        "کاردانو" | "ada" => Some("ADA"),
        "لایتکوین" | "لایت" | "ltc" => Some("LTC"),
        "شیبا" | "shib" => Some("SHIB"),
        "نات" | "ناتکوین" | "not" => Some("NOT"),
        "پپه" | "pepe" => Some("PEPE"),
        "آوالانچ" | "avax" => Some("AVAX"),
        "پولکادات" | "dot" => Some("DOT"),
        "لینک" | "link" => Some("LINK"),
        _ => None,
    }
}

/// Parses «قیمت <ارز>» / «نرخ <ارز>» / «price <ارز>» / «بررسی <ارز>» (rejects «چک <ارز>»).
pub fn parse_price_trigger(raw: &str) -> Option<&'static str> {
    let cleaned = raw
        .replace('ي', "ی")
        .replace('ك', "ک")
        .replace('\u{200c}', " ");
    let t = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| matches!(c, '؟' | '?' | '!' | '.' | '،' | ' '))
        .to_string();
    if t.is_empty() || t.chars().count() > 44 {
        return None;
    }
    let lower = t.to_lowercase();
    let rest = ["قیمت ", "نرخ ", "price ", "بررسی ", "/قیمت ", "/price "]
        .iter()
        .find_map(|p| lower.strip_prefix(p))?;
    let mut body = rest.trim();
    for filler in ["لحظه ای ", "الان ", "امروز ", "زنده ", "روز "] {
        if let Some(b2) = body.strip_prefix(filler) {
            body = b2.trim();
        }
    }
    parse_coin_alias(body)
}

pub fn fmt_num(v: f64) -> String {
    let abs = v.abs();
    let raw = if abs >= 100.0 {
        format!("{:.0}", v)
    } else if abs >= 1.0 {
        format!("{:.2}", v)
    } else {
        format!("{:.6}", v).trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let (neg, rest) = match raw.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, raw.as_str()),
    };
    let (int_p, frac_p) = rest.split_once('.').map(|(a, b)| (a, Some(b))).unwrap_or((rest, None));
    let mut grouped = String::new();
    for (i, ch) in int_p.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let int_out: String = grouped.chars().rev().collect();
    let mut out = if neg { format!("-{}", int_out) } else { int_out };
    if let Some(f) = frac_p {
        if !f.is_empty() {
            out.push('.');
            out.push_str(f);
        }
    }
    out
}

fn parse_f64_clean(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.replace([',', '٬', ' '], "").parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

pub async fn fetch_market_snapshot(http: &reqwest::Client) -> MarketSnapshot {
    let mut snap = MarketSnapshot::default();
    let timeout = Duration::from_secs(8);

    // 1. Nobitex IRT stats (USDT/IRT + major crypto IRT prices)
    if let Ok(resp) = http
        .get("https://api.nobitex.ir/market/stats")
        .timeout(timeout)
        .send()
        .await
    {
        if let Ok(j) = resp.json::<Value>().await {
            if let Some(stats) = j.get("stats").and_then(|v| v.as_object()) {
                for (k, obj) in stats {
                    if let Some(base) = k.strip_suffix("-rls") {
                        let latest_toman = parse_f64_clean(obj.get("latest")) / 10.0;
                        let hi = parse_f64_clean(obj.get("dayHigh")) / 10.0;
                        let lo = parse_f64_clean(obj.get("dayLow")) / 10.0;
                        let chg = parse_f64_clean(obj.get("dayChange"));
                        if latest_toman > 0.0 {
                            let sym = base.to_uppercase();
                            if sym == "USDT" {
                                snap.usdt_irt = latest_toman;
                            }
                            snap.coins_irt.insert(sym.clone(), latest_toman);
                            snap.coins_chg.insert(sym.clone(), chg);
                            if hi > 0.0 { snap.coins_high.insert(sym.clone(), hi); }
                            if lo > 0.0 { snap.coins_low.insert(sym.clone(), lo); }
                        }
                    } else if let Some(base) = k.strip_suffix("-usdt") {
                        let latest = parse_f64_clean(obj.get("latest"));
                        if latest > 0.0 {
                            snap.coins_usd.insert(base.to_uppercase(), latest);
                        }
                    }
                }
            }
        }
    }

    // 2. TGJU free-market USD and 18K Gold (rial -> toman)
    if let Ok(resp) = http
        .get("https://call1.tgju.org/ajax.json")
        .timeout(timeout)
        .send()
        .await
    {
        if let Ok(j) = resp.json::<Value>().await {
            if let Some(cur) = j.get("current") {
                if let Some(d) = cur.get("price_dollar_rl") {
                    let p = parse_f64_clean(d.get("p")) / 10.0;
                    if p > 0.0 {
                        snap.usd_free_irt = p;
                        let dp = parse_f64_clean(d.get("dp"));
                        snap.usd_change = if d.get("dt").and_then(|v| v.as_str()) == Some("low") { -dp } else { dp };
                    }
                }
                if let Some(g) = cur.get("geram18") {
                    let p = parse_f64_clean(g.get("p")) / 10.0;
                    if p > 0.0 {
                        snap.gold18_irt = p;
                        let dp = parse_f64_clean(g.get("dp"));
                        snap.gold18_change = if g.get("dt").and_then(|v| v.as_str()) == Some("low") { -dp } else { dp };
                    }
                }
            }
        }
    }

    // 3. Fallback USD crypto tickers from KuCoin if Nobitex didn't return them
    if snap.coins_usd.get("BTC").copied().unwrap_or(0.0) <= 0.0 {
        if let Ok(resp) = http
            .get("https://api.kucoin.com/api/v1/market/allTickers")
            .timeout(timeout)
            .send()
            .await
        {
            if let Ok(j) = resp.json::<Value>().await {
                if let Some(arr) = j.pointer("/data/ticker").and_then(|v| v.as_array()) {
                    for it in arr {
                        let s = it.get("symbol").and_then(|v| v.as_str()).unwrap_or("");
                        if let Some(base) = s.strip_suffix("-USDT") {
                            let last = parse_f64_clean(it.get("last"));
                            if last > 0.0 {
                                snap.coins_usd.insert(base.to_string(), last);
                            }
                        }
                    }
                }
            }
        }
    }
    snap
}

/// Fetches 24 hourly close candles: KuCoin primary, Gate.io v4 fallback (index `2` is close!).
pub async fn fetch_24h_candles(http: &reqwest::Client, sym: &str) -> (Vec<f64>, f64, f64, f64) {
    let s = sym.to_uppercase();
    if let Ok(r) = http
        .get(format!("https://api.kucoin.com/api/v1/market/candles?type=1hour&symbol={}-USDT", s))
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        if let Ok(j) = r.json::<Value>().await {
            if let Some(arr) = j.get("data").and_then(|v| v.as_array()) {
                if arr.len() >= 8 {
                    let mut closes: Vec<f64> = arr.iter().take(24).rev().filter_map(|x| parse_f64_clean(x.get(2)).into()).filter(|v: &f64| *v > 0.0).collect();
                    let highs: Vec<f64> = arr.iter().take(24).map(|x| parse_f64_clean(x.get(3))).filter(|v| *v > 0.0).collect();
                    let lows: Vec<f64> = arr.iter().take(24).map(|x| parse_f64_clean(x.get(4))).filter(|v| *v > 0.0).collect();
                    if closes.len() >= 4 {
                        let chg = (closes.last().unwrap() - closes[0]) / closes[0] * 100.0;
                        let hi = highs.into_iter().fold(closes[0], f64::max);
                        let lo = lows.into_iter().fold(closes[0], f64::min);
                        return (std::mem::take(&mut closes), chg, hi, lo);
                    }
                }
            }
        }
    }
    // Gate.io v4 fallback: [timestamp, quote_vol, close, high, low, open, ...]
    if let Ok(r) = http
        .get(format!("https://api.gateio.ws/api/v4/spot/candlesticks?currency_pair={}_USDT&interval=1h&limit=24", s))
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        if let Ok(Value::Array(arr)) = r.json::<Value>().await {
            let closes: Vec<f64> = arr.iter().map(|x| parse_f64_clean(x.get(2))).filter(|v| *v > 0.0).collect();
            let highs: Vec<f64> = arr.iter().map(|x| parse_f64_clean(x.get(3))).filter(|v| *v > 0.0).collect();
            let lows: Vec<f64> = arr.iter().map(|x| parse_f64_clean(x.get(4))).filter(|v| *v > 0.0).collect();
            if closes.len() >= 4 {
                let chg = (closes.last().unwrap() - closes[0]) / closes[0] * 100.0;
                let hi = highs.into_iter().fold(closes[0], f64::max);
                let lo = lows.into_iter().fold(closes[0], f64::min);
                return (closes, chg, hi, lo);
            }
        }
    }
    (Vec::new(), 0.0, 0.0, 0.0)
}

pub struct SpreadBubble {
    pub usd_free: f64,
    pub usdt: f64,
    pub spread_toman: f64,
    pub spread_pct: f64,
    pub gold18: f64,
    pub paxg: f64,
    pub intrinsic: f64,
    pub bubble_toman: f64,
    pub bubble_pct: f64,
}

pub fn compute_spread_bubble(snap: &MarketSnapshot) -> SpreadBubble {
    let usd_free = snap.usd_free_irt;
    let usdt = snap.usdt_irt;
    let gold18 = snap.gold18_irt;
    let paxg = snap.coins_usd.get("PAXG").copied().unwrap_or(0.0);
    let spread_toman = if usdt > 0.0 && usd_free > 0.0 { usdt - usd_free } else { 0.0 };
    let spread_pct = if usd_free > 0.0 && spread_toman != 0.0 {
        spread_toman / usd_free * 100.0
    } else {
        0.0
    };
    let base_usd = if usd_free > 0.0 { usd_free } else { usdt };
    let intrinsic = if paxg > 0.0 && base_usd > 0.0 {
        ((paxg * 0.75) / 31.1035) * base_usd
    } else {
        0.0
    };
    let bubble_toman = if gold18 > 0.0 && intrinsic > 0.0 { gold18 - intrinsic } else { 0.0 };
    let bubble_pct = if intrinsic > 0.0 && bubble_toman != 0.0 {
        bubble_toman / intrinsic * 100.0
    } else {
        0.0
    };
    SpreadBubble {
        usd_free, usdt, spread_toman, spread_pct, gold18, paxg, intrinsic, bubble_toman, bubble_pct,
    }
}

pub fn format_spread_bubble_html(snap: &MarketSnapshot) -> String {
    let sb = compute_spread_bubble(snap);
    let mut out = String::from("📊 <b>تحلیل اختلاف دلار آزاد / تتر و حباب طلای ۱۸ عیار</b>\n\n");
    if sb.usd_free > 0.0 {
        out.push_str(&format!("💵 <b>دلار آزاد تهران:</b> <code>{}</code> تومان\n", fmt_num(sb.usd_free)));
    }
    if sb.usdt > 0.0 {
        out.push_str(&format!("💲 <b>تتر (USDT):</b> <code>{}</code> تومان\n", fmt_num(sb.usdt)));
    }
    if sb.usd_free > 0.0 && sb.usdt > 0.0 {
        let sg = if sb.spread_toman >= 0.0 { "+" } else { "" };
        out.push_str(&format!(
            "↔️ <b>اختلاف تتر با دلار آزاد:</b> <code>{}{}</code> تومان (<code>{}{:.2}%</code>)\n",
            sg, fmt_num(sb.spread_toman), sg, sb.spread_pct
        ));
    }
    out.push('\n');
    if sb.gold18 > 0.0 {
        out.push_str(&format!("🥇 <b>طلای ۱۸ بازار:</b> <code>{}</code> تومان\n", fmt_num(sb.gold18)));
    }
    if sb.paxg > 0.0 {
        out.push_str(&format!("🌐 <b>انس جهانی (PAXG):</b> <code>${}</code>\n", fmt_num(sb.paxg)));
    }
    if sb.intrinsic > 0.0 {
        out.push_str(&format!("🧮 <b>ارزش ذاتی ۱۸ عیار:</b> <code>{}</code> تومان\n", fmt_num(sb.intrinsic)));
    }
    if sb.gold18 > 0.0 && sb.intrinsic > 0.0 {
        let sg = if sb.bubble_toman >= 0.0 { "+" } else { "" };
        let lbl = if sb.bubble_toman >= 0.0 { "حباب مثبت" } else { "تخفیف نسبت به ارزش ذاتی" };
        out.push_str(&format!(
            "🫧 <b>{}:</b> <code>{}{}</code> تومان (<code>{}{:.2}%</code>)\n",
            lbl, sg, fmt_num(sb.bubble_toman), sg, sb.bubble_pct
        ));
    }
    out
}

/// Per-coin customized inline buttons (distinct layout for USD, USDT, GOLD18, PAXG, majors, altcoins).
pub fn build_coin_custom_kb(sym: &str) -> Keyboard {
    let s = sym.to_uppercase();
    match s.as_str() {
        "USD" => vec![
            vec![InlineBtn::cb("🧮 تبدیل دلار ↔ تومان", "cpri_conv_USD"), InlineBtn::cb("📊 اختلاف دلار و تتر", "cpri_spread")],
            vec![InlineBtn::cb("🥇 حباب طلای ۱۸", "cpri_bubble"), InlineBtn::cb("🔔 هشدار قیمت دلار", "cpri_alert_USD")],
            vec![InlineBtn::cb("🔄 بروزرسانی", "get_USD"), InlineBtn::cb("📋 تابلوی بازار", "cpri_board")],
        ],
        "USDT" => vec![
            vec![InlineBtn::cb("🧮 تبدیل تتر ↔ تومان", "cpri_conv_USDT"), InlineBtn::cb("📊 اختلاف تتر و دلار", "cpri_spread")],
            vec![InlineBtn::cb("🪙 قیمت بیت‌کوین", "get_BTC"), InlineBtn::cb("🔔 هشدار قیمت تتر", "cpri_alert_USDT")],
            vec![InlineBtn::cb("🔄 بروزرسانی", "get_USDT"), InlineBtn::cb("📋 تابلوی بازار", "cpri_board")],
        ],
        "GOLD18" => vec![
            vec![InlineBtn::cb("🧮 حباب طلای ۱۸", "cpri_bubble"), InlineBtn::cb("⚖️ گرم ↔ مثقال", "cpri_g2m")],
            vec![InlineBtn::cb("💵 دلار آزاد", "get_USD"), InlineBtn::cb("🔔 هشدار قیمت طلا", "cpri_alert_GOLD18")],
            vec![InlineBtn::cb("🔄 بروزرسانی", "get_GOLD18"), InlineBtn::cb("📋 تابلوی بازار", "cpri_board")],
        ],
        "PAXG" => vec![
            vec![InlineBtn::cb("🥇 حباب طلای داخلی", "cpri_bubble"), InlineBtn::cb("⚖️ معادل گرم ۱۸", "cpri_g2m")],
            vec![InlineBtn::cb("🔔 هشدار انس", "cpri_alert_PAXG"), InlineBtn::cb("🔄 بروزرسانی", "get_PAXG")],
        ],
        "BTC" | "ETH" | "SOL" | "TON" | "BNB" | "XRP" | "DOGE" | "TRX" => {
            let cmp = if s == "BTC" { "ETH" } else { "BTC" };
            vec![
                vec![InlineBtn::cb(format!("🧮 تبدیل {}", s), format!("cpri_conv_{}", s)), InlineBtn::cb(format!("📈 مقایسه با {}", cmp), format!("cpri_cmp_{}_{}", s, cmp))],
                vec![InlineBtn::cb(format!("🔔 هشدار {}", s), format!("cpri_alert_{}", s)), InlineBtn::cb("📊 اختلاف و حباب", "cpri_spread")],
                vec![InlineBtn::cb("🔄 بروزرسانی", format!("get_{}", s)), InlineBtn::cb("📋 تابلوی بازار", "cpri_board")],
            ]
        }
        _ => vec![
            vec![InlineBtn::cb(format!("🧮 تبدیل {}", s), format!("cpri_conv_{}", s)), InlineBtn::cb("📈 مقایسه با BTC", format!("cpri_cmp_{}_BTC", s))],
            vec![InlineBtn::cb(format!("🔔 هشدار {}", s), format!("cpri_alert_{}", s)), InlineBtn::cb("🔄 بروزرسانی", format!("get_{}", s))],
            vec![InlineBtn::cb("📋 تابلوی بازار", "cpri_board")],
        ],
    }
}

pub fn format_coin_card_caption(sym: &str, snap: &MarketSnapshot, chg: f64, hi: f64, lo: f64) -> String {
    let s = sym.to_uppercase();
    let icon = match s.as_str() {
        "USD" => "💵",
        "USDT" => "💲",
        "GOLD18" => "🥇",
        "PAXG" => "🌐",
        "BTC" => "🪙",
        "ETH" => "🔷",
        "SOL" => "🟣",
        "TON" => "💎",
        _ => "🪙",
    };
    let arrow = if chg < 0.0 { "📉" } else { "📈" };
    let sign = if chg >= 0.0 { "+" } else { "" };
    let name = coin_persian_name(&s);
    let mut lines = vec![format!("{} <b>{}</b>  ·  <code>{}</code>", icon, html_escape(name), s)];

    match s.as_str() {
        "USD" => {
            lines.push(format!("💰 <code>{}</code> تومان   {} <code>{}{:.2}%</code>", fmt_num(snap.usd_free_irt), arrow, sign, chg));
            let sb = compute_spread_bubble(snap);
            if sb.usd_free > 0.0 && sb.usdt > 0.0 {
                let sg = if sb.spread_toman >= 0.0 { "+" } else { "" };
                lines.push(format!("↔️ اختلاف با تتر: <code>{}{}</code> تومان ({}{:.2}%)", sg, fmt_num(sb.spread_toman), sg, sb.spread_pct));
            }
        }
        "USDT" => {
            lines.push(format!("💰 <code>{}</code> تومان   {} <code>{}{:.2}%</code>", fmt_num(snap.usdt_irt), arrow, sign, chg));
            let sb = compute_spread_bubble(snap);
            if sb.usd_free > 0.0 && sb.usdt > 0.0 {
                let sg = if sb.spread_toman >= 0.0 { "+" } else { "" };
                lines.push(format!("↔️ اختلاف با دلار آزاد: <code>{}{}</code> تومان ({}{:.2}%)", sg, fmt_num(sb.spread_toman), sg, sb.spread_pct));
            }
        }
        "GOLD18" => {
            lines.push(format!("💰 <code>{}</code> تومان   {} <code>{}{:.2}%</code>", fmt_num(snap.gold18_irt), arrow, sign, chg));
            let sb = compute_spread_bubble(snap);
            if sb.gold18 > 0.0 && sb.intrinsic > 0.0 {
                let sg = if sb.bubble_toman >= 0.0 { "+" } else { "" };
                lines.push(format!("🫧 حباب تخمینی: <code>{}{}</code> تومان ({}{:.2}%)", sg, fmt_num(sb.bubble_toman), sg, sb.bubble_pct));
            }
        }
        _ => {
            let pu = snap.coins_usd.get(&s).copied().unwrap_or(0.0);
            let pi = snap.coins_irt.get(&s).copied().unwrap_or(pu * snap.usdt_irt);
            lines.push(format!("💵 <code>${}</code>   ·   <code>{}</code> تومان", fmt_num(pu), fmt_num(pi)));
            lines.push(format!("{} ۲۴ ساعت: <code>{}{:.2}%</code>", arrow, sign, chg));
            if hi > 0.0 && lo > 0.0 {
                lines.push(format!("🔺 <code>${}</code>  |  🔻 <code>${}</code>", fmt_num(hi), fmt_num(lo)));
            }
        }
    }
    lines.join("\n")
}

#[derive(Clone, Copy)]
struct CoinTheme {
    is_dark: bool,
    bg0: [u8; 3],
    bg1: [u8; 3],
    bg2: [u8; 3],
    card0: [u8; 3],
    card1: [u8; 3],
    border: [u8; 3],
    spot: [u8; 3],
    coin_face: [u8; 3],
    coin_lite: [u8; 3],
    coin_deep: [u8; 3],
    rim_gold: [u8; 3],
    rim_dark: [u8; 3],
    line: [u8; 3],
    tilt: f32,
    motif: u8, // 0=guilloche, 1=hexgrid, 2=sunburst, 3=cybergrid, 4=facets, 5=stripes, 6=diamonds, 7=waves
    emblem: u8, // 0=$, 1=₮, 2=18K, 3=₿, 4=Ξ, 5=SOL, 6=TON, 7=BNB, 8=TRX, 9=DOGE, 10=XRP, 11=mono
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h6 = (h.rem_euclid(1.0)) * 6.0;
    let i = h6.floor() as i32;
    let f = h6 - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    let (r, g, b) = match i.rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8]
}

fn coin_theme(sym: &str) -> CoinTheme {
    match sym.to_uppercase().as_str() {
        "USD" => CoinTheme {
            is_dark: false, bg0: [8, 44, 30], bg1: [22, 112, 76], bg2: [86, 176, 128],
            card0: [244, 248, 246], card1: [220, 238, 230], border: [255, 255, 255], spot: [38, 190, 122],
            coin_face: [22, 128, 86], coin_lite: [106, 224, 168], coin_deep: [10, 62, 42],
            rim_gold: [236, 196, 98], rim_dark: [142, 102, 30], line: [22, 168, 108],
            tilt: 0.22, motif: 0, emblem: 0,
        },
        "USDT" => CoinTheme {
            is_dark: true, bg0: [6, 22, 26], bg1: [12, 74, 72], bg2: [34, 168, 152],
            card0: [14, 34, 38], card1: [10, 24, 28], border: [78, 226, 206], spot: [38, 210, 190],
            coin_face: [22, 148, 134], coin_lite: [102, 238, 220], coin_deep: [8, 68, 64],
            rim_gold: [188, 246, 238], rim_dark: [14, 88, 82], line: [42, 228, 202],
            tilt: -0.20, motif: 1, emblem: 1,
        },
        "GOLD18" | "PAXG" => CoinTheme {
            is_dark: true, bg0: [22, 14, 4], bg1: [84, 56, 10], bg2: [186, 136, 30],
            card0: [32, 25, 14], card1: [18, 14, 8], border: [246, 206, 98], spot: [248, 196, 68],
            coin_face: [208, 152, 34], coin_lite: [255, 236, 142], coin_deep: [104, 68, 10],
            rim_gold: [255, 224, 118], rim_dark: [122, 82, 14], line: [250, 204, 72],
            tilt: 0.19, motif: 2, emblem: 2,
        },
        "BTC" => CoinTheme {
            is_dark: true, bg0: [20, 12, 4], bg1: [96, 48, 8], bg2: [216, 124, 22],
            card0: [28, 22, 16], card1: [17, 13, 10], border: [252, 168, 52], spot: [250, 156, 36],
            coin_face: [228, 132, 22], coin_lite: [255, 214, 106], coin_deep: [112, 54, 6],
            rim_gold: [255, 208, 96], rim_dark: [128, 66, 8], line: [252, 166, 42],
            tilt: 0.24, motif: 3, emblem: 3,
        },
        "ETH" => CoinTheme {
            is_dark: true, bg0: [10, 12, 34], bg1: [36, 48, 128], bg2: [106, 124, 232],
            card0: [18, 22, 46], card1: [12, 14, 30], border: [136, 154, 255], spot: [120, 140, 255],
            coin_face: [76, 94, 206], coin_lite: [188, 202, 255], coin_deep: [32, 40, 104],
            rim_gold: [214, 224, 255], rim_dark: [54, 66, 154], line: [126, 148, 255],
            tilt: -0.21, motif: 4, emblem: 4,
        },
        "SOL" => CoinTheme {
            is_dark: true, bg0: [16, 8, 34], bg1: [74, 28, 134], bg2: [24, 178, 164],
            card0: [22, 14, 42], card1: [12, 14, 30], border: [56, 236, 202], spot: [166, 78, 255],
            coin_face: [44, 30, 82], coin_lite: [96, 244, 212], coin_deep: [22, 12, 46],
            rim_gold: [68, 238, 204], rim_dark: [146, 62, 224], line: [36, 234, 194],
            tilt: 0.22, motif: 5, emblem: 5,
        },
        "TON" => CoinTheme {
            is_dark: false, bg0: [6, 38, 72], bg1: [18, 114, 198], bg2: [96, 198, 250],
            card0: [244, 250, 255], card1: [218, 236, 252], border: [255, 255, 255], spot: [38, 168, 248],
            coin_face: [0, 136, 218], coin_lite: [132, 218, 255], coin_deep: [0, 68, 126],
            rim_gold: [218, 244, 255], rim_dark: [0, 92, 162], line: [0, 146, 232],
            tilt: -0.22, motif: 4, emblem: 6,
        },
        "BNB" => CoinTheme {
            is_dark: true, bg0: [18, 18, 20], bg1: [68, 54, 16], bg2: [212, 164, 24],
            card0: [26, 24, 20], card1: [16, 15, 13], border: [246, 194, 38], spot: [244, 190, 26],
            coin_face: [36, 34, 30], coin_lite: [255, 224, 96], coin_deep: [14, 12, 10],
            rim_gold: [246, 194, 32], rim_dark: [142, 102, 10], line: [246, 196, 38],
            tilt: 0.21, motif: 6, emblem: 7,
        },
        "TRX" => CoinTheme {
            is_dark: true, bg0: [28, 6, 10], bg1: [118, 18, 30], bg2: [224, 48, 62],
            card0: [34, 14, 18], card1: [20, 10, 12], border: [246, 82, 96], spot: [248, 56, 72],
            coin_face: [196, 26, 40], coin_lite: [255, 136, 144], coin_deep: [92, 10, 18],
            rim_gold: [255, 174, 178], rim_dark: [124, 16, 26], line: [248, 68, 84],
            tilt: -0.22, motif: 4, emblem: 8,
        },
        "DOGE" => CoinTheme {
            is_dark: false, bg0: [54, 40, 14], bg1: [152, 122, 52], bg2: [226, 196, 108],
            card0: [252, 248, 236], card1: [240, 228, 196], border: [255, 252, 238], spot: [214, 172, 68],
            coin_face: [194, 156, 62], coin_lite: [250, 228, 148], coin_deep: [108, 82, 24],
            rim_gold: [246, 218, 128], rim_dark: [132, 100, 32], line: [192, 148, 42],
            tilt: 0.21, motif: 0, emblem: 9,
        },
        "XRP" => CoinTheme {
            is_dark: true, bg0: [8, 18, 32], bg1: [24, 62, 108], bg2: [72, 148, 214],
            card0: [14, 26, 42], card1: [10, 18, 30], border: [118, 192, 248], spot: [76, 174, 248],
            coin_face: [36, 86, 142], coin_lite: [148, 214, 255], coin_deep: [16, 40, 74],
            rim_gold: [198, 232, 255], rim_dark: [28, 68, 118], line: [78, 178, 252],
            tilt: -0.19, motif: 7, emblem: 10,
        },
        other => {
            let mut h: u32 = 2166136261;
            for b in other.bytes() {
                h ^= b as u32;
                h = h.wrapping_mul(16777619);
            }
            let hue = (h % 360) as f32 / 360.0;
            CoinTheme {
                is_dark: true,
                bg0: hsv_to_rgb(hue, 0.72, 0.12),
                bg1: hsv_to_rgb(hue, 0.76, 0.42),
                bg2: hsv_to_rgb(hue + 0.08, 0.70, 0.80),
                card0: hsv_to_rgb(hue, 0.46, 0.14),
                card1: hsv_to_rgb(hue, 0.50, 0.09),
                border: hsv_to_rgb(hue, 0.65, 0.96),
                spot: hsv_to_rgb(hue, 0.78, 0.96),
                coin_face: hsv_to_rgb(hue, 0.76, 0.74),
                coin_lite: hsv_to_rgb(hue, 0.34, 0.98),
                coin_deep: hsv_to_rgb(hue, 0.82, 0.36),
                rim_gold: hsv_to_rgb(hue, 0.22, 0.98),
                rim_dark: hsv_to_rgb(hue, 0.78, 0.44),
                line: hsv_to_rgb(hue, 0.72, 0.98),
                tilt: if h & 1 == 0 { 0.20 } else { -0.20 },
                motif: (h % 8) as u8,
                emblem: 11,
            }
        }
    }
}

#[inline]
fn blend_px(img: &mut ImageBuffer<Rgba<u8>, Vec<u8>>, x: i32, y: i32, col: [u8; 3], a: f32) {
    if a <= 0.0 || x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
        return;
    }
    let alpha = a.clamp(0.0, 1.0);
    let p = img.get_pixel_mut(x as u32, y as u32);
    p[0] = (p[0] as f32 * (1.0 - alpha) + col[0] as f32 * alpha).clamp(0.0, 255.0) as u8;
    p[1] = (p[1] as f32 * (1.0 - alpha) + col[1] as f32 * alpha).clamp(0.0, 255.0) as u8;
    p[2] = (p[2] as f32 * (1.0 - alpha) + col[2] as f32 * alpha).clamp(0.0, 255.0) as u8;
    p[3] = 255;
}

fn fill_circle_aa(img: &mut ImageBuffer<Rgba<u8>, Vec<u8>>, cx: f32, cy: f32, r: f32, col: [u8; 3], a: f32) {
    let x0 = (cx - r - 2.0).floor() as i32;
    let x1 = (cx + r + 2.0).ceil() as i32;
    let y0 = (cy - r - 2.0).floor() as i32;
    let y1 = (cy + r + 2.0).ceil() as i32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            let cov = (r + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(img, x, y, col, a * cov);
            }
        }
    }
}

fn draw_line_aa(img: &mut ImageBuffer<Rgba<u8>, Vec<u8>>, x0: f32, y0: f32, x1: f32, y1: f32, thick: f32, col: [u8; 3], a: f32) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len2 = dx * dx + dy * dy;
    let min_x = (x0.min(x1) - thick - 2.0).floor() as i32;
    let max_x = (x0.max(x1) + thick + 2.0).ceil() as i32;
    let min_y = (y0.min(y1) - thick - 2.0).floor() as i32;
    let max_y = (y0.max(y1) + thick + 2.0).ceil() as i32;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let t = if len2 > 1e-6 {
                (((x as f32 - x0) * dx + (y as f32 - y0) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let px = x0 + dx * t;
            let py = y0 + dy * t;
            let dist = ((x as f32 - px).powi(2) + (y as f32 - py).powi(2)).sqrt();
            let cov = (thick * 0.5 + 0.6 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(img, x, y, col, a * cov);
            }
        }
    }
}

fn sd_rounded_rect(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// Crisp compact built-in 5×7 bitmap glyphs for zero-font-dependency price cards.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        '$' => [0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100],
        '%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        '+' => [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        ',' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000],
        '/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        ':' => [0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b01100, 0b00000],
        '=' => [0b00000, 0b00000, 0b11111, 0b00000, 0b11111, 0b00000, 0b00000],
        '_' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111],
        '@' => [0b01110, 0b10001, 0b10111, 0b10101, 0b10110, 0b10000, 0b01110],
        _ => [0; 7],
    }
}

fn draw_text(img: &mut ImageBuffer<Rgba<u8>, Vec<u8>>, x0: i32, y0: i32, text: &str, scale: i32, col: [u8; 3], a: f32) {
    let mut cx = x0;
    for ch in text.chars() {
        let rows = glyph_5x7(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits >> (4 - rx)) & 1 == 1 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            blend_px(img, cx + rx * scale + dx, y0 + ry as i32 * scale + dy, col, a);
                        }
                    }
                }
            }
        }
        cx += 6 * scale;
    }
}

fn draw_coin_emblem(img: &mut ImageBuffer<Rgba<u8>, Vec<u8>>, emblem: u8, cx: f32, cy: f32, r: f32, top: [u8; 3], side: [u8; 3], sym: &str) {
    let sw = (r * 0.16).max(3.0);
    match emblem {
        0 => { // USD '$' sculpted
            let s = (r / 7.5).max(3.0) as i32;
            draw_text(img, (cx - 2.5 * s as f32) as i32 + 3, (cy - 3.5 * s as f32) as i32 + 3, "$", s, side, 0.95);
            draw_text(img, (cx - 2.5 * s as f32) as i32, (cy - 3.5 * s as f32) as i32, "$", s, top, 1.0);
        }
        1 => { // USDT '₮'
            let ty = cy - r * 0.34;
            draw_line_aa(img, cx - r * 0.38, ty + 3.0, cx + r * 0.38, ty + 3.0, sw, side, 0.95);
            draw_line_aa(img, cx + 3.0, ty + 3.0, cx + 3.0, cy + r * 0.44 + 3.0, sw, side, 0.95);
            draw_line_aa(img, cx - r * 0.38, ty, cx + r * 0.38, ty, sw, top, 1.0);
            draw_line_aa(img, cx, ty, cx, cy + r * 0.44, sw, top, 1.0);
            draw_line_aa(img, cx - r * 0.42, cy - r * 0.03, cx + r * 0.42, cy - r * 0.03, sw * 0.6, top, 0.95);
        }
        2 => { // Gold 18K
            let s = (r / 15.0).max(2.0) as i32;
            let tw = 3 * 6 * s - s;
            let tx = (cx - tw as f32 / 2.0) as i32;
            let ty = (cy - 3.5 * s as f32) as i32;
            draw_text(img, tx + 2, ty + 3, "18K", s, side, 0.95);
            draw_text(img, tx, ty, "18K", s, top, 1.0);
        }
        3 => { // BTC '₿' geometric
            let x = cx - r * 0.16;
            draw_line_aa(img, x, cy - r * 0.46, x, cy + r * 0.46, sw, top, 1.0);
            draw_line_aa(img, cx - r * 0.06, cy - r * 0.56, cx - r * 0.06, cy + r * 0.56, sw * 0.62, top, 0.95);
            draw_line_aa(img, cx + r * 0.14, cy - r * 0.56, cx + r * 0.14, cy + r * 0.56, sw * 0.62, top, 0.95);
            draw_line_aa(img, x, cy - r * 0.42, cx + r * 0.24, cy - r * 0.34, sw * 0.85, top, 1.0);
            draw_line_aa(img, cx + r * 0.24, cy - r * 0.34, cx + r * 0.24, cy - r * 0.08, sw * 0.85, top, 1.0);
            draw_line_aa(img, x, cy - r * 0.02, cx + r * 0.30, cy + r * 0.04, sw * 0.85, top, 1.0);
            draw_line_aa(img, cx + r * 0.30, cy + r * 0.04, cx + r * 0.30, cy + r * 0.34, sw * 0.85, top, 1.0);
            draw_line_aa(img, x, cy + r * 0.40, cx + r * 0.28, cy + r * 0.34, sw * 0.85, top, 1.0);
        }
        4 => { // ETH octahedron facets
            let pts = [
                (cx, cy - r * 0.56),
                (cx - r * 0.36, cy + r * 0.04),
                (cx + r * 0.36, cy + r * 0.04),
                (cx, cy + r * 0.56),
            ];
            draw_line_aa(img, pts[0].0, pts[0].1, pts[1].0, pts[1].1, sw * 0.75, [242, 246, 255], 1.0);
            draw_line_aa(img, pts[0].0, pts[0].1, pts[2].0, pts[2].1, sw * 0.75, [186, 202, 255], 1.0);
            draw_line_aa(img, pts[1].0, pts[1].1, pts[2].0, pts[2].1, sw * 0.55, [210, 224, 255], 0.9);
            draw_line_aa(img, pts[1].0, pts[1].1, pts[3].0, pts[3].1, sw * 0.75, [238, 244, 255], 1.0);
            draw_line_aa(img, pts[2].0, pts[2].1, pts[3].0, pts[3].1, sw * 0.75, [142, 162, 245], 1.0);
            draw_line_aa(img, pts[0].0, pts[0].1, cx, cy + r * 0.20, sw * 0.55, [224, 234, 255], 0.85);
        }
        5 => { // SOL triple neon bars
            let cols = [[0u8, 255, 163], [3, 225, 255], [190, 72, 255]];
            for (i, yo) in [-0.30f32, 0.0, 0.30].iter().enumerate() {
                let y = cy + r * yo;
                let s = if i == 1 { -r * 0.08 } else { r * 0.08 };
                draw_line_aa(img, cx - r * 0.36 + s, y, cx + r * 0.36 - s, y, r * 0.17, cols[i], 1.0);
            }
        }
        6 => { // TON shield triangle
            let ty = cy - r * 0.34;
            let by = cy + r * 0.44;
            let hw = r * 0.44;
            draw_line_aa(img, cx - hw, ty, cx + hw, ty, sw * 0.85, top, 1.0);
            draw_line_aa(img, cx - hw, ty, cx, by, sw * 0.85, top, 1.0);
            draw_line_aa(img, cx + hw, ty, cx, by, sw * 0.85, top, 1.0);
            draw_line_aa(img, cx, ty, cx, by, sw * 0.75, top, 0.95);
        }
        7 => { // BNB diamonds
            let rr = r * 0.24;
            draw_line_aa(img, cx, cy - rr * 2.0, cx + rr * 1.4, cy - rr * 0.6, sw * 0.75, top, 1.0);
            draw_line_aa(img, cx, cy - rr * 2.0, cx - rr * 1.4, cy - rr * 0.6, sw * 0.75, top, 1.0);
            draw_line_aa(img, cx, cy + rr * 2.0, cx + rr * 1.4, cy + rr * 0.6, sw * 0.75, top, 1.0);
            draw_line_aa(img, cx, cy + rr * 2.0, cx - rr * 1.4, cy + rr * 0.6, sw * 0.75, top, 1.0);
            fill_circle_aa(img, cx, cy, r * 0.16, top, 1.0);
        }
        8 => { // TRX triangle
            let p1 = (cx - r * 0.40, cy - r * 0.34);
            let p2 = (cx + r * 0.40, cy - r * 0.10);
            let p3 = (cx + r * 0.12, cy + r * 0.42);
            let pm = (cx + r * 0.04, cy - r * 0.02);
            draw_line_aa(img, p1.0, p1.1, p2.0, p2.1, sw * 0.65, top, 1.0);
            draw_line_aa(img, p2.0, p2.1, p3.0, p3.1, sw * 0.65, top, 1.0);
            draw_line_aa(img, p3.0, p3.1, p1.0, p1.1, sw * 0.65, top, 1.0);
            draw_line_aa(img, p1.0, p1.1, pm.0, pm.1, sw * 0.5, top, 0.9);
            draw_line_aa(img, p2.0, p2.1, pm.0, pm.1, sw * 0.5, top, 0.9);
            draw_line_aa(img, p3.0, p3.1, pm.0, pm.1, sw * 0.5, top, 0.9);
        }
        9 => { // DOGE 'Ð'
            let s = (r / 7.5).max(3.0) as i32;
            draw_text(img, (cx - 2.5 * s as f32) as i32, (cy - 3.5 * s as f32) as i32, "D", s, top, 1.0);
            draw_line_aa(img, cx - r * 0.42, cy, cx + r * 0.14, cy, sw * 0.72, top, 1.0);
        }
        10 => { // XRP opposing chevrons
            draw_line_aa(img, cx - r * 0.36, cy - r * 0.36, cx, cy - r * 0.08, sw * 0.75, top, 1.0);
            draw_line_aa(img, cx + r * 0.36, cy - r * 0.36, cx, cy - r * 0.08, sw * 0.75, top, 1.0);
            draw_line_aa(img, cx - r * 0.36, cy + r * 0.36, cx, cy + r * 0.08, sw * 0.75, top, 1.0);
            draw_line_aa(img, cx + r * 0.36, cy + r * 0.36, cx, cy + r * 0.08, sw * 0.75, top, 1.0);
        }
        _ => { // Monogram
            let label: String = sym.chars().take(2).collect();
            let s = (r / (if label.len() == 1 { 7.5 } else { 12.0 })).max(2.0) as i32;
            let tw = label.len() as i32 * 6 * s - s;
            let tx = (cx - tw as f32 / 2.0) as i32;
            let ty = (cy - 3.5 * s as f32) as i32;
            draw_text(img, tx + 2, ty + 3, &label, s, side, 0.95);
            draw_text(img, tx, ty, &label, s, top, 1.0);
        }
    }
}

/// Renders a studio-grade 3D per-coin PNG card natively in pure Rust (zero font/Pillow dependency).
/// Includes themed dark/light frosted glass card, architectural backdrop motif, volumetric spotlight,
/// split back/front 3D tilted orbital rings with glossy spheres, thick milled-edge 3D sculpted coin
/// medallion with anti-aliased vector emblem, KPI strip, 24h range position gauge, and Catmull-Rom
/// glowing area chart with min/max markers and live beacon.
#[allow(dead_code)]
pub fn render_price_card_png(sym: &str, prices: &[f64], chg: f64) -> Option<Vec<u8>> {
    render_price_card_png_ex(sym, prices, chg, None, None, None, None)
}

pub fn render_price_card_png_ex(
    sym: &str,
    prices: &[f64],
    chg: f64,
    cur_price: Option<f64>,
    high_p: Option<f64>,
    low_p: Option<f64>,
    extra_tag: Option<(&str, &str)>,
) -> Option<Vec<u8>> {
    let w: u32 = 960;
    let h: u32 = 580;
    let s_sym = sym.to_uppercase();
    let th = coin_theme(&s_sym);
    let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::new(w, h);

    // 1. Studio 3D backdrop gradient + depth bokeh orbs
    for y in 0..h {
        let ty = y as f32 / h as f32;
        for x in 0..w {
            let tx = x as f32 / w as f32;
            let mix = (0.55 * ty + 0.45 * tx).clamp(0.0, 1.0);
            let glow1 = (1.0 - (((tx - 0.80).powi(2) + (ty - 0.24).powi(2)).sqrt() * 1.65)).clamp(0.0, 1.0).powi(2);
            let glow2 = (1.0 - (((tx - 0.14).powi(2) + (ty - 0.82).powi(2)).sqrt() * 1.9)).clamp(0.0, 1.0).powi(2);
            let r = th.bg0[0] as f32 * (1.0 - mix) + th.bg1[0] as f32 * mix * 0.72 + th.bg2[0] as f32 * (glow1 * 0.48 + glow2 * 0.22);
            let g = th.bg0[1] as f32 * (1.0 - mix) + th.bg1[1] as f32 * mix * 0.72 + th.bg2[1] as f32 * (glow1 * 0.48 + glow2 * 0.22);
            let b = th.bg0[2] as f32 * (1.0 - mix) + th.bg1[2] as f32 * mix * 0.72 + th.bg2[2] as f32 * (glow1 * 0.48 + glow2 * 0.22);
            img.put_pixel(x, y, Rgba([r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8, 255]));
        }
    }
    fill_circle_aa(&mut img, 48.0, 320.0, 108.0, th.bg2, 0.20);
    fill_circle_aa(&mut img, 915.0, 360.0, 125.0, th.bg1, 0.28);

    // 2. Rounded glass card with outer aura + grounded drop shadow + architectural motif
    let (ccx, ccy, chw, chh, crad) = (w as f32 * 0.5, h as f32 * 0.5, 434.0, 252.0, 30.0);
    for y in 0..h {
        let fy = y as f32;
        for x in 0..w {
            let fx = x as f32;
            let d_sh = sd_rounded_rect(fx, fy - 14.0, ccx, ccy, chw, chh, crad);
            if d_sh > -2.0 && d_sh < 34.0 {
                let sa = (1.0 - (d_sh.max(0.0) / 34.0)).powi(2) * 0.55;
                blend_px(&mut img, x as i32, y as i32, [0, 0, 0], sa);
            }
            let d_au = sd_rounded_rect(fx, fy, ccx, ccy, chw + 2.0, chh + 2.0, crad + 2.0);
            if d_au > 0.0 && d_au < 22.0 {
                let aa = (1.0 - d_au / 22.0).powi(2) * (if th.is_dark { 0.34 } else { 0.16 });
                blend_px(&mut img, x as i32, y as i32, th.spot, aa);
            }
            let d_card = sd_rounded_rect(fx, fy, ccx, ccy, chw, chh, crad);
            if d_card <= 0.5 {
                let rx = (fx - (ccx - chw)) / (2.0 * chw);
                let ry = (fy - (ccy - chh)) / (2.0 * chh);
                let t = (0.56 * ry + 0.44 * rx).clamp(0.0, 1.0);
                let spot_k = (1.0 - (((rx - 0.80) / 0.36).powi(2) + ((ry - 0.30) / 0.44).powi(2)).sqrt()).clamp(0.0, 1.0).powi(2) * (if th.is_dark { 0.28 } else { 0.14 });
                let sheen = if rx * 0.72 + ry < 0.48 { (0.48 - (rx * 0.72 + ry)) * (if th.is_dark { 0.10 } else { 0.26 }) } else { 0.0 };
                let r = th.card0[0] as f32 * (1.0 - t) + th.card1[0] as f32 * t + (th.spot[0] as f32 - th.card0[0] as f32) * spot_k + 255.0 * sheen;
                let g = th.card0[1] as f32 * (1.0 - t) + th.card1[1] as f32 * t + (th.spot[1] as f32 - th.card0[1] as f32) * spot_k + 255.0 * sheen;
                let b = th.card0[2] as f32 * (1.0 - t) + th.card1[2] as f32 * t + (th.spot[2] as f32 - th.card0[2] as f32) * spot_k + 255.0 * sheen;
                let edge_cov = (0.5 - d_card).clamp(0.0, 1.0);
                blend_px(&mut img, x as i32, y as i32, [r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8], edge_cov);
                // motif lines clipped cleanly inside card with smooth radial fade (no rectangular cutoff!)
                let motif_a = match th.motif {
                    0 => {
                        let dist = ((fx - 766.0).powi(2) + (fy - 166.0).powi(2)).sqrt();
                        if (dist % 32.0) < 1.3 && dist < 340.0 {
                            (1.0 - dist / 340.0).max(0.0) * 0.11
                        } else {
                            0.0
                        }
                    }
                    1 | 6 => {
                        let dist = ((fx - 766.0).powi(2) + (fy - 166.0).powi(2)).sqrt();
                        let v = ((fx - 520.0).abs() + (fy - 140.0).abs()) % 46.0;
                        if v < 1.4 && dist < 440.0 {
                            (1.0 - dist / 440.0).max(0.0) * 0.11
                        } else {
                            0.0
                        }
                    }
                    2 => {
                        let dist = ((fx - 766.0).powi(2) + (fy - 166.0).powi(2)).sqrt();
                        let ang = (fy - 166.0).atan2(fx - 766.0);
                        if (((ang + std::f32::consts::PI) / 0.28).floor() as i32) % 2 == 0 && dist < 340.0 {
                            (1.0 - dist / 340.0).powf(1.3) * 0.13
                        } else {
                            0.0
                        }
                    }
                    3 => {
                        if fy > 290.0 && (((fy - 290.0) % 28.0) < 1.2 || (((fx - 480.0) / ((fy - 240.0).max(20.0) * 0.14)).abs() % 1.0) < 0.04) {
                            ((fy - 290.0) / 240.0).clamp(0.0, 1.0) * 0.10
                        } else {
                            0.0
                        }
                    }
                    5 => {
                        let fade = ((fx - 380.0) / 420.0).clamp(0.0, 1.0);
                        if ((fx + fy * 0.85) % 68.0) < 16.0 { fade * 0.09 } else { 0.0 }
                    }
                    7 => {
                        if ((fy - (fx * 0.035).sin() * 14.0) % 44.0).abs() < 1.5 { 0.07 } else { 0.0 }
                    }
                    _ => {
                        let fade = ((fx - 420.0) / 380.0).clamp(0.0, 1.0);
                        if ((fx - fy * 0.5) % 72.0).abs() < 1.5 { fade * 0.09 } else { 0.0 }
                    }
                };
                if motif_a > 0.001 {
                    blend_px(&mut img, x as i32, y as i32, th.spot, motif_a);
                }
                // crisp inner glass rim
                if d_card > -2.6 {
                    blend_px(&mut img, x as i32, y as i32, th.border, (if th.is_dark { 0.72 } else { 0.90 }) * edge_cov);
                }
            }
        }
    }

    let ink = if th.is_dark { [244u8, 248, 255] } else { [14u8, 24, 30] };
    let mut_c = if th.is_dark { [154u8, 174, 198] } else { [96u8, 114, 122] };
    let trend = if chg < 0.0 { [255u8, 76, 102] } else { [38u8, 214, 134] };

    // 3. Header: Coin ticker, big price, change pill, optional spread/bubble badge
    let c_val = cur_price.or_else(|| prices.last().copied()).unwrap_or(0.0);
    let pair_lbl = if matches!(s_sym.as_str(), "USD" | "USDT" | "GOLD18") { format!("{}/TOMAN", s_sym) } else { format!("{}/USD", s_sym) };
    draw_text(&mut img, 84, 72, &pair_lbl, 3, mut_c, 0.95);
    draw_text(&mut img, 84, 102, &s_sym, 7, ink, 1.0);

    let price_str = if c_val > 0.0 {
        if matches!(s_sym.as_str(), "USD" | "USDT" | "GOLD18") {
            fmt_num(c_val)
        } else {
            format!("${}", fmt_num(c_val))
        }
    } else {
        "--".to_string()
    };
    let p_scale = if price_str.len() <= 8 { 5 } else { 4 };
    draw_text(&mut img, 84, 166, &price_str, p_scale, ink, 1.0);

    let chg_str = format!("{}{:.2}%", if chg >= 0.0 { "+" } else { "" }, chg);
    let pill_x0 = 84;
    let pill_y0 = 216;
    let pill_w = (chg_str.len() as i32 * 18 + 30).max(118);
    for y in pill_y0..(pill_y0 + 34) {
        for x in pill_x0..(pill_x0 + pill_w) {
            if sd_rounded_rect(x as f32, y as f32, pill_x0 as f32 + pill_w as f32 * 0.5, pill_y0 as f32 + 17.0, pill_w as f32 * 0.5, 17.0, 17.0) <= 0.0 {
                blend_px(&mut img, x, y, trend, if th.is_dark { 0.24 } else { 0.18 });
            }
        }
    }
    draw_text(&mut img, pill_x0 + 16, pill_y0 + 7, &chg_str, 3, trend, 1.0);
    if let Some((et_lbl, et_val)) = extra_tag {
        let ex_txt = format!("{}: {}", et_lbl, et_val);
        draw_text(&mut img, pill_x0 + pill_w + 18, pill_y0 + 9, &ex_txt, 2, th.line, 0.95);
    } else {
        draw_text(&mut img, pill_x0 + pill_w + 18, pill_y0 + 9, "LIVE 24H", 2, mut_c, 0.90);
    }

    // 4. Hero 3D tilted coin medallion with split back/front 3D orbital rings!
    let (ocx, ocy, cr) = (766.0f32, 166.0f32, 74.0f32);
    let (orb_rx, orb_ry) = (124.0f32, 36.0f32);
    let orb_tilt = if th.tilt >= 0.0 { -0.28f32 } else { 0.28f32 };
    let orbit_pt = |deg: f32| -> (f32, f32) {
        let rad = deg.to_radians();
        let x0 = orb_rx * rad.cos();
        let y0 = orb_ry * rad.sin();
        (ocx + x0 * orb_tilt.cos() - y0 * orb_tilt.sin(), ocy + x0 * orb_tilt.sin() + y0 * orb_tilt.cos())
    };
    // back half orbit
    for deg in (180..360).step_by(4) {
        let p0 = orbit_pt(deg as f32);
        let p1 = orbit_pt((deg + 4) as f32);
        draw_line_aa(&mut img, p0.0, p0.1, p1.0, p1.1, 2.4, th.line, 0.50);
    }
    let bp = orbit_pt(240.0);
    fill_circle_aa(&mut img, bp.0, bp.1, 4.8, th.rim_gold, 0.92);

    // Grounded ambient occlusion shadow + bounce caustic beneath coin
    for y in (ocy as i32 + 52)..(ocy as i32 + 104) {
        for x in (ocx as i32 - 90)..(ocx as i32 + 90) {
            let ex = (x as f32 - ocx) / 76.0;
            let ey = (y as f32 - (ocy + 78.0)) / 14.0;
            let d = (ex * ex + ey * ey).sqrt();
            if d < 1.0 {
                blend_px(&mut img, x, y, [0, 0, 0], (1.0 - d).powi(2) * 0.42);
                blend_px(&mut img, x, y, th.spot, (1.0 - d).powi(2) * 0.22);
            }
        }
    }

    // Thick extruded milled/reeded 3D coin edge
    let dx_dir = if th.tilt >= 0.0 { -0.82f32 } else { 0.82f32 };
    let depth = 16i32;
    let fx_scale = 0.86f32;
    for k in (1..=depth).rev() {
        let t = k as f32 / depth as f32;
        let ridge = 0.86 + 0.14 * (t * std::f32::consts::PI * 6.0).sin();
        let sheen = 0.65 + 0.50 * (1.0 - t);
        let col = [
            ((th.rim_dark[0] as f32 * 0.72 + th.rim_gold[0] as f32 * 0.28) * sheen * ridge).clamp(0.0, 255.0) as u8,
            ((th.rim_dark[1] as f32 * 0.72 + th.rim_gold[1] as f32 * 0.28) * sheen * ridge).clamp(0.0, 255.0) as u8,
            ((th.rim_dark[2] as f32 * 0.72 + th.rim_gold[2] as f32 * 0.28) * sheen * ridge).clamp(0.0, 255.0) as u8,
        ];
        let lx = ocx + dx_dir * k as f32 * 0.92;
        let ly = ocy + k as f32 * 0.55;
        for y in (ly - cr - 2.0) as i32..=(ly + cr + 2.0) as i32 {
            for x in (lx - cr - 2.0) as i32..=(lx + cr + 2.0) as i32 {
                let d = (((x as f32 - lx) / fx_scale).powi(2) + (y as f32 - ly).powi(2)).sqrt();
                let cov = (cr + 0.6 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_px(&mut img, x, y, col, cov);
                }
            }
        }
    }

    // Metallic tilted coin face with directional radial lighting + double beveled rim + specular sweep
    for y in (ocy - cr - 2.0) as i32..=(ocy + cr + 2.0) as i32 {
        for x in (ocx - cr - 2.0) as i32..=(ocx + cr + 2.0) as i32 {
            let ux = (x as f32 - ocx) / (cr * fx_scale);
            let uy = (y as f32 - ocy) / cr;
            let rad = (ux * ux + uy * uy).sqrt();
            let cov = (1.0 + 0.014 - rad) * cr;
            if cov > 0.0 {
                let a = cov.clamp(0.0, 1.0);
                let col = if rad > 0.93 {
                    th.rim_dark
                } else if rad > 0.85 {
                    th.rim_gold
                } else if rad > 0.82 {
                    th.coin_deep
                } else {
                    let light = (1.0 - (((ux + 0.28).powi(2) + (uy + 0.34).powi(2)).sqrt() * 0.72)).clamp(0.0, 1.0);
                    let r = th.coin_deep[0] as f32 * (1.0 - light) * 0.4 + th.coin_face[0] as f32 * 0.58 + th.coin_lite[0] as f32 * light.powf(1.5) * 0.58;
                    let g = th.coin_deep[1] as f32 * (1.0 - light) * 0.4 + th.coin_face[1] as f32 * 0.58 + th.coin_lite[1] as f32 * light.powf(1.5) * 0.58;
                    let b = th.coin_deep[2] as f32 * (1.0 - light) * 0.4 + th.coin_face[2] as f32 * 0.58 + th.coin_lite[2] as f32 * light.powf(1.5) * 0.58;
                    [r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8]
                };
                blend_px(&mut img, x, y, col, a);
                // diagonal glass dome sheen
                let sd = (ux + uy * 0.75 + 0.16).abs();
                if sd < 0.13 && rad < 0.84 {
                    blend_px(&mut img, x, y, [255, 255, 255], (1.0 - sd / 0.13) * 0.18 * a);
                }
            }
        }
    }
    draw_coin_emblem(&mut img, th.emblem, ocx, ocy, cr * 0.88, [252, 250, 244], th.rim_dark, &s_sym);

    // front half orbit + glowing spheres
    for deg in (0..180).step_by(4) {
        let p0 = orbit_pt(deg as f32);
        let p1 = orbit_pt((deg + 4) as f32);
        draw_line_aa(&mut img, p0.0, p0.1, p1.0, p1.1, 2.8, th.line, 0.92);
    }
    for (deg, rad, col) in [(26.0f32, 6.2f32, th.line), (144.0, 4.8, th.rim_gold)] {
        let fp = orbit_pt(deg);
        fill_circle_aa(&mut img, fp.0, fp.1, rad + 3.0, col, 0.32);
        fill_circle_aa(&mut img, fp.0, fp.1, rad, col, 1.0);
        fill_circle_aa(&mut img, fp.0 - rad * 0.25, fp.1 - rad * 0.28, rad * 0.38, [255, 255, 255], 0.85);
    }

    // 5. Chart data & 24h range position gauge
    let pts: Vec<f64> = if prices.len() >= 4 {
        prices.to_vec()
    } else {
        (0..24)
            .map(|i| 100.0 + (i as f64 / 3.2).sin() * 4.5 + if chg >= 0.0 { i as f64 * 0.55 } else { -(i as f64) * 0.55 })
            .collect()
    };
    let min_p = low_p.filter(|v| *v > 0.0).unwrap_or_else(|| pts.iter().cloned().fold(f64::INFINITY, f64::min));
    let max_p = high_p.filter(|v| *v > 0.0).unwrap_or_else(|| pts.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
    let span = (max_p - min_p).max(1e-9);
    let last_p = cur_price.filter(|v| *v > 0.0).unwrap_or_else(|| pts.last().copied().unwrap_or(min_p));
    let pos = ((last_p - min_p) / span).clamp(0.0, 1.0) as f32;

    // 24H range bar
    let (bx0, bx1, by) = (176.0f32, 816.0f32, 286.0f32);
    draw_text(&mut img, 84, 279, "RANGE", 2, mut_c, 0.90);
    draw_line_aa(&mut img, bx0, by, bx1, by, 7.0, if th.is_dark { [70, 82, 102] } else { [196, 206, 214] }, 0.55);
    let fx_end = bx0 + (bx1 - bx0) * pos.max(0.02);
    draw_line_aa(&mut img, bx0, by, fx_end, by, 7.0, th.line, 0.95);
    fill_circle_aa(&mut img, fx_end, by, 10.0, th.line, 0.35);
    fill_circle_aa(&mut img, fx_end, by, 6.2, [255, 255, 255], 1.0);
    fill_circle_aa(&mut img, fx_end, by, 3.6, th.line, 1.0);
    draw_text(&mut img, 830, 279, &format!("{:.0}%", pos * 100.0), 2, th.line, 1.0);

    // High/Low compact labels
    let hi_s = format!("H {}", fmt_num(max_p));
    let lo_s = format!("L {}", fmt_num(min_p));
    draw_text(&mut img, 84, 310, &hi_s, 2, [38, 214, 134], 0.95);
    draw_text(&mut img, 258, 310, &lo_s, 2, [255, 86, 108], 0.95);

    // 6. Smooth Catmull-Rom glowing area chart
    let (gx0, gy0, gx1, gy1) = (84.0f32, 344.0f32, 876.0f32, 492.0f32);
    let gw = gx1 - gx0;
    let gh = gy1 - gy0;
    for step in 0..=4 {
        let yy = gy0 + gh * step as f32 / 4.0;
        let mut dx = gx0;
        while dx < gx1 {
            draw_line_aa(&mut img, dx, yy, (dx + 6.0).min(gx1), yy, 1.0, if th.is_dark { [255, 255, 255] } else { [120, 140, 152] }, 0.14);
            dx += 14.0;
        }
    }

    let c_min = pts.iter().cloned().fold(f64::INFINITY, f64::min);
    let c_max = pts.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let c_span = (c_max - c_min).max(1e-9);
    let sample_at = |t: f32| -> f32 {
        let fidx = t * (pts.len() - 1) as f32;
        let i1 = fidx.floor() as usize;
        let u = fidx - i1 as f32;
        let p0 = pts[i1.saturating_sub(1)];
        let p1 = pts[i1.min(pts.len() - 1)];
        let p2 = pts[(i1 + 1).min(pts.len() - 1)];
        let p3 = pts[(i1 + 2).min(pts.len() - 1)];
        let u2 = u * u;
        let u3 = u2 * u;
        let v = 0.5 * ((2.0 * p1) + (-p0 + p2) * u as f64 + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * u2 as f64 + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * u3 as f64);
        let norm = ((v - c_min) / c_span).clamp(-0.08, 1.08) as f32;
        gy1 - 12.0 - norm * (gh - 24.0)
    };

    let mut prev = (gx0, sample_at(0.0));
    for xi in (gx0 as i32)..=(gx1 as i32) {
        let t = (xi as f32 - gx0) / gw;
        let py = sample_at(t);
        // Area gradient fill under curve
        for yi in (py.max(gy0) as i32)..=(gy1 as i32) {
            let fade = 1.0 - (yi as f32 - py).max(0.0) / (gy1 - py).max(1.0);
            blend_px(&mut img, xi, yi, th.spot, (if th.is_dark { 0.34 } else { 0.24 }) * fade.powf(1.4));
        }
        // Soft neon bloom halo behind line
        draw_line_aa(&mut img, prev.0, prev.1, xi as f32, py, 8.5, th.line, if th.is_dark { 0.22 } else { 0.14 });
        // Crisp main line
        draw_line_aa(&mut img, prev.0, prev.1, xi as f32, py, 3.0, th.line, 1.0);
        if th.is_dark {
            draw_line_aa(&mut img, prev.0, prev.1, xi as f32, py, 1.1, [255, 255, 255], 0.55);
        }
        prev = (xi as f32, py);
    }

    // Live vertical guide + pulsing beacon dot at end
    let (lx, ly) = (gx1, sample_at(1.0));
    let mut yy = ly + 10.0;
    while yy < gy1 {
        draw_line_aa(&mut img, lx, yy, lx, (yy + 4.0).min(gy1), 1.6, th.line, 0.72);
        yy += 9.0;
    }
    fill_circle_aa(&mut img, lx, ly, 16.0, th.line, 0.28);
    fill_circle_aa(&mut img, lx, ly, 8.5, [255, 255, 255], 1.0);
    fill_circle_aa(&mut img, lx, ly, 5.2, th.line, 1.0);

    // 6b. Iranian quick-convert strip (compact millions, right-aligned inside card frame)
    let fmt_compact_t = |v: f64| -> String {
        if v >= 1_000_000_000.0 {
            format!("{:.2}B", v / 1_000_000_000.0)
        } else if v >= 100_000_000.0 {
            format!("{:.1}M", v / 1_000_000.0)
        } else if v >= 1_000_000.0 {
            format!("{:.2}M", v / 1_000_000.0)
        } else if v >= 1_000.0 {
            format!("{:.0}K", v / 1_000.0)
        } else {
            fmt_num(v)
        }
    };
    let quick_txt = if matches!(s_sym.as_str(), "USD" | "USDT") && c_val > 0.0 {
        format!("100 {}={}  500={}", s_sym, fmt_compact_t(c_val * 100.0), fmt_compact_t(c_val * 500.0))
    } else if s_sym == "GOLD18" && c_val > 0.0 {
        format!("MESGHAL={}  10G={}", fmt_compact_t(c_val * 4.3318), fmt_compact_t(c_val * 10.0))
    } else if c_val > 0.0 {
        let q100 = 100.0 / c_val;
        let q_fmt = if q100 >= 10.0 { format!("{:.1}", q100) } else if q100 >= 1.0 { format!("{:.2}", q100) } else { format!("{:.5}", q100) };
        let mood = if pos >= 0.86 && chg >= 0.0 { "NEAR HIGH" } else if chg >= 3.0 { "STRONG UP" } else if chg >= 0.0 { "BULLISH" } else if chg <= -3.0 { "SELLING" } else { "COOLING" };
        format!("$100={} {}  {}", q_fmt, s_sym, mood)
    } else {
        "LIVE TEHRAN MARKET".to_string()
    };
    let qw = (quick_txt.chars().count() as i32) * 12;
    let qx = (gx1 as i32 - qw).max(468);
    draw_text(&mut img, qx, 310, &quick_txt, 2, th.line, 0.92);

    // 7. Footer bar (channel-ready watermark + command tip + Jalali date, flush with gx0..gx1)
    let jdate: String = crate::innovations::now_jalali_str().split_whitespace().next().unwrap_or("").to_string();
    let j_lbl = if jdate.is_empty() { "NOW" } else { &jdate };
    let cmd_lbl = format!("PRICE {}", s_sym);
    draw_text(&mut img, 84, 514, "@GAME_IRAN_AMIR_BOT", 2, ink, 0.88);
    let cmd_x = ((84 + 876) / 2) - ((cmd_lbl.chars().count() as i32) * 6);
    draw_text(&mut img, cmd_x, 514, &cmd_lbl, 2, th.line, 0.95);
    let j_x = gx1 as i32 - ((j_lbl.chars().count() as i32) * 12);
    draw_text(&mut img, j_x, 514, j_lbl, 2, mut_c, 0.90);

    let mut buf = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut buf, image::ImageFormat::Png)
        .ok()?;
    Some(buf.into_inner())
}

pub fn format_full_market_board(snap: &MarketSnapshot) -> String {
    let mut lines = vec!["📋 <b>تابلوی لحظه‌ای بازار ارز، طلا و رمزارز</b>\n".to_string()];
    if snap.usd_free_irt > 0.0 {
        lines.push(format!("💵 <b>دلار آزاد:</b> <code>{}</code> تومان ({:+.2}%)", fmt_num(snap.usd_free_irt), snap.usd_change));
    }
    if snap.usdt_irt > 0.0 {
        lines.push(format!("💲 <b>تتر (USDT):</b> <code>{}</code> تومان", fmt_num(snap.usdt_irt)));
    }
    if snap.gold18_irt > 0.0 {
        lines.push(format!("🥇 <b>طلای ۱۸ عیار:</b> <code>{}</code> تومان ({:+.2}%)", fmt_num(snap.gold18_irt), snap.gold18_change));
    }
    lines.push(String::new());
    for sym in ["BTC", "ETH", "SOL", "TON", "BNB", "TRX", "DOGE", "XRP", "PAXG"] {
        let pu = snap.coins_usd.get(sym).copied().unwrap_or(0.0);
        let pi = snap.coins_irt.get(sym).copied().unwrap_or(pu * snap.usdt_irt);
        if pu > 0.0 || pi > 0.0 {
            let chg = snap.coins_chg.get(sym).copied().unwrap_or(0.0);
            let arrow = if chg < 0.0 { "📉" } else { "📈" };
            lines.push(format!(
                "• <b>{}</b>: <code>${}</code> | <code>{}</code> ت {} {:+.2}%",
                coin_persian_name(sym), fmt_num(pu), fmt_num(pi), arrow, chg
            ));
        }
    }
    lines.push("\n💡 برای بنر اختصاصی هر ارز بنویسید: <code>قیمت دلار</code>، <code>قیمت تتر</code>، <code>قیمت طلا</code> یا <code>قیمت BTC</code>".to_string());
    lines.join("\n")
}

pub async fn send_coin_card(tg: &TgClient, chat_id: i64, sym: &str, reply_to: Option<i64>) {
    let s = sym.to_uppercase();
    let snap = fetch_market_snapshot(&tg.http).await;
    let (candles, c_chg, hi, lo) = if matches!(s.as_str(), "USD" | "USDT" | "GOLD18") {
        (Vec::new(), if s == "USD" { snap.usd_change } else if s == "GOLD18" { snap.gold18_change } else { snap.coins_chg.get("USDT").copied().unwrap_or(0.0) }, 0.0, 0.0)
    } else {
        fetch_24h_candles(&tg.http, &s).await
    };
    let cap = format_coin_card_caption(&s, &snap, c_chg, hi, lo);
    let kb = build_coin_custom_kb(&s);
    let cur_p = match s.as_str() {
        "USD" => Some(snap.usd_free_irt).filter(|v| *v > 0.0),
        "USDT" => Some(snap.usdt_irt).filter(|v| *v > 0.0),
        "GOLD18" => Some(snap.gold18_irt).filter(|v| *v > 0.0),
        other => snap.coins_usd.get(other).copied().filter(|v| *v > 0.0),
    };
    let sb = compute_spread_bubble(&snap);
    let sp_str = format!("{:+.2}%", sb.spread_pct);
    let bu_str = format!("{:+.2}%", sb.bubble_pct);
    let extra = match s.as_str() {
        "USD" if sb.usd_free > 0.0 && sb.usdt > 0.0 => Some(("VS USDT", sp_str.as_str())),
        "USDT" if sb.usd_free > 0.0 && sb.usdt > 0.0 => Some(("VS USD", sp_str.as_str())),
        "GOLD18" if sb.gold18 > 0.0 && sb.intrinsic > 0.0 => Some(("BUBBLE", bu_str.as_str())),
        _ => None,
    };
    if let Some(png) = render_price_card_png_ex(
        &s,
        &candles,
        c_chg,
        cur_p,
        if hi > 0.0 { Some(hi) } else { None },
        if lo > 0.0 { Some(lo) } else { None },
        extra,
    ) {
        if tg.send_photo_bytes(chat_id, png, &format!("{}.png", s), &cap, reply_to, Some(kb.clone())).await.is_ok() {
            return;
        }
    }
    let _ = tg.send_html(chat_id, &cap, reply_to, Some(kb)).await;
}

pub async fn check_and_fire_price_alerts(tg: &TgClient, store: &Store) -> usize {
    let alerts = store.list_active_price_alerts(None);
    if alerts.is_empty() {
        return 0;
    }
    let snap = fetch_market_snapshot(&tg.http).await;
    let mut fired = 0usize;
    for a in alerts {
        let cur = match a.sym.as_str() {
            "USD" => snap.usd_free_irt,
            "USDT" => snap.usdt_irt,
            "GOLD18" => snap.gold18_irt,
            other => {
                if a.unit.eq_ignore_ascii_case("IRT") {
                    snap.coins_irt.get(other).copied().unwrap_or_else(|| snap.coins_usd.get(other).copied().unwrap_or(0.0) * snap.usdt_irt)
                } else {
                    snap.coins_usd.get(other).copied().unwrap_or(0.0)
                }
            }
        };
        if cur <= 0.0 {
            continue;
        }
        let hit = if a.direction == "above" { cur >= a.target_val } else { cur <= a.target_val };
        if hit {
            store.deactivate_price_alert(a.id);
            let dir_lbl = if a.direction == "above" { "≥" } else { "≤" };
            let u_lbl = if a.unit.eq_ignore_ascii_case("IRT") { "تومان" } else { "دلار" };
            let txt = format!(
                "🔔 <b>هشدار قیمت فعال شد!</b>\n\n💎 ارز: <b>{}</b>\n🎯 شرط: {} <code>{}</code> {}\n💰 نرخ فعلی: <code>{}</code> {}",
                html_escape(&a.sym), dir_lbl, fmt_num(a.target_val), u_lbl, fmt_num(cur), u_lbl
            );
            let _ = tg.send_html(a.chat_id, &txt, None, Some(build_coin_custom_kb(&a.sym))).await;
            fired += 1;
        }
    }
    fired
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_per_coin_custom_kb_distinct() {
        assert_eq!(parse_price_trigger("قیمت دلار"), Some("USD"));
        assert_eq!(parse_price_trigger("قیمت تتر"), Some("USDT"));
        assert_eq!(parse_price_trigger("قیمت طلا"), Some("GOLD18"));
        assert_eq!(parse_price_trigger("قیمت btc"), Some("BTC"));
        assert_eq!(parse_price_trigger("قیمت لحظه‌ای اتریوم"), Some("ETH"));
        assert_eq!(parse_price_trigger("چک دلار"), None);
        assert_eq!(parse_price_trigger("چک btc"), None);
        let usd = build_coin_custom_kb("USD");
        let g18 = build_coin_custom_kb("GOLD18");
        let btc = build_coin_custom_kb("BTC");
        let flat = |kb: &Keyboard| kb.iter().flatten().filter_map(|b| b.callback_data.clone()).collect::<Vec<_>>();
        assert!(flat(&usd).contains(&"cpri_spread".to_string()));
        assert!(flat(&g18).contains(&"cpri_g2m".to_string()));
        assert!(flat(&btc).contains(&"cpri_cmp_BTC_ETH".to_string()));
        assert_ne!(flat(&usd), flat(&g18));
    }

    #[test]
    fn test_spread_bubble_math_and_card_png() {
        let mut snap = MarketSnapshot::default();
        snap.usd_free_irt = 82_000.0;
        snap.usdt_irt = 85_000.0;
        snap.gold18_irt = 4_800_000.0;
        snap.coins_usd.insert("PAXG".to_string(), 2_700.0);
        let sb = compute_spread_bubble(&snap);
        assert_eq!(sb.spread_toman, 3_000.0);
        assert!(sb.intrinsic > 0.0);
        assert_eq!(sb.bubble_toman, sb.gold18 - sb.intrinsic);

        let mut seen = std::collections::HashSet::new();
        for (sym, cur, chg) in [
            ("USD", 82_800.0, 1.97),
            ("USDT", 85_000.0, 1.80),
            ("GOLD18", 4_920_000.0, 4.46),
            ("BTC", 96_842.5, 5.95),
            ("ETH", 3_318.2, -4.65),
            ("SOL", 229.45, 12.48),
            ("TON", 6.22, 6.87),
            ("TRX", 0.2374, -1.49),
        ] {
            let pts = [cur * 0.96, cur * 0.975, cur * 0.968, cur * 0.985, cur * 0.992, cur];
            let extra = match sym {
                "USD" => Some(("VS USDT", "+2.65%")),
                "USDT" => Some(("VS USD", "+2.65%")),
                "GOLD18" => Some(("BUBBLE", "+11.4%")),
                _ => None,
            };
            let png = render_price_card_png_ex(sym, &pts, chg, Some(cur), Some(cur * 1.005), Some(cur * 0.955), extra).unwrap();
            assert!(png.starts_with(b"\x89PNG"));
            assert!(png.len() > 8_000, "{} card too small: {}", sym, png.len());
            assert!(seen.insert(png.clone()), "{} card collided with another coin!", sym);
            if let Ok(dir) = std::env::var("DUMP_CARDS_DIR") {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(format!("{}/{}.png", dir, sym), &png);
            }
        }
    }
}
