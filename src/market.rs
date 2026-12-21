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
use image::{ImageBuffer, Rgba, RgbaImage};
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
            is_dark: false,
            card0: [242, 249, 245], card1: [216, 236, 226], border: [204, 168, 86], spot: [28, 176, 112],
            coin_face: [22, 128, 86], coin_lite: [106, 224, 168], coin_deep: [10, 62, 42],
            rim_gold: [236, 196, 98], rim_dark: [142, 102, 30], line: [14, 146, 94],
            tilt: 0.22,
        },
        "USDT" => CoinTheme {
            is_dark: true,
            card0: [8, 28, 30], card1: [5, 18, 20], border: [72, 224, 198], spot: [32, 206, 180],
            coin_face: [22, 148, 134], coin_lite: [102, 238, 220], coin_deep: [8, 68, 64],
            rim_gold: [188, 246, 238], rim_dark: [14, 88, 82], line: [48, 232, 204],
            tilt: -0.20,
        },
        "GOLD18" => CoinTheme {
            is_dark: true,
            card0: [30, 22, 10], card1: [16, 12, 6], border: [246, 204, 96], spot: [246, 192, 64],
            coin_face: [208, 152, 34], coin_lite: [255, 236, 142], coin_deep: [104, 68, 10],
            rim_gold: [255, 224, 118], rim_dark: [122, 82, 14], line: [252, 204, 72],
            tilt: 0.19,
        },
        "PAXG" => CoinTheme {
            is_dark: true,
            card0: [12, 22, 46], card1: [8, 14, 32], border: [228, 198, 130], spot: [96, 142, 224],
            coin_face: [26, 52, 108], coin_lite: [246, 226, 168], coin_deep: [10, 22, 54],
            rim_gold: [236, 206, 136], rim_dark: [116, 92, 46], line: [234, 198, 118],
            tilt: -0.20,
        },
        "BTC" => CoinTheme {
            is_dark: true,
            card0: [28, 19, 12], card1: [16, 11, 8], border: [250, 170, 56], spot: [248, 150, 34],
            coin_face: [228, 132, 22], coin_lite: [255, 214, 106], coin_deep: [112, 54, 6],
            rim_gold: [255, 208, 96], rim_dark: [128, 66, 8], line: [252, 168, 46],
            tilt: 0.24,
        },
        "ETH" => CoinTheme {
            is_dark: true,
            card0: [15, 20, 44], card1: [10, 13, 30], border: [142, 160, 255], spot: [112, 134, 252],
            coin_face: [76, 94, 206], coin_lite: [188, 202, 255], coin_deep: [32, 40, 104],
            rim_gold: [214, 224, 255], rim_dark: [54, 66, 154], line: [134, 156, 255],
            tilt: -0.21,
        },
        "SOL" => CoinTheme {
            is_dark: true,
            card0: [20, 12, 38], card1: [10, 14, 28], border: [56, 232, 198], spot: [156, 78, 250],
            coin_face: [44, 30, 82], coin_lite: [96, 244, 212], coin_deep: [22, 12, 46],
            rim_gold: [68, 238, 204], rim_dark: [146, 62, 224], line: [42, 234, 196],
            tilt: 0.22,
        },
        "TON" => CoinTheme {
            is_dark: false,
            card0: [240, 248, 255], card1: [214, 233, 250], border: [44, 136, 212], spot: [30, 154, 242],
            coin_face: [0, 136, 218], coin_lite: [132, 218, 255], coin_deep: [0, 68, 126],
            rim_gold: [218, 244, 255], rim_dark: [0, 92, 162], line: [0, 124, 208],
            tilt: -0.22,
        },
        "BNB" => CoinTheme {
            is_dark: true,
            card0: [26, 22, 16], card1: [15, 13, 10], border: [246, 196, 46], spot: [244, 190, 28],
            coin_face: [36, 34, 30], coin_lite: [255, 224, 96], coin_deep: [14, 12, 10],
            rim_gold: [246, 194, 32], rim_dark: [142, 102, 10], line: [248, 198, 42],
            tilt: 0.21,
        },
        "TRX" => CoinTheme {
            is_dark: true,
            card0: [32, 12, 16], card1: [18, 8, 11], border: [246, 92, 104], spot: [242, 54, 70],
            coin_face: [196, 26, 40], coin_lite: [255, 136, 144], coin_deep: [92, 10, 18],
            rim_gold: [255, 174, 178], rim_dark: [124, 16, 26], line: [248, 74, 88],
            tilt: -0.22,
        },
        "DOGE" => CoinTheme {
            is_dark: false,
            card0: [252, 247, 232], card1: [236, 222, 188], border: [188, 146, 62], spot: [204, 160, 56],
            coin_face: [194, 156, 62], coin_lite: [250, 228, 148], coin_deep: [108, 82, 24],
            rim_gold: [246, 218, 128], rim_dark: [132, 100, 32], line: [164, 120, 24],
            tilt: 0.21,
        },
        "XRP" => CoinTheme {
            is_dark: true,
            card0: [12, 24, 42], card1: [8, 16, 28], border: [126, 196, 248], spot: [72, 168, 246],
            coin_face: [36, 86, 142], coin_lite: [148, 214, 255], coin_deep: [16, 40, 74],
            rim_gold: [198, 232, 255], rim_dark: [28, 68, 118], line: [86, 182, 252],
            tilt: -0.19,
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
                card0: hsv_to_rgb(hue, 0.44, 0.14),
                card1: hsv_to_rgb(hue, 0.50, 0.08),
                border: hsv_to_rgb(hue, 0.58, 0.94),
                spot: hsv_to_rgb(hue, 0.76, 0.94),
                coin_face: hsv_to_rgb(hue, 0.76, 0.72),
                coin_lite: hsv_to_rgb(hue, 0.32, 0.98),
                coin_deep: hsv_to_rgb(hue, 0.82, 0.34),
                rim_gold: hsv_to_rgb(hue, 0.22, 0.98),
                rim_dark: hsv_to_rgb(hue, 0.78, 0.44),
                line: hsv_to_rgb(hue, 0.68, 0.98),
                tilt: if h & 1 == 0 { 0.20 } else { -0.20 },
            }
        }
    }
}

#[inline]
fn blend_px(img: &mut ImageBuffer<Rgba<u8>, Vec<u8>>, x: i32, y: i32, col: [u8; 3], a: f32) {
    crate::banner_art::blend_px_over(img, x, y, col, a);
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

fn fill_radial_glow(img: &mut ImageBuffer<Rgba<u8>, Vec<u8>>, cx: f32, cy: f32, r: f32, col: [u8; 3], max_a: f32) {
    let x0 = (cx - r).floor().max(0.0) as i32;
    let x1 = (cx + r).ceil().min(img.width() as f32 - 1.0) as i32;
    let y0 = (cy - r).floor().max(0.0) as i32;
    let y1 = (cy + r).ceil().min(img.height() as f32 - 1.0) as i32;
    let inv_r = 1.0 / r.max(1.0);
    for y in y0..=y1 {
        let dy = y as f32 - cy;
        for x in x0..=x1 {
            let dx = x as f32 - cx;
            let d = (dx * dx + dy * dy).sqrt() * inv_r;
            if d < 1.0 {
                let fall = (1.0 - d).powi(2);
                blend_px(img, x, y, col, max_a * fall);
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

fn title_sprite_key(sym: &str) -> &'static str {
    match sym {
        "USD" => "title_USD",
        "USDT" => "title_USDT",
        "GOLD18" => "title_GOLD18",
        "PAXG" => "title_PAXG",
        "BTC" => "title_BTC",
        "ETH" => "title_ETH",
        "SOL" => "title_SOL",
        "TON" => "title_TON",
        "BNB" => "title_BNB",
        "TRX" => "title_TRX",
        "DOGE" => "title_DOGE",
        "XRP" => "title_XRP",
        "ADA" => "title_ADA",
        "LTC" => "title_LTC",
        "AVAX" => "title_AVAX",
        "DOT" => "title_DOT",
        "LINK" => "title_LINK",
        "NOT" => "title_NOT",
        "PEPE" => "title_PEPE",
        "SHIB" => "title_SHIB",
        _ => "title_DEFAULT",
    }
}

fn tag_sprite_key(sym: &str) -> &'static str {
    match sym {
        "USD" => "tag_usd",
        "USDT" => "tag_usdt",
        "GOLD18" => "tag_gold18",
        "PAXG" => "tag_paxg",
        _ => "tag_crypto",
    }
}

fn draw_procedural_coin(img: &mut ImageBuffer<Rgba<u8>, Vec<u8>>, th: &CoinTheme, ocx: f32, ocy: f32, cr: f32, sym: &str) {
    let dx_dir = if th.tilt >= 0.0 { -0.82f32 } else { 0.82f32 };
    let depth = 22i32;
    let fx_scale = 0.88f32;
    for k in (1..=depth).rev() {
        let t = k as f32 / depth as f32;
        let ridge = 0.86 + 0.14 * (t * std::f32::consts::PI * 8.0).sin();
        let sheen = 0.62 + 0.50 * (1.0 - t);
        let col = [
            ((th.rim_dark[0] as f32 * 0.68 + th.rim_gold[0] as f32 * 0.32) * sheen * ridge).clamp(0.0, 255.0) as u8,
            ((th.rim_dark[1] as f32 * 0.68 + th.rim_gold[1] as f32 * 0.32) * sheen * ridge).clamp(0.0, 255.0) as u8,
            ((th.rim_dark[2] as f32 * 0.68 + th.rim_gold[2] as f32 * 0.32) * sheen * ridge).clamp(0.0, 255.0) as u8,
        ];
        let lx = ocx + dx_dir * k as f32 * 0.86;
        let ly = ocy + k as f32 * 0.56;
        for y in (ly - cr - 2.0) as i32..=(ly + cr + 2.0) as i32 {
            for x in (lx - cr - 2.0) as i32..=(lx + cr + 2.0) as i32 {
                let d = (((x as f32 - lx) / fx_scale).powi(2) + (y as f32 - ly).powi(2)).sqrt();
                let cov = (cr + 0.6 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_px(img, x, y, col, cov);
                }
            }
        }
    }
    for y in (ocy - cr - 2.0) as i32..=(ocy + cr + 2.0) as i32 {
        for x in (ocx - cr - 2.0) as i32..=(ocx + cr + 2.0) as i32 {
            let ux = (x as f32 - ocx) / (cr * fx_scale);
            let uy = (y as f32 - ocy) / cr;
            let rad = (ux * ux + uy * uy).sqrt();
            let cov = (1.0 + 0.012 - rad) * cr;
            if cov > 0.0 {
                let a = cov.clamp(0.0, 1.0);
                let col = if rad > 0.94 {
                    th.rim_dark
                } else if rad > 0.86 {
                    let ang = uy.atan2(ux);
                    let bead = 0.86 + 0.14 * (ang * 24.0).cos();
                    [
                        (th.rim_gold[0] as f32 * bead).clamp(0.0, 255.0) as u8,
                        (th.rim_gold[1] as f32 * bead).clamp(0.0, 255.0) as u8,
                        (th.rim_gold[2] as f32 * bead).clamp(0.0, 255.0) as u8,
                    ]
                } else if rad > 0.82 {
                    th.coin_deep
                } else {
                    let light = (1.0 - (((ux + 0.28).powi(2) + (uy + 0.34).powi(2)).sqrt() * 0.72)).clamp(0.0, 1.0);
                    let brush = 0.96 + 0.04 * (uy.atan2(ux) * 18.0).sin();
                    let r = (th.coin_deep[0] as f32 * (1.0 - light) * 0.42 + th.coin_face[0] as f32 * 0.56 + th.coin_lite[0] as f32 * light.powf(1.5) * 0.58) * brush;
                    let g = (th.coin_deep[1] as f32 * (1.0 - light) * 0.42 + th.coin_face[1] as f32 * 0.56 + th.coin_lite[1] as f32 * light.powf(1.5) * 0.58) * brush;
                    let b = (th.coin_deep[2] as f32 * (1.0 - light) * 0.42 + th.coin_face[2] as f32 * 0.56 + th.coin_lite[2] as f32 * light.powf(1.5) * 0.58) * brush;
                    [r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8]
                };
                blend_px(img, x, y, col, a);
                let sd = (ux + uy * 0.75 + 0.16).abs();
                if sd < 0.13 && rad < 0.84 {
                    blend_px(img, x, y, [255, 255, 255], (1.0 - sd / 0.13) * 0.20 * a);
                }
            }
        }
    }
    let label: String = sym.chars().take(3).collect();
    let sz = if label.len() <= 2 { 64.0 } else { 48.0 };
    let tw = crate::banner_art::measure_smooth_text(&label, sz);
    let tx = (ocx - tw * 0.5).round() as i32;
    let ty = crate::banner_art::cap_center_y(ocy, sz);
    let _ = crate::banner_art::draw_smooth_text_shadow(img, &label, tx, ty, sz, [254, 250, 238], 1.0, th.rim_dark, 0.85, 3);
}

fn fmt_compact_fa_unit(v: f64) -> (String, Option<&'static str>) {
    if v >= 1_000_000_000.0 {
        (format!("{:.2}", v / 1_000_000_000.0), Some("word_billion"))
    } else if v >= 100_000_000.0 {
        (format!("{:.1}", v / 1_000_000.0), Some("word_million"))
    } else if v >= 1_000_000.0 {
        (format!("{:.2}", v / 1_000_000.0), Some("word_million"))
    } else {
        (fmt_num(v), None)
    }
}

/// Renders a museum-grade `1536×1024` RGB PNG price banner natively in pure Rust (zero new deps).
/// Composites matte banknote/currency/vault plates behind translucent frosted glass, heavy 3D
/// Achaemenid palace frames, sculpted 24K Faravahar crest, studio PBR 3D coin medallions,
/// and razor-sharp `Vazirmatn-Bold` + pre-shaped Persian RTL labels from `ui_atlas.png`.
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
    render_price_card_png_for_bot(
        sym,
        prices,
        chg,
        cur_price,
        high_p,
        low_p,
        extra_tag,
        crate::config::BOT1_USERNAME,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_price_card_png_for_bot(
    sym: &str,
    prices: &[f64],
    chg: f64,
    cur_price: Option<f64>,
    high_p: Option<f64>,
    low_p: Option<f64>,
    extra_tag: Option<(&str, &str)>,
    bot_user: &str,
) -> Option<Vec<u8>> {
    use crate::banner_art::{
        cap_center_y, coin_sprite, composite_alpha, draw_persian_sprite,
        draw_persian_sprite_centered, draw_persian_sprite_shadow, draw_smooth_text,
        draw_smooth_text_shadow, faravahar, fill_rounded_rect_over, fill_rounded_rect_vgrad_over,
        frame_overlay, measure_smooth_text, sprite_dims, CARD_H, CARD_W, FARAVAHAR_W,
    };

    let s_sym = sym.to_uppercase();
    let th = coin_theme(&s_sym);
    let is_light = !th.is_dark;
    let is_toman = matches!(s_sym.as_str(), "USD" | "USDT" | "GOLD18");

    let ink = if is_light { [18u8, 28, 34] } else { [246u8, 248, 252] };
    let mut_c = if is_light { [64u8, 82, 88] } else { [182u8, 196, 214] };
    let gold_hi = if is_light { [156u8, 114, 34] } else { [244u8, 206, 116] };
    let sh_col = if is_light { [255u8, 255, 255] } else { [4u8, 6, 10] };
    let sh_a = if is_light { 0.45 } else { 0.55 };
    let trend_col = if chg < 0.0 {
        if is_light { [196u8, 36, 58] } else { [255u8, 86, 108] }
    } else if chg > 0.0 {
        if is_light { [14u8, 134, 78] } else { [54u8, 224, 146] }
    } else {
        gold_hi
    };
    let trend_sprite = if chg >= 0.4 {
        "trend_bull"
    } else if chg <= -0.4 {
        "trend_bear"
    } else {
        "trend_flat"
    };

    // 1. Full-bleed 1536×1024 matte banknote / bullion / vault plate
    let mut img = crate::banner_art::bg_plate(&s_sym, th.spot);

    // 2. Main translucent frosted glass card so matte banknote/vault shows unmistakably through!
    let (card_a_top, card_a_bot) = if is_light { (0.40, 0.54) } else { (0.35, 0.50) };
    fill_rounded_rect_vgrad_over(
        &mut img,
        68.0,
        64.0,
        1468.0,
        960.0,
        28.0,
        th.card0,
        card_a_top,
        th.card1,
        card_a_bot,
        Some((th.border, if is_light { 0.72 } else { 0.62 }, 2.2)),
    );
    // Subtle inner antique gold bezel hairline
    fill_rounded_rect_over(
        &mut img,
        78.0,
        74.0,
        1458.0,
        950.0,
        22.0,
        [0, 0, 0],
        0.0,
        Some((if is_light { [180, 140, 62] } else { [232, 194, 104] }, if is_light { 0.46 } else { 0.34 }, 1.2)),
    );

    // Subtle atmospheric spotlight glow behind hero coin (left quadrant)
    let (ocx, ocy) = (272.0f32, 326.0f32);
    fill_radial_glow(&mut img, ocx, ocy, 215.0, th.spot, if is_light { 0.22 } else { 0.28 });
    fill_radial_glow(&mut img, 1240.0, 290.0, 280.0, th.spot, if is_light { 0.08 } else { 0.14 });

    // 3. Heavy 3D Achaemenid architectural frame overlay (columns, bull capitals, merlons, lotus frieze, rosettes)
    composite_alpha(&mut img, frame_overlay(is_light), 0, 0, 1.0);

    // 4. Sculpted 24K metallic Faravahar crest crowning top bezel (x: 594..942, y: 4..167)
    let crest_x = (CARD_W as i32 - FARAVAHAR_W as i32) / 2;
    composite_alpha(&mut img, faravahar(), crest_x, 4, 1.0);

    // 5. Top header pills — kept well clear of Faravahar (x: 594..942) and corner rosettes!
    let jnow = crate::innovations::now_jalali_str();
    let jdate = jnow.split_whitespace().next().unwrap_or("");
    let jtime = jnow.split_whitespace().last().unwrap_or("");
    let pair_lbl = if is_toman {
        format!("{}/TOMAN", s_sym)
    } else {
        format!("{}/USD", s_sym)
    };
    let top_left_txt = if !jdate.is_empty() && !jtime.is_empty() && jdate != jtime {
        format!("{}  •  {}", jtime, pair_lbl)
    } else {
        pair_lbl.clone()
    };
    let tl_sz = 20.0;
    let tl_w = measure_smooth_text(&top_left_txt, tl_sz);
    let tl_pill_x1 = (98.0 + tl_w + 42.0).min(526.0);
    let pill_bg = if is_light { [248, 251, 250] } else { [12, 16, 24] };
    let pill_fa = if is_light { 0.72 } else { 0.66 };
    fill_rounded_rect_over(
        &mut img,
        98.0,
        88.0,
        tl_pill_x1,
        132.0,
        22.0,
        pill_bg,
        pill_fa,
        Some((th.border, if is_light { 0.60 } else { 0.48 }, 1.2)),
    );
    draw_smooth_text(&mut img, &top_left_txt, 118, cap_center_y(110.0, tl_sz), tl_sz, ink, 0.94);

    // Top-right LIVE badge pill ("زنده • ۲۴ ساعته" + emerald live dot)
    let tr_x0 = 1138.0;
    let tr_x1 = 1434.0;
    fill_rounded_rect_over(
        &mut img,
        tr_x0,
        88.0,
        tr_x1,
        132.0,
        22.0,
        pill_bg,
        pill_fa,
        Some((if is_light { [24, 152, 92] } else { [60, 224, 150] }, 0.60, 1.3)),
    );
    let live_dot_col = if is_light { [18u8, 154, 92] } else { [56u8, 232, 154] };
    fill_circle_aa(&mut img, tr_x1 - 28.0, 110.0, 11.0, live_dot_col, 0.28);
    fill_circle_aa(&mut img, tr_x1 - 28.0, 110.0, 6.2, live_dot_col, 1.0);
    let _ = draw_persian_sprite_centered(
        &mut img,
        "live_badge",
        ((tr_x0 + tr_x1 - 36.0) * 0.5).round() as i32,
        110,
        0.92,
        ink,
        0.96,
    );

    // 6. Left quadrant: Hero 3D studio coin medallion + split tilted orbital rings
    let (orb_rx, orb_ry) = (176.0f32, 48.0f32);
    let orb_tilt = if th.tilt >= 0.0 { -0.26f32 } else { 0.26f32 };
    let orbit_pt = |deg: f32| -> (f32, f32) {
        let rad = deg.to_radians();
        let x0 = orb_rx * rad.cos();
        let y0 = orb_ry * rad.sin();
        (ocx + x0 * orb_tilt.cos() - y0 * orb_tilt.sin(), ocy + x0 * orb_tilt.sin() + y0 * orb_tilt.cos())
    };
    for deg in (180..360).step_by(3) {
        let p0 = orbit_pt(deg as f32);
        let p1 = orbit_pt((deg + 3) as f32);
        draw_line_aa(&mut img, p0.0, p0.1, p1.0, p1.1, 2.8, th.line, if is_light { 0.45 } else { 0.52 });
    }
    let bp = orbit_pt(242.0);
    fill_circle_aa(&mut img, bp.0, bp.1, 6.5, th.rim_gold, 0.90);

    // Grounded contact shadow beneath medallion
    for y in (ocy as i32 + 104)..(ocy as i32 + 158) {
        for x in (ocx as i32 - 120)..=(ocx as i32 + 120) {
            let ex = (x as f32 - ocx) / 108.0;
            let ey = (y as f32 - (ocy + 130.0)) / 18.0;
            let d = (ex * ex + ey * ey).sqrt();
            if d < 1.0 {
                blend_px(&mut img, x, y, [0, 0, 0], (1.0 - d).powi(2) * (if is_light { 0.30 } else { 0.46 }));
                blend_px(&mut img, x, y, th.spot, (1.0 - d).powi(2) * 0.16);
            }
        }
    }

    if let Some(sp) = coin_sprite(&s_sym) {
        let ox = (ocx - sp.width() as f32 * 0.5).round() as i32;
        let oy = (ocy - sp.height() as f32 * 0.5).round() as i32;
        composite_alpha(&mut img, sp, ox, oy, 1.0);
    } else {
        draw_procedural_coin(&mut img, &th, ocx, ocy, 108.0, &s_sym);
    }

    // Front orbital arc + glossy spheres
    for deg in (0..180).step_by(3) {
        let p0 = orbit_pt(deg as f32);
        let p1 = orbit_pt((deg + 3) as f32);
        draw_line_aa(&mut img, p0.0, p0.1, p1.0, p1.1, 3.2, th.line, 0.90);
    }
    for (deg, rad, col) in [(24.0f32, 8.2f32, th.line), (146.0, 6.2, th.rim_gold)] {
        let fp = orbit_pt(deg);
        fill_circle_aa(&mut img, fp.0, fp.1, rad + 4.5, col, 0.32);
        fill_circle_aa(&mut img, fp.0, fp.1, rad, col, 1.0);
        fill_circle_aa(&mut img, fp.0 - rad * 0.25, fp.1 - rad * 0.28, rad * 0.38, [255, 255, 255], 0.88);
    }

    // Pair badge pill cleanly centered beneath coin
    let pb_sz = 19.0;
    let pb_tw = measure_smooth_text(&pair_lbl, pb_sz);
    let pb_hw = (pb_tw * 0.5 + 22.0).max(76.0);
    fill_rounded_rect_over(
        &mut img,
        ocx - pb_hw,
        452.0,
        ocx + pb_hw,
        488.0,
        18.0,
        pill_bg,
        if is_light { 0.72 } else { 0.68 },
        Some((th.border, 0.55, 1.2)),
    );
    draw_smooth_text(
        &mut img,
        &pair_lbl,
        (ocx - pb_tw * 0.5).round() as i32,
        cap_center_y(470.0, pb_sz),
        pb_sz,
        gold_hi,
        0.96,
    );

    // 7. Right quadrant: RTL Persian title, ticker chip, Persian tag, HUGE price, change & trend badges
    let rx = 1430;
    let title_key = title_sprite_key(&s_sym);
    let (raw_tw, raw_th) = sprite_dims(title_key, 1.0).unwrap_or((220.0, 56.0));
    let title_sc = (1.18f32).min(520.0 / raw_tw.max(1.0)).min(70.0 / raw_th.max(1.0));
    let title_h = raw_th * title_sc;
    let title_y = (206.0 - title_h * 0.5).round() as i32;
    let title_lx = draw_persian_sprite_shadow(&mut img, title_key, rx, title_y, title_sc, ink, 1.0, sh_col, sh_a, 3)
        .unwrap_or(rx - 200);

    // Ticker chip neatly left of Persian title
    let tk_sz = 26.0;
    let tk_w = measure_smooth_text(&s_sym, tk_sz);
    let tk_x1 = (title_lx - 20) as f32;
    let tk_x0 = (tk_x1 - (tk_w + 38.0)).max(496.0);
    fill_rounded_rect_over(
        &mut img,
        tk_x0,
        186.0,
        tk_x1,
        228.0,
        12.0,
        th.line,
        if is_light { 0.16 } else { 0.22 },
        Some((th.border, 0.72, 1.4)),
    );
    let tk_cx = (tk_x0 + tk_x1 - tk_w) * 0.5;
    draw_smooth_text(&mut img, &s_sym, tk_cx.round() as i32, cap_center_y(207.0, tk_sz), tk_sz, th.line, 1.0);

    // Persian tag sprite + subtle gold divider line
    let tag_lx = draw_persian_sprite(&mut img, tag_sprite_key(&s_sym), rx, 248, 0.94, gold_hi, 0.96).unwrap_or(rx - 180);
    let div_x0 = (tag_lx - 180).max(520) as f32;
    if tag_lx - 18 > div_x0 as i32 {
        draw_line_aa(&mut img, div_x0, 263.0, (tag_lx - 18) as f32, 263.0, 1.6, th.border, if is_light { 0.50 } else { 0.42 });
    }

    // HUGE smooth LTR price + unit pill
    let c_val = cur_price.or_else(|| prices.last().copied()).unwrap_or(0.0);
    let price_str = if c_val > 0.0 {
        if is_toman {
            fmt_num(c_val)
        } else {
            format!("${}", fmt_num(c_val))
        }
    } else {
        "--".to_string()
    };
    let price_right = if is_toman {
        let ux = draw_persian_sprite_shadow(&mut img, "unit_toman", rx, 344, 1.02, gold_hi, 0.98, sh_col, sh_a * 0.8, 2)
            .unwrap_or(rx - 90);
        ux - 22
    } else {
        let unit_lbl = "USD";
        let usz = 26.0;
        let uw = measure_smooth_text(unit_lbl, usz);
        let ux0 = rx as f32 - uw - 30.0;
        fill_rounded_rect_over(
            &mut img,
            ux0,
            344.0,
            rx as f32,
            386.0,
            12.0,
            pill_bg,
            0.66,
            Some((th.border, 0.58, 1.2)),
        );
        draw_smooth_text(&mut img, unit_lbl, (ux0 + 15.0).round() as i32, cap_center_y(365.0, usz), usz, gold_hi, 0.96);
        ux0.round() as i32 - 20
    };
    let max_pw = (price_right - 486).max(260) as f32;
    let base_psz = if price_str.len() <= 8 { 92.0 } else if price_str.len() <= 11 { 82.0 } else { 72.0 };
    let est_pw = measure_smooth_text(&price_str, base_psz);
    let psz = if est_pw > max_pw { base_psz * (max_pw / est_pw) } else { base_psz };
    let pw = measure_smooth_text(&price_str, psz);
    let px = (price_right as f32 - pw).round() as i32;
    if is_light {
        // Subtle feathered radial glow behind dark numerals on intricate light banknote art
        fill_radial_glow(&mut img, px as f32 + pw * 0.5, 348.0, (pw * 0.58).max(160.0), [252, 254, 252], 0.34);
    }
    let _ = draw_smooth_text_shadow(&mut img, &price_str, px, cap_center_y(348.0, psz), psz, ink, 1.0, sh_col, if is_light { 0.55 } else { 0.72 }, 4);

    // Line 4: Right-aligned Change pill + Trend badge pill + optional Spread/Bubble badge
    let chg_arrow = if chg < 0.0 { "▼ " } else if chg > 0.0 { "▲ " } else { "• " };
    let chg_str = format!("{}{}{:.2}%", chg_arrow, if chg >= 0.0 { "+" } else { "" }, chg);
    let chg_sz = 26.0;
    let chg_w = measure_smooth_text(&chg_str, chg_sz);
    let chg_x1 = rx as f32;
    let chg_x0 = chg_x1 - (chg_w + 40.0).max(150.0);
    fill_rounded_rect_over(
        &mut img,
        chg_x0,
        412.0,
        chg_x1,
        460.0,
        24.0,
        trend_col,
        if is_light { 0.17 } else { 0.22 },
        Some((trend_col, 0.72, 1.5)),
    );
    draw_smooth_text(
        &mut img,
        &chg_str,
        ((chg_x0 + chg_x1 - chg_w) * 0.5).round() as i32,
        cap_center_y(436.0, chg_sz),
        chg_sz,
        trend_col,
        1.0,
    );

    let (tr_sw, _) = sprite_dims(trend_sprite, 0.94).unwrap_or((110.0, 26.0));
    let tr_x1 = chg_x0 - 16.0;
    let tr_x0 = tr_x1 - (tr_sw + 42.0);
    fill_rounded_rect_over(
        &mut img,
        tr_x0,
        412.0,
        tr_x1,
        460.0,
        24.0,
        pill_bg,
        if is_light { 0.68 } else { 0.64 },
        Some((th.border, 0.52, 1.2)),
    );
    let _ = draw_persian_sprite_centered(
        &mut img,
        trend_sprite,
        ((tr_x0 + tr_x1) * 0.5).round() as i32,
        436,
        0.94,
        ink,
        0.96,
    );

    if let Some((et_lbl, et_val)) = extra_tag {
        let lbl_key = match et_lbl.to_uppercase().as_str() {
            "VS USDT" => Some("kpi_spread_usdt"),
            "VS USD" => Some("kpi_spread_usd"),
            "BUBBLE" => Some("kpi_bubble"),
            _ => None,
        };
        let ex_sz = 21.0;
        let vw = measure_smooth_text(et_val, ex_sz);
        let lw = lbl_key.and_then(|k| sprite_dims(k, 0.80)).map(|(w, _)| w).unwrap_or_else(|| measure_smooth_text(et_lbl, 19.0));
        let ex_x1 = tr_x0 - 16.0;
        let ex_x0 = (ex_x1 - (lw + vw + 58.0)).max(478.0);
        if ex_x1 - ex_x0 > lw + vw + 26.0 {
            fill_rounded_rect_over(
                &mut img,
                ex_x0,
                412.0,
                ex_x1,
                460.0,
                24.0,
                pill_bg,
                if is_light { 0.68 } else { 0.64 },
                Some((th.line, 0.56, 1.2)),
            );
            let mut erx = ex_x1.round() as i32 - 22;
            if let Some(k) = lbl_key {
                erx = draw_persian_sprite(&mut img, k, erx, 425, 0.80, mut_c, 0.96).unwrap_or(erx) - 12;
            } else {
                let lw0 = measure_smooth_text(et_lbl, 19.0);
                draw_smooth_text(&mut img, et_lbl, erx - lw0.round() as i32, cap_center_y(436.0, 19.0), 19.0, mut_c, 0.96);
                erx -= lw0.round() as i32 + 12;
            }
            draw_smooth_text(&mut img, et_val, erx - vw.round() as i32, cap_center_y(436.0, ex_sz), ex_sz, th.line, 1.0);
        }
    }

    // 8. Chart & KPI data prep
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

    // 9. Three crisp frosted KPI tiles (RTL order: Right = 0, Center = 1, Left = 2)
    let kpi_bg = if is_light { [248, 252, 250] } else { [11, 15, 22] };
    let kpi_a = if is_light { 0.68 } else { 0.58 };
    let tile_rects = [(1004.0f32, 1434.0f32), (550.0, 980.0), (96.0, 526.0)];
    let hi_txt = if is_toman { fmt_num(max_p) } else { format!("${}", fmt_num(max_p)) };
    let lo_txt = if is_toman { fmt_num(min_p) } else { format!("${}", fmt_num(min_p)) };
    let hi_col = if is_light { [14u8, 134, 78] } else { [62u8, 228, 152] };
    let lo_col = if is_light { [196u8, 36, 58] } else { [255u8, 96, 118] };

    let draw_kpi_tile = |canvas: &mut RgbaImage, idx: usize, lbl_key: &str, val_txt: &str, val_col: [u8; 3], val_sprite: Option<&str>| {
        let (x0, x1) = tile_rects[idx];
        fill_rounded_rect_over(
            canvas,
            x0,
            504.0,
            x1,
            606.0,
            20.0,
            kpi_bg,
            kpi_a,
            Some((th.border, if is_light { 0.56 } else { 0.44 }, 1.4)),
        );
        // Thin top metallic sheen bar
        draw_line_aa(canvas, x0 + 26.0, 506.5, x1 - 26.0, 506.5, 1.5, gold_hi, if is_light { 0.42 } else { 0.36 });
        let _ = draw_persian_sprite(canvas, lbl_key, x1 as i32 - 26, 522, 0.88, mut_c, 0.96);
        if let Some(sk) = val_sprite {
            let _ = draw_persian_sprite(canvas, sk, x1 as i32 - 26, 558, 1.05, val_col, 1.0);
            let pct_s = format!("{:.0}%", pos * 100.0);
            draw_smooth_text(canvas, &pct_s, x0 as i32 + 26, cap_center_y(572.0, 26.0), 26.0, mut_c, 0.94);
        } else {
            let max_vw = x1 - x0 - 52.0;
            let base_vs = 34.0;
            let est = measure_smooth_text(val_txt, base_vs);
            let vs = if est > max_vw { base_vs * (max_vw / est) } else { base_vs };
            let vw = measure_smooth_text(val_txt, vs);
            draw_smooth_text(canvas, val_txt, (x1 - 26.0 - vw).round() as i32, cap_center_y(574.0, vs), vs, val_col, 1.0);
        }
    };

    match s_sym.as_str() {
        "USD" => {
            if let Some((_, val)) = extra_tag {
                let sp_col = if val.starts_with('-') { lo_col } else { hi_col };
                draw_kpi_tile(&mut img, 0, "kpi_spread_usdt", val, sp_col, None);
            } else {
                draw_kpi_tile(&mut img, 0, "kpi_trend", "", trend_col, Some(trend_sprite));
            }
            draw_kpi_tile(&mut img, 1, "kpi_high", &hi_txt, hi_col, None);
            draw_kpi_tile(&mut img, 2, "kpi_low", &lo_txt, lo_col, None);
        }
        "USDT" => {
            if let Some((_, val)) = extra_tag {
                let sp_col = if val.starts_with('-') { lo_col } else { hi_col };
                draw_kpi_tile(&mut img, 0, "kpi_spread_usd", val, sp_col, None);
            } else {
                draw_kpi_tile(&mut img, 0, "kpi_trend", "", trend_col, Some(trend_sprite));
            }
            draw_kpi_tile(&mut img, 1, "kpi_high", &hi_txt, hi_col, None);
            draw_kpi_tile(&mut img, 2, "kpi_low", &lo_txt, lo_col, None);
        }
        "GOLD18" => {
            if let Some((_, val)) = extra_tag {
                let bu_col = if val.starts_with('-') { hi_col } else { gold_hi };
                draw_kpi_tile(&mut img, 0, "kpi_bubble", val, bu_col, None);
            } else {
                draw_kpi_tile(&mut img, 0, "kpi_trend", "", trend_col, Some(trend_sprite));
            }
            let mesghal = if c_val > 0.0 { fmt_num(c_val * 4.3318) } else { "--".to_string() };
            draw_kpi_tile(&mut img, 1, "kpi_mesghal", &mesghal, gold_hi, None);
            draw_kpi_tile(&mut img, 2, "kpi_trend", "", trend_col, Some(trend_sprite));
        }
        _ => {
            draw_kpi_tile(&mut img, 0, "kpi_high", &hi_txt, hi_col, None);
            draw_kpi_tile(&mut img, 1, "kpi_low", &lo_txt, lo_col, None);
            draw_kpi_tile(&mut img, 2, "kpi_trend", "", trend_col, Some(trend_sprite));
        }
    }

    // 10. Frosted 24H range bar + glowing Catmull-Rom area chart panel
    fill_rounded_rect_over(
        &mut img,
        96.0,
        624.0,
        1434.0,
        850.0,
        22.0,
        kpi_bg,
        if is_light { 0.68 } else { 0.60 },
        Some((th.border, if is_light { 0.56 } else { 0.44 }, 1.4)),
    );

    // 24H Range gauge row (y: 654)
    let r_lx = draw_persian_sprite(&mut img, "range_24h", 1408, 640, 0.90, mut_c, 0.96).unwrap_or(1284);
    let bx0 = 204.0f32;
    let bx1 = (r_lx - 26) as f32;
    let by = 654.0f32;
    let track_col = if is_light { [186u8, 200, 208] } else { [66u8, 78, 98] };
    draw_line_aa(&mut img, bx0, by, bx1, by, 8.0, track_col, 0.62);
    let fx_end = bx0 + (bx1 - bx0) * pos.max(0.02);
    draw_line_aa(&mut img, bx0, by, fx_end, by, 8.0, th.line, 0.96);
    fill_circle_aa(&mut img, fx_end, by, 13.0, th.line, 0.34);
    fill_circle_aa(&mut img, fx_end, by, 7.6, [255, 255, 255], 1.0);
    fill_circle_aa(&mut img, fx_end, by, 4.4, th.line, 1.0);
    let pct_lbl = format!("{:.0}%", pos * 100.0);
    draw_smooth_text(&mut img, &pct_lbl, 126, cap_center_y(654.0, 23.0), 23.0, th.line, 1.0);

    // Chart grid + Catmull-Rom curve
    let (gx0, gy0, gx1, gy1) = (128.0f32, 684.0f32, 1400.0f32, 834.0f32);
    let gw = gx1 - gx0;
    let gh = gy1 - gy0;
    let grid_col = if is_light { [92u8, 118, 126] } else { [255u8, 255, 255] };
    for step in 0..=4 {
        let yy = gy0 + gh * step as f32 / 4.0;
        let mut dx = gx0;
        while dx < gx1 {
            draw_line_aa(&mut img, dx, yy, (dx + 8.0).min(gx1), yy, 1.1, grid_col, if is_light { 0.16 } else { 0.11 });
            dx += 18.0;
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
        let norm = ((v - c_min) / c_span).clamp(-0.06, 1.06) as f32;
        gy1 - 14.0 - norm * (gh - 28.0)
    };

    let mut prev = (gx0, sample_at(0.0));
    let step_x = 2i32;
    let mut xi = gx0 as i32;
    while xi <= gx1 as i32 {
        let t = ((xi as f32 - gx0) / gw).clamp(0.0, 1.0);
        let py = sample_at(t);
        for fill_x in xi..(xi + step_x).min(gx1 as i32 + 1) {
            for yi in (py.max(gy0) as i32)..=(gy1 as i32) {
                let fade = 1.0 - (yi as f32 - py).max(0.0) / (gy1 - py).max(1.0);
                blend_px(&mut img, fill_x, yi, th.spot, (if is_light { 0.22 } else { 0.30 }) * fade.powf(1.45));
            }
        }
        draw_line_aa(&mut img, prev.0, prev.1, xi as f32, py, 9.5, th.line, if is_light { 0.14 } else { 0.22 });
        draw_line_aa(&mut img, prev.0, prev.1, xi as f32, py, 3.6, th.line, 1.0);
        if th.is_dark {
            draw_line_aa(&mut img, prev.0, prev.1, xi as f32, py, 1.2, [255, 255, 255], 0.58);
        }
        prev = (xi as f32, py);
        xi += step_x;
    }

    // Min & Max point markers on the curve
    let (mut min_i, mut max_i) = (0usize, 0usize);
    for (i, v) in pts.iter().enumerate() {
        if *v < pts[min_i] { min_i = i; }
        if *v > pts[max_i] { max_i = i; }
    }
    let pt_xy = |idx: usize| -> (f32, f32) {
        let t = idx as f32 / (pts.len() - 1).max(1) as f32;
        (gx0 + gw * t, sample_at(t))
    };
    let (mx, my) = pt_xy(max_i);
    fill_circle_aa(&mut img, mx, my, 5.5, hi_col, 1.0);
    fill_circle_aa(&mut img, mx, my, 2.5, [255, 255, 255], 0.95);
    let (lx_min, ly_min) = pt_xy(min_i);
    fill_circle_aa(&mut img, lx_min, ly_min, 5.5, lo_col, 1.0);
    fill_circle_aa(&mut img, lx_min, ly_min, 2.5, [255, 255, 255], 0.95);

    // Live vertical guide + pulsing beacon dot at right endpoint
    let (ex, ey) = (gx1, sample_at(1.0));
    let mut yy = ey + 12.0;
    while yy < gy1 {
        draw_line_aa(&mut img, ex, yy, ex, (yy + 5.0).min(gy1), 1.8, th.line, 0.72);
        yy += 11.0;
    }
    fill_circle_aa(&mut img, ex, ey, 19.0, th.line, 0.26);
    fill_circle_aa(&mut img, ex, ey, 10.0, [255, 255, 255], 1.0);
    fill_circle_aa(&mut img, ex, ey, 6.0, th.line, 1.0);

    // 11. Dedicated Persian quick-convert frosted strip (y: 862..904)
    fill_rounded_rect_over(
        &mut img,
        96.0,
        862.0,
        1434.0,
        904.0,
        14.0,
        kpi_bg,
        if is_light { 0.66 } else { 0.56 },
        Some((th.border, if is_light { 0.44 } else { 0.34 }, 1.1)),
    );
    let mut crx = draw_persian_sprite(&mut img, "quick_label", 1408, 872, 0.84, gold_hi, 0.98).unwrap_or(1300) - 22;
    let qsz = 21.0;
    let qy = cap_center_y(883.0, qsz);
    let draw_q_num = |canvas: &mut RgbaImage, rx_p: &mut i32, txt: &str, col: [u8; 3]| {
        let tw = measure_smooth_text(txt, qsz).round() as i32;
        draw_smooth_text(canvas, txt, *rx_p - tw, qy, qsz, col, 0.98);
        *rx_p -= tw + 10;
    };
    let draw_q_spr = |canvas: &mut RgbaImage, rx_p: &mut i32, key: &str, col: [u8; 3]| {
        if let Some(lx) = draw_persian_sprite(canvas, key, *rx_p, 873, 0.82, col, 0.96) {
            *rx_p = lx - 10;
        }
    };

    if matches!(s_sym.as_str(), "USD" | "USDT") && c_val > 0.0 {
        for (i, qty) in [100.0f64, 500.0].iter().enumerate() {
            if i > 0 {
                draw_q_num(&mut img, &mut crx, "•", mut_c);
            }
            draw_q_num(&mut img, &mut crx, &format!("{:.0}", qty), ink);
            if s_sym == "USD" {
                draw_q_spr(&mut img, &mut crx, "word_dollar", mut_c);
            } else {
                draw_q_num(&mut img, &mut crx, "USDT", mut_c);
            }
            draw_q_num(&mut img, &mut crx, "=", gold_hi);
            let (cn, u_opt) = fmt_compact_fa_unit(c_val * qty);
            draw_q_num(&mut img, &mut crx, &cn, th.line);
            if let Some(uk) = u_opt {
                draw_q_spr(&mut img, &mut crx, uk, mut_c);
            } else {
                draw_q_spr(&mut img, &mut crx, "unit_toman", mut_c);
            }
        }
    } else if s_sym == "GOLD18" && c_val > 0.0 {
        let items = [(1.0f64, "word_mesghal", 4.3318), (10.0f64, "word_gram", 1.0)];
        for (i, (qty, wk, mult)) in items.iter().enumerate() {
            if i > 0 {
                draw_q_num(&mut img, &mut crx, "•", mut_c);
            }
            draw_q_num(&mut img, &mut crx, &format!("{:.0}", qty), ink);
            draw_q_spr(&mut img, &mut crx, wk, mut_c);
            draw_q_num(&mut img, &mut crx, "=", gold_hi);
            let (cn, u_opt) = fmt_compact_fa_unit(c_val * qty * mult);
            draw_q_num(&mut img, &mut crx, &cn, th.line);
            if let Some(uk) = u_opt {
                draw_q_spr(&mut img, &mut crx, uk, mut_c);
            }
        }
    } else if c_val > 0.0 {
        let fmt_q = |u: f64| -> String {
            let q = u / c_val;
            if q >= 100.0 {
                format!("{:.0}", q)
            } else if q >= 10.0 {
                format!("{:.1}", q)
            } else if q >= 1.0 {
                format!("{:.2}", q)
            } else if q >= 0.01 {
                format!("{:.4}", q)
            } else {
                format!("{:.5}", q)
            }
        };
        let eq1 = format!("$100 = {} {}", fmt_q(100.0), s_sym);
        let eq2 = format!("$1,000 = {} {}", fmt_q(1000.0), s_sym);
        draw_q_num(&mut img, &mut crx, &eq1, th.line);
        draw_q_num(&mut img, &mut crx, "•", mut_c);
        draw_q_num(&mut img, &mut crx, &eq2, ink);
    }

    // 12. Clean footer inside safe margin (y: 914..948): Jalali left | @bot_user center | cmd_prefix + SYM right
    let raw_bu = bot_user.trim().trim_start_matches('@');
    let bot_handle = if raw_bu.is_empty() {
        format!("@{}", crate::config::BOT1_USERNAME)
    } else {
        format!("@{}", raw_bu)
    };
    let fsz = 20.0;
    let fy = cap_center_y(930.0, fsz);
    let j_lbl = if jdate.is_empty() { "TEHRAN" } else { jdate };
    draw_smooth_text(&mut img, j_lbl, 112, fy, fsz, mut_c, 0.94);

    let bw = measure_smooth_text(&bot_handle, fsz);
    draw_smooth_text(&mut img, &bot_handle, (CARD_W as f32 * 0.5 - bw * 0.5).round() as i32, fy, fsz, ink, 0.94);

    let cmd_lx = draw_persian_sprite(&mut img, "cmd_prefix", 1422, 914, 0.84, mut_c, 0.96).unwrap_or(1260);
    let sym_w = measure_smooth_text(&s_sym, fsz).round() as i32;
    draw_smooth_text(&mut img, &s_sym, cmd_lx - 10 - sym_w, fy, fsz, gold_hi, 0.98);

    // Encode crisp 24-bit RGB PNG (smaller & faster than RGBA)
    let mut buf = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .into_rgb8()
        .write_to(&mut buf, image::ImageFormat::Png)
        .ok()?;
    let out = buf.into_inner();
    debug_assert_eq!(CARD_W, 1536);
    debug_assert_eq!(CARD_H, 1024);
    Some(out)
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

pub async fn send_coin_card(tg: &TgClient, chat_id: i64, sym: &str, reply_to: Option<i64>, bot_user: &str) {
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
    if let Some(png) = render_price_card_png_for_bot(
        &s,
        &candles,
        c_chg,
        cur_p,
        if hi > 0.0 { Some(hi) } else { None },
        if lo > 0.0 { Some(lo) } else { None },
        extra,
        bot_user,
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

        // Theme distinctness checks: USD (light) vs USDT (dark), PAXG (lapis) vs GOLD18 (saffron)
        let t_usd = coin_theme("USD");
        let t_usdt = coin_theme("USDT");
        assert!(!t_usd.is_dark && t_usdt.is_dark);
        let t_gold = coin_theme("GOLD18");
        let t_paxg = coin_theme("PAXG");
        assert_ne!(t_gold.card0, t_paxg.card0);
        assert_ne!(t_gold.spot, t_paxg.spot);
        assert_ne!(t_gold.coin_face, t_paxg.coin_face);
        assert_ne!(t_gold.border, t_paxg.border);
        assert_ne!(t_gold.line, t_paxg.line);

        let mut seen = std::collections::HashSet::new();
        for (sym, cur, chg) in [
            ("USD", 82_800.0, 1.97),
            ("USDT", 85_000.0, 1.80),
            ("GOLD18", 4_920_000.0, 4.46),
            ("PAXG", 2_742.50, 1.24),
            ("BTC", 96_842.5, 5.95),
            ("ETH", 3_318.2, -4.65),
            ("SOL", 229.45, 12.48),
            ("TON", 6.22, 6.87),
            ("BNB", 698.40, 2.15),
            ("TRX", 0.2374, -1.49),
            ("DOGE", 0.3842, 7.62),
            ("XRP", 2.4180, -2.35),
            ("ADA", 1.0840, 3.12),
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
            assert!(png.len() > 80_000, "{} card too small: {}", sym, png.len());
            let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap();
            assert_eq!(decoded.width(), 1536, "{} wrong width", sym);
            assert_eq!(decoded.height(), 1024, "{} wrong height", sym);
            assert_eq!(decoded.color(), image::ColorType::Rgb8, "{} expected RGB8 PNG", sym);
            assert!(seen.insert(png.clone()), "{} card collided with another coin!", sym);
            if let Ok(dir) = std::env::var("DUMP_CARDS_DIR") {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(format!("{}/{}.png", dir, sym), &png);
            }
        }

        // Dynamic bot_user handle must produce distinct bytes (Bot 1 vs Bot 2)
        let sample_pts = [80_000.0, 81_000.0, 80_500.0, 82_000.0, 82_800.0];
        let bot1 = render_price_card_png_for_bot("USD", &sample_pts, 1.5, Some(82_800.0), Some(83_100.0), Some(79_900.0), None, "Game_iran_amir_bot").unwrap();
        let bot2 = render_price_card_png_for_bot("USD", &sample_pts, 1.5, Some(82_800.0), Some(83_100.0), Some(79_900.0), None, "Amirtools_app").unwrap();
        assert_ne!(bot1, bot2, "bot_user footer handle did not change rendered PNG!");
        if let Ok(dir) = std::env::var("DUMP_CARDS_DIR") {
            let _ = std::fs::write(format!("{}/USD_bot2.png", dir), &bot2);
        }
    }
}
