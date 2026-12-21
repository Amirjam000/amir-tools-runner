//! Embedded Achaemenid palace & matte banknote/currency banner assets for Rust v7.4.0.
//!
//! Zero external runtime dependencies: all 29 JPEG/PNG assets under `assets/banners/`
//! are compiled into the binary via `include_bytes!`, decoded lazily once into
//! `OnceLock` caches, and composited via exact Porter-Duff src-over blending.
//! Smooth anti-aliased digits/ASCII and pre-shaped Persian RTL labels are blitted
//! from `ui_atlas.png` using exact bounding boxes from `crate::banner_atlas_meta`.

use crate::banner_atlas_meta::{
    GlyphRect, SpriteRect, ATLAS_FONT_PX, ATLAS_H, ATLAS_H_REF, ATLAS_W, GLYPHS, SPRITES,
};
use image::imageops::FilterType;
use image::{GrayImage, ImageFormat, RgbaImage};
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

pub const CARD_W: u32 = 1536;
pub const CARD_H: u32 = 1024;
pub const FARAVAHAR_W: u32 = 348;
pub const FARAVAHAR_H: u32 = 163;
pub const COIN_SPRITE_PX: u32 = 264;

// --- Embedded matte currency/banknote/vault background plates (13 JPEGs) ---
const BG_USD: &[u8] = include_bytes!("../assets/banners/bg_USD.jpg");
const BG_USDT: &[u8] = include_bytes!("../assets/banners/bg_USDT.jpg");
const BG_GOLD18: &[u8] = include_bytes!("../assets/banners/bg_GOLD18.jpg");
const BG_PAXG: &[u8] = include_bytes!("../assets/banners/bg_PAXG.jpg");
const BG_BTC: &[u8] = include_bytes!("../assets/banners/bg_BTC.jpg");
const BG_ETH: &[u8] = include_bytes!("../assets/banners/bg_ETH.jpg");
const BG_SOL: &[u8] = include_bytes!("../assets/banners/bg_SOL.jpg");
const BG_TON: &[u8] = include_bytes!("../assets/banners/bg_TON.jpg");
const BG_BNB: &[u8] = include_bytes!("../assets/banners/bg_BNB.jpg");
const BG_TRX: &[u8] = include_bytes!("../assets/banners/bg_TRX.jpg");
const BG_DOGE: &[u8] = include_bytes!("../assets/banners/bg_DOGE.jpg");
const BG_XRP: &[u8] = include_bytes!("../assets/banners/bg_XRP.jpg");
const BG_GENERIC: &[u8] = include_bytes!("../assets/banners/bg_GENERIC.jpg");

// --- Embedded Achaemenid architectural frames (2 indexed P+tRNS PNGs) ---
const FRAME_DARK: &[u8] = include_bytes!("../assets/banners/frame_dark.png");
const FRAME_LIGHT: &[u8] = include_bytes!("../assets/banners/frame_light.png");

// --- Embedded sculpted 3D Faravahar crest (RGBA PNG) ---
const FARAVAHAR_GOLD: &[u8] = include_bytes!("../assets/banners/faravahar_gold.png");

// --- Embedded 3D studio PBR coin medallions (12 indexed P+tRNS PNGs) ---
const COIN_USD: &[u8] = include_bytes!("../assets/banners/coin_USD.png");
const COIN_USDT: &[u8] = include_bytes!("../assets/banners/coin_USDT.png");
const COIN_GOLD18: &[u8] = include_bytes!("../assets/banners/coin_GOLD18.png");
const COIN_PAXG: &[u8] = include_bytes!("../assets/banners/coin_PAXG.png");
const COIN_BTC: &[u8] = include_bytes!("../assets/banners/coin_BTC.png");
const COIN_ETH: &[u8] = include_bytes!("../assets/banners/coin_ETH.png");
const COIN_SOL: &[u8] = include_bytes!("../assets/banners/coin_SOL.png");
const COIN_TON: &[u8] = include_bytes!("../assets/banners/coin_TON.png");
const COIN_BNB: &[u8] = include_bytes!("../assets/banners/coin_BNB.png");
const COIN_TRX: &[u8] = include_bytes!("../assets/banners/coin_TRX.png");
const COIN_DOGE: &[u8] = include_bytes!("../assets/banners/coin_DOGE.png");
const COIN_XRP: &[u8] = include_bytes!("../assets/banners/coin_XRP.png");

// --- Embedded Vazirmatn-Bold + RTL Persian alpha mask atlas (L-mode PNG) ---
const UI_ATLAS: &[u8] = include_bytes!("../assets/banners/ui_atlas.png");

fn decode_rgba(bytes: &[u8], fmt: ImageFormat) -> RgbaImage {
    image::load_from_memory_with_format(bytes, fmt)
        .expect("embedded banner asset must decode")
        .to_rgba8()
}

fn decode_bg_scaled(bytes: &[u8]) -> RgbaImage {
    let raw = decode_rgba(bytes, ImageFormat::Jpeg);
    if raw.width() == CARD_W && raw.height() == CARD_H {
        raw
    } else {
        image::imageops::resize(&raw, CARD_W, CARD_H, FilterType::Triangle)
    }
}

fn decode_coin_scaled(bytes: &[u8]) -> RgbaImage {
    let raw = decode_rgba(bytes, ImageFormat::Png);
    if raw.width() == COIN_SPRITE_PX && raw.height() == COIN_SPRITE_PX {
        raw
    } else {
        image::imageops::resize(&raw, COIN_SPRITE_PX, COIN_SPRITE_PX, FilterType::Lanczos3)
    }
}

fn bg_bytes_for(sym: &str) -> Option<&'static [u8]> {
    match sym {
        "USD" => Some(BG_USD),
        "USDT" => Some(BG_USDT),
        "GOLD18" => Some(BG_GOLD18),
        "PAXG" => Some(BG_PAXG),
        "BTC" => Some(BG_BTC),
        "ETH" => Some(BG_ETH),
        "SOL" => Some(BG_SOL),
        "TON" => Some(BG_TON),
        "BNB" => Some(BG_BNB),
        "TRX" => Some(BG_TRX),
        "DOGE" => Some(BG_DOGE),
        "XRP" => Some(BG_XRP),
        _ => None,
    }
}

fn coin_bytes_for(sym: &str) -> Option<&'static [u8]> {
    match sym {
        "USD" => Some(COIN_USD),
        "USDT" => Some(COIN_USDT),
        "GOLD18" => Some(COIN_GOLD18),
        "PAXG" => Some(COIN_PAXG),
        "BTC" => Some(COIN_BTC),
        "ETH" => Some(COIN_ETH),
        "SOL" => Some(COIN_SOL),
        "TON" => Some(COIN_TON),
        "BNB" => Some(COIN_BNB),
        "TRX" => Some(COIN_TRX),
        "DOGE" => Some(COIN_DOGE),
        "XRP" => Some(COIN_XRP),
        _ => None,
    }
}

fn bg_cache() -> &'static RwLock<HashMap<&'static str, RgbaImage>> {
    static CACHE: OnceLock<RwLock<HashMap<&'static str, RgbaImage>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn coin_cache() -> &'static RwLock<HashMap<&'static str, &'static RgbaImage>> {
    static CACHE: OnceLock<RwLock<HashMap<&'static str, &'static RgbaImage>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn known_key(sym: &str) -> Option<&'static str> {
    match sym {
        "USD" => Some("USD"),
        "USDT" => Some("USDT"),
        "GOLD18" => Some("GOLD18"),
        "PAXG" => Some("PAXG"),
        "BTC" => Some("BTC"),
        "ETH" => Some("ETH"),
        "SOL" => Some("SOL"),
        "TON" => Some("TON"),
        "BNB" => Some("BNB"),
        "TRX" => Some("TRX"),
        "DOGE" => Some("DOGE"),
        "XRP" => Some("XRP"),
        _ => None,
    }
}

/// Returns a `1536×1024` matte currency/banknote/vault plate.
/// Dedicated symbols return their exact cached baked plate; remaining symbols
/// softly tint `bg_GENERIC.jpg` toward `accent` so every coin stays distinct.
pub fn bg_plate(sym: &str, accent: [u8; 3]) -> RgbaImage {
    let up = sym.to_uppercase();
    if let Some(key) = known_key(&up) {
        if let Ok(r) = bg_cache().read() {
            if let Some(im) = r.get(key) {
                return im.clone();
            }
        }
        let decoded = decode_bg_scaled(bg_bytes_for(key).expect("known bg key"));
        if let Ok(mut w) = bg_cache().write() {
            w.entry(key).or_insert_with(|| decoded.clone());
        }
        return decoded;
    }

    static GENERIC_BASE: OnceLock<RgbaImage> = OnceLock::new();
    let base = GENERIC_BASE.get_or_init(|| decode_bg_scaled(BG_GENERIC));
    let mut out = base.clone();
    let ar = accent[0] as f32;
    let ag = accent[1] as f32;
    let ab = accent[2] as f32;
    let cw = CARD_W as f32;
    let ch = CARD_H as f32;
    for y in 0..CARD_H {
        let ny = y as f32 / ch - 0.42;
        for x in 0..CARD_W {
            let nx = x as f32 / cw - 0.52;
            let rad = (nx * nx * 1.15 + ny * ny * 1.55).sqrt().clamp(0.0, 1.0);
            let p = out.get_pixel_mut(x, y);
            let lum = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0;
            // Subtle accent glaze strongest in midtones + soft radial studio wash.
            let glaze = (0.24 + (1.0 - rad) * 0.20) * (0.45 + 0.55 * lum);
            let tr = p[0] as f32 * (1.0 - glaze) + (ar * (0.42 + 0.85 * lum)) * glaze;
            let tg = p[1] as f32 * (1.0 - glaze) + (ag * (0.42 + 0.85 * lum)) * glaze;
            let tb = p[2] as f32 * (1.0 - glaze) + (ab * (0.42 + 0.85 * lum)) * glaze;
            let vig = 1.0 - rad * rad * 0.22;
            p[0] = (tr * vig).clamp(0.0, 255.0) as u8;
            p[1] = (tg * vig).clamp(0.0, 255.0) as u8;
            p[2] = (tb * vig).clamp(0.0, 255.0) as u8;
            p[3] = 255;
        }
    }
    out
}

/// Returns the cached `1536×1024` Achaemenid architectural frame overlay.
pub fn frame_overlay(is_light: bool) -> &'static RgbaImage {
    static DARK: OnceLock<RgbaImage> = OnceLock::new();
    static LIGHT: OnceLock<RgbaImage> = OnceLock::new();
    if is_light {
        LIGHT.get_or_init(|| decode_rgba(FRAME_LIGHT, ImageFormat::Png))
    } else {
        DARK.get_or_init(|| decode_rgba(FRAME_DARK, ImageFormat::Png))
    }
}

/// Returns the cached `348×163` sculpted 3D metallic Faravahar crest.
pub fn faravahar() -> &'static RgbaImage {
    static CREST: OnceLock<RgbaImage> = OnceLock::new();
    CREST.get_or_init(|| {
        let raw = decode_rgba(FARAVAHAR_GOLD, ImageFormat::Png);
        image::imageops::resize(&raw, FARAVAHAR_W, FARAVAHAR_H, FilterType::Lanczos3)
    })
}

/// Returns the cached `264×264` studio PBR coin medallion sprite for top 12 symbols.
pub fn coin_sprite(sym: &str) -> Option<&'static RgbaImage> {
    let key = known_key(&sym.to_uppercase())?;
    if let Ok(r) = coin_cache().read() {
        if let Some(im) = r.get(key) {
            return Some(*im);
        }
    }
    let bytes = coin_bytes_for(key)?;
    let mut w = coin_cache().write().ok()?;
    let entry = w.entry(key).or_insert_with(|| Box::leak(Box::new(decode_coin_scaled(bytes))));
    Some(*entry)
}

/// Returns the cached grayscale 8-bit `ui_atlas.png` alpha mask.
pub fn ui_atlas() -> &'static GrayImage {
    static ATLAS: OnceLock<GrayImage> = OnceLock::new();
    ATLAS.get_or_init(|| {
        let img = image::load_from_memory_with_format(UI_ATLAS, ImageFormat::Png)
            .expect("embedded ui_atlas.png must decode")
            .to_luma8();
        assert_eq!(img.dimensions(), (ATLAS_W, ATLAS_H), "ui_atlas.png dimension mismatch");
        assert!(ATLAS_H_REF > ATLAS_FONT_PX, "invalid atlas reference height");
        img
    })
}

#[inline]
pub fn blend_px_over(dst: &mut RgbaImage, x: i32, y: i32, col: [u8; 3], a: f32) {
    if a <= 0.0 || x < 0 || y < 0 || x >= dst.width() as i32 || y >= dst.height() as i32 {
        return;
    }
    let alpha = a.clamp(0.0, 1.0);
    let p = dst.get_pixel_mut(x as u32, y as u32);
    let da = p[3] as f32 / 255.0;
    if da >= 0.999 {
        let inv = 1.0 - alpha;
        p[0] = (p[0] as f32 * inv + col[0] as f32 * alpha).clamp(0.0, 255.0) as u8;
        p[1] = (p[1] as f32 * inv + col[1] as f32 * alpha).clamp(0.0, 255.0) as u8;
        p[2] = (p[2] as f32 * inv + col[2] as f32 * alpha).clamp(0.0, 255.0) as u8;
        p[3] = 255;
    } else {
        let out_a = alpha + da * (1.0 - alpha);
        if out_a > 1e-6 {
            let k = 1.0 / out_a;
            let k_dst = da * (1.0 - alpha);
            p[0] = ((col[0] as f32 * alpha + p[0] as f32 * k_dst) * k).clamp(0.0, 255.0) as u8;
            p[1] = ((col[1] as f32 * alpha + p[1] as f32 * k_dst) * k).clamp(0.0, 255.0) as u8;
            p[2] = ((col[2] as f32 * alpha + p[2] as f32 * k_dst) * k).clamp(0.0, 255.0) as u8;
            p[3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
        }
    }
}

/// Bounds-safe Porter-Duff src-over RGBA image compositor.
pub fn composite_alpha(dst: &mut RgbaImage, src: &RgbaImage, ox: i32, oy: i32, opacity: f32) {
    let op = opacity.clamp(0.0, 1.0);
    if op <= 0.0 {
        return;
    }
    let dw = dst.width() as i32;
    let dh = dst.height() as i32;
    let sw = src.width() as i32;
    let sh = src.height() as i32;

    let x_start = ox.max(0);
    let y_start = oy.max(0);
    let x_end = (ox + sw).min(dw);
    let y_end = (oy + sh).min(dh);

    for dy in y_start..y_end {
        let sy = (dy - oy) as u32;
        for dx in x_start..x_end {
            let sp = src.get_pixel((dx - ox) as u32, sy);
            if sp[3] == 0 {
                continue;
            }
            let a = (sp[3] as f32 / 255.0) * op;
            blend_px_over(dst, dx, dy, [sp[0], sp[1], sp[2]], a);
        }
    }
}

/// Bilinear-sampled grayscale alpha blitter clamped strictly inside `[sx..sx+sw, sy..sy+sh]`
/// so adjacent atlas cells never bleed into rendered glyphs or Persian sprites.
#[allow(clippy::too_many_arguments)]
pub fn composite_tinted_luma(
    dst: &mut RgbaImage,
    mask: &GrayImage,
    sx: u32,
    sy: u32,
    sw: u32,
    sh: u32,
    dx: i32,
    dy: i32,
    target_w: f32,
    target_h: f32,
    color: [u8; 3],
    alpha: f32,
) {
    if sw == 0 || sh == 0 || target_w <= 0.0 || target_h <= 0.0 || alpha <= 0.0 {
        return;
    }
    let mw = mask.width();
    let mh = mask.height();
    let x0 = (dx - 1).max(0);
    let y0 = (dy - 1).max(0);
    let x1 = ((dx as f32 + target_w).ceil() as i32 + 1).min(dst.width() as i32);
    let y1 = ((dy as f32 + target_h).ceil() as i32 + 1).min(dst.height() as i32);
    let scale_x = sw as f32 / target_w;
    let scale_y = sh as f32 / target_h;
    let sw_i = sw as i32;
    let sh_i = sh as i32;

    let sample = |ix: i32, iy: i32| -> f32 {
        if ix < 0 || iy < 0 || ix >= sw_i || iy >= sh_i {
            return 0.0;
        }
        let mx = sx + ix as u32;
        let my = sy + iy as u32;
        if mx >= mw || my >= mh {
            return 0.0;
        }
        mask.get_pixel(mx, my)[0] as f32 / 255.0
    };

    for py in y0..y1 {
        let v = ((py as f32 + 0.5) - dy as f32) * scale_y - 0.5;
        let iy0 = v.floor() as i32;
        let fy = v - iy0 as f32;
        let iy1 = iy0 + 1;
        for px in x0..x1 {
            let u = ((px as f32 + 0.5) - dx as f32) * scale_x - 0.5;
            let ix0 = u.floor() as i32;
            let fx = u - ix0 as f32;
            let ix1 = ix0 + 1;

            let a00 = sample(ix0, iy0);
            let a10 = sample(ix1, iy0);
            let a01 = sample(ix0, iy1);
            let a11 = sample(ix1, iy1);
            let top = a00 + (a10 - a00) * fx;
            let bot = a01 + (a11 - a01) * fx;
            let cov = top + (bot - top) * fy;
            if cov > 0.004 {
                blend_px_over(dst, px, py, color, cov * alpha);
            }
        }
    }
}

fn find_glyph(ch: char) -> Option<&'static GlyphRect> {
    static MAP: OnceLock<HashMap<char, &'static GlyphRect>> = OnceLock::new();
    let m = MAP.get_or_init(|| GLYPHS.iter().map(|g| (g.ch, g)).collect());
    m.get(&ch).copied()
}

fn find_sprite(key: &str) -> Option<&'static SpriteRect> {
    static MAP: OnceLock<HashMap<&'static str, &'static SpriteRect>> = OnceLock::new();
    let m = MAP.get_or_init(|| SPRITES.iter().map(|s| (s.key, s)).collect());
    m.get(key).copied()
}

/// Measures rendered width of `text` in pixels using `Vazirmatn-Bold` atlas metrics.
pub fn measure_smooth_text(text: &str, size_px: f32) -> f32 {
    let scale = size_px / ATLAS_FONT_PX;
    let mut w = 0.0f32;
    for ch in text.chars() {
        if let Some(g) = find_glyph(ch) {
            w += g.adv as f32 * scale;
        }
    }
    w
}

/// Converts a desired vertical center of uppercase/digit cap-height into top `y` for `draw_smooth_text`.
#[inline]
pub fn cap_center_y(center_y: f32, size_px: f32) -> i32 {
    // In `banner_atlas_meta.rs`, uppercase/digits span y_off=15..51 (center=33.0 at ATLAS_FONT_PX=48.0).
    (center_y - 33.0 * (size_px / ATLAS_FONT_PX)).round() as i32
}

/// Draws anti-aliased LTR text using `ui_atlas.png` glyphs and returns ending `x`.
pub fn draw_smooth_text(
    dst: &mut RgbaImage,
    text: &str,
    x: i32,
    y: i32,
    size_px: f32,
    color: [u8; 3],
    alpha: f32,
) -> i32 {
    let mask = ui_atlas();
    let scale = size_px / ATLAS_FONT_PX;
    let mut cx = x as f32;
    for ch in text.chars() {
        if let Some(g) = find_glyph(ch) {
            if ch != ' ' {
                let gx = cx.round() as i32;
                let gy = (y as f32 + g.y_off as f32 * scale).round() as i32;
                composite_tinted_luma(
                    dst,
                    mask,
                    g.x,
                    g.y,
                    g.w,
                    g.h,
                    gx,
                    gy,
                    g.w as f32 * scale,
                    g.h as f32 * scale,
                    color,
                    alpha,
                );
            }
            cx += g.adv as f32 * scale;
        }
    }
    cx.round() as i32
}

/// Draws `draw_smooth_text` with a soft offset drop shadow for crisp contrast over glass.
#[allow(clippy::too_many_arguments)]
pub fn draw_smooth_text_shadow(
    dst: &mut RgbaImage,
    text: &str,
    x: i32,
    y: i32,
    size_px: f32,
    color: [u8; 3],
    alpha: f32,
    shadow_col: [u8; 3],
    shadow_a: f32,
    dy_sh: i32,
) -> i32 {
    if shadow_a > 0.0 {
        let _ = draw_smooth_text(dst, text, x + 1, y + dy_sh, size_px, shadow_col, shadow_a);
    }
    draw_smooth_text(dst, text, x, y, size_px, color, alpha)
}

pub fn sprite_dims(key: &str, scale: f32) -> Option<(f32, f32)> {
    let s = find_sprite(key)?;
    Some((s.w as f32 * scale, s.h as f32 * scale))
}

/// Draws a pre-shaped RTL Persian sprite right-aligned to `right_x` with top at `y`.
/// Returns the drawn `left_x` coordinate for clean RTL chaining.
pub fn draw_persian_sprite(
    dst: &mut RgbaImage,
    key: &str,
    right_x: i32,
    y: i32,
    scale: f32,
    color: [u8; 3],
    alpha: f32,
) -> Option<i32> {
    let s = find_sprite(key)?;
    let tw = s.w as f32 * scale;
    let th = s.h as f32 * scale;
    let dx = (right_x as f32 - tw).round() as i32;
    composite_tinted_luma(dst, ui_atlas(), s.x, s.y, s.w, s.h, dx, y, tw, th, color, alpha);
    Some(dx)
}

/// Draws a pre-shaped RTL Persian sprite centered at `(cx, cy)`. Returns `(left_x, right_x)`.
pub fn draw_persian_sprite_centered(
    dst: &mut RgbaImage,
    key: &str,
    cx: i32,
    cy: i32,
    scale: f32,
    color: [u8; 3],
    alpha: f32,
) -> Option<(i32, i32)> {
    let s = find_sprite(key)?;
    let tw = s.w as f32 * scale;
    let th = s.h as f32 * scale;
    let dx = (cx as f32 - tw * 0.5).round() as i32;
    let dy = (cy as f32 - th * 0.5).round() as i32;
    composite_tinted_luma(dst, ui_atlas(), s.x, s.y, s.w, s.h, dx, dy, tw, th, color, alpha);
    Some((dx, (dx as f32 + tw).round() as i32))
}

/// Draws a subtle shadow + Persian RTL sprite right-aligned at `right_x`. Returns `left_x`.
#[allow(clippy::too_many_arguments)]
pub fn draw_persian_sprite_shadow(
    dst: &mut RgbaImage,
    key: &str,
    right_x: i32,
    y: i32,
    scale: f32,
    color: [u8; 3],
    alpha: f32,
    shadow_col: [u8; 3],
    shadow_a: f32,
    dy_sh: i32,
) -> Option<i32> {
    if shadow_a > 0.0 {
        let _ = draw_persian_sprite(dst, key, right_x + 1, y + dy_sh, scale, shadow_col, shadow_a);
    }
    draw_persian_sprite(dst, key, right_x, y, scale, color, alpha)
}

#[inline]
fn sd_rrect(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// Anti-aliased Porter-Duff rounded rectangle SDF fill with optional border stroke.
#[allow(clippy::too_many_arguments)]
pub fn fill_rounded_rect_over(
    dst: &mut RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    r: f32,
    fill: [u8; 3],
    fill_a: f32,
    border: Option<([u8; 3], f32, f32)>,
) {
    fill_rounded_rect_vgrad_over(dst, x0, y0, x1, y1, r, fill, fill_a, fill, fill_a, border);
}

/// Anti-aliased Porter-Duff rounded rectangle with vertical color/opacity gradient fill
/// and optional border `(color, alpha, stroke_px)`.
#[allow(clippy::too_many_arguments)]
pub fn fill_rounded_rect_vgrad_over(
    dst: &mut RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    r: f32,
    fill_top: [u8; 3],
    a_top: f32,
    fill_bot: [u8; 3],
    a_bot: f32,
    border: Option<([u8; 3], f32, f32)>,
) {
    let w = (x1 - x0).max(0.0);
    let h = (y1 - y0).max(0.0);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hw = w * 0.5;
    let hh = h * 0.5;
    let bw = border.map(|(_, _, t)| t.max(0.0)).unwrap_or(0.0);
    let pad = bw + 2.0;

    let min_x = (x0 - pad).floor().max(0.0) as i32;
    let max_x = (x1 + pad).ceil().min(dst.width() as f32) as i32;
    let min_y = (y0 - pad).floor().max(0.0) as i32;
    let max_y = (y1 + pad).ceil().min(dst.height() as f32) as i32;

    // Fast-path interior box skips SDF sqrt where distance is strictly < -(bw + 1.5).
    let in_x0 = (x0 + rad + pad).ceil() as i32;
    let in_x1 = (x1 - rad - pad).floor() as i32;
    let in_y0 = (y0 + rad + pad).ceil() as i32;
    let in_y1 = (y1 - rad - pad).floor() as i32;

    for y in min_y..max_y {
        let fy = y as f32 + 0.5;
        let t = ((fy - y0) / h).clamp(0.0, 1.0);
        let fr = (fill_top[0] as f32 * (1.0 - t) + fill_bot[0] as f32 * t) as u8;
        let fg = (fill_top[1] as f32 * (1.0 - t) + fill_bot[1] as f32 * t) as u8;
        let fb = (fill_top[2] as f32 * (1.0 - t) + fill_bot[2] as f32 * t) as u8;
        let fa = a_top * (1.0 - t) + a_bot * t;
        let inside_y = y >= in_y0 && y < in_y1;

        for x in min_x..max_x {
            if inside_y && x >= in_x0 && x < in_x1 {
                if fa > 0.001 {
                    blend_px_over(dst, x, y, [fr, fg, fb], fa);
                }
                continue;
            }
            let fx = x as f32 + 0.5;
            let d = sd_rrect(fx, fy, cx, cy, hw, hh, rad);
            let fill_cov = (0.5 - d).clamp(0.0, 1.0);
            if fill_cov > 0.0 && fa > 0.001 {
                blend_px_over(dst, x, y, [fr, fg, fb], fa * fill_cov);
            }
            if let Some((bc, ba, bthick)) = border {
                if bthick > 0.0 && ba > 0.001 {
                    // Inner edge stroke spanning [-bthick, 0] with 1px smooth AA ramp.
                    let half = bthick * 0.5;
                    let bd = (d + half).abs() - half;
                    let b_cov = (0.5 - bd).clamp(0.0, 1.0);
                    if b_cov > 0.0 {
                        blend_px_over(dst, x, y, bc, ba * b_cov);
                    }
                }
            }
        }
    }
}
