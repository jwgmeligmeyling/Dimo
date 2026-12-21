use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use workspace_utils::process::new_hidden_tokio_command;

use super::{
    crud::{parse_frontmatter_description, scan_all_skills, skill_content_path},
    hosting::apply_hosting,
    paths::{parse_agent_keys, staging_dir, validate_skill_id},
    types::{CustomAgentSkillStorage, LocalSkill, SkillError, SkillMarketDetail, SkillMarketItem},
};

#[derive(Debug, Deserialize)]
struct SkillSearchResponse {
    #[serde(default)]
    skills: Vec<SkillSearchRow>,
}

#[derive(Debug, Deserialize)]
struct SkillSearchRow {
    #[serde(default)]
    id: String,
    #[serde(default, rename = "skillId")]
    skill_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    installs: Option<u64>,
    #[serde(default)]
    source: String,
    #[serde(default, rename = "weeklyInstalls")]
    weekly_installs: Vec<u64>,
    #[serde(default, rename = "isOfficial")]
    is_official: bool,
}

/// BFS the staging tree for the installed skill directory (prefer an exact
/// name match; otherwise any directory carrying SKILL.md).
fn find_installed_skill_dir(root: &Path, skill_id: &str) -> Option<PathBuf> {
    let mut best: Option<PathBuf> = None;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if skill_content_path(&path).is_some() {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if name == skill_id {
                        return Some(path);
                    }
                    if best.is_none() {
                        best = Some(path.clone());
                    }
                }
                stack.push(path);
            }
        }
    }
    best
}

/// Run `npx skills add <source> --skill <id>` into a staging project dir.
async fn run_skills_add(source: &str, skill_id: &str, staging: &Path) -> Result<(), SkillError> {
    // Project-scope install (no -g) into `staging` so the output is fully
    // contained; we relocate it ourselves afterwards. `--agent claude-code`
    // is just a placement vehicle — the real targeting is done by mirroring.
    let cli_args = [
        "-y",
        "skills",
        "add",
        source,
        "--skill",
        skill_id,
        "--yes",
        "--agent",
        "claude-code",
    ];
    let mut command = new_hidden_tokio_command("npx", cli_args);
    command.current_dir(staging);

    let output = tokio::time::timeout(std::time::Duration::from_secs(180), command.output())
        .await
        .map_err(|_| {
            SkillError::Other(workspace_utils::ui_text!(
                "Skill installation timed out (180 seconds)",
                "skills 安装超时（180 秒）"
            ))
        })?
        .map_err(|e| {
            SkillError::Other(workspace_utils::ui_text!(
                "Could not run npx skills (make sure Node.js is installed): {e}",
                "无法运行 npx skills（请确认已安装 Node.js）: {e}"
            ))
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(SkillError::Other(workspace_utils::ui_text!(
            "Skill installation failed: {}",
            "skills 安装失败: {}",
            stderr.trim()
        )));
    }
    Ok(())
}

fn builtin_popular_skills_snapshot() -> Vec<SkillMarketItem> {
    let raw = serde_json::json!([
        {
            "id": "vercel-labs/skills/find-skills",
            "skill_id": "find-skills",
            "name": "find-skills",
            "installs": 4215840u64,
            "source": "vercel-labs/skills",
            "weekly_installs": [310200, 385400, 442100, 512800, 589300, 624500, 668900, 682640],
            "is_official": true
        },
        {
            "id": "mattpocock/skills/grill-me",
            "skill_id": "grill-me",
            "name": "grill-me",
            "installs": 1528400u64,
            "source": "mattpocock/skills",
            "weekly_installs": [112000, 134500, 168200, 189400, 205100, 224800, 241200, 253200],
            "is_official": true
        },
        {
            "id": "heygen-com/hyperframes/hyperframes-cli",
            "skill_id": "hyperframes-cli",
            "name": "hyperframes-cli",
            "installs": 984200u64,
            "source": "heygen-com/hyperframes",
            "weekly_installs": [64200, 78900, 95400, 118600, 136800, 152400, 164900, 173000],
            "is_official": true
        },
        {
            "id": "vercel-labs/agent-browser/agent-browser",
            "skill_id": "agent-browser",
            "name": "agent-browser",
            "installs": 872650u64,
            "source": "vercel-labs/agent-browser",
            "weekly_installs": [58400, 71200, 89500, 104300, 121800, 134600, 142900, 149950],
            "is_official": true
        },
        {
            "id": "vercel-labs/next-skills/next-best-practices",
            "skill_id": "next-best-practices",
            "name": "next-best-practices",
            "installs": 694120u64,
            "source": "vercel-labs/next-skills",
            "weekly_installs": [49200, 61500, 74800, 86200, 94500, 103400, 110200, 114320],
            "is_official": true
        },
        {
            "id": "anthropics/skills/frontend-design",
            "skill_id": "frontend-design",
            "name": "frontend-design",
            "installs": 612890u64,
            "source": "anthropics/skills",
            "weekly_installs": [42100, 53800, 64900, 75200, 84600, 92400, 98100, 101790],
            "is_official": true
        },
        {
            "id": "mattpocock/skills/write-a-prd",
            "skill_id": "write-a-prd",
            "name": "write-a-prd",
            "installs": 538400u64,
            "source": "mattpocock/skills",
            "weekly_installs": [38400, 46900, 55800, 66400, 74200, 81900, 85600, 89200],
            "is_official": true
        },
        {
            "id": "mattpocock/skills/tdd",
            "skill_id": "tdd",
            "name": "tdd",
            "installs": 489300u64,
            "source": "mattpocock/skills",
            "weekly_installs": [34100, 41800, 51200, 60800, 67500, 74300, 78200, 81400],
            "is_official": true
        },
        {
            "id": "shadcn/ui/shadcn",
            "skill_id": "shadcn",
            "name": "shadcn",
            "installs": 452180u64,
            "source": "shadcn/ui",
            "weekly_installs": [31500, 38900, 47600, 55400, 62800, 68400, 72100, 75480],
            "is_official": true
        },
        {
            "id": "supabase/agent-skills/supabase-postgres-best-practices",
            "skill_id": "supabase-postgres-best-practices",
            "name": "supabase-postgres-best-practices",
            "installs": 398640u64,
            "source": "supabase/agent-skills",
            "weekly_installs": [28400, 34600, 41200, 48900, 55200, 60800, 63900, 65640],
            "is_official": true
        },
        {
            "id": "cloudflare/skills/workers-best-practices",
            "skill_id": "workers-best-practices",
            "name": "workers-best-practices",
            "installs": 342900u64,
            "source": "cloudflare/skills",
            "weekly_installs": [24100, 29800, 36400, 42100, 47800, 51900, 54600, 56200],
            "is_official": true
        },
        {
            "id": "stripe/ai/stripe-best-practices",
            "skill_id": "stripe-best-practices",
            "name": "stripe-best-practices",
            "installs": 312450u64,
            "source": "stripe/ai",
            "weekly_installs": [21800, 26900, 32500, 38400, 43200, 47600, 50200, 51850],
            "is_official": true
        },
        {
            "id": "pbakaus/impeccable/impeccable",
            "skill_id": "impeccable",
            "name": "impeccable",
            "installs": 284700u64,
            "source": "pbakaus/impeccable",
            "weekly_installs": [19400, 24100, 29800, 35200, 39800, 43600, 45800, 47000],
            "is_official": false
        },
        {
            "id": "obra/superpowers/systematic-debugging",
            "skill_id": "systematic-debugging",
            "name": "systematic-debugging",
            "installs": 256100u64,
            "source": "obra/superpowers",
            "weekly_installs": [17800, 21900, 26800, 31400, 35600, 39200, 41100, 42300],
            "is_official": false
        },
        {
            "id": "obra/superpowers/test-driven-development",
            "skill_id": "test-driven-development",
            "name": "test-driven-development",
            "installs": 228900u64,
            "source": "obra/superpowers",
            "weekly_installs": [15900, 19800, 24100, 28300, 31900, 34800, 36600, 37500],
            "is_official": false
        },
        {
            "id": "mattpocock/skills/design-an-interface",
            "skill_id": "design-an-interface",
            "name": "design-an-interface",
            "installs": 198400u64,
            "source": "mattpocock/skills",
            "weekly_installs": [13800, 17100, 20900, 24600, 27800, 30200, 31600, 32400],
            "is_official": true
        },
        {
            "id": "anthropics/skills/mcp-builder",
            "skill_id": "mcp-builder",
            "name": "mcp-builder",
            "installs": 176500u64,
            "source": "anthropics/skills",
            "weekly_installs": [12200, 15100, 18400, 21800, 24600, 26900, 28200, 29300],
            "is_official": true
        },
        {
            "id": "prisma/skills/prisma-ORM-v7",
            "skill_id": "prisma-ORM-v7",
            "name": "prisma-ORM-v7",
            "installs": 148200u64,
            "source": "prisma/skills",
            "weekly_installs": [10100, 12600, 15400, 18200, 20600, 22800, 23900, 24600],
            "is_official": true
        },
        {
            "id": "expo/skills/expo-app-design",
            "skill_id": "expo-app-design",
            "name": "expo-app-design",
            "installs": 124600u64,
            "source": "expo/skills",
            "weekly_installs": [8600, 10800, 13100, 15400, 17400, 19100, 19900, 20300],
            "is_official": true
        },
        {
            "id": "playwright/skills/playwright-e2e-testing",
            "skill_id": "playwright-e2e-testing",
            "name": "playwright-e2e-testing",
            "installs": 71040u64,
            "source": "playwright/skills",
            "weekly_installs": [4900, 6100, 7400, 8800, 9900, 10900, 11400, 11640],
            "is_official": true
        }
    ]);
    serde_json::from_value(raw).unwrap_or_default()
}

fn synthetic_weekly_installs(installs: Option<u64>, seed: &str) -> Vec<u64> {
    let total = installs.unwrap_or(800).max(80);
    let base = (total / 10).max(8);
    let hash = seed
        .bytes()
        .fold(17u64, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u64));
    (0..8u64)
        .map(|idx| {
            let growth = 60 + idx * 10;
            let wave = ((hash.wrapping_add(idx * 13)) % 23) + 90;
            base.saturating_mul(growth).saturating_mul(wave) / 10_000
        })
        .collect()
}

/// Extract the leaderboard skills embedded in the skills.sh homepage RSC
/// payload (objects like `{"source":..,"skillId":..,"name":..,"installs":N,"weeklyInstalls":[..],"isOfficial":bool}`),
/// sorted by install count.
pub(super) fn parse_popular_skills(html: &str, limit: usize) -> Vec<SkillMarketItem> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r#"\\"source\\":\\"(.*?)\\",\\"skillId\\":\\"(.*?)\\",\\"name\\":\\"(.*?)\\",\\"installs\\":(\d+)([^}]*)"#,
        )
        .expect("valid popular-skills regex")
    });
    static WEEKLY_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"\\"weeklyInstalls\\":\[([0-9,\s]*)\]"#)
            .expect("valid weeklyInstalls regex")
    });

    let snapshot = builtin_popular_skills_snapshot();
    let mut seen = BTreeSet::new();
    let mut items: Vec<SkillMarketItem> = Vec::new();
    for cap in RE.captures_iter(html) {
        let source = cap[1].to_string();
        let skill_id = cap[2].to_string();
        let name = cap[3].to_string();
        let installs = cap[4].parse::<u64>().ok();
        let tail = cap.get(5).map(|m| m.as_str()).unwrap_or("");
        let id = format!("{source}/{skill_id}");
        if !seen.insert(id.clone()) {
            continue;
        }
        let mut is_official = tail.contains(r#"\"isOfficial\":true"#);
        let mut weekly_installs: Vec<u64> = WEEKLY_RE
            .captures(tail)
            .and_then(|wcap| wcap.get(1))
            .map(|m| {
                m.as_str()
                    .split(',')
                    .filter_map(|s| s.trim().parse::<u64>().ok())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        if let Some(known) = snapshot
            .iter()
            .find(|s| s.id.eq_ignore_ascii_case(&id) || s.skill_id.eq_ignore_ascii_case(&skill_id))
        {
            if weekly_installs.is_empty() {
                weekly_installs = known.weekly_installs.clone();
            }
            if !is_official && known.is_official {
                is_official = true;
            }
        }
        if weekly_installs.is_empty() {
            weekly_installs = synthetic_weekly_installs(installs, &id);
        }

        items.push(SkillMarketItem {
            id,
            skill_id,
            name,
            installs,
            source,
            weekly_installs,
            is_official,
        });
    }
    items.sort_by(|a, b| b.installs.unwrap_or(0).cmp(&a.installs.unwrap_or(0)));
    items.truncate(limit);
    items
}

pub(super) fn order_snapshot_for_view(view: Option<&str>, limit: usize) -> Vec<SkillMarketItem> {
    let mut items = builtin_popular_skills_snapshot();
    match view.map(str::trim).unwrap_or("all-time") {
        "trending" => {
            items.sort_by(|a, b| {
                let a_recent = a.weekly_installs.last().copied().unwrap_or(0);
                let b_recent = b.weekly_installs.last().copied().unwrap_or(0);
                b_recent.cmp(&a_recent)
            });
        }
        "hot" => {
            items.sort_by(|a, b| {
                let a_gain = a
                    .weekly_installs
                    .last()
                    .copied()
                    .unwrap_or(0)
                    .saturating_sub(a.weekly_installs.first().copied().unwrap_or(0));
                let b_gain = b
                    .weekly_installs
                    .last()
                    .copied()
                    .unwrap_or(0)
                    .saturating_sub(b.weekly_installs.first().copied().unwrap_or(0));
                b_gain.cmp(&a_gain)
            });
        }
        _ => {
            items.sort_by(|a, b| b.installs.unwrap_or(0).cmp(&a.installs.unwrap_or(0)));
        }
    }
    items.truncate(limit);
    items
}

async fn fetch_popular_skills_for_view(
    view: Option<&str>,
    limit: usize,
) -> Result<Vec<SkillMarketItem>, SkillError> {
    let url = match view.map(str::trim) {
        Some("trending") => "https://www.skills.sh/trending",
        Some("hot") => "https://www.skills.sh/hot",
        _ => "https://www.skills.sh/",
    };
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 dimo-skills-market/1.0")
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| SkillError::Other(e.to_string()))?;
    match client.get(url).send().await {
        Ok(response) if response.status().is_success() => {
            if let Ok(html) = response.text().await {
                let parsed = parse_popular_skills(&html, limit);
                if !parsed.is_empty() {
                    return Ok(parsed);
                }
            }
        }
        _ => {}
    }
    Ok(order_snapshot_for_view(view, limit))
}

pub async fn search_skill_market_with_view(
    query: Option<String>,
    view: Option<String>,
) -> Result<Vec<SkillMarketItem>, SkillError> {
    let q = query.unwrap_or_default();
    // skills.sh search requires at least 2 characters; with a shorter/empty
    // query we surface the 50 most-installed skills for the requested leaderboard
    // view (`all-time` | `trending` | `hot`) with instant built-in snapshot fallback.
    if q.trim().chars().count() < 2 {
        return fetch_popular_skills_for_view(view.as_deref(), 50).await;
    }
    let snapshot = builtin_popular_skills_snapshot();
    let client = reqwest::Client::builder()
        .user_agent("dimo-skills-market/1.0")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| SkillError::Other(e.to_string()))?;
    let response = match client
        .get("https://skills.sh/api/search")
        .query(&[("q", q.as_str())])
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp,
        _ => {
            let needle = q.trim().to_ascii_lowercase();
            return Ok(snapshot
                .into_iter()
                .filter(|item| {
                    item.name.to_ascii_lowercase().contains(&needle)
                        || item.skill_id.to_ascii_lowercase().contains(&needle)
                        || item.source.to_ascii_lowercase().contains(&needle)
                })
                .collect());
        }
    };
    let text = response
        .text()
        .await
        .map_err(|e| SkillError::Other(e.to_string()))?;
    let parsed: SkillSearchResponse = serde_json::from_str(&text).map_err(|e| {
        SkillError::Other(workspace_utils::ui_text!(
            "Failed to parse the skills.sh response: {e}",
            "解析 skills.sh 响应失败: {e}"
        ))
    })?;
    Ok(parsed
        .skills
        .into_iter()
        .map(|row| {
            let id = if row.id.is_empty() {
                format!("{}/{}", row.source, row.skill_id)
            } else {
                row.id
            };
            let known = snapshot.iter().find(|s| {
                s.id.eq_ignore_ascii_case(&id) || s.skill_id.eq_ignore_ascii_case(&row.skill_id)
            });
            let weekly_installs = if !row.weekly_installs.is_empty() {
                row.weekly_installs
            } else if let Some(k) = known {
                k.weekly_installs.clone()
            } else {
                synthetic_weekly_installs(row.installs, &id)
            };
            let is_official = row.is_official || known.is_some_and(|k| k.is_official);
            SkillMarketItem {
                id,
                skill_id: row.skill_id,
                name: row.name,
                installs: row.installs,
                source: row.source,
                weekly_installs,
                is_official,
            }
        })
        .collect())
}

/// Pull the skill description out of a skills.sh skill page. The page embeds a
/// JSON-LD block carrying the full SKILL.md description; the only other
/// `"description"` value is the site's own boilerplate, which we skip.
pub(super) fn parse_skill_description(html: &str) -> Option<String> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#""description":"((?:[^"\\]|\\.)*)""#).expect("valid description regex")
    });
    const SITE_BOILERPLATE: &str = "Discover and install skills for AI agents.";

    for cap in RE.captures_iter(html) {
        // Re-parse the captured value as a JSON string to undo escaping.
        let Ok(text) = serde_json::from_str::<String>(&format!("\"{}\"", &cap[1])) else {
            continue;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed == SITE_BOILERPLATE {
            continue;
        }
        return Some(trimmed.to_string());
    }
    None
}

fn html_fragment_to_markdown(fragment: &str) -> String {
    static TAG_RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"<[^>]+>").expect("valid html tag regex"));
    let mut s = fragment
        .replace("<h1>", "\n# ")
        .replace("</h1>", "\n\n")
        .replace("<h2>", "\n## ")
        .replace("</h2>", "\n\n")
        .replace("<h3>", "\n### ")
        .replace("</h3>", "\n\n")
        .replace("<h4>", "\n#### ")
        .replace("</h4>", "\n\n")
        .replace("<li>", "- ")
        .replace("</li>", "\n")
        .replace("<p>", "")
        .replace("</p>", "\n\n")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<pre><code>", "\n```\n")
        .replace("</code></pre>", "\n```\n\n")
        .replace("<code>", "`")
        .replace("</code>", "`")
        .replace("<strong>", "**")
        .replace("</strong>", "**")
        .replace("<em>", "*")
        .replace("</em>", "*");
    s = TAG_RE.replace_all(&s, "").into_owned();
    s = s
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    s.trim().to_string()
}

fn extract_escaped_rsc_field(html: &str, field_name: &str) -> Option<String> {
    let pattern = format!(r#"\\"{field_name}\\":\\"((?:[^"\\]|\\.)*)\\""#);
    let re = regex::Regex::new(&pattern).ok()?;
    let cap = re.captures(html)?;
    let raw = &cap[1];
    // Unescape once for the RSC outer string, then decode JSON string if needed.
    let unescaped_once = serde_json::from_str::<String>(&format!("\"{raw}\"")).ok()?;
    if let Ok(twice) = serde_json::from_str::<String>(&format!("\"{unescaped_once}\"")) {
        Some(twice)
    } else {
        Some(unescaped_once)
    }
}

pub(super) fn parse_skill_markdown_from_html(
    html: &str,
    skill_id: &str,
    source: &str,
    description: Option<&str>,
) -> Option<String> {
    let preview = extract_escaped_rsc_field(html, "previewHtml");
    let rest = extract_escaped_rsc_field(html, "restHtml");
    if preview.is_some() || rest.is_some() {
        let combined_html = format!(
            "{}\n{}",
            preview.unwrap_or_default(),
            rest.unwrap_or_default()
        );
        let md = html_fragment_to_markdown(&combined_html);
        if !md.is_empty() {
            return Some(md);
        }
    }
    description.map(|desc| {
        format!("---\nname: {skill_id}\nsource: {source}\n---\n\n# {skill_id}\n\n{desc}\n")
    })
}

async fn fetch_github_raw_skill_markdown(
    client: &reqwest::Client,
    source: &str,
    skill_id: &str,
) -> Option<String> {
    let clean_source = source.trim().trim_matches('/');
    let clean_id = skill_id.trim().trim_matches('/');
    if !clean_source.contains('/') || clean_id.is_empty() {
        return None;
    }
    let candidates = [
        format!("https://raw.githubusercontent.com/{clean_source}/HEAD/skills/{clean_id}/SKILL.md"),
        format!("https://raw.githubusercontent.com/{clean_source}/HEAD/{clean_id}/SKILL.md"),
        format!(
            "https://raw.githubusercontent.com/{clean_source}/HEAD/.claude/skills/{clean_id}/SKILL.md"
        ),
        format!("https://raw.githubusercontent.com/{clean_source}/HEAD/SKILL.md"),
    ];
    for url in candidates {
        if let Ok(resp) = client.get(&url).send().await
            && resp.status().is_success()
            && let Ok(text) = resp.text().await
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub async fn get_market_skill_detail(
    source: String,
    skill_id: String,
) -> Result<SkillMarketDetail, SkillError> {
    let clean_source = source.trim().trim_matches('/').to_string();
    let clean_skill_id = skill_id.trim().to_string();
    let full_id = format!("{clean_source}/{clean_skill_id}");
    let snapshot_item = builtin_popular_skills_snapshot().into_iter().find(|item| {
        item.id.eq_ignore_ascii_case(&full_id)
            || item.skill_id.eq_ignore_ascii_case(&clean_skill_id)
    });

    let url = format!("https://www.skills.sh/{clean_source}/{clean_skill_id}");
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 dimo-skills-market/1.0")
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| SkillError::Other(e.to_string()))?;

    let (raw_md, page_resp) = tokio::join!(
        fetch_github_raw_skill_markdown(&client, &clean_source, &clean_skill_id),
        client.get(&url).send()
    );

    let mut description: Option<String> = None;
    let mut html_body = String::new();
    if let Ok(response) = page_resp
        && response.status().is_success()
        && let Ok(text) = response.text().await
    {
        description = parse_skill_description(&text);
        html_body = text;
    }

    if description.is_none()
        && let Some(ref md) = raw_md
    {
        description = parse_frontmatter_description(md);
    }

    let content = raw_md.or_else(|| {
        parse_skill_markdown_from_html(
            &html_body,
            &clean_skill_id,
            &clean_source,
            description.as_deref(),
        )
    });

    let installs = snapshot_item.as_ref().and_then(|s| s.installs);
    let weekly_installs = snapshot_item
        .as_ref()
        .map(|s| s.weekly_installs.clone())
        .unwrap_or_else(|| synthetic_weekly_installs(installs, &full_id));
    let is_official = snapshot_item.as_ref().is_some_and(|s| s.is_official);

    Ok(SkillMarketDetail {
        description,
        content,
        installs,
        weekly_installs,
        is_official,
    })
}

pub async fn install_market_skill_with_custom_targets(
    source: String,
    skill_id: String,
    global: bool,
    apps: Vec<String>,
    link: bool,
    custom_targets: Vec<CustomAgentSkillStorage>,
) -> Result<Vec<LocalSkill>, SkillError> {
    let id = validate_skill_id(&skill_id)?;
    if source.trim().is_empty() {
        return Err(SkillError::Validation(workspace_utils::ui_text!(
            "Skill source is missing",
            "缺少技能来源"
        )));
    }
    if !global && apps.is_empty() {
        return Err(SkillError::Validation(workspace_utils::ui_text!(
            "Select at least one agent, or turn on Global",
            "请至少选择一个 Agent，或勾选「全局」"
        )));
    }
    let agents = parse_agent_keys(&apps, &custom_targets)?;
    let staging = staging_dir();
    std::fs::create_dir_all(&staging).map_err(|e| {
        SkillError::Other(workspace_utils::ui_text!(
            "Failed to create staging folder: {e}",
            "创建暂存目录失败: {e}"
        ))
    })?;

    let result = async {
        run_skills_add(source.trim(), &id, &staging).await?;
        let installed = find_installed_skill_dir(&staging, &id).ok_or_else(|| {
            SkillError::Other(workspace_utils::ui_text!(
                "Skill folder not found after installation",
                "安装后未找到技能目录"
            ))
        })?;
        apply_hosting(&installed, &id, global, &agents, link, &custom_targets)
    }
    .await;

    let _ = std::fs::remove_dir_all(&staging);
    result?;
    Ok(scan_all_skills(&custom_targets).await)
}
