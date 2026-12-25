//! Solo & multiplayer games: Tic-Tac-Toe (`doz`), Nim, Rock-Paper-Scissors
//! (`rps`), Dice with anti-farm cooldown, Coin Flip, and Quick Quiz.

use crate::tg::{InlineBtn, Keyboard};
use rand::Rng;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[derive(Clone)]
pub struct DozGame {
    pub board: [u8; 9], // 0=empty, 1=X, 2=O
    pub p1: i64,
    pub p2: Option<i64>,
    pub turn: u8,
}

#[derive(Clone)]
pub struct GameHub {
    doz: Arc<Mutex<HashMap<String, DozGame>>>,
    dice_last: Arc<Mutex<HashMap<i64, f64>>>,
}

impl Default for GameHub {
    fn default() -> Self {
        Self::new()
    }
}

impl GameHub {
    pub fn new() -> Self {
        Self {
            doz: Arc::new(Mutex::new(HashMap::new())),
            dice_last: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn dice_cooldown_left(&self, uid: i64, gap_sec: f64) -> i64 {
        let now = now_secs();
        let Ok(mut map) = self.dice_last.lock() else { return 0 };
        if let Some(prev) = map.get(&uid).copied() {
            let left = gap_sec - (now - prev);
            if left > 0.0 && left <= gap_sec {
                return left.ceil() as i64;
            }
        }
        map.insert(uid, now);
        0
    }

    pub fn new_doz(&self, host_uid: i64) -> (String, String, Keyboard) {
        let id = &uuid::Uuid::new_v4().simple().to_string()[..6];
        let g = DozGame { board: [0; 9], p1: host_uid, p2: None, turn: 1 };
        if let Ok(mut map) = self.doz.lock() {
            if map.len() > 500 {
                map.clear();
            }
            map.insert(id.to_string(), g.clone());
        }
        let (txt, kb) = render_doz(id, &g, None);
        (id.to_string(), txt, kb)
    }

    pub fn move_doz(&self, id: &str, uid: i64, cell: usize) -> Option<(String, Keyboard, bool)> {
        let mut map = self.doz.lock().ok()?;
        let g = map.get_mut(id)?;
        if cell >= 9 || g.board[cell] != 0 {
            return None;
        }
        if g.p2.is_none() && uid != g.p1 {
            g.p2 = Some(uid);
        }
        let expected = if g.turn == 1 { Some(g.p1) } else { g.p2 };
        if expected != Some(uid) {
            return None;
        }
        g.board[cell] = g.turn;
        let winner = doz_winner(&g.board);
        let draw = winner.is_none() && g.board.iter().all(|&x| x != 0);
        let done = winner.is_some() || draw;
        if !done {
            g.turn = if g.turn == 1 { 2 } else { 1 };
        }
        let status = if let Some(w) = winner {
            Some(if w == 1 { "🏆 برنده: بازیکن ❌" } else { "🏆 برنده: بازیکن ⭕️" })
        } else if draw {
            Some("🤝 بازی مساوی شد!")
        } else {
            None
        };
        let (txt, kb) = render_doz(id, g, status);
        if done {
            map.remove(id);
        }
        Some((txt, kb, done))
    }
}

fn doz_winner(b: &[u8; 9]) -> Option<u8> {
    const LINES: [[usize; 3]; 8] = [
        [0, 1, 2], [3, 4, 5], [6, 7, 8],
        [0, 3, 6], [1, 4, 7], [2, 5, 8],
        [0, 4, 8], [2, 4, 6],
    ];
    for [a, c, d] in LINES {
        if b[a] != 0 && b[a] == b[c] && b[c] == b[d] {
            return Some(b[a]);
        }
    }
    None
}

fn render_doz(id: &str, g: &DozGame, status: Option<&str>) -> (String, Keyboard) {
    let icon = |v: u8| match v { 1 => "❌", 2 => "⭕️", _ => "⬜️" };
    let mut rows = Vec::new();
    for r in 0..3 {
        let mut row = Vec::new();
        for c in 0..3 {
            let idx = r * 3 + c;
            row.push(InlineBtn::cb(icon(g.board[idx]), format!("doz_{}_{}", id, idx)));
        }
        rows.push(row);
    }
    let header = match status {
        Some(s) => format!("🎮 <b>دوز (XO)</b>\n{}", s),
        None => format!("🎮 <b>دوز (XO)</b>\nنوبت: {}", if g.turn == 1 { "❌ بازیکن اول" } else { "⭕️ بازیکن دوم" }),
    };
    (header, rows)
}

pub fn play_rps(user_choice: &str) -> String {
    let u = match user_choice.trim().to_lowercase().as_str() {
        "سنگ" | "rock" | "r" => 0,
        "کاغذ" | "paper" | "p" => 1,
        "قیچی" | "scissors" | "s" => 2,
        _ => return "🎮 انتخاب: <code>سنگ</code>، <code>کاغذ</code> یا <code>قیچی</code>".to_string(),
    };
    let b = rand::thread_rng().gen_range(0..3);
    let names = ["🪨 سنگ", "📄 کاغذ", "✂️ قیچی"];
    let res = if u == b {
        "🤝 مساوی!"
    } else if (u + 1) % 3 == b {
        "😅 ربات برد!"
    } else {
        "🎉 شما بردید!"
    };
    format!("شما: {}\nربات: {}\n\n<b>{}</b>", names[u], names[b], res)
}

pub fn coin_flip() -> &'static str {
    if rand::thread_rng().gen_bool(0.5) {
        "🪙 <b>شیر!</b>"
    } else {
        "🪙 <b>خط!</b>"
    }
}

pub fn random_quiz() -> (String, usize) {
    const QS: &[(&str, usize)] = &[
        ("پایتخت ایران کدام شهر است؟\n۱) مشهد  ۲) تهران  ۳) اصفهان  ۴) شیراز", 2),
        ("کدام زبان سیستم‌عامل لینوکس را بیشتر می‌سازد؟\n۱) C  ۲) HTML  ۳) CSS  ۴) SQL", 1),
        ("۱ جریب برابر چند متر مربع است؟\n۱) ۱۰۰  ۲) ۱۰۰۰  ۳) ۱۰۰۰۰  ۴) ۵۰۰", 2),
    ];
    let (q, a) = QS[rand::thread_rng().gen_range(0..QS.len())];
    (format!("❓ <b>معمای سریع:</b>\n\n{}\n(پاسخ با عدد ۱ تا ۴)", q), a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_doz_win_and_dice_cooldown() {
        let hub = GameHub::new();
        assert_eq!(hub.dice_cooldown_left(1, 8.0), 0);
        assert!(hub.dice_cooldown_left(1, 8.0) > 0);
        let (id, _, _) = hub.new_doz(10);
        assert!(hub.move_doz(&id, 10, 0).is_some());
        assert!(hub.move_doz(&id, 20, 3).is_some());
        assert!(hub.move_doz(&id, 10, 1).is_some());
        assert!(hub.move_doz(&id, 20, 4).is_some());
        let (_txt, _kb, done) = hub.move_doz(&id, 10, 2).unwrap();
        assert!(done);
    }
}
