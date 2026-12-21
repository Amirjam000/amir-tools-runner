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

/// Per-coin accent palette: (bg_dark, accent_a, accent_b, line_color).
fn coin_theme(sym: &str) -> ([u8; 3], [u8; 3], [u8; 3], [u8; 3]) {
    match sym.to_uppercase().as_str() {
        "BTC" => ([48, 28, 8], [186, 112, 24], [244, 174, 54], [246, 174, 56]),
        "ETH" => ([20, 24, 58], [68, 86, 192], [116, 138, 242], [108, 132, 240]),
        "SOL" => ([28, 14, 56], [134, 68, 212], [44, 202, 186], [96, 206, 196]),
        "TON" => ([8, 36, 66], [24, 142, 218], [84, 194, 246], [56, 178, 240]),
        "GOLD18" | "PAXG" => ([48, 34, 8], [182, 138, 28], [234, 192, 68], [228, 182, 52]),
        "TRX" => ([54, 12, 20], [194, 42, 64], [238, 96, 108], [230, 74, 88]),
        "DOGE" => ([46, 36, 12], [176, 140, 56], [224, 190, 96], [212, 172, 72]),
        "USD" => ([10, 48, 32], [36, 152, 98], [82, 204, 144], [52, 196, 132]),
        "USDT" => ([8, 48, 44], [28, 152, 136], [76, 204, 186], [42, 196, 174]),
        _ => ([12, 46, 38], [42, 142, 106], [88, 196, 156], [68, 204, 156]),
    }
}

/// Renders a crisp, redesigned per-coin PNG card natively in Rust (no Pillow/font dependency!).
/// Features themed diagonal gradient backdrop, frosted card panel, smooth filled sparkline,
/// min/max guide lines, delta indicator bar, and coin-colored accent frame.
pub fn render_price_card_png(sym: &str, prices: &[f64], chg: f64) -> Option<Vec<u8>> {
    let w: u32 = 960;
    let h: u32 = 520;
    let (bg, a, b, line_col) = coin_theme(sym);
    let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::new(w, h);

    // 1. Diagonal themed backdrop gradient
    for y in 0..h {
        let ty = y as f32 / h as f32;
        for x in 0..w {
            let tx = x as f32 / w as f32;
            let mix = (0.55 * ty + 0.45 * tx).clamp(0.0, 1.0);
            let glow = ((tx - 0.82).powi(2) + (ty - 0.22).powi(2)).sqrt();
            let g_k = (1.0 - glow * 1.9).clamp(0.0, 1.0);
            let r = (bg[0] as f32 * (1.0 - mix) + a[0] as f32 * mix * 0.45 + b[0] as f32 * g_k * 0.35).clamp(0.0, 255.0) as u8;
            let g = (bg[1] as f32 * (1.0 - mix) + a[1] as f32 * mix * 0.45 + b[1] as f32 * g_k * 0.35).clamp(0.0, 255.0) as u8;
            let bl = (bg[2] as f32 * (1.0 - mix) + a[2] as f32 * mix * 0.45 + b[2] as f32 * g_k * 0.35).clamp(0.0, 255.0) as u8;
            img.put_pixel(x, y, Rgba([r, g, bl, 255]));
        }
    }

    // 2. Frosted inner card (x: 42..918, y: 36..484)
    let (cx0, cy0, cx1, cy1) = (42u32, 36u32, w - 42, h - 36);
    for y in cy0..cy1 {
        let ry = (y - cy0) as f32 / (cy1 - cy0) as f32;
        for x in cx0..cx1 {
            let is_border = x == cx0 || x == cx1 - 1 || y == cy0 || y == cy1 - 1 || x == cx0 + 1 || y == cy0 + 1;
            if is_border {
                img.put_pixel(x, y, Rgba([255, 255, 255, 190]));
            } else {
                let p = img.get_pixel(x, y);
                let base = 242.0 - 22.0 * ry;
                let r = (p[0] as f32 * 0.14 + base * 0.86).clamp(0.0, 255.0) as u8;
                let g = (p[1] as f32 * 0.14 + (base + 4.0) * 0.86).clamp(0.0, 255.0) as u8;
                let bl = (p[2] as f32 * 0.14 + (base + 6.0) * 0.86).clamp(0.0, 255.0) as u8;
                img.put_pixel(x, y, Rgba([r, g, bl, 255]));
            }
        }
    }

    // 3. Accent pill bar at top-left indicating trend (green up / red down)
    let trend = if chg < 0.0 { [232u8, 64, 84] } else { [34u8, 178, 112] };
    for y in (cy0 + 28)..(cy0 + 44) {
        for x in (cx0 + 36)..(cx0 + 156) {
            img.put_pixel(x, y, Rgba([trend[0], trend[1], trend[2], 255]));
        }
    }
    // Coin theme stripe on right side
    for y in (cy0 + 28)..(cy0 + 44) {
        for x in (cx1 - 140)..(cx1 - 36) {
            img.put_pixel(x, y, Rgba([line_col[0], line_col[1], line_col[2], 255]));
        }
    }

    // 4. Sparkline chart area
    let pts: Vec<f64> = if prices.len() >= 4 {
        prices.to_vec()
    } else {
        (0..24)
            .map(|i| 100.0 + (i as f64 / 3.2).sin() * 4.0 + if chg >= 0.0 { i as f64 * 0.6 } else { -(i as f64) * 0.6 })
            .collect()
    };
    let min_p = pts.iter().cloned().fold(f64::INFINITY, f64::min);
    let max_p = pts.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let span = (max_p - min_p).max(1e-9);

    let gx0 = cx0 + 44;
    let gx1 = cx1 - 44;
    let gy0 = cy0 + 100;
    let gy1 = cy1 - 70;
    let gw = (gx1 - gx0) as f32;
    let gh = (gy1 - gy0) as f32;

    // Subtle horizontal grid lines
    for step in 0..=4 {
        let yy = gy0 + ((gh * step as f32 / 4.0) as u32);
        if yy < h {
            for x in gx0..gx1 {
                img.put_pixel(x, yy, Rgba([205, 212, 220, 255]));
            }
        }
    }

    // Area fill + crisp curve line
    for x in gx0..gx1 {
        let t = (x - gx0) as f32 / gw;
        let idx_f = t * (pts.len() - 1) as f32;
        let i0 = idx_f.floor() as usize;
        let i1 = (i0 + 1).min(pts.len() - 1);
        let frac = idx_f - i0 as f32;
        let val = pts[i0] * (1.0 - frac as f64) + pts[i1] * frac as f64;
        let norm = ((val - min_p) / span) as f32;
        let py = gy1 - (norm * gh) as u32;

        // translucent fill underneath curve
        for y in py..gy1 {
            let fade = 1.0 - ((y - py) as f32 / (gy1 - py).max(1) as f32);
            let p = img.get_pixel(x, y);
            let alpha = 0.28 * fade;
            let r = (p[0] as f32 * (1.0 - alpha) + line_col[0] as f32 * alpha) as u8;
            let g = (p[1] as f32 * (1.0 - alpha) + line_col[1] as f32 * alpha) as u8;
            let bl = (p[2] as f32 * (1.0 - alpha) + line_col[2] as f32 * alpha) as u8;
            img.put_pixel(x, y, Rgba([r, g, bl, 255]));
        }

        // thick antialiased line stroke
        for dy in -2i32..=2 {
            let yy = (py as i32 + dy).clamp(gy0 as i32, gy1 as i32) as u32;
            img.put_pixel(x, yy, Rgba([line_col[0], line_col[1], line_col[2], 255]));
        }
    }

    // Last-price glowing dot
    let last_norm = ((pts.last().copied().unwrap_or(min_p) - min_p) / span) as f32;
    let dx_c = gx1 as i32;
    let dy_c = (gy1 - (last_norm * gh) as u32) as i32;
    for ry in -12i32..=12 {
        for rx in -12i32..=12 {
            let dist = ((rx * rx + ry * ry) as f32).sqrt();
            let px = (dx_c + rx).clamp(0, w as i32 - 1) as u32;
            let py = (dy_c + ry).clamp(0, h as i32 - 1) as u32;
            if dist <= 6.0 {
                img.put_pixel(px, py, Rgba([255, 255, 255, 255]));
            } else if dist <= 10.0 {
                img.put_pixel(px, py, Rgba([line_col[0], line_col[1], line_col[2], 255]));
            }
        }
    }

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
    lines.push("\n💡 برای کارت اختصاصی هر ارز بنویسید: <code>دلار</code>، <code>تتر</code>، <code>طلا</code> یا <code>BTC</code>".to_string());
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
    if let Some(png) = render_price_card_png(&s, &candles, c_chg) {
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

        let png = render_price_card_png("BTC", &[90000.0, 91200.0, 90500.0, 93000.0, 94500.0], 4.2).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
    }
}
