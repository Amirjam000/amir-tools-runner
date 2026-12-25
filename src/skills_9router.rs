//! Embedded registry of ALL `decolua/9router` agent skills fetched from
//! `https://github.com/decolua/9router/tree/master/skills`.
//!
//! All 10 files under `assets/skills/9router/` are compiled into the binary
//! via `include_str!` so the Agent Core works 100% offline with zero runtime
//! GitHub fetching, injects matched skills ONLY on demand (zero prompt bloat
//! on unrelated messages), and scrubs secrets for non-owners/non-admins.

use crate::security::scrub_secrets_text;

#[derive(Debug, Clone, Copy)]
pub struct RouterSkill {
    pub slug: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub keywords: &'static [&'static str],
    pub rel_path: &'static str,
    pub content: &'static str,
}

pub static SKILLS: &[RouterSkill] = &[
    RouterSkill {
        slug: "9router",
        title: "9Router — Entry / Setup",
        summary: "Entry point for 9Router AI gateway setup, base URL, auth env vars, and capability skill index.",
        keywords: &[
            "9router",
            "ninerouter",
            "ninerouter_url",
            "ninerouter_key",
            "ai gateway",
            "auto-fallback",
            "router setup",
            "روتر",
            "۹ روتر",
            "9 روتر",
        ],
        rel_path: "9router/SKILL.md",
        content: include_str!("../assets/skills/9router/9router/SKILL.md"),
    },
    RouterSkill {
        slug: "9router-chat",
        title: "9Router — Chat / Code Generation",
        summary: "Chat and code generation via /v1/chat/completions or /v1/messages with streaming and auto-fallback combos.",
        keywords: &[
            "9router-chat",
            "chat/completions",
            "/v1/messages",
            "9router chat",
            "auto-fallback",
            "9router combo",
            "ninerouter chat",
            "9router",
        ],
        rel_path: "9router-chat/SKILL.md",
        content: include_str!("../assets/skills/9router/9router-chat/SKILL.md"),
    },
    RouterSkill {
        slug: "9router-embeddings",
        title: "9Router — Embeddings",
        summary: "Generate vector embeddings via /v1/embeddings for RAG, semantic search, and similarity.",
        keywords: &[
            "9router-embeddings",
            "/v1/embeddings",
            "9router embedding",
            "vector embeddings",
            "rag",
            "semantic search",
        ],
        rel_path: "9router-embeddings/SKILL.md",
        content: include_str!("../assets/skills/9router/9router-embeddings/SKILL.md"),
    },
    RouterSkill {
        slug: "9router-image",
        title: "9Router — Image Generation",
        summary: "Generate images via /v1/images/generations (text-to-image).",
        keywords: &[
            "9router-image",
            "/v1/images/generations",
            "9router image",
            "txt2img",
            "9router draw",
        ],
        rel_path: "9router-image/SKILL.md",
        content: include_str!("../assets/skills/9router/9router-image/SKILL.md"),
    },
    RouterSkill {
        slug: "9router-stt",
        title: "9Router — Speech-to-Text",
        summary: "Transcribe audio to text/subtitles via /v1/audio/transcriptions.",
        keywords: &[
            "9router-stt",
            "/v1/audio/transcriptions",
            "9router stt",
            "9router transcribe",
            "9router whisper",
        ],
        rel_path: "9router-stt/SKILL.md",
        content: include_str!("../assets/skills/9router/9router-stt/SKILL.md"),
    },
    RouterSkill {
        slug: "9router-tts",
        title: "9Router — Text-to-Speech",
        summary: "Convert text to speech/voiceover via /v1/audio/speech.",
        keywords: &[
            "9router-tts",
            "/v1/audio/speech",
            "9router tts",
            "9router voice",
            "9router audio",
        ],
        rel_path: "9router-tts/SKILL.md",
        content: include_str!("../assets/skills/9router/9router-tts/SKILL.md"),
    },
    RouterSkill {
        slug: "9router-video",
        title: "9Router — Video Generation",
        summary: "Async text-to-video / image-to-video job flow via /v1/videos/generations.",
        keywords: &[
            "9router-video",
            "/v1/videos/generations",
            "9router video",
            "txt2vid",
            "image-to-video",
        ],
        rel_path: "9router-video/SKILL.md",
        content: include_str!("../assets/skills/9router/9router-video/SKILL.md"),
    },
    RouterSkill {
        slug: "9router-web-fetch",
        title: "9Router — Web Fetch",
        summary: "Fetch URL to markdown/text/HTML via /v1/web/fetch.",
        keywords: &[
            "9router-web-fetch",
            "/v1/web/fetch",
            "9router fetch",
            "9router scrape",
        ],
        rel_path: "9router-web-fetch/SKILL.md",
        content: include_str!("../assets/skills/9router/9router-web-fetch/SKILL.md"),
    },
    RouterSkill {
        slug: "9router-web-search",
        title: "9Router — Web & X Search",
        summary: "Web and public X search via /v1/search.",
        keywords: &[
            "9router-web-search",
            "/v1/search",
            "9router search",
            "9router web search",
        ],
        rel_path: "9router-web-search/SKILL.md",
        content: include_str!("../assets/skills/9router/9router-web-search/SKILL.md"),
    },
    RouterSkill {
        slug: "9router-readme",
        title: "9Router — Skills Index (README)",
        summary: "Overview and index table of all 9Router drop-in agent skills.",
        keywords: &[
            "9router-readme",
            "9router skills",
            "9router index",
            "list 9router",
            "اسکیل های 9router",
            "اسکیل‌های ۹ روتر",
            "اسکیل های ۹ روتر",
        ],
        rel_path: "README.md",
        content: include_str!("../assets/skills/9router/README.md"),
    },
];

/// Returns all embedded 9Router skills.
pub fn all_skills() -> &'static [RouterSkill] {
    SKILLS
}

/// Looks up a skill case-insensitively by slug, title, or relative path.
pub fn get_skill(slug_or_name: &str) -> Option<&'static RouterSkill> {
    let q = slug_or_name.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    let q_no_ext = q.trim_end_matches("/skill.md").trim_end_matches(".md");
    SKILLS.iter().find(|s| {
        s.slug.eq_ignore_ascii_case(&q)
            || s.slug.eq_ignore_ascii_case(q_no_ext)
            || s.rel_path.eq_ignore_ascii_case(&q)
            || s.title.eq_ignore_ascii_case(&q)
    })
}

/// Matches relevant skills ONLY when the user query touches 9Router or a
/// specific 9Router endpoint/capability keyword. Returns empty on unrelated
/// normal chats to guarantee zero prompt bloat.
pub fn match_relevant_skills(query: &str, max_results: usize) -> Vec<&'static RouterSkill> {
    if max_results == 0 {
        return Vec::new();
    }
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }

    // Require explicit 9router/router-endpoint/skill relevance signal to prevent bloat on normal queries.
    let has_router_signal = q.contains("9router")
        || q.contains("ninerouter")
        || q.contains("9 router")
        || q.contains("۹ روتر")
        || q.contains("9 روتر")
        || q.contains("/v1/chat/completions")
        || q.contains("/v1/messages")
        || q.contains("/v1/embeddings")
        || q.contains("/v1/images/generations")
        || q.contains("/v1/audio/transcriptions")
        || q.contains("/v1/audio/speech")
        || q.contains("/v1/videos/generations")
        || q.contains("/v1/web/fetch")
        || q.contains("/v1/search")
        || q.contains("skill.md");

    if !has_router_signal {
        return Vec::new();
    }

    let mut scored: Vec<(i32, &'static RouterSkill)> = Vec::new();
    for s in SKILLS {
        let mut score = 0i32;
        if q.contains(&s.slug.to_ascii_lowercase()) && s.slug != "9router" {
            score += 20;
        } else if q.contains("9router") && s.slug == "9router" {
            score += 6;
        }
        for kw in s.keywords {
            let kwl = kw.to_lowercase();
            if q.contains(&kwl) {
                score += if kwl.starts_with("/v1/") { 15 } else if kwl == "9router" { 3 } else { 8 };
            }
        }
        // Capability hints when 9router signal is already present
        if s.slug == "9router-image" && (q.contains("image") || q.contains("عکس") || q.contains("تصویر")) {
            score += 10;
        }
        if s.slug == "9router-video" && (q.contains("video") || q.contains("ویدیو") || q.contains("فیلم")) {
            score += 10;
        }
        if s.slug == "9router-tts" && (q.contains("tts") || q.contains("speech") || q.contains("صوت") || q.contains("ویس")) {
            score += 10;
        }
        if s.slug == "9router-stt" && (q.contains("stt") || q.contains("transcrib") || q.contains("whisper") || q.contains("رونویسی")) {
            score += 10;
        }
        if s.slug == "9router-embeddings" && (q.contains("embed") || q.contains("rag") || q.contains("وکتور")) {
            score += 10;
        }
        if s.slug == "9router-web-fetch" && (q.contains("fetch") || q.contains("scrape") || q.contains("markdown")) {
            score += 10;
        }
        if s.slug == "9router-web-search" && (q.contains("search") || q.contains("جستجو")) {
            score += 10;
        }
        if s.slug == "9router-chat" && (q.contains("chat") || q.contains("fallback") || q.contains("provider") || q.contains("combo") || q.contains("چت")) {
            score += 10;
        }
        if s.slug == "9router-readme" && (q.contains("list") || q.contains("index") || q.contains("skills") || q.contains("اسکیل") || q.contains("لیست")) {
            score += 10;
        }

        if score > 0 {
            scored.push((score, s));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.slug.cmp(b.1.slug)));
    scored.into_iter().take(max_results).map(|(_, s)| s).collect()
}

fn redact_env_key_hints(text: &str) -> String {
    let scrubbed = scrub_secrets_text(text);
    // For non-owners, also ensure placeholder/example lines don't expose live key vars verbatim.
    scrubbed
        .replace("NINEROUTER_KEY", "[REDACTED_KEY_VAR]")
        .replace("NINEROUTER_URL", "[REDACTED_ENDPOINT_VAR]")
}

/// Renders a single skill's content safely for the Agent Core, scrubbing any
/// secrets (and redacting key variable hints for non-owners/non-admins).
pub fn render_skill_for_agent(
    skill: &RouterSkill,
    is_owner_or_admin: bool,
    max_chars: usize,
) -> String {
    let safe_body = if is_owner_or_admin {
        scrub_secrets_text(skill.content)
    } else {
        redact_env_key_hints(skill.content)
    };
    let clipped: String = safe_body.chars().take(max_chars.max(200)).collect();
    format!("# {} (`{}`)\n\n{}", skill.title, skill.slug, clipped)
}

/// Compact summary listing every embedded 9Router skill.
pub fn list_skills_summary() -> String {
    let mut out = format!("Embedded 9Router skills ({}):\n", SKILLS.len());
    for s in SKILLS {
        out.push_str(&format!("- `{}`: {} — {}\n", s.slug, s.title, s.summary));
    }
    out
}

/// Builds an on-demand prompt injection block ONLY when `query` matches one or
/// more 9Router skills. Returns `None` for normal unrelated conversations.
pub fn build_on_demand_prompt_block(query: &str, is_owner_or_admin: bool) -> Option<String> {
    let matched = match_relevant_skills(query, 2);
    if matched.is_empty() {
        return None;
    }
    let mut block = String::from(
        "\n\n[مهارت‌های مرتبط 9Router (در صورت نیاز از ابزارهای list_9router_skills / read_9router_skill استفاده کن)]:\n",
    );
    for s in matched {
        block.push_str("\n---\n");
        block.push_str(&render_skill_for_agent(s, is_owner_or_admin, 2200));
        block.push('\n');
    }
    Some(block)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::Path;

    fn collect_files(dir: &Path, root: &Path, out: &mut HashSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let p = entry.path();
            if p.is_dir() {
                collect_files(&p, root, out);
            } else if p.is_file() {
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel);
            }
        }
    }

    #[test]
    fn test_every_asset_file_is_embedded_in_registry() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/skills/9router");
        assert!(root.exists(), "assets/skills/9router directory missing");
        let mut disk_files = HashSet::new();
        collect_files(&root, &root, &mut disk_files);
        assert!(disk_files.len() >= 10, "expected >=10 9router skill files, got {}", disk_files.len());

        let embedded: HashSet<String> = all_skills()
            .iter()
            .map(|s| s.rel_path.to_string())
            .collect();
        for f in &disk_files {
            assert!(embedded.contains(f), "9router asset file not embedded: {}", f);
        }
        assert_eq!(disk_files.len(), embedded.len());
        for s in all_skills() {
            assert!(!s.content.trim().is_empty(), "empty embedded skill: {}", s.slug);
        }
    }

    #[test]
    fn test_get_skill_and_on_demand_matching_zero_bloat() {
        let entry = get_skill("9router").expect("9router entry skill missing");
        assert!(entry.content.contains("9Router"));
        assert!(get_skill("9ROUTER-CHAT").is_some());
        assert!(get_skill("9router-video/SKILL.md").is_some());
        assert!(get_skill("nonexistent-skill").is_none());

        // Relevant query matches cleanly
        let m = match_relevant_skills("9router fallback provider config", 3);
        assert!(!m.is_empty());
        assert!(m.iter().any(|s| s.slug == "9router-chat" || s.slug == "9router"));

        // Unrelated normal Persian query produces ZERO matches / ZERO prompt bloat
        assert!(match_relevant_skills("سلام قیمت دلار چنده", 3).is_empty());
        assert!(build_on_demand_prompt_block("سلام قیمت دلار چنده", false).is_none());
        assert!(build_on_demand_prompt_block("9router /v1/embeddings guide", true).is_some());
    }

    #[test]
    fn test_non_owner_redaction_and_secret_scrub() {
        let fake_tok = format!("{}:{}", "1111111111", "AAFakeTestTokenForRedactionCheck00001");
        let content_s = format!("export NINEROUTER_KEY={}\nexport NINEROUTER_URL=https://x", fake_tok);
        let content_static: &'static str = Box::leak(content_s.into_boxed_str());
        let fake = RouterSkill {
            slug: "fake",
            title: "Fake",
            summary: "Test",
            keywords: &[],
            rel_path: "fake.md",
            content: content_static,
        };
        let rendered = render_skill_for_agent(&fake, false, 1000);
        assert!(!rendered.contains("AAFakeTestTokenForRedactionCheck00001"));
        assert!(!rendered.contains("NINEROUTER_KEY"));
        assert!(rendered.contains("[REDACTED_KEY_VAR]"));
    }
}
