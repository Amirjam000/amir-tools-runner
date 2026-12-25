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
    era_key: &'static str,
    era_sprite: &'static str,
    base: [u8; 3],
    surf: [u8; 3],
    acc: [u8; 3],
    gold: [u8; 3],
    veil: f32,
    coin_face: [u8; 3],
    coin_lite: [u8; 3],
    coin_deep: [u8; 3],
    rim_gold: [u8; 3],
    rim_dark: [u8; 3],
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

const PERSIAN_ERA_CYCLE: &[(&str, &str)] = &[
    ("era_modern", "era_modern"),
    ("era_safavid", "era_safavid"),
    ("era_sassanian", "era_sassanian"),
    ("era_seljuk", "era_seljuk"),
    ("era_parthian", "era_parthian"),
    ("era_elamite", "era_elamite"),
    ("era_zand_qajar", "era_zand_qajar"),
    ("faravahar_gold", "era_achaemenid"),
];

fn coin_theme(sym: &str) -> CoinTheme {
    match sym.to_uppercase().as_str() {
        "USD" => CoinTheme {
            era_key: "faravahar_gold", era_sprite: "era_achaemenid",
            base: [10, 22, 18], surf: [16, 33, 27], acc: [86, 206, 152], gold: [218, 188, 122], veil: 0.72,
            coin_face: [22, 128, 86], coin_lite: [106, 224, 168], coin_deep: [10, 62, 42],
            rim_gold: [236, 196, 98], rim_dark: [142, 102, 30], tilt: 0.22,
        },
        "USDT" => CoinTheme {
            era_key: "era_sassanian", era_sprite: "era_sassanian",
            base: [9, 22, 25], surf: [14, 34, 38], acc: [74, 204, 194], gold: [206, 198, 172], veil: 0.74,
            coin_face: [22, 148, 134], coin_lite: [102, 238, 220], coin_deep: [8, 68, 64],
            rim_gold: [188, 246, 238], rim_dark: [14, 88, 82], tilt: -0.20,
        },
        "GOLD18" => CoinTheme {
            era_key: "era_zand_qajar", era_sprite: "era_zand_qajar",
            base: [21, 16, 10], surf: [33, 25, 16], acc: [234, 194, 98], gold: [238, 204, 122], veil: 0.74,
            coin_face: [208, 152, 34], coin_lite: [255, 236, 142], coin_deep: [104, 68, 10],
            rim_gold: [255, 224, 118], rim_dark: [122, 82, 14], tilt: 0.19,
        },
        "PAXG" => CoinTheme {
            era_key: "era_elamite", era_sprite: "era_elamite",
            base: [11, 17, 30], surf: [18, 27, 46], acc: [218, 184, 114], gold: [222, 194, 134], veil: 0.76,
            coin_face: [26, 52, 108], coin_lite: [246, 226, 168], coin_deep: [10, 22, 54],
            rim_gold: [236, 206, 136], rim_dark: [116, 92, 46], tilt: -0.20,
        },
        "BTC" => CoinTheme {
            era_key: "era_safavid", era_sprite: "era_safavid",
            base: [20, 15, 11], surf: [32, 24, 18], acc: [238, 168, 76], gold: [220, 190, 128], veil: 0.76,
            coin_face: [228, 132, 22], coin_lite: [255, 214, 106], coin_deep: [112, 54, 6],
            rim_gold: [255, 208, 96], rim_dark: [128, 66, 8], tilt: 0.24,
        },
        "ETH" => CoinTheme {
            era_key: "era_seljuk", era_sprite: "era_seljuk",
            base: [11, 15, 29], surf: [18, 24, 44], acc: [132, 162, 242], gold: [214, 188, 132], veil: 0.76,
            coin_face: [76, 94, 206], coin_lite: [188, 202, 255], coin_deep: [32, 40, 104],
            rim_gold: [214, 224, 255], rim_dark: [54, 66, 154], tilt: -0.21,
        },
        "SOL" => CoinTheme {
            era_key: "era_parthian", era_sprite: "era_parthian",
            base: [17, 13, 28], surf: [27, 21, 44], acc: [174, 136, 240], gold: [214, 200, 164], veil: 0.78,
            coin_face: [44, 30, 82], coin_lite: [96, 244, 212], coin_deep: [22, 12, 46],
            rim_gold: [68, 238, 204], rim_dark: [146, 62, 224], tilt: 0.22,
        },
        "TON" => CoinTheme {
            era_key: "era_modern", era_sprite: "era_modern",
            base: [9, 19, 30], surf: [15, 30, 46], acc: [86, 188, 238], gold: [212, 202, 170], veil: 0.78,
            coin_face: [0, 136, 218], coin_lite: [132, 218, 255], coin_deep: [0, 68, 126],
            rim_gold: [218, 244, 255], rim_dark: [0, 92, 162], tilt: -0.22,
        },
        "BNB" => CoinTheme {
            era_key: "era_zand_qajar", era_sprite: "era_zand_qajar",
            base: [19, 17, 12], surf: [31, 27, 19], acc: [234, 188, 76], gold: [228, 198, 126], veil: 0.76,
            coin_face: [36, 34, 30], coin_lite: [255, 224, 96], coin_deep: [14, 12, 10],
            rim_gold: [246, 194, 32], rim_dark: [142, 102, 10], tilt: 0.21,
        },
        "TRX" => CoinTheme {
            era_key: "era_modern", era_sprite: "era_modern",
            base: [23, 12, 16], surf: [36, 19, 25], acc: [234, 108, 124], gold: [216, 188, 136], veil: 0.78,
            coin_face: [196, 26, 40], coin_lite: [255, 136, 144], coin_deep: [92, 10, 18],
            rim_gold: [255, 174, 178], rim_dark: [124, 16, 26], tilt: -0.22,
        },
        "DOGE" => CoinTheme {
            era_key: "era_elamite", era_sprite: "era_elamite",
            base: [20, 17, 11], surf: [32, 27, 18], acc: [222, 186, 98], gold: [226, 198, 132], veil: 0.78,
            coin_face: [194, 156, 62], coin_lite: [250, 228, 148], coin_deep: [108, 82, 24],
            rim_gold: [246, 218, 128], rim_dark: [132, 100, 32], tilt: 0.21,
        },
        "XRP" => CoinTheme {
            era_key: "era_safavid", era_sprite: "era_safavid",
            base: [11, 19, 28], surf: [18, 30, 44], acc: [126, 188, 232], gold: [212, 194, 146], veil: 0.78,
            coin_face: [36, 86, 142], coin_lite: [148, 214, 255], coin_deep: [16, 40, 74],
            rim_gold: [198, 232, 255], rim_dark: [28, 68, 118], tilt: -0.19,
        },
        "ADA" => CoinTheme {
            era_key: "era_parthian", era_sprite: "era_parthian",
            base: [10, 17, 30], surf: [16, 27, 46], acc: [112, 164, 242], gold: [214, 196, 148], veil: 0.78,
            coin_face: [40, 88, 182], coin_lite: [158, 202, 255], coin_deep: [18, 38, 88],
            rim_gold: [210, 228, 255], rim_dark: [32, 62, 134], tilt: 0.20,
        },
        "LTC" => CoinTheme {
            era_key: "faravahar_gold", era_sprite: "era_achaemenid",
            base: [14, 18, 26], surf: [22, 28, 40], acc: [164, 184, 218], gold: [214, 196, 150], veil: 0.78,
            coin_face: [74, 96, 138], coin_lite: [214, 224, 242], coin_deep: [34, 46, 72],
            rim_gold: [220, 228, 242], rim_dark: [56, 72, 108], tilt: -0.20,
        },
        "AVAX" => CoinTheme {
            era_key: "era_sassanian", era_sprite: "era_sassanian",
            base: [22, 12, 15], surf: [35, 19, 24], acc: [232, 112, 122], gold: [218, 192, 140], veil: 0.78,
            coin_face: [194, 42, 54], coin_lite: [255, 150, 158], coin_deep: [96, 18, 24],
            rim_gold: [248, 188, 192], rim_dark: [128, 24, 34], tilt: 0.20,
        },
        "SUI" => CoinTheme {
            era_key: "era_seljuk", era_sprite: "era_seljuk",
            base: [9, 18, 28], surf: [15, 29, 44], acc: [92, 192, 242], gold: [212, 196, 152], veil: 0.78,
            coin_face: [34, 128, 198], coin_lite: [156, 226, 255], coin_deep: [14, 58, 102],
            rim_gold: [204, 236, 255], rim_dark: [26, 92, 152], tilt: -0.20,
        },
        other => {
            let mut h: u32 = 2166136261;
            for b in other.bytes() {
                h ^= b as u32;
                h = h.wrapping_mul(16777619);
            }
            let (era_key, era_sprite) = PERSIAN_ERA_CYCLE[(h as usize) % PERSIAN_ERA_CYCLE.len()];
            let hue = (h % 360) as f32 / 360.0;
            let raw_acc = hsv_to_rgb(hue, 0.56, 0.90);
            let acc = [
                ((raw_acc[0] as f32 * 0.86 + 32.0).clamp(78.0, 236.0)) as u8,
                ((raw_acc[1] as f32 * 0.86 + 32.0).clamp(78.0, 236.0)) as u8,
                ((raw_acc[2] as f32 * 0.86 + 32.0).clamp(78.0, 236.0)) as u8,
            ];
            let base = [
                (acc[0] as f32 * 0.06 + 9.0) as u8,
                (acc[1] as f32 * 0.06 + 11.0) as u8,
                (acc[2] as f32 * 0.06 + 15.0) as u8,
            ];
            let surf = [base[0].saturating_add(9), base[1].saturating_add(10), base[2].saturating_add(12)];
            CoinTheme {
                era_key, era_sprite, base, surf, acc, gold: [218, 192, 134], veil: 0.78,
                coin_face: hsv_to_rgb(hue, 0.68, 0.66),
                coin_lite: hsv_to_rgb(hue, 0.28, 0.96),
                coin_deep: hsv_to_rgb(hue, 0.76, 0.30),
                rim_gold: hsv_to_rgb(hue, 0.20, 0.96),
                rim_dark: hsv_to_rgb(hue, 0.72, 0.40),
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

#[allow(clippy::too_many_arguments)]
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
    let depth = 20i32;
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
        let lx = ocx + dx_dir * k as f32 * 0.84;
        let ly = ocy + k as f32 * 0.54;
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
    let sz = if label.len() <= 2 { 60.0 } else { 46.0 };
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

/// Renders a v8.1.0 Multi-Era Minimalist Persian Heritage `1536×1024` RGB PNG price banner
/// natively in pure Rust (zero extra runtime dependencies):
/// - Celebrates ALL 8 Iranian historical eras (Elamite, Achaemenid, Parthian, Sassanian,
///   Seljuk-Timurid, Safavid Esfahan, Zand-Qajar Shiraz, and Modern Azadi Tower & Damavand).
/// - Strictly harmonized 60/30/10 dark-luxury monochromatic palette per currency (zero color clash).
/// - Calm, spacious 3-zone editorial layout: whisper-thin double gold hairline frame, floating 3D
///   studio coin (no noisy orbital rings), 1 unified frosted 3-column metrics strip, serene glowing
///   sparkline chart, and 1 clean minimalist text footer.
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
        bg_plate_harmonized, cap_center_y, coin_sprite, composite_alpha, composite_era_watermark,
        draw_diamond, draw_persian_sprite, draw_persian_sprite_centered,
        draw_persian_sprite_shadow, draw_smooth_text, draw_smooth_text_shadow, era_emblem,
        fill_rounded_rect_over, measure_smooth_text, sprite_dims, CARD_H, CARD_W,
    };

    let s_sym = sym.to_uppercase();
    let th = coin_theme(&s_sym);
    let is_toman = matches!(s_sym.as_str(), "USD" | "USDT" | "GOLD18");
    let up = chg >= 0.0;

    // Harmonized calm semantic & ink tokens (identical to Python v8.1.0)
    let ink = [246u8, 248, 250];
    let ink_soft = [214u8, 222, 228];
    let mut_c = [146u8, 158, 168];
    let up_col = [98u8, 214, 158];
    let dn_col = [236u8, 116, 128];
    let up_bg = [20u8, 56, 44];
    let dn_bg = [64u8, 24, 34];
    let trend_col = if up { up_col } else { dn_col };
    let trend_bg = if up { up_bg } else { dn_bg };
    let trend_sprite = if chg >= 0.35 {
        "trend_bull"
    } else if chg <= -0.35 {
        "trend_bear"
    } else {
        "trend_flat"
    };

    // ── LAYER 0: Harmoniously Color-Graded Duotone Currency/Banknote Backdrop + Studio Glows ──
    let mut img = bg_plate_harmonized(&s_sym, th.base, th.acc, th.veil);

    // Subtle atmospheric studio lights behind coin, top era seal, and hero zone
    let (ocx, ocy) = (228.0f32, 286.0f32);
    fill_radial_glow(&mut img, ocx, ocy, 250.0, th.acc, 0.17);
    fill_radial_glow(&mut img, CARD_W as f32 * 0.5, 84.0, 170.0, th.gold, 0.13);
    fill_radial_glow(&mut img, 1220.0, 290.0, 280.0, th.acc, 0.09);

    // Ultra-subtle 6.5% monochrome architectural watermark of this coin's Persian historical emblem
    let wm_w = if th.era_key == "faravahar_gold" { 520.0 } else { 420.0 };
    composite_era_watermark(&mut img, th.era_key, (CARD_W / 2) as i32, 560, wm_w, th.gold, 0.065);

    // ── LAYER 1: Whisper-Thin Royal Double Gold Hairline Frame + 4 Tiny Corner Diamonds ──
    fill_rounded_rect_over(
        &mut img,
        34.0,
        30.0,
        CARD_W as f32 - 34.0,
        CARD_H as f32 - 30.0,
        26.0,
        [0, 0, 0],
        0.0,
        Some((th.gold, 0.36, 1.4)),
    );
    fill_rounded_rect_over(
        &mut img,
        46.0,
        42.0,
        CARD_W as f32 - 46.0,
        CARD_H as f32 - 42.0,
        20.0,
        [0, 0, 0],
        0.0,
        Some((th.gold, 0.13, 1.0)),
    );
    for (cx_d, cy_d) in [
        (62.0f32, 58.0f32),
        (CARD_W as f32 - 62.0, 58.0),
        (62.0, CARD_H as f32 - 58.0),
        (CARD_W as f32 - 62.0, CARD_H as f32 - 58.0),
    ] {
        draw_diamond(&mut img, cx_d, cy_d, 4.8, th.gold, 0.58);
    }

    // ── LAYER 2: Center-Top Sculpted Persian Historical Era Seal + Balanced Flanking Hairlines ──
    let era_im = era_emblem(th.era_key);
    let ew = era_im.width() as f32;
    let ex_p = ((CARD_W as f32 - ew) * 0.5).round() as i32;
    let ey_p = if th.era_key == "faravahar_gold" { 48 } else { 44 };
    fill_radial_glow(
        &mut img,
        CARD_W as f32 * 0.5,
        ey_p as f32 + era_im.height() as f32 * 0.5,
        (ew * 0.65).max(70.0),
        th.gold,
        0.16,
    );
    composite_alpha(&mut img, era_im, ex_p, ey_p, 1.0);

    let w_gap0 = ew * 0.5 + 26.0;
    let w_gap1 = w_gap0 + 96.0;
    let mid_x = CARD_W as f32 * 0.5;
    draw_line_aa(&mut img, mid_x - w_gap1, 86.0, mid_x - w_gap0, 86.0, 1.2, th.gold, 0.25);
    draw_line_aa(&mut img, mid_x + w_gap0, 86.0, mid_x + w_gap1, 86.0, 1.2, th.gold, 0.25);

    // ── LAYER 3: Clean Typographic Top Bar (ZERO heavy pill boxes!) ──
    let lx = 92.0f32;
    let rx = CARD_W as f32 - 92.0; // 1444.0
    let jnow = crate::innovations::now_jalali_str();
    let jdate = jnow.split_whitespace().next().unwrap_or("");
    let jtime = jnow.split_whitespace().last().unwrap_or("");
    let top_left = if !jdate.is_empty() && !jtime.is_empty() && jdate != jtime {
        format!("{}  •  {}", jdate, jtime)
    } else if !jdate.is_empty() {
        jdate.to_string()
    } else {
        "TEHRAN LIVE".to_string()
    };
    draw_smooth_text(&mut img, &top_left, lx as i32, cap_center_y(86.0, 19.0), 19.0, mut_c, 0.94);

    // Right: Calm green live dot + "زنده" + "•" + Iranian Historical Era Persian title
    fill_circle_aa(&mut img, rx - 5.0, 86.0, 5.2, up_col, 1.0);
    let era_sc = 0.68f32;
    let (_, lh_live) = sprite_dims("live_badge", era_sc).unwrap_or((28.0, 18.0));
    let live_lx = draw_persian_sprite(
        &mut img,
        "live_badge",
        (rx - 20.0) as i32,
        (86.0 - lh_live * 0.5).round() as i32,
        era_sc,
        th.gold,
        0.96,
    )
    .unwrap_or((rx - 60.0) as i32);
    let dot_w = measure_smooth_text("•", 18.0);
    let dot_x = live_lx as f32 - 10.0 - dot_w;
    draw_smooth_text(&mut img, "•", dot_x.round() as i32, cap_center_y(86.0, 18.0), 18.0, th.gold, 0.82);
    let (_, era_h) = sprite_dims(th.era_sprite, era_sc).unwrap_or((200.0, 20.0));
    let _ = draw_persian_sprite(
        &mut img,
        th.era_sprite,
        (dot_x - 10.0).round() as i32,
        (86.0 - era_h * 0.5).round() as i32,
        era_sc,
        th.gold,
        0.96,
    );

    // ── LAYER 4: Left Floating 3D Studio Metallic Coin (NO orbital rings, silky studio shadow!) ──
    for y in (ocy as i32 + 78)..(ocy as i32 + 144) {
        let ey = (y as f32 - (ocy + 111.0)) / 24.0;
        for x in (ocx as i32 - 134)..=(ocx as i32 + 134) {
            let ex = (x as f32 - ocx) / 118.0;
            let d = (ex * ex + ey * ey).sqrt();
            if d < 1.0 {
                let fall = (1.0 - d).powf(2.2);
                blend_px(&mut img, x, y, [0, 0, 0], fall * 0.44);
            }
        }
    }
    if let Some(cc) = coin_sprite(&s_sym) {
        let ox = (ocx - cc.cx_frac * cc.img.width() as f32).round() as i32;
        let oy = (ocy - cc.cy_frac * cc.img.height() as f32).round() as i32;
        composite_alpha(&mut img, &cc.img, ox, oy, 1.0);
    } else {
        draw_procedural_coin(&mut img, &th, ocx, ocy, 102.0, &s_sym);
    }

    // ── LAYER 5: Right-Aligned Spacious Hero Title, Massive Price & Single Semantic Trend Row ──
    let rxi = rx as i32;
    let title_key = title_sprite_key(&s_sym);
    let (raw_tw, raw_th) = sprite_dims(title_key, 1.0).unwrap_or((220.0, 56.0));
    let title_sc = (0.94f32).min(500.0 / raw_tw.max(1.0)).min(54.0 / raw_th.max(1.0));
    let title_h = raw_th * title_sc;
    let title_y = (192.0 - title_h * 0.5).round() as i32;
    let title_lx = draw_persian_sprite_shadow(&mut img, title_key, rxi, title_y, title_sc, ink, 1.0, [0, 0, 0], 0.55, 3)
        .unwrap_or(rxi - 200);

    let unit_en = if is_toman { "IRT" } else { "USDT" };
    let pair_str = format!("{} / {}", s_sym, unit_en);
    let pair_sz = 19.5;
    let pair_w = measure_smooth_text(&pair_str, pair_sz);
    draw_smooth_text(
        &mut img,
        &pair_str,
        (title_lx as f32 - 22.0 - pair_w).round() as i32,
        cap_center_y(198.0, pair_sz),
        pair_sz,
        mut_c,
        0.92,
    );

    // Massive ultra-crisp hero price + shadowed gold unit label to its left (RTL natural reading!)
    let c_val = cur_price.or_else(|| prices.last().copied()).unwrap_or(0.0);
    let price_str = if c_val > 0.0 { fmt_num(c_val) } else { "--".to_string() };
    let unit_w = if is_toman {
        sprite_dims("unit_toman", 0.78).map(|(w, _)| w).unwrap_or(72.0)
    } else {
        measure_smooth_text("USDT", 25.0)
    };
    let max_pw = (rx - 430.0 - unit_w - 28.0).max(260.0);
    let base_psz = if price_str.len() <= 7 {
        110.0
    } else if price_str.len() <= 10 {
        96.0
    } else if price_str.len() <= 13 {
        80.0
    } else {
        66.0
    };
    let est_pw = measure_smooth_text(&price_str, base_psz);
    let psz = if est_pw > max_pw { base_psz * (max_pw / est_pw) } else { base_psz };
    let pw = measure_smooth_text(&price_str, psz);
    let price_x = (rx - pw).round() as i32;
    let _ = draw_smooth_text_shadow(&mut img, &price_str, price_x, cap_center_y(286.0, psz), psz, ink, 1.0, [0, 0, 0], 0.62, 4);

    if is_toman {
        let (_, uh) = sprite_dims("unit_toman", 0.78).unwrap_or((68.0, 32.0));
        let _ = draw_persian_sprite_shadow(
            &mut img,
            "unit_toman",
            price_x - 24,
            (304.0 - uh * 0.5).round() as i32,
            0.78,
            th.gold,
            0.98,
            [0, 0, 0],
            0.55,
            2,
        );
    } else {
        let uw = measure_smooth_text("USDT", 25.0);
        let _ = draw_smooth_text_shadow(
            &mut img,
            "USDT",
            (price_x as f32 - 24.0 - uw).round() as i32,
            cap_center_y(306.0, 25.0),
            25.0,
            th.gold,
            0.98,
            [0, 0, 0],
            0.55,
            2,
        );
    }

    // Single Clean Trend Row: ONE muted semantic change pill + ONE understated Persian tag
    let chg_arrow = if up { "▲ " } else { "▼ " };
    let chg_str = format!("{}{}{:.2}%", chg_arrow, if up { "+" } else { "" }, chg);
    let chg_sz = 21.0;
    let chg_w = measure_smooth_text(&chg_str, chg_sz);
    let pill_w = (chg_w + 46.0).max(134.0);
    let px0 = rx - pill_w;
    fill_rounded_rect_over(
        &mut img,
        px0,
        366.0,
        rx,
        406.0,
        20.0,
        trend_bg,
        0.72,
        Some((trend_col, 0.48, 1.2)),
    );
    draw_smooth_text(
        &mut img,
        &chg_str,
        ((px0 + rx - chg_w) * 0.5).round() as i32,
        cap_center_y(386.0, chg_sz),
        chg_sz,
        trend_col,
        1.0,
    );
    let (_, tag_h) = sprite_dims(tag_sprite_key(&s_sym), 0.72).unwrap_or((130.0, 22.0));
    let _ = draw_persian_sprite(
        &mut img,
        tag_sprite_key(&s_sym),
        (px0 - 22.0).round() as i32,
        (386.0 - tag_h * 0.5).round() as i32,
        0.72,
        mut_c,
        0.94,
    );

    // ── Chart & KPI data prep ──
    let pts: Vec<f64> = if prices.len() >= 4 {
        prices.to_vec()
    } else {
        (0..24)
            .map(|i| {
                let base_v = if c_val > 0.0 { c_val } else { 100.0 };
                let wave = (i as f64 / 3.4).sin() * 0.0045;
                let drift = if up { (i as f64 - 23.0) * 0.0005 } else { (23.0 - i as f64) * 0.0005 };
                base_v * (1.0 + wave + drift)
            })
            .collect()
    };
    let min_p = low_p.filter(|v| *v > 0.0).unwrap_or_else(|| pts.iter().cloned().fold(f64::INFINITY, f64::min));
    let max_p = high_p.filter(|v| *v > 0.0).unwrap_or_else(|| pts.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
    let hi_txt = fmt_num(max_p);
    let lo_txt = fmt_num(min_p);

    // ── LAYER 6: ONE Unified Frosted 3-Column Metrics Strip (x=92..1444, y=444..548) ──
    let (my0, my1) = (444.0f32, 548.0f32);
    fill_rounded_rect_over(
        &mut img,
        lx,
        my0,
        rx,
        my1,
        20.0,
        th.surf,
        0.74,
        Some((th.gold, 0.28, 1.2)),
    );
    // Whisper-thin top metallic gold highlight hairline
    draw_line_aa(&mut img, lx + 28.0, my0 + 1.5, rx - 28.0, my0 + 1.5, 1.2, th.gold, 0.38);

    let col_w = (rx - lx) / 3.0;
    for i in 1..3 {
        let sx = lx + col_w * i as f32;
        draw_line_aa(&mut img, sx, my0 + 22.0, sx, my1 - 22.0, 1.1, th.gold, 0.18);
    }

    let draw_metric_col = |canvas: &mut RgbaImage, idx: usize, lbl_key: &str, val_txt: &str, val_col: [u8; 3], val_sprite: Option<&str>| {
        let cx_m = (lx + col_w * idx as f32 + col_w * 0.5).round() as i32;
        let _ = draw_persian_sprite_centered(canvas, lbl_key, cx_m, 472, 0.72, mut_c, 0.94);
        if let Some(sk) = val_sprite {
            let _ = draw_persian_sprite_centered(canvas, sk, cx_m, 514, 0.94, val_col, 1.0);
        } else {
            let max_vw = col_w - 42.0;
            let base_vs = if val_txt.len() <= 12 { 30.0 } else { 25.0 };
            let est = measure_smooth_text(val_txt, base_vs);
            let vs = if est > max_vw { base_vs * (max_vw / est) } else { base_vs };
            let vw = measure_smooth_text(val_txt, vs);
            draw_smooth_text(canvas, val_txt, (cx_m as f32 - vw * 0.5).round() as i32, cap_center_y(515.0, vs), vs, val_col, 1.0);
        }
    };

    match s_sym.as_str() {
        "USD" => {
            if let Some((_, val)) = extra_tag {
                let sp_col = if val.starts_with('-') { up_col } else { dn_col };
                draw_metric_col(&mut img, 0, "kpi_spread_usdt", val, sp_col, None);
            } else {
                draw_metric_col(&mut img, 0, "kpi_trend", "", trend_col, Some(trend_sprite));
            }
            draw_metric_col(&mut img, 1, "kpi_low", &lo_txt, ink, None);
            draw_metric_col(&mut img, 2, "kpi_high", &hi_txt, ink, None);
        }
        "USDT" => {
            if let Some((_, val)) = extra_tag {
                let sp_col = if val.starts_with('-') { dn_col } else { up_col };
                draw_metric_col(&mut img, 0, "kpi_spread_usd", val, sp_col, None);
            } else {
                draw_metric_col(&mut img, 0, "kpi_trend", "", trend_col, Some(trend_sprite));
            }
            draw_metric_col(&mut img, 1, "kpi_low", &lo_txt, ink, None);
            draw_metric_col(&mut img, 2, "kpi_high", &hi_txt, ink, None);
        }
        "GOLD18" => {
            if let Some((_, val)) = extra_tag {
                let bu_col = if val.starts_with('-') { up_col } else { dn_col };
                draw_metric_col(&mut img, 0, "kpi_bubble", val, bu_col, None);
            } else {
                draw_metric_col(&mut img, 0, "kpi_trend", "", trend_col, Some(trend_sprite));
            }
            draw_metric_col(&mut img, 1, "kpi_low", &lo_txt, th.gold, None);
            let mesghal = if c_val > 0.0 { fmt_num(c_val * 4.3318) } else { "--".to_string() };
            draw_metric_col(&mut img, 2, "kpi_mesghal", &mesghal, ink, None);
        }
        _ => {
            draw_metric_col(&mut img, 0, "kpi_low", &lo_txt, ink, None);
            draw_metric_col(&mut img, 1, "kpi_high", &hi_txt, ink, None);
            draw_metric_col(&mut img, 2, "kpi_trend", "", ink_soft, Some(trend_sprite));
        }
    }

    // ── LAYER 7: ONE Calm, Spacious Sparkline Chart Panel (x=92..1444, y=580..896) ──
    let (cy0, cy1) = (580.0f32, 896.0f32);
    fill_rounded_rect_over(
        &mut img,
        lx,
        cy0,
        rx,
        cy1,
        22.0,
        th.surf,
        0.70,
        Some((th.gold, 0.25, 1.2)),
    );

    let (gx0, gy0, gx1, gy1) = (lx + 34.0, cy0 + 42.0, rx - 178.0, cy1 - 64.0);
    let gw = gx1 - gx0;
    let gh = gy1 - gy0;

    let c_min = pts.iter().cloned().fold(f64::INFINITY, f64::min);
    let c_max = pts.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let raw_span = (c_max - c_min).max(1e-9);
    let padv = raw_span * 0.14;
    let mn2 = c_min - padv;
    let mx2 = c_max + padv;
    let span2 = (mx2 - mn2).max(1e-9);

    // Only 3 quiet horizontal dotted gridlines + calm right-aligned price labels
    for step in 0..3 {
        let frac = step as f32 / 2.0;
        let yy = gy0 + gh * frac;
        let mut dx = gx0;
        while dx < gx1 + 12.0 {
            draw_line_aa(&mut img, dx, yy, (dx + 5.0).min(gx1 + 12.0), yy, 1.0, [255, 255, 255], 0.10);
            dx += 14.0;
        }
        let val_l = mx2 - span2 * frac as f64;
        let lab = if is_toman { fmt_num(val_l) } else { format!("${}", fmt_num(val_l)) };
        let lw = measure_smooth_text(&lab, 16.5);
        draw_smooth_text(&mut img, &lab, (rx - 28.0 - lw).round() as i32, cap_center_y(yy, 16.5), 16.5, mut_c, 0.90);
    }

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
        let norm = ((v - mn2) / span2).clamp(0.0, 1.0) as f32;
        gy1 - norm * gh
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
                blend_px(&mut img, fill_x, yi, th.acc, 0.28 * fade.powf(1.65));
            }
        }
        draw_line_aa(&mut img, prev.0, prev.1, xi as f32, py, 8.8, th.acc, 0.22);
        draw_line_aa(&mut img, prev.0, prev.1, xi as f32, py, 3.6, th.acc, 1.0);
        prev = (xi as f32, py);
        xi += step_x;
    }

    // Single serene live beacon at right tip (no extra clutter dots along the curve!)
    let (ex, ey) = (gx1, sample_at(1.0));
    fill_circle_aa(&mut img, ex, ey, 19.0, th.acc, 0.28);
    fill_circle_aa(&mut img, ex, ey, 9.5, [255, 255, 255], 1.0);
    fill_circle_aa(&mut img, ex, ey, 5.6, th.acc, 1.0);

    // Minimal X-axis labels
    for (frac, lbl) in [(0.0f32, "-24h"), (0.33, "-16h"), (0.66, "-8h")] {
        let xx = gx0 + gw * frac;
        let lw = measure_smooth_text(lbl, 15.5);
        let tx = if frac == 0.0 { xx } else { xx - lw * 0.5 };
        draw_smooth_text(&mut img, lbl, tx.round() as i32, cap_center_y(gy1 + 30.0, 15.5), 15.5, mut_c, 0.88);
    }
    let now_w = measure_smooth_text("LIVE", 15.5);
    draw_smooth_text(&mut img, "LIVE", (gx1 - now_w * 0.5).round() as i32, cap_center_y(gy1 + 30.0, 15.5), 15.5, th.acc, 0.96);

    // ── LAYER 8: Refined Minimalist 1-Line Footer (y = 936, ZERO bottom boxes!) ──
    let fy_mid = 936.0f32;
    let fsz = 17.5f32;
    let fy = cap_center_y(fy_mid, fsz);

    // Left: single quiet quick-convert equivalence
    if c_val > 0.0 {
        let q_left = if matches!(s_sym.as_str(), "USD" | "USDT") {
            let (cn, u_opt) = fmt_compact_fa_unit(c_val * 100.0);
            let suf = match u_opt {
                Some("word_billion") => "B",
                Some("word_million") => "M",
                _ => "",
            };
            format!("100 {} = {}{} IRT", s_sym, cn, suf)
        } else if s_sym == "GOLD18" {
            let (cn, u_opt) = fmt_compact_fa_unit(c_val * 4.3318);
            let suf = match u_opt {
                Some("word_billion") => "B",
                Some("word_million") => "M",
                _ => "",
            };
            format!("1 Mesghal = {}{} IRT", cn, suf)
        } else {
            let q = 100.0 / c_val;
            let qs = if q >= 100.0 {
                format!("{:.0}", q)
            } else if q >= 10.0 {
                format!("{:.1}", q)
            } else if q >= 1.0 {
                format!("{:.2}", q)
            } else {
                format!("{:.4}", q)
            };
            format!("$100 = {} {}", qs, s_sym)
        };
        draw_smooth_text(&mut img, &q_left, lx as i32, fy, fsz, mut_c, 0.90);
    }

    // Center: Bot handle in soft antique gold
    let raw_bu = bot_user.trim().trim_start_matches('@');
    let bot_handle = if raw_bu.is_empty() {
        format!("@{}", crate::config::BOT1_USERNAME)
    } else {
        format!("@{}", raw_bu)
    };
    let bsz = 19.5f32;
    let bw = measure_smooth_text(&bot_handle, bsz);
    draw_smooth_text(&mut img, &bot_handle, (CARD_W as f32 * 0.5 - bw * 0.5).round() as i32, cap_center_y(fy_mid, bsz), bsz, th.gold, 0.96);

    // Right: Quiet command hint ("دستور: قیمت" + SYM)
    let (_, cmd_h) = sprite_dims("cmd_prefix", 0.68).unwrap_or((90.0, 20.0));
    let cmd_lx = draw_persian_sprite(
        &mut img,
        "cmd_prefix",
        rxi,
        (fy_mid - cmd_h * 0.5).round() as i32,
        0.68,
        mut_c,
        0.90,
    )
    .unwrap_or(rxi - 110);
    let sym_w = measure_smooth_text(&s_sym, fsz);
    draw_smooth_text(&mut img, &s_sym, (cmd_lx as f32 - 8.0 - sym_w).round() as i32, fy, fsz, th.gold, 0.92);

    // Encode crisp 24-bit RGB PNG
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
        let mut snap = MarketSnapshot {
            usd_free_irt: 82_000.0,
            usdt_irt: 85_000.0,
            gold18_irt: 4_800_000.0,
            ..MarketSnapshot::default()
        };
        snap.coins_usd.insert("PAXG".to_string(), 2_700.0);
        let sb = compute_spread_bubble(&snap);
        assert_eq!(sb.spread_toman, 3_000.0);
        assert!(sb.intrinsic > 0.0);
        assert_eq!(sb.bubble_toman, sb.gold18 - sb.intrinsic);

        // Multi-Era Persian Heritage theme distinctness checks across all 8 Iranian historical eras
        let t_usd = coin_theme("USD");
        let t_usdt = coin_theme("USDT");
        assert_ne!(t_usd.era_key, t_usdt.era_key);
        assert_ne!(t_usd.base, t_usdt.base);
        assert_ne!(t_usd.acc, t_usdt.acc);
        let t_gold = coin_theme("GOLD18");
        let t_paxg = coin_theme("PAXG");
        assert_ne!(t_gold.era_key, t_paxg.era_key);
        assert_ne!(t_gold.base, t_paxg.base);
        assert_ne!(t_gold.surf, t_paxg.surf);
        assert_ne!(t_gold.coin_face, t_paxg.coin_face);
        assert_ne!(t_gold.acc, t_paxg.acc);
        // Verify all 8 Iranian historical eras appear across the 8 primary currencies
        let primary_eras: std::collections::HashSet<&str> =
            ["USD", "USDT", "GOLD18", "PAXG", "BTC", "ETH", "SOL", "TON"]
                .iter()
                .map(|s| coin_theme(s).era_key)
                .collect();
        assert_eq!(primary_eras.len(), 8, "all 8 Iranian historical eras must be represented!");

        let mut seen = std::collections::HashSet::new();
        for (sym, cur, chg) in [
            ("USD", 86_450.0, 1.42),
            ("USDT", 87_470.0, 0.95),
            ("GOLD18", 6_485_000.0, 2.34),
            ("PAXG", 2_742.50, 0.84),
            ("BTC", 96_420.0, 3.18),
            ("ETH", 3_428.5, -1.26),
            ("SOL", 214.80, 4.65),
            ("TON", 5.84, -0.68),
            ("BNB", 698.40, 2.15),
            ("TRX", 0.2374, -1.49),
            ("DOGE", 0.3842, 7.62),
            ("XRP", 2.4180, -2.35),
            ("ADA", 1.0840, 3.12),
        ] {
            let pts: Vec<f64> = (0..24)
                .map(|i| {
                    let wave = (i as f64 * 0.55).sin() * cur * 0.008;
                    let drift = (i as f64 - 23.0) * cur * if chg >= 0.0 { 0.0012 } else { -0.0008 };
                    (cur + drift + wave).max(cur * 0.5)
                })
                .collect();
            let extra = match sym {
                "USD" => Some(("VS USDT", "+1.18%")),
                "USDT" => Some(("VS USD", "+1.18%")),
                "GOLD18" => Some(("BUBBLE", "+2.85%")),
                _ => None,
            };
            let png = render_price_card_png_ex(sym, &pts, chg, Some(cur), Some(cur * 1.012), Some(cur * 0.975), extra).unwrap();
            assert!(png.starts_with(b"\x89PNG"));
            assert!(png.len() > 80_000, "{} card too small: {}", sym, png.len());
            let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap();
            assert_eq!(decoded.width(), 1536, "{} wrong width", sym);
            assert_eq!(decoded.height(), 1024, "{} wrong height", sym);
            assert_eq!(decoded.color(), image::ColorType::Rgb8, "{} expected RGB8 PNG", sym);
            assert!(seen.insert(png.clone()), "{} card collided with another coin!", sym);
            if let Ok(dir) = std::env::var("DUMP_CARDS_DIR") {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(format!("{}/rs_{}.png", dir, sym), &png);
            }
        }

        // Dynamic bot_user handle must produce distinct bytes (Bot 1 vs Bot 2)
        let sample_pts = [80_000.0, 81_000.0, 80_500.0, 82_000.0, 82_800.0];
        let bot1 = render_price_card_png_for_bot("USD", &sample_pts, 1.5, Some(82_800.0), Some(83_100.0), Some(79_900.0), None, "Game_iran_amir_bot").unwrap();
        let bot2 = render_price_card_png_for_bot("USD", &sample_pts, 1.5, Some(82_800.0), Some(83_100.0), Some(79_900.0), None, "Amirtools_app").unwrap();
        assert_ne!(bot1, bot2, "bot_user footer handle did not change rendered PNG!");
        if let Ok(dir) = std::env::var("DUMP_CARDS_DIR") {
            let _ = std::fs::write(format!("{}/rs_USD_bot2.png", dir), &bot2);
        }
    }
}
