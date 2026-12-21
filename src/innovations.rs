//! Innovative everyday Persian utilities & network/web helpers:
//! - Bill Splitter (`/split`) & Loan Installment Calculator (`/loan`)
//! - Unit Converter (including Iranian `جریب = 1000 m²`!)
//! - Safe Jalali ↔ Gregorian Date Converter & Today briefing
//! - Daily Digest (`/digest`: Jalali date, Tehran weather, market, bubble, RSS news, reminders & alerts)
//! - Secure Password, SHA-256 Hash, Abjad, Base64, QR PNG, Weather, IP/DNS/Port/Wiki, Null-safe RSS News
//! - Fal Hafez, Jokes, Facts, Quotes, Riddles & Safe Math Evaluator

use crate::db::Store;
use crate::market::{compute_spread_bubble, fetch_market_snapshot, fmt_num};
use crate::security::validate_safe_external_url;
use crate::tg::html_escape;
use anyhow::Result;
use chrono::{Datelike, FixedOffset, Utc};
use image::Luma;
use qrcode::QrCode;
use rand::Rng;
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Cursor;
use std::sync::OnceLock;
use std::time::Duration;

pub fn normalize_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '۰' | '٠' => '0',
            '۱' | '١' => '1',
            '۲' | '٢' => '2',
            '۳' | '٣' => '3',
            '۴' | '٤' => '4',
            '۵' | '٥' => '5',
            '۶' | '٦' => '6',
            '۷' | '٧' => '7',
            '۸' | '٨' => '8',
            '۹' | '٩' => '9',
            '٫' => '.',
            '٬' => ',',
            other => other,
        })
        .collect()
}

pub fn parse_num_fa(s: &str) -> Option<f64> {
    normalize_digits(s).replace(',', "").trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

pub fn calc_bill_split(total_toman: f64, people: usize) -> (i64, usize, i64, i64) {
    let n = people.max(1);
    let total = total_toman.round() as i64;
    let each = (total_toman / n as f64).round() as i64;
    let rem = total - each * n as i64;
    (total, n, each, rem)
}

pub fn calc_loan_installment(principal: f64, annual_rate_pct: f64, months: usize) -> (i64, i64, i64) {
    let m = months.max(1);
    let r = (annual_rate_pct / 100.0) / 12.0;
    let monthly = if r <= 0.0 {
        principal / m as f64
    } else {
        let pow = (1.0 + r).powi(m as i32);
        principal * (r * pow) / (pow - 1.0)
    };
    let total = monthly * m as f64;
    (monthly.round() as i64, total.round() as i64, (total - principal).round() as i64)
}

pub fn convert_unit(value: f64, from_u: &str, to_u: &str) -> Option<f64> {
    let norm = |u: &str| match u.trim().to_lowercase().as_str() {
        "m" | "متر" => ("len", 1.0),
        "cm" | "سانت" | "سانتی‌متر" => ("len", 0.01),
        "km" | "کیلومتر" => ("len", 1000.0),
        "mi" | "مایل" => ("len", 1609.344),
        "ft" | "فوت" => ("len", 0.3048),
        "kg" | "کیلو" | "کیلوگرم" => ("mass", 1.0),
        "g" | "گرم" => ("mass", 0.001),
        "lb" | "پوند" => ("mass", 0.45359237),
        "m2" | "مترمربع" | "m²" => ("area", 1.0),
        "jarib" | "جریب" => ("area", 1000.0), // exact Iranian jarib = 1000 m²
        "hectare" | "هکتار" | "ha" => ("area", 10_000.0),
        "km2" | "km²" => ("area", 1_000_000.0),
        _ => ("", 0.0),
    };
    let (c1, f1) = norm(from_u);
    let (c2, f2) = norm(to_u);
    if c1.is_empty() || c1 != c2 || f2 == 0.0 {
        return None;
    }
    Some(value * f1 / f2)
}

pub fn gregorian_to_jalali(gy: i32, gm: i32, gd: i32) -> (i32, i32, i32) {
    let g_d_m = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let gy2 = if gm > 2 { gy + 1 } else { gy };
    let mut days = 355666 + (365 * gy) + ((gy2 + 3) / 4) - ((gy2 + 99) / 100) + ((gy2 + 399) / 400)
        + gd + g_d_m[(gm - 1).clamp(0, 11) as usize];
    let mut jy = -1595 + (33 * (days / 12053));
    days %= 12053;
    jy += 4 * (days / 1461);
    days %= 1461;
    if days > 365 {
        jy += (days - 1) / 365;
        days = (days - 1) % 365;
    }
    let (jm, jd) = if days < 186 {
        (1 + days / 31, 1 + (days % 31))
    } else {
        (7 + (days - 186) / 30, 1 + ((days - 186) % 30))
    };
    (jy, jm, jd)
}

pub fn now_jalali_str() -> String {
    let tehran = FixedOffset::east_opt(3 * 3600 + 1800).unwrap();
    let now = Utc::now().with_timezone(&tehran);
    let (jy, jm, jd) = gregorian_to_jalali(now.year(), now.month() as i32, now.day() as i32);
    format!("{:04}/{:02}/{:02} — {}", jy, jm, jd, now.format("%H:%M"))
}

pub fn generate_password(len: usize) -> String {
    let n = len.clamp(8, 64);
    let alphabet = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*-_=+";
    let mut rng = rand::thread_rng();
    (0..n).map(|_| alphabet[rng.gen_range(0..alphabet.len())] as char).collect()
}

pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn abjad_calc(text: &str) -> String {
    let val = |c: char| -> i64 {
        match c {
            'ا' | 'آ' | 'أ' | 'إ' | 'ء' => 1, 'ب' | 'پ' => 2, 'ج' | 'چ' => 3, 'د' => 4,
            'ه' | 'ة' => 5, 'و' => 6, 'ز' | 'ژ' => 7, 'ح' => 8, 'ط' => 9, 'ی' | 'ي' | 'ئ' => 10,
            'ک' | 'ك' | 'گ' => 20, 'ل' => 30, 'م' => 40, 'ن' => 50, 'س' => 60, 'ع' => 70,
            'ف' => 80, 'ص' => 90, 'ق' => 100, 'ر' => 200, 'ش' => 300, 'ت' => 400, 'ث' => 500,
            'خ' => 600, 'ذ' => 700, 'ض' => 800, 'ظ' => 900, 'غ' => 1000, _ => 0,
        }
    };
    let total: i64 = text.chars().map(val).sum();
    format!("🔢 <b>محاسبه ابجد کبیر</b>\n\n📝 عبارت: <code>{}</code>\n✨ مجموع ابجد: <b>{}</b>", html_escape(text), total)
}

pub fn make_qr_png(content: &str) -> Result<Vec<u8>> {
    let code = QrCode::new(content.as_bytes())?;
    let img = code.render::<Luma<u8>>().min_dimensions(480, 480).build();
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma8(img).write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

pub fn eval_safe_math(expr: &str) -> Result<f64> {
    let cleaned = normalize_digits(expr).replace(['×', 'x', 'X'], "*").replace('÷', "/").replace(' ', "");
    if cleaned.is_empty() || cleaned.len() > 160 {
        anyhow::bail!("invalid expression");
    }
    if !cleaned.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '*' | '/' | '(' | ')' | '.')) {
        anyhow::bail!("unsupported characters");
    }
    let bytes = cleaned.as_bytes();
    let mut pos = 0usize;
    fn parse_expr(b: &[u8], p: &mut usize) -> Result<f64> {
        let mut v = parse_term(b, p)?;
        while *p < b.len() && (b[*p] == b'+' || b[*p] == b'-') {
            let op = b[*p];
            *p += 1;
            let rhs = parse_term(b, p)?;
            v = if op == b'+' { v + rhs } else { v - rhs };
        }
        Ok(v)
    }
    fn parse_term(b: &[u8], p: &mut usize) -> Result<f64> {
        let mut v = parse_factor(b, p)?;
        while *p < b.len() && (b[*p] == b'*' || b[*p] == b'/') {
            let op = b[*p];
            *p += 1;
            let rhs = parse_factor(b, p)?;
            if op == b'/' {
                if rhs == 0.0 { anyhow::bail!("division by zero"); }
                v /= rhs;
            } else {
                v *= rhs;
            }
        }
        Ok(v)
    }
    fn parse_factor(b: &[u8], p: &mut usize) -> Result<f64> {
        if *p < b.len() && b[*p] == b'-' {
            *p += 1;
            return Ok(-parse_factor(b, p)?);
        }
        if *p < b.len() && b[*p] == b'(' {
            *p += 1;
            let v = parse_expr(b, p)?;
            if *p >= b.len() || b[*p] != b')' { anyhow::bail!("unclosed '('"); }
            *p += 1;
            return Ok(v);
        }
        let start = *p;
        while *p < b.len() && (b[*p].is_ascii_digit() || b[*p] == b'.') {
            *p += 1;
        }
        if start == *p { anyhow::bail!("number expected"); }
        let s = std::str::from_utf8(&b[start..*p])?;
        Ok(s.parse::<f64>()?)
    }
    let val = parse_expr(bytes, &mut pos)?;
    if pos != bytes.len() || !val.is_finite() {
        anyhow::bail!("invalid math");
    }
    Ok(val)
}

pub async fn weather_report(http: &reqwest::Client, city: &str) -> String {
    let q = urlencoding::encode(city.trim());
    let geo_url = format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=fa", q);
    let Ok(gr) = http.get(&geo_url).timeout(Duration::from_secs(7)).send().await else {
        return "⚠️ سرویس هواشناسی الان در دسترس نیست.".to_string();
    };
    let Ok(gj) = gr.json::<Value>().await else {
        return "⚠️ شهر مورد نظر پیدا نشد.".to_string();
    };
    let Some(first) = gj.get("results").and_then(|v| v.as_array()).and_then(|a| a.first()) else {
        return "⚠️ شهری با این نام پیدا نشد.".to_string();
    };
    let lat = first.get("latitude").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let lon = first.get("longitude").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let name = first.get("name").and_then(|v| v.as_str()).unwrap_or(city);
    let w_url = format!("https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&current_weather=true", lat, lon);
    if let Ok(wr) = http.get(&w_url).timeout(Duration::from_secs(7)).send().await {
        if let Ok(wj) = wr.json::<Value>().await {
            if let Some(cw) = wj.get("current_weather") {
                let temp = cw.get("temperature").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let wind = cw.get("windspeed").and_then(|v| v.as_f64()).unwrap_or(0.0);
                return format!(
                    "🌤 <b>آب‌وهوای {}</b>\n\n🌡 دما: <b>{:.1}°C</b>\n💨 باد: <b>{:.1} km/h</b>",
                    html_escape(name), temp, wind
                );
            }
        }
    }
    "⚠️ دریافت وضعیت هوا ناموفق بود.".to_string()
}

pub async fn fetch_latest_news_text(http: &reqwest::Client, max_items: usize) -> String {
    static ITEM_RE: OnceLock<Regex> = OnceLock::new();
    static TITLE_RE: OnceLock<Regex> = OnceLock::new();
    let item_re = ITEM_RE.get_or_init(|| Regex::new(r"(?is)<item[^>]*>(.*?)</item>").unwrap());
    let title_re = TITLE_RE.get_or_init(|| Regex::new(r"(?is)<title[^>]*>(?:<!\[CDATA\[)?(.*?)(?:\]\]>)?</title>").unwrap());

    let feeds = ["https://digiato.com/feed", "https://www.zoomit.ir/feed/"];
    let mut lines = Vec::new();
    for url in feeds {
        if let Ok(r) = http.get(url).timeout(Duration::from_secs(6)).send().await {
            if let Ok(body) = r.text().await {
                for cap in item_re.captures_iter(&body).take(4) {
                    if let Some(t) = title_re.captures(&cap[1]).and_then(|c| c.get(1)) {
                        let clean = t.as_str().trim();
                        if !clean.is_empty() {
                            lines.push(format!("• {}", html_escape(&clean.chars().take(120).collect::<String>())));
                        }
                    }
                    if lines.len() >= max_items {
                        break;
                    }
                }
            }
        }
        if lines.len() >= max_items {
            break;
        }
    }
    lines.join("\n")
}

pub async fn ip_lookup(http: &reqwest::Client, target: &str, is_admin: bool, shield_on: bool) -> String {
    let t = target.trim();
    if !is_admin && shield_on {
        if validate_safe_external_url(&format!("http://{}", t), false, true).is_err() {
            return "🛡 استعلام آی‌پی‌های داخلی مجاز نیست.".to_string();
        }
    }
    let url = format!("http://ip-api.com/json/{}?lang=fa", urlencoding::encode(t));
    let Ok(r) = http.get(&url).timeout(Duration::from_secs(7)).send().await else {
        return "⚠️ سرویس استعلام IP در دسترس نیست.".to_string();
    };
    let Ok(j) = r.json::<Value>().await else {
        return "⚠️ پاسخ نامعتبر.".to_string();
    };
    if j.get("status").and_then(|v| v.as_str()) != Some("success") {
        return "⚠️ اطلاعاتی برای این آدرس یافت نشد.".to_string();
    }
    format!(
        "🌐 <b>اطلاعات آدرس <code>{}</code></b>\n• کشور: {}\n• شهر: {}\n• سرویس‌دهنده: {}",
        html_escape(j.get("query").and_then(|v| v.as_str()).unwrap_or(t)),
        html_escape(j.get("country").and_then(|v| v.as_str()).unwrap_or("-")),
        html_escape(j.get("city").and_then(|v| v.as_str()).unwrap_or("-")),
        html_escape(j.get("isp").and_then(|v| v.as_str()).unwrap_or("-")),
    )
}

pub async fn wikipedia_summary(http: &reqwest::Client, term: &str) -> String {
    let enc = urlencoding::encode(term.trim());
    let url = format!("https://fa.wikipedia.org/api/rest_v1/page/summary/{}", enc);
    if let Ok(r) = http.get(&url).timeout(Duration::from_secs(7)).send().await {
        if r.status().is_success() {
            if let Ok(j) = r.json::<Value>().await {
                if let Some(ext) = j.get("extract").and_then(|v| v.as_str()) {
                    return format!("📚 <b>{}</b>\n\n{}", html_escape(j.get("title").and_then(|v| v.as_str()).unwrap_or(term)), html_escape(ext));
                }
            }
        }
    }
    "📚 مقاله‌ای با این عنوان پیدا نشد.".to_string()
}

pub async fn build_daily_digest(http: &reqwest::Client, store: &Store, uid: i64) -> String {
    let snap = fetch_market_snapshot(http).await;
    let sb = compute_spread_bubble(&snap);
    let weather = weather_report(http, "Tehran").await;
    let news = fetch_latest_news_text(http, 3).await;
    let rems = store.count_pending_reminders(uid);
    let alerts = store.list_active_price_alerts(Some(uid)).len();

    let mut out = format!("🗞 <b>خلاصه هوشمند امروز</b>\n📅 {}\n\n", now_jalali_str());
    out.push_str("💹 <b>نبض بازار:</b>\n");
    if sb.usd_free > 0.0 { out.push_str(&format!("• دلار آزاد: <code>{}</code> تومان\n", fmt_num(sb.usd_free))); }
    if sb.usdt > 0.0 { out.push_str(&format!("• تتر: <code>{}</code> تومان\n", fmt_num(sb.usdt))); }
    if sb.gold18 > 0.0 { out.push_str(&format!("• طلای ۱۸: <code>{}</code> تومان\n", fmt_num(sb.gold18))); }
    if sb.bubble_toman != 0.0 {
        let sg = if sb.bubble_toman >= 0.0 { "+" } else { "" };
        out.push_str(&format!("• حباب طلای ۱۸: <code>{}{}</code> ({}{:.1}%)\n", sg, fmt_num(sb.bubble_toman), sg, sb.bubble_pct));
    }
    if let Some(btc) = snap.coins_usd.get("BTC") {
        out.push_str(&format!("• بیت‌کوین: <code>${}</code>\n", fmt_num(*btc)));
    }
    out.push_str(&format!("\n{}\n", weather));
    if !news.is_empty() {
        out.push_str(&format!("\n📰 <b>اخبار فناوری:</b>\n{}\n", news));
    }
    out.push_str(&format!("\n📌 یادآورهای در انتظار: <b>{}</b>  |  🔔 هشدارهای قیمت فعال: <b>{}</b>", rems, alerts));
    out
}

pub fn hafez_fal() -> String {
    const FALS: &[(&str, &str)] = &[
        ("الا یا ایها الساقی ادر کاساً و ناولها\nکه عشق آسان نمود اول ولی افتاد مشکل‌ها", "گشایشی نزدیک در راه است؛ با صبر و توکل مسیر هموار می‌شود."),
        ("مژده ای دل که مسیحا نفسی می‌آید\nکه ز انفاس خوشش بوی کسی می‌آید", "خبر خوشی به‌زودی به شما می‌رسد؛ امیدتان را حفظ کنید."),
        ("یوسف گمگشته بازآید به کنعان غم مخور\nکلبه احزان شود روزی گلستان غم مخور", "دوران نگرانی می‌گذرد و روزگار به کام شما خواهد چرخید."),
        ("درخت دوستی بنشان که کام دل به بار آرد\nنهال دشمنی برکن که رنج بی‌شمار آرد", "با مهربانی و همدلی، بهترین نتیجه را در کار و روابط می‌گیرید."),
    ];
    let (poem, tabir) = FALS[rand::thread_rng().gen_range(0..FALS.len())];
    format!("📜 <b>فال حافظ</b>\n\n<i>{}</i>\n\n🔮 <b>تعبیر:</b> {}", html_escape(poem), html_escape(tabir))
}

pub fn persian_joke() -> &'static str {
    const ITEMS: &[&str] = &[
        "😄 به برنامه‌نویس گفتن برو یه نون بخر، اگه تخم‌مرغ داشت ۶ تا بیار. برگشت ۶ تا نون آورد گفت تخم‌مرغ داشت!",
        "😄 فرق آدم عادی و برنامه‌نویس اینه که وقتی همه چیز درست کار می‌کنه، برنامه‌نویس مشکوک می‌شه!",
        "😄 از یه نفر پرسیدن رمزت چیه؟ گفت ۱۲۳۴۵۶. گفتن امن نیست! گفت نگران نباش، فارسی تایپ کردم!",
    ];
    ITEMS[rand::thread_rng().gen_range(0..ITEMS.len())]
}

pub fn persian_quote() -> &'static str {
    const ITEMS: &[&str] = &[
        "✨ «بنی‌آدم اعضای یک پیکرند — سعدی»",
        "✨ «بهترین زمان برای کاشتن درخت بیست سال پیش بود؛ دومین زمان بهتر امروز است.»",
        "✨ «کار بزرگ از قدم‌های کوچک و پیوسته ساخته می‌شود.»",
    ];
    ITEMS[rand::thread_rng().gen_range(0..ITEMS.len())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bill_split_loan_unit_math() {
        assert_eq!(calc_bill_split(1_000_000.0, 4), (1_000_000, 4, 250_000, 0));
        let (m, _t, i) = calc_loan_installment(120_000_000.0, 0.0, 12);
        assert_eq!(m, 10_000_000);
        assert_eq!(i, 0);
        assert_eq!(convert_unit(1.0, "جریب", "m2"), Some(1000.0));
        assert_eq!(eval_safe_math("(2+3)*۴").unwrap(), 20.0);
        assert!(eval_safe_math("1/0").is_err());
        assert_eq!(gregorian_to_jalali(2025, 3, 21), (1404, 1, 1));
    }
}
