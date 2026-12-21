use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use workspace_utils::ui_locale::UiLocale;

#[cfg(unix)]
use super::crud::place_skill;
use super::{
    crud::{
        list_skills_in_dir, parse_frontmatter_description, remove_if_exists, skill_group,
        symlink_dir,
    },
    hosting::{
        LEGACY_MULTI_AGENT_SKILL_ID, host_bot_skill_is_current, merge_hosting_destination,
        owned_plugin_projection, physical_path_key, project_plugin_skills_with_layout,
        remove_plugin_skill_projections_with_layout, sync_bot_home_skills_with_host_dir,
        sync_builtin_workflow_pulse_skills_with_layout, sync_host_multi_agent_skill_with_layout,
    },
    market::{
        order_snapshot_for_view, parse_popular_skills, parse_skill_description,
        parse_skill_markdown_from_html,
    },
    paths::{
        SkillHostingLayout, agent_primary_skill_dir, allows_markdown_file, parse_agent_keys,
        resolved_skill_dirs, skill_dirs, validate_skill_id,
    },
    types::{ALL_AGENTS, SkillDir},
    *,
};
use crate::AgentKind;

#[test]
fn skills_surface_is_registry_wide() {
    let surfaces = ALL_AGENTS
        .into_iter()
        .map(skills_surface)
        .collect::<Vec<_>>();

    assert_eq!(surfaces.len(), ALL_AGENTS.len());
    assert!(surfaces.iter().any(|surface| {
        surface.agent_type == AgentKind::Codex && surface.strategy == AgentSkillsStrategy::Directory
    }));
}

#[test]
fn validates_skill_ids() {
    assert_eq!(validate_skill_id("  my-skill ").unwrap(), "my-skill");
    assert!(validate_skill_id("").is_err());
    assert!(validate_skill_id(".hidden").is_err());
    assert!(validate_skill_id("a/b").is_err());
    assert!(validate_skill_id("a b").is_err());
}

#[tokio::test]
async fn lists_nested_skill_bundles() {
    let temp = tempfile::tempdir().unwrap();
    let nested = temp.path().join("pack").join("nested-skill");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(
        nested.join("SKILL.md"),
        "---\ndescription: Nested skill\n---\nbody\n",
    )
    .unwrap();
    std::fs::write(temp.path().join("flat.md"), "---\ndescription: Flat\n---\n").unwrap();

    let dir = SkillDir {
        scope: AgentSkillScope::Global,
        path: temp.path().to_path_buf(),
        read_only: false,
    };
    let items = list_skills_in_dir(&dir, true).await;
    let mut ids: Vec<_> = items.into_iter().map(|item| item.id).collect();
    ids.sort();
    assert_eq!(ids, vec!["flat".to_string(), "nested-skill".to_string()]);
}

#[test]
fn parses_frontmatter_description() {
    let content = "---\nname: x\nshort-description: hello world\n---\nbody";
    assert_eq!(
        parse_frontmatter_description(content).as_deref(),
        Some("hello world")
    );
    let fallback = "---\ndescription: \"fallback\"\n---\nbody";
    assert_eq!(
        parse_frontmatter_description(fallback).as_deref(),
        Some("fallback")
    );
    assert_eq!(parse_frontmatter_description("no frontmatter"), None);
}

#[test]
fn codex_and_pi_support_markdown_file_skills() {
    assert!(allows_markdown_file(AgentKind::Codex));
    assert!(allows_markdown_file(AgentKind::Pi));
    assert!(!allows_markdown_file(AgentKind::ClaudeCode));
}

#[test]
fn groups_skills_by_prefix() {
    assert_eq!(skill_group("minimax-search"), "minimax");
    assert_eq!(skill_group("minimax-tts"), "minimax");
    assert_eq!(skill_group("standalone"), "standalone");
    assert_eq!(skill_group("-leading"), "-leading");
}

#[test]
fn parses_popular_skills_from_homepage_payload() {
    let html = r#"x[{\"source\":\"vercel-labs/skills\",\"skillId\":\"find-skills\",\"name\":\"find-skills\",\"installs\":2002939,\"weeklyInstalls\":[10,20,30,40,50,60,70,80],\"isOfficial\":true},{\"source\":\"a/b\",\"skillId\":\"low\",\"name\":\"Low\",\"installs\":5}]y"#;
    let items = parse_popular_skills(html, 50);
    assert_eq!(items.len(), 2);
    // Sorted by installs descending.
    assert_eq!(items[0].skill_id, "find-skills");
    assert_eq!(items[0].id, "vercel-labs/skills/find-skills");
    assert_eq!(items[0].installs, Some(2002939));
    assert!(items[0].is_official);
    assert_eq!(
        items[0].weekly_installs,
        vec![10, 20, 30, 40, 50, 60, 70, 80]
    );
    assert_eq!(items[1].skill_id, "low");
    assert!(!items[1].is_official);
    assert_eq!(items[1].weekly_installs.len(), 8);
}

#[test]
fn builtin_leaderboard_snapshot_supports_all_time_trending_and_hot_views() {
    let all_time = order_snapshot_for_view(Some("all-time"), 20);
    assert_eq!(all_time.len(), 20);
    assert_eq!(all_time[0].skill_id, "find-skills");
    assert!(all_time.iter().all(|item| item.weekly_installs.len() == 8));

    let trending = order_snapshot_for_view(Some("trending"), 20);
    assert_eq!(trending.len(), 20);
    assert!(
        trending[0].weekly_installs.last().copied().unwrap_or(0)
            >= trending[1].weekly_installs.last().copied().unwrap_or(0)
    );

    let hot = order_snapshot_for_view(Some("hot"), 20);
    assert_eq!(hot.len(), 20);
}

#[test]
fn parses_skill_markdown_from_embedded_rsc_preview_and_rest_html() {
    let html = r#"<script>self.__next_f.push([1,"{\"previewHtml\":\"<h1>Find Skills</h1><p>Discover and install <code>SKILL.md</code> packages.</p>\",\"restHtml\":\"<h2>Usage</h2><pre><code>npx skills add vercel-labs/skills --skill find-skills</code></pre>\"}"])</script>"#;
    let md = parse_skill_markdown_from_html(
        html,
        "find-skills",
        "vercel-labs/skills",
        Some("Fallback description"),
    )
    .expect("extracted markdown");
    assert!(md.contains("# Find Skills"), "md: {md}");
    assert!(md.contains("`SKILL.md`"), "md: {md}");
    assert!(md.contains("## Usage"), "md: {md}");
    assert!(
        md.contains("npx skills add vercel-labs/skills --skill find-skills"),
        "md: {md}"
    );
}

#[test]
fn parses_skill_description_skipping_site_boilerplate() {
    let html = r#"<script>{"name":"x","description":"A great skill that does things.\nUse it often."}</script>
        <script>{"url":"https://www.skills.sh","description":"Discover and install skills for AI agents."}</script>"#;
    // The site boilerplate appears second; the skill description must win
    // regardless of order, so put the real one first here and confirm.
    assert_eq!(
        parse_skill_description(html).as_deref(),
        Some("A great skill that does things.\nUse it often.")
    );
    assert_eq!(
        parse_skill_description(r#"{"description":"Discover and install skills for AI agents."}"#),
        None
    );
}

#[test]
fn every_agent_has_a_primary_skill_dir() {
    for agent in ALL_AGENTS {
        assert!(
            agent_primary_skill_dir(agent).is_some(),
            "{agent:?} should resolve a primary skills dir"
        );
    }
}

#[test]
fn every_agent_has_a_writable_global_skill_dir() {
    for agent in ALL_AGENTS {
        let dirs = skill_dirs(agent, None);
        assert!(
            dirs.iter()
                .any(|d| matches!(d.scope, AgentSkillScope::Global) && !d.read_only),
            "{agent:?} should have a writable global skills dir"
        );
    }
}

#[test]
fn deepseek_project_skills_walk_up_to_the_git_root() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join(".git"), "gitdir: /tmp/fake").unwrap();
    let nested = root.path().join("crates").join("agents");
    std::fs::create_dir_all(&nested).unwrap();

    let dirs = skill_dirs(AgentKind::DeepseekHarness, Some(&nested));
    assert!(
        dirs.iter().any(|dir| {
            dir.scope == AgentSkillScope::Project
                && dir.path == root.path().join(".dsh").join("skills")
        }),
        "DeepSeek project skills must hang off the git root, not the nested cwd"
    );
}

fn plant_owned_host_skill(agent_dir: &Path, skill_id: &str) {
    let skill = agent_dir.join(skill_id);
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "stale projection").unwrap();
    std::fs::write(skill.join(".dimo-plugin-owner"), HOST_MULTI_AGENT_PLUGIN_ID).unwrap();
}

#[test]
fn host_bot_skill_is_written_only_under_dimo_home() {
    let temp = tempfile::tempdir().unwrap();
    let codex = temp.path().join("codex");
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), codex.clone())]),
    };
    plant_owned_host_skill(&codex, LEGACY_MULTI_AGENT_SKILL_ID);
    plant_owned_host_skill(&codex, HOST_MULTI_AGENT_SKILL_ID);
    let plugin_store = temp
        .path()
        .join("store/.plugins")
        .join(HOST_MULTI_AGENT_PLUGIN_ID)
        .join(LEGACY_MULTI_AGENT_SKILL_ID);
    std::fs::create_dir_all(&plugin_store).unwrap();
    std::fs::write(plugin_store.join("SKILL.md"), "stale store").unwrap();

    let dest = temp.path().join("dimo-home/skills/dimo-bot");
    sync_host_multi_agent_skill_with_layout(true, &layout, &dest, UiLocale::En).unwrap();

    assert!(dest.join("SKILL.md").is_file());
    assert!(dest.join("SPACE-RULES.md").is_file());
    assert!(dest.join("MEMORY.md").is_file());
    assert!(
        std::fs::read_to_string(dest.join("SKILL.md"))
            .unwrap()
            .contains("name: dimo-bot")
    );
    assert!(!dest.join("COLLABORATION-SPACE.md").exists());
    assert!(!dest.join("SESSION-AND-DELEGATION.md").exists());
    assert!(
        !codex.join(LEGACY_MULTI_AGENT_SKILL_ID).exists(),
        "legacy Agent CLI projections must be removed"
    );
    assert!(
        !codex.join(HOST_MULTI_AGENT_SKILL_ID).exists(),
        "dimo-bot must not be projected into Agent CLI skill dirs"
    );
    assert!(
        !temp
            .path()
            .join("store/.plugins")
            .join(HOST_MULTI_AGENT_PLUGIN_ID)
            .exists()
    );

    sync_host_multi_agent_skill_with_layout(false, &layout, &dest, UiLocale::En).unwrap();
    assert!(!dest.exists());
}

#[test]
fn dimo_bot_skill_dir_is_under_dimo_home_skills() {
    let dir = dimo_bot_skill_dir();
    assert!(dir.is_absolute());
    assert_eq!(
        dir.file_name().and_then(|name| name.to_str()),
        Some(HOST_MULTI_AGENT_SKILL_ID)
    );
    assert_eq!(
        dir.parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str()),
        Some("skills")
    );
}

#[test]
fn plugin_projection_never_overwrites_an_unowned_same_name_skill() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([
            ("codex".to_string(), temp.path().join("codex")),
            ("claude_code".to_string(), temp.path().join("claude")),
        ]),
    };
    let source = temp.path().join("source/research");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("SKILL.md"), "plugin skill").unwrap();
    let user_skill = temp.path().join("codex/research");
    std::fs::create_dir_all(&user_skill).unwrap();
    std::fs::write(user_skill.join("SKILL.md"), "user skill").unwrap();

    let results = project_plugin_skills_with_layout(
        "dev.dimo.research",
        &[("research".to_string(), source.join("SKILL.md"))],
        &BTreeSet::from(["codex".to_string(), "claude_code".to_string()]),
        true,
        &layout,
        UiLocale::En,
    )
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(user_skill.join("SKILL.md")).unwrap(),
        "user skill"
    );
    assert!(results.iter().any(|result| {
        result.agent_id == "codex" && result.status == PluginSkillProjectionStatus::Collision
    }));
    assert_eq!(
        std::fs::read_to_string(temp.path().join("claude/research/SKILL.md")).unwrap(),
        "plugin skill"
    );
    assert!(owned_plugin_projection(
        &temp.path().join("claude/research"),
        "dev.dimo.research"
    ));
}

#[test]
fn plugin_projection_prunes_skills_the_plugin_no_longer_contributes() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([
            ("codex".to_string(), temp.path().join("codex")),
            ("claude_code".to_string(), temp.path().join("claude")),
        ]),
    };
    let sources = temp.path().join("source");
    let skill_source = |id: &str| {
        let dir = sources.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), format!("---\nname: {id}\n---\n")).unwrap();
        (id.to_string(), dir.join("SKILL.md"))
    };
    let all = vec![skill_source("kept"), skill_source("dropped")];
    let agents = BTreeSet::from(["codex".to_string(), "claude_code".to_string()]);
    let store = temp.path().join("store/.plugins/dev.dimo.science");

    let project = |skills: &[(String, PathBuf)]| {
        project_plugin_skills_with_layout(
            "dev.dimo.science",
            skills,
            &agents,
            true,
            &layout,
            UiLocale::En,
        )
        .unwrap()
    };
    project(&all);
    assert!(temp.path().join("codex/dropped/SKILL.md").is_file());

    // A later projection contributes only `kept`, as happens when a domain
    // is switched off or a package upgrade drops a Skill.
    let results = project(&all[..1]);

    assert!(temp.path().join("codex/kept/SKILL.md").is_file());
    assert!(!temp.path().join("codex/dropped").exists());
    assert!(!temp.path().join("claude/dropped").exists());
    assert!(!store.join("dropped").exists());
    assert!(
        store.join("kept/SKILL.md").is_file(),
        "pruning one Skill must not disturb its siblings"
    );
    assert!(
        results.iter().all(|result| result.skill_id != "dropped"),
        "a pruned Skill is reconciliation, not a per-Agent projection outcome"
    );
}

#[test]
fn bundled_plugin_development_skill_projects_into_agent_dirs() {
    let source = tempfile::tempdir().unwrap();
    let skill = source.path().join("SKILL.md");
    std::fs::write(
        &skill,
        "---\nname: dimo-plugin-development\ndescription: Develop a plugin.\n---\n# Develop\n",
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), temp.path().join("codex"))]),
    };

    let results = project_plugin_skills_with_layout(
        "dimo.plugin-development",
        &[("dimo-plugin-development".to_string(), skill)],
        &BTreeSet::from(["codex".to_string()]),
        false,
        &layout,
        UiLocale::En,
    )
    .unwrap();

    assert!(results.iter().any(|result| {
        result.agent_id == "codex" && result.status == PluginSkillProjectionStatus::Projected
    }));
    assert!(
        temp.path()
            .join("codex/dimo-plugin-development/SKILL.md")
            .is_file()
    );
}

/// Relative path and content of every file under `root`, without the marker
/// that records which Plugin owns a projection.
fn projected_files(root: &Path) -> BTreeMap<String, String> {
    fn visit(root: &Path, dir: &Path, files: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, files);
            } else if path.file_name().unwrap() != ".dimo-plugin-owner" {
                let relative = path.strip_prefix(root).unwrap().to_string_lossy();
                files.insert(
                    relative.replace('\\', "/"),
                    std::fs::read_to_string(&path).unwrap(),
                );
            }
        }
    }
    let mut files = BTreeMap::new();
    visit(root, root, &mut files);
    files
}

fn text_files<const N: usize>(files: [(&str, &str); N]) -> BTreeMap<String, String> {
    files
        .map(|(path, content)| (path.to_owned(), content.to_owned()))
        .into()
}

fn write_files(root: &Path, files: &BTreeMap<String, String>) {
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
}

#[test]
fn plugin_skill_projection_rejects_parent_and_current_directory_ids() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::new(),
    };
    for id in [".", ".."] {
        assert!(
            project_plugin_skills_with_layout(
                id,
                &[],
                &BTreeSet::new(),
                false,
                &layout,
                UiLocale::En,
            )
            .is_err()
        );
    }
}

#[test]
fn plugin_skill_projection_follows_the_ui_language() {
    let english = text_files([
        ("SKILL.md", "english"),
        ("references/a.md", "english a"),
        ("references/b.md", "english b"),
    ]);
    // `references/b.md` has no translation and falls back to the base file.
    let chinese = text_files([
        ("SKILL.md", "中文"),
        ("references/a.md", "中文 a"),
        ("references/b.md", "english b"),
        ("references/zh-only.md", "仅中文"),
    ]);

    for link in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let layout = SkillHostingLayout {
            store: temp.path().join("store"),
            agent_dirs: BTreeMap::from([("codex".to_string(), temp.path().join("codex"))]),
        };
        let source = temp.path().join("source/research");
        write_files(&source, &english);
        write_files(
            &source.join("locales/zh-CN"),
            &text_files([
                ("SKILL.md", "中文"),
                ("references/a.md", "中文 a"),
                ("references/zh-only.md", "仅中文"),
            ]),
        );
        let source_before = projected_files(&source);

        // Switching back also drops the file only the Chinese folder has.
        for (locale, expected) in [
            (UiLocale::En, &english),
            (UiLocale::ZhCn, &chinese),
            (UiLocale::En, &english),
        ] {
            let results = project_plugin_skills_with_layout(
                "acme.research",
                &[("research".to_string(), source.join("SKILL.md"))],
                &BTreeSet::from(["codex".to_string()]),
                link,
                &layout,
                locale,
            )
            .unwrap();
            assert!(
                results
                    .iter()
                    .all(|result| result.status == PluginSkillProjectionStatus::Projected),
                "a localized copy must not read as a user edit"
            );
            let projected = temp.path().join("codex/research");
            assert_eq!(&projected_files(&projected), expected);
            assert!(!projected.join("locales").exists());
        }
        assert_eq!(projected_files(&source), source_before);
    }
}

#[test]
fn plugin_skills_without_a_shipped_language_folder_project_unchanged() {
    for files in [
        text_files([("SKILL.md", "plain"), ("references/a.md", "a")]),
        // Not a language the UI ships, so these are the Skill's own files.
        text_files([
            ("SKILL.md", "plain"),
            ("locales/en.json", "{}"),
            ("locales/fr/SKILL.md", "français"),
        ]),
    ] {
        for locale in [UiLocale::En, UiLocale::ZhCn] {
            let temp = tempfile::tempdir().unwrap();
            let layout = SkillHostingLayout {
                store: temp.path().join("store"),
                agent_dirs: BTreeMap::from([("codex".to_string(), temp.path().join("codex"))]),
            };
            let source = temp.path().join("source/research");
            write_files(&source, &files);
            project_plugin_skills_with_layout(
                "acme.research",
                &[("research".to_string(), source.join("SKILL.md"))],
                &BTreeSet::from(["codex".to_string()]),
                true,
                &layout,
                locale,
            )
            .unwrap();
            assert_eq!(projected_files(&temp.path().join("codex/research")), files);
        }
    }
}

#[cfg(unix)]
#[test]
fn plugin_skill_projection_ignores_symlinks_in_a_language_folder() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), temp.path().join("codex"))]),
    };
    let source = temp.path().join("source/research");
    write_files(&source, &text_files([("SKILL.md", "english")]));
    write_files(
        &source.join("locales/zh-CN"),
        &text_files([("references/a.md", "中文 a")]),
    );
    // A discarded translation must never be dereferenced during the base copy.
    symlink_dir(
        &temp.path().join("missing"),
        &source.join("locales/zh-CN/dangling"),
    )
    .unwrap();
    std::fs::write(temp.path().join("secret"), "secret").unwrap();
    symlink_dir(
        &temp.path().join("secret"),
        &source.join("locales/zh-CN/SKILL.md"),
    )
    .unwrap();

    project_plugin_skills_with_layout(
        "acme.research",
        &[("research".to_string(), source.join("SKILL.md"))],
        &BTreeSet::from(["codex".to_string()]),
        true,
        &layout,
        UiLocale::ZhCn,
    )
    .unwrap();

    assert_eq!(
        projected_files(&temp.path().join("codex/research")),
        text_files([("SKILL.md", "english"), ("references/a.md", "中文 a")])
    );
}

#[test]
fn plugin_skill_projection_keeps_the_base_entry_on_a_type_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), temp.path().join("codex"))]),
    };
    let source = temp.path().join("source/research");
    let base = text_files([("SKILL.md", "english"), ("references/a.md", "english a")]);
    write_files(&source, &base);
    let project = || {
        project_plugin_skills_with_layout(
            "acme.research",
            &[("research".to_string(), source.join("SKILL.md"))],
            &BTreeSet::from(["codex".to_string()]),
            true,
            &layout,
            UiLocale::ZhCn,
        )
        .unwrap();
        projected_files(&temp.path().join("codex/research"))
    };

    write_files(
        &source.join("locales/zh-CN"),
        &text_files([("SKILL.md/note.md", "中文"), ("references", "中文")]),
    );
    assert_eq!(project(), base);

    // The language folder itself can also be a file.
    std::fs::remove_dir_all(source.join("locales")).unwrap();
    write_files(&source, &text_files([("locales/zh-CN", "中文")]));
    assert_eq!(project(), base);
}

#[test]
fn bundled_plugin_skills_with_a_chinese_folder_have_english_base_files() {
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    for skill in [
        "plugin-development/contents/skills/dimo-plugin-development",
        "session-enhance/contents/skills/dimo-session-enhance",
        "computer-use/contents/skills/computer-use",
        "tauri-ui-debugger/contents/skills/ui-element-tokens",
        "voice-input/contents/skills/voice-input",
    ] {
        let mut base = projected_files(&plugins.join(skill));
        let chinese = projected_files(&plugins.join(skill).join("locales/zh-CN"));
        base.retain(|path, _| !path.starts_with("locales/"));
        assert!(base.keys().eq(chinese.keys()), "{skill}");
        for (path, content) in &base {
            assert!(
                !content
                    .chars()
                    .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
                "{skill}/{path} still contains Chinese"
            );
        }
    }
}

#[test]
fn removing_a_plugin_deletes_only_its_owned_skill_projections() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([
            ("codex".to_string(), temp.path().join("codex")),
            ("claude_code".to_string(), temp.path().join("claude")),
        ]),
    };
    let source = temp.path().join("source/research");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("SKILL.md"), "plugin skill").unwrap();
    project_plugin_skills_with_layout(
        "dev.dimo.research",
        &[("research".to_string(), source.join("SKILL.md"))],
        &BTreeSet::from(["codex".to_string(), "claude_code".to_string()]),
        true,
        &layout,
        UiLocale::En,
    )
    .unwrap();
    let user_skill = temp.path().join("codex/notes");
    std::fs::create_dir_all(&user_skill).unwrap();
    std::fs::write(user_skill.join("SKILL.md"), "user skill").unwrap();

    remove_plugin_skill_projections_with_layout(
        "dev.dimo.research",
        &["research".to_owned(), "notes".to_owned()],
        &layout,
    )
    .unwrap();

    assert!(!temp.path().join("codex/research").exists());
    assert!(!temp.path().join("claude/research").exists());
    assert!(
        !temp
            .path()
            .join("store/.plugins/dev.dimo.research")
            .exists()
    );
    assert_eq!(
        std::fs::read_to_string(user_skill.join("SKILL.md")).unwrap(),
        "user skill"
    );
}

#[test]
fn custom_agent_skills_require_an_explicit_storage_declaration() {
    assert!(resolved_skill_dirs("local-reviewer", None, None).is_err());

    let directory = std::env::temp_dir().join("dimo-custom-agent-skills");
    let storage = CustomAgentSkillStorage {
        agent_id: "local-reviewer".to_string(),
        shared_store: true,
        directory: Some(directory.clone()),
    };
    let workspace = std::env::temp_dir().join("dimo-custom-agent-workspace");
    let (dirs, allow_markdown) =
        resolved_skill_dirs("local-reviewer", Some(&storage), Some(&workspace)).unwrap();

    assert!(!allow_markdown);
    assert_eq!(dirs.first().map(|dir| &dir.path), Some(&directory));
    assert!(dirs.iter().any(|dir| {
        dir.scope == AgentSkillScope::Project
            && dir.path == workspace.join(".agents").join("skills")
    }));
}

#[tokio::test]
async fn saved_cline_data_root_resolves_the_sibling_skills_directory() {
    let root = tempfile::tempdir().unwrap();
    let cline_root = root.path().join(".cline");
    let data_root = cline_root.join("data");
    let environment = HashMap::from([("CLINE_DIR".to_string(), data_root.display().to_string())]);

    let paths = with_saved_agent_environment(environment, async {
        skill_dirs(AgentKind::Cline, None)
            .into_iter()
            .map(|dir| dir.path)
            .collect::<Vec<_>>()
    })
    .await;

    assert!(paths.contains(&cline_root.join("skills")));
    assert!(!paths.contains(&data_root.join("skills")));
}

#[test]
fn physical_skill_paths_normalize_parent_segments_and_symlinked_ancestors() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    let lexical = real.join("nested").join("..").join("skill");
    let expected = physical_path_key(&real.join("skill"));

    assert_eq!(physical_path_key(&lexical), expected);

    #[cfg(unix)]
    {
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(physical_path_key(&link.join("skill")), expected);
    }
}

#[cfg(unix)]
#[test]
fn existing_managed_skill_symlink_never_collapses_into_the_central_source() {
    let root = tempfile::tempdir().unwrap();
    let central = root.path().join("central").join("example");
    let destination = root.path().join("agent").join("skills").join("example");
    std::fs::create_dir_all(&central).unwrap();
    std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&central, &destination).unwrap();

    let mut destinations = BTreeMap::new();
    merge_hosting_destination(&mut destinations, destination.clone(), true);

    let key = destinations.keys().next().unwrap();
    assert_eq!(key, &physical_path_key(&destination));
    assert_ne!(key, &std::fs::canonicalize(&central).unwrap());
    place_skill(&central, key, true).unwrap();
    assert!(central.is_dir());
    assert_eq!(
        std::fs::canonicalize(key).unwrap(),
        std::fs::canonicalize(&central).unwrap()
    );
}

#[tokio::test]
async fn saved_hermes_home_expands_tilde_for_skills() {
    let environment =
        HashMap::from([("HERMES_HOME".to_string(), "~/.hermes-dimo-test".to_string())]);
    let paths = with_saved_agent_environment(environment, async {
        skill_dirs(AgentKind::Hermes, None)
            .into_iter()
            .map(|dir| dir.path)
            .collect::<Vec<_>>()
    })
    .await;

    assert!(
        paths.contains(
            &dirs::home_dir()
                .unwrap()
                .join(".hermes-dimo-test")
                .join("skills")
        )
    );
}

#[test]
fn hermes_and_fixed_custom_storage_report_only_supported_scopes() {
    let hermes = skills_surface(AgentKind::Hermes);
    assert!(hermes.global_supported);
    assert!(!hermes.project_supported);

    let storage = CustomAgentSkillStorage {
        agent_id: "fixed-reviewer".to_string(),
        shared_store: false,
        directory: Some(std::env::temp_dir().join("fixed-reviewer-skills")),
    };
    let (dirs, _) = resolved_skill_dirs("fixed-reviewer", Some(&storage), None).unwrap();
    assert!(dirs.iter().all(|dir| dir.scope == AgentSkillScope::Global));
}

#[test]
fn marketplace_target_validation_accepts_declared_custom_agents() {
    let storage = CustomAgentSkillStorage {
        agent_id: "local-reviewer".to_string(),
        shared_store: true,
        directory: None,
    };
    assert_eq!(
        parse_agent_keys(&["local-reviewer".to_string()], &[storage])
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        ["local-reviewer"]
    );
}

#[test]
fn dimo_bot_skill_states_space_protocol_and_core_tools() {
    let skill = include_str!("dimo-bot/SKILL.md");
    let en = (
        include_str!("dimo-bot/SPACE-RULES.md"),
        include_str!("dimo-bot/MEMORY.md"),
        [
            "[Done]",
            "[Context and constraints]",
            "[Remaining work and closure]",
        ],
    );
    let zh = (
        include_str!("dimo-bot/SPACE-RULES.zh-CN.md"),
        include_str!("dimo-bot/MEMORY.zh-CN.md"),
        ["【已完成】", "【上下文与约束】", "【待办与闭环】"],
    );
    for (playbook, memory, handoff_sections) in [en, zh] {
        assert_dimo_bot_skill_contract(skill, playbook, memory, handoff_sections);
    }
}

fn assert_dimo_bot_skill_contract(
    skill: &str,
    playbook: &str,
    memory: &str,
    handoff_sections: [&str; 3],
) {
    for body in [skill, playbook, memory] {
        assert!(
            !body.contains("我正在查看项目中"),
            "progress examples must stay out of skill text"
        );
        assert!(
            !body.contains("我已经查看了项目的完整架构"),
            "progress examples must stay out of skill text"
        );
        assert!(body.contains("Bot Home"), "missing Bot Home term");
    }
    for body in [skill, playbook] {
        assert!(body.contains("GroupSpace"), "missing GroupSpace term");
        assert!(body.contains("[PASS]"), "missing silent-pass token");
        assert!(body.contains("@BotName"), "missing GroupSpace @ addressing");
    }
    // Bot Coordinator invariants in SKILL.md
    assert!(
        skill.contains("<dimo_bot_v2_preamble>")
            && skill.contains("<bot_context_delta>")
            && skill.contains("<untrusted_memory_data>"),
        "SKILL.md must document preamble/delta injection and untrusted memory fencing"
    );
    assert!(
        skill.contains("SOUL.md")
            && skill.contains("MEMORY.md")
            && skill.contains("memory/topics/")
            && skill.contains("memory/journal/"),
        "SKILL.md must document the 4-tier Bot Home memory hierarchy"
    );
    assert!(
        skill.contains("new_worktree")
            && skill.contains("existing_worktree")
            && skill.contains("inheritable_by_workers")
            && skill.contains("dismissed"),
        "SKILL.md must document worktree strategies, inheritable connector grants, and dismissed status"
    );
    for cmd in [
        "dimo item create",
        "dimo item update",
        "dimo item list",
        "dimo item resolve",
        "dimo worker dispatch",
        "dimo worker batch-dispatch",
        "dimo worker inspect",
        "dimo worker steer",
        "dimo worker respond",
        "dimo worker cancel",
        "dimo worker transfer",
        "dimo session hand-to-bot",
        "dimo env topology",
        "dimo bot offer",
        "dimo bot google-setup",
        "dimo bot automation",
        "dimo bot memory read",
        "dimo bot memory write",
        "dimo bot memory search",
        "dimo browser",
        "dimo ask",
        "dimo secret offer",
        "dimo skills get",
    ] {
        assert!(skill.contains(cmd), "missing Bot CLI command `{cmd}`");
    }
    // GroupSpace playbook invariants
    assert!(
        playbook.contains("~/.dimo/groups/<slug>/")
            && playbook.contains("GROUP.md")
            && playbook.contains("supervisor_led")
            && playbook.contains("lead_coordinated")
            && playbook.contains("peer_round_robin"),
        "SPACE-RULES.md must document global GroupSpace home, GROUP.md, and all 3 governance modes"
    );
    assert!(
        playbook.contains("collection/")
            && playbook.contains("group_id")
            && playbook.contains("dimo worker transfer")
            && playbook.contains("dimo session hand-to-bot")
            && playbook.contains("WhoCanAsk"),
        "SPACE-RULES.md must document collection handoffs, shared BotItems, CLI handoffs, and IM WhoCanAsk"
    );
    assert!(
        handoff_sections
            .iter()
            .all(|section| playbook.contains(section)),
        "SPACE-RULES.md must retain concise incremental handoff sections"
    );
    // Guarded 4-tier MEMORY.md invariants
    assert!(
        memory.contains("<data_dir>/bots/<bot_id>/")
            && memory.contains("memory/topics/<slug>.md")
            && memory.contains("memory/journal/YYYY-MM.md")
            && memory.contains("memory/archive.md")
            && memory.contains("<untrusted_memory_data>"),
        "MEMORY.md must document all 4 Bot Home memory tiers and prompt-injection fence"
    );
    assert!(
        memory.contains("dimo bot memory read")
            && memory.contains("dimo bot memory write")
            && memory.contains("dimo bot memory search")
            && memory.contains("match_text")
            && memory.contains("SecretScanner")
            && memory.contains("Re-add Guard")
            && memory.contains("builtin:memory-tidy-up"),
        "MEMORY.md must document CLI memory contracts, SecretScanner, Re-add Guard, and memory-tidy-up"
    );
    // Ensure zero V1 / legacy MCP drift remains in dimo-bot skill docs
    for body in [skill, playbook, memory] {
        for obsolete in [
            "post_space_message",
            "read_space_messages",
            "~/.dimo/spaces/<space_id>",
            "fact_id",
            "Dimo-superagent-mcp",
            "Workspace Hand-over",
        ] {
            assert!(
                !body.contains(obsolete),
                "obsolete token `{obsolete}` must not appear in dimo-bot skill docs"
            );
        }
    }
}

#[test]
fn shared_hosting_destinations_keep_a_selected_owner() {
    let shared = PathBuf::from("/tmp/shared-skills/example");
    let mut destinations = BTreeMap::new();

    merge_hosting_destination(&mut destinations, shared.clone(), true);
    merge_hosting_destination(&mut destinations, shared.clone(), false);

    assert_eq!(destinations.get(&physical_path_key(&shared)), Some(&true));
}

#[test]
fn sync_host_multi_agent_skill_updates_in_place_without_deleting_live_dir() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), temp.path().join("codex"))]),
    };
    let dest = temp.path().join("dimo-bot");

    sync_host_multi_agent_skill_with_layout(true, &layout, &dest, UiLocale::En).unwrap();
    assert!(dest.join("SKILL.md").is_file());
    assert!(dest.join("SPACE-RULES.md").is_file());
    assert!(dest.join("MEMORY.md").is_file());

    // Write a stale file and hold an open file handle to SKILL.md while re-syncing
    let stale = dest.join("STALE.md");
    std::fs::write(&stale, "stale").unwrap();
    let _open_handle = std::fs::File::open(dest.join("SKILL.md")).unwrap();

    sync_host_multi_agent_skill_with_layout(true, &layout, &dest, UiLocale::En).unwrap();
    assert!(!stale.exists(), "stale entry should be pruned");
    assert!(dest.join("SKILL.md").is_file());
}

#[test]
fn sync_bot_home_skills_projects_builtin_and_custom_skills_and_prunes_stale_entries() {
    let temp = tempfile::tempdir().unwrap();
    let host_skill_dir = temp.path().join("host-dimo-bot");
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::new(),
    };
    sync_host_multi_agent_skill_with_layout(true, &layout, &host_skill_dir, UiLocale::En).unwrap();

    let bot_home = temp.path().join("bot-home");
    let custom_skill = bot_home.join("skills/deploy-guard");
    std::fs::create_dir_all(&custom_skill).unwrap();
    std::fs::write(
        custom_skill.join("SKILL.md"),
        "---\nname: deploy-guard\ndescription: Guard production rollouts\n---\n\n# v1\n",
    )
    .unwrap();

    // Preserve any unmanaged user-created entry in .agents/skills.
    let unmanaged = bot_home.join(".agents/skills/manual-skill");
    std::fs::create_dir_all(&unmanaged).unwrap();
    std::fs::write(unmanaged.join("SKILL.md"), "# manual\n").unwrap();

    sync_bot_home_skills_with_host_dir(&bot_home, Some("codex"), &host_skill_dir).unwrap();

    for dot_root in [".agents", ".claude", ".codex"] {
        let dot_dir = bot_home.join(dot_root);
        assert!(
            dot_dir.join(BOT_SKILL_PROJECTION_MARKER).is_file(),
            "{dot_root} must carry projection marker"
        );
        assert!(
            dot_dir.join("skills/dimo-bot/SKILL.md").is_file(),
            "{dot_root} must project dimo-bot SKILL.md"
        );
        assert!(
            dot_dir.join("skills/dimo-bot/SPACE-RULES.md").is_file(),
            "{dot_root} must project dimo-bot SPACE-RULES.md"
        );
        let projected_custom =
            std::fs::read_to_string(dot_dir.join("skills/deploy-guard/SKILL.md")).unwrap();
        assert!(projected_custom.contains("# v1"));
    }
    assert!(unmanaged.join("SKILL.md").is_file());

    // Update custom skill and re-sync.
    std::fs::write(
        custom_skill.join("SKILL.md"),
        "---\nname: deploy-guard\ndescription: Guard production rollouts\n---\n\n# v2\n",
    )
    .unwrap();
    sync_bot_home_skills_with_host_dir(&bot_home, Some("codex"), &host_skill_dir).unwrap();
    let updated =
        std::fs::read_to_string(bot_home.join(".claude/skills/deploy-guard/SKILL.md")).unwrap();
    assert!(updated.contains("# v2"));

    // Delete custom skill and verify stale managed projection is pruned while dimo-bot & unmanaged stay.
    std::fs::remove_dir_all(&custom_skill).unwrap();
    sync_bot_home_skills_with_host_dir(&bot_home, Some("codex"), &host_skill_dir).unwrap();
    assert!(!bot_home.join(".agents/skills/deploy-guard").exists());
    assert!(!bot_home.join(".claude/skills/deploy-guard").exists());
    assert!(!bot_home.join(".codex/skills/deploy-guard").exists());
    assert!(bot_home.join(".agents/skills/dimo-bot/SKILL.md").is_file());
    assert!(unmanaged.join("SKILL.md").is_file());
}

#[test]
fn host_skills_follow_the_ui_language_and_english_ones_contain_no_chinese() {
    let temp = tempfile::tempdir().unwrap();
    let store = temp.path().join("skills");
    let layout = SkillHostingLayout {
        store: store.clone(),
        agent_dirs: BTreeMap::from([("codex".to_string(), temp.path().join("codex"))]),
    };
    let bot_skill = store.join("dimo-bot");
    let bot_home = temp.path().join("bot-home");
    std::fs::create_dir_all(&bot_home).unwrap();
    let project = |locale| {
        sync_host_multi_agent_skill_with_layout(true, &layout, &bot_skill, locale).unwrap();
        sync_builtin_workflow_pulse_skills_with_layout(&layout, locale).unwrap();
        sync_bot_home_skills_with_host_dir(&bot_home, Some("codex"), &bot_skill).unwrap();
    };
    let roots = [
        store.clone(),
        temp.path().join("codex"),
        bot_home.join(".agents/skills"),
    ];

    project(UiLocale::En);
    assert!(host_bot_skill_is_current(&bot_skill, UiLocale::En));
    assert!(!host_bot_skill_is_current(&bot_skill, UiLocale::ZhCn));
    for root in &roots {
        for entry in std::fs::read_dir(root).unwrap().flatten() {
            for file in std::fs::read_dir(entry.path()).unwrap().flatten() {
                let text = std::fs::read_to_string(file.path()).unwrap();
                assert!(
                    !text.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)),
                    "{} contains Chinese",
                    file.path().display()
                );
            }
        }
    }

    // Switching the UI language replaces the projected copies in place.
    project(UiLocale::ZhCn);
    assert!(host_bot_skill_is_current(&bot_skill, UiLocale::ZhCn));
    assert_eq!(
        std::fs::read_to_string(roots[2].join("dimo-bot/SPACE-RULES.md")).unwrap(),
        include_str!("dimo-bot/SPACE-RULES.zh-CN.md")
    );
    for root in &roots {
        assert_eq!(
            std::fs::read_to_string(root.join("dimo-browser/SKILL.md")).unwrap(),
            include_str!("dimo-browser/SKILL.zh-CN.md")
        );
    }
}

#[test]
fn remove_skill_entry_handles_directory_symlinks_and_readonly_directories() {
    let temp = tempfile::tempdir().unwrap();
    let target_dir = temp.path().join("target-skill");
    std::fs::create_dir_all(&target_dir).unwrap();
    std::fs::write(target_dir.join("SKILL.md"), "---\nname: target\n---\n").unwrap();

    let link_path = temp.path().join("linked-skill");
    if symlink_dir(&target_dir, &link_path).is_ok() {
        remove_if_exists(&link_path).expect("directory symlink must be removable");
        assert!(!link_path.exists());
        assert!(
            target_dir.join("SKILL.md").is_file(),
            "removing directory symlink must not delete target contents"
        );
    }

    let readonly_dir = temp.path().join("readonly-skill");
    std::fs::create_dir_all(&readonly_dir).unwrap();
    let readonly_file = readonly_dir.join("SKILL.md");
    std::fs::write(&readonly_file, "---\nname: ro\n---\n").unwrap();
    let mut perms = std::fs::metadata(&readonly_file).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&readonly_file, perms).unwrap();

    remove_if_exists(&readonly_dir).expect("readonly skill directory must be removable");
    assert!(!readonly_dir.exists());
}

#[test]
fn sync_builtin_workflow_pulse_skills_projects_into_store_and_agents() {
    let temp = tempfile::tempdir().unwrap();
    let codex_dir = temp.path().join("codex");
    let legacy_plugin_skill = codex_dir.join("dimo-workflow-creator");
    std::fs::create_dir_all(&legacy_plugin_skill).unwrap();
    std::fs::write(legacy_plugin_skill.join("SKILL.md"), "legacy").unwrap();
    std::fs::write(
        legacy_plugin_skill.join(".dimo-plugin-owner"),
        "dimo.workflow-creator",
    )
    .unwrap();

    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), codex_dir.clone())]),
    };
    sync_builtin_workflow_pulse_skills_with_layout(&layout, UiLocale::En).unwrap();

    for skill_id in [
        "dimo-cli",
        "dimo-browser",
        "dimo-chat-visuals",
        "dimo-workflow-creator",
        "pulse-workflow-author",
        "pulse-automation-architect",
    ] {
        assert!(layout.store.join(skill_id).join("SKILL.md").is_file());
        assert!(codex_dir.join(skill_id).join("SKILL.md").is_file());
    }
    let updated =
        std::fs::read_to_string(codex_dir.join("dimo-workflow-creator/SKILL.md")).unwrap();
    assert!(updated.contains("dimo workflow"));
    assert!(!updated.contains("Dimo-superagent-mcp"));
    assert!(
        !codex_dir
            .join("dimo-workflow-creator/.dimo-plugin-owner")
            .exists()
    );
}

#[test]
fn sync_builtin_dimo_cli_updates_owned_copies_and_respects_user_owned_dir() {
    let temp = tempfile::tempdir().unwrap();
    let claude_dir = temp.path().join("claude");
    let codex_dir = temp.path().join("codex");
    let gemini_dir = temp.path().join("gemini");
    let agents_dir = temp.path().join("agents");

    // Stale built-in-owned copy in codex must be upgraded cleanly.
    let stale_builtin = codex_dir.join("dimo-cli");
    std::fs::create_dir_all(&stale_builtin).unwrap();
    std::fs::write(stale_builtin.join("SKILL.md"), "stale dimo-cli").unwrap();
    std::fs::write(
        stale_builtin.join(".dimo-builtin-owner"),
        "host.workflow-pulse",
    )
    .unwrap();

    // User-owned custom dimo-cli directory in gemini (no owner marker) must never be overwritten.
    let user_custom = gemini_dir.join("dimo-cli");
    std::fs::create_dir_all(&user_custom).unwrap();
    std::fs::write(user_custom.join("SKILL.md"), "# User Custom dimo-cli\n").unwrap();

    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([
            ("claude_code".to_string(), claude_dir.clone()),
            ("codex".to_string(), codex_dir.clone()),
            ("gemini".to_string(), gemini_dir.clone()),
            ("agents".to_string(), agents_dir.clone()),
        ]),
    };

    sync_builtin_workflow_pulse_skills_with_layout(&layout, UiLocale::En).unwrap();

    let expected = include_str!("dimo-cli/SKILL.md");
    assert_eq!(
        std::fs::read_to_string(layout.store.join("dimo-cli/SKILL.md")).unwrap(),
        expected
    );
    for dir in [&claude_dir, &codex_dir, &agents_dir] {
        assert_eq!(
            std::fs::read_to_string(dir.join("dimo-cli/SKILL.md")).unwrap(),
            expected,
            "{} should receive latest dimo-cli SKILL.md",
            dir.display()
        );
    }
    assert_eq!(
        std::fs::read_to_string(user_custom.join("SKILL.md")).unwrap(),
        "# User Custom dimo-cli\n",
        "non-Dimo user-owned dimo-cli directory must not be overwritten"
    );
}

#[test]
fn sync_bot_home_skills_projects_dimo_bot_browser_and_dimo_cli() {
    let temp = tempfile::tempdir().unwrap();
    let skills_store = temp.path().join("dimo-home/skills");
    let layout = SkillHostingLayout {
        store: skills_store.clone(),
        agent_dirs: BTreeMap::new(),
    };
    let host_bot_skill_dir = skills_store.join("dimo-bot");
    sync_host_multi_agent_skill_with_layout(true, &layout, &host_bot_skill_dir, UiLocale::En)
        .unwrap();
    sync_builtin_workflow_pulse_skills_with_layout(&layout, UiLocale::En).unwrap();

    let bot_home = temp.path().join("bot-home");
    std::fs::create_dir_all(&bot_home).unwrap();

    sync_bot_home_skills_with_host_dir(&bot_home, Some("codex"), &host_bot_skill_dir).unwrap();

    for dot_root in [".agents", ".claude", ".codex"] {
        let skills_root = bot_home.join(dot_root).join("skills");
        for skill_id in ["dimo-bot", "dimo-browser", "dimo-chat-visuals", "dimo-cli"] {
            let md = skills_root.join(skill_id).join("SKILL.md");
            assert!(
                md.is_file(),
                "{dot_root} in Bot Home must project {skill_id}/SKILL.md"
            );
        }
        assert!(
            std::fs::read_to_string(skills_root.join("dimo-cli/SKILL.md"))
                .unwrap()
                .contains("dimo skills get")
        );
        assert!(
            std::fs::read_to_string(skills_root.join("dimo-browser/SKILL.md"))
                .unwrap()
                .contains("dimo browser")
        );
        assert!(
            std::fs::read_to_string(skills_root.join("dimo-chat-visuals/SKILL.md"))
                .unwrap()
                .contains("::dimo-visual")
        );
    }
}

#[test]
fn embedded_dimo_cli_skill_matches_repo_copy_and_all_builtins_are_cli_first() {
    let embedded_cli = include_str!("dimo-cli/SKILL.md");
    let repo_cli_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.agents/skills/dimo-cli/SKILL.md");
    let repo_cli = std::fs::read_to_string(&repo_cli_path).unwrap_or_else(|err| {
        panic!(
            "failed to read repo dimo-cli skill at {}: {err}",
            repo_cli_path.display()
        )
    });
    assert_eq!(
        embedded_cli.replace("\r\n", "\n"),
        repo_cli.replace("\r\n", "\n"),
        "crates/agents/src/skills/dimo-cli/SKILL.md must stay 100% identical to .agents/skills/dimo-cli/SKILL.md"
    );

    let all_builtins = [
        ("dimo-cli/SKILL.md", embedded_cli),
        ("dimo-bot/SKILL.md", include_str!("dimo-bot/SKILL.md")),
        (
            "dimo-bot/SPACE-RULES.md",
            include_str!("dimo-bot/SPACE-RULES.md"),
        ),
        ("dimo-bot/MEMORY.md", include_str!("dimo-bot/MEMORY.md")),
        (
            "dimo-browser/SKILL.md",
            include_str!("dimo-browser/SKILL.md"),
        ),
        (
            "dimo-chat-visuals/SKILL.md",
            include_str!("dimo-chat-visuals/SKILL.md"),
        ),
        (
            "dimo-workflow-creator/SKILL.md",
            include_str!("dimo-workflow-creator/SKILL.md"),
        ),
        (
            "pulse-automation-architect/SKILL.md",
            include_str!("pulse-automation-architect/SKILL.md"),
        ),
        (
            "pulse-workflow-author/SKILL.md",
            include_str!("pulse-workflow-author/SKILL.md"),
        ),
    ];

    for (name, body) in all_builtins {
        assert!(
            !body.contains("Dimo-superagent-mcp"),
            "{name} must not reference legacy Dimo-superagent-mcp"
        );
    }

    assert!(include_str!("dimo-browser/SKILL.md").contains("dimo browser tabs"));
    assert!(include_str!("dimo-browser/SKILL.md").contains("dimo secret offer"));
    assert!(include_str!("dimo-chat-visuals/SKILL.md").contains("::dimo-visual"));
    assert!(include_str!("dimo-chat-visuals/SKILL.md").contains("<!DOCTYPE html>"));
    assert!(include_str!("dimo-workflow-creator/SKILL.md").contains("dimo workflow patch"));
    assert!(include_str!("pulse-automation-architect/SKILL.md").contains("dimo pulse rule-save"));
    assert!(include_str!("pulse-workflow-author/SKILL.md").contains("dimo workflow patch"));
    assert!(include_str!("pulse-workflow-author/SKILL.md").contains("dimo pulse rule-save"));
}

#[test]
fn codex_skills_traversal_budget_detects_entry_and_dir_overflows_and_ranks_heaviest_subdirs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    let small = root.join("small-skill");
    let heavy = root.join("bloated-skill");
    std::fs::create_dir_all(&small).unwrap();
    std::fs::create_dir_all(heavy.join("node_modules/pkg")).unwrap();
    std::fs::write(small.join("SKILL.md"), "ok").unwrap();
    for idx in 0..8 {
        std::fs::write(heavy.join(format!("file-{idx}.txt")), "x").unwrap();
    }

    // Under budget returns None.
    assert!(check_codex_skills_traversal_budget_with_limits(&root, 100, 100, 6).is_none());

    // Entry overflow stops promptly and flags `bloated-skill` first.
    let overflow = check_codex_skills_traversal_budget_with_limits(&root, 6, 100, 6)
        .expect("should detect entry overflow");
    assert!(overflow.entries_scanned > 6);
    assert_eq!(overflow.heaviest_subdirs[0].name, "bloated-skill");
    let diag = overflow.format_diagnostic();
    assert!(diag.contains("bloated-skill"));
    assert!(diag.contains("~/.agents/skills"));

    // Dir overflow stops promptly when max_dirs is exceeded.
    let dir_overflow = check_codex_skills_traversal_budget_with_limits(&root, 100, 2, 6)
        .expect("should detect dir overflow");
    assert!(dir_overflow.dirs_scanned > 2);
    assert!(dir_overflow.format_diagnostic().contains("directories"));
}

#[test]
fn codex_skills_traversal_budget_respects_max_depth_and_guards_symlink_cycles() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    let deep = root.join("skill-a/d2/d3/d4");
    std::fs::create_dir_all(&deep).unwrap();
    for idx in 0..10 {
        std::fs::write(deep.join(format!("deep-{idx}.txt")), "x").unwrap();
    }

    // With max_depth = 2, entries at depth 4/5 are never visited so budget is not exceeded.
    assert!(check_codex_skills_traversal_budget_with_limits(&root, 8, 8, 2).is_none());
    // With max_depth = 6, those deep entries are visited and trigger overflow.
    assert!(check_codex_skills_traversal_budget_with_limits(&root, 8, 8, 6).is_some());

    // Directory symlink cycle back to root must not loop infinitely.
    let cycle_root = temp.path().join("cycle-skills");
    let sub = cycle_root.join("looping");
    std::fs::create_dir_all(&sub).unwrap();
    let _ = symlink_dir(&cycle_root, &sub.join("back-to-root"));
    assert!(check_codex_skills_traversal_budget_with_limits(&cycle_root, 50, 50, 6).is_none());
}

#[test]
fn codex_skills_traversal_error_enrichment_lists_offenders_and_is_idempotent() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    let heavy = root.join("huge-vendor");
    std::fs::create_dir_all(&heavy).unwrap();
    for idx in 0..6 {
        std::fs::write(heavy.join(format!("f-{idx}.txt")), "x").unwrap();
    }

    let raw = "failed to load skills: skills scan reached its traversal limit";
    let enriched = enrich_codex_skills_traversal_error_with_limits(raw, &[root], 4, 10, 6)
        .expect("should enrich traversal limit error");
    assert!(enriched.contains("huge-vendor"));
    assert!(enriched.contains("~/.agents/skills"));

    // Second enrichment pass must be a no-op (idempotent).
    assert!(enrich_codex_skills_traversal_error_with_limits(&enriched, &[], 4, 10, 6).is_none());

    // Unrelated errors are untouched.
    assert!(
        enrich_codex_skills_traversal_error_with_limits("random rpc error", &[], 4, 10, 6)
            .is_none()
    );
}

#[tokio::test]
async fn list_agent_skills_discovers_bot_home_skills_directory_directly() {
    let temp = tempfile::tempdir().unwrap();
    let bot_home = temp.path().join("bot-123");
    std::fs::create_dir_all(bot_home.join("skills/release-check")).unwrap();
    std::fs::write(bot_home.join("bot.json"), r#"{"id":"bot-123"}"#).unwrap();
    std::fs::write(
        bot_home.join("skills/release-check/SKILL.md"),
        "---\nname: release-check\ndescription: Verify release checklist.\n---\n\n# Release\n",
    )
    .unwrap();
    // Projected dimo-bot skill in `.agents/skills` should also be visible even for ClaudeCode.
    std::fs::create_dir_all(bot_home.join(".agents/skills/dimo-bot")).unwrap();
    std::fs::write(
        bot_home.join(".agents/skills/dimo-bot/SKILL.md"),
        "---\nname: dimo-bot\ndescription: Bot operating protocol.\n---\n",
    )
    .unwrap();

    let bot_home_str = bot_home.to_string_lossy().to_string();

    // ClaudeCode discovers `<bot_home>/skills/release-check` directly (even before `.claude/skills` sync)
    // AND projected `.agents/skills/dimo-bot`.
    let claude = list_agent_skills_with_storage(
        "claude_code".to_string(),
        Some(bot_home_str.clone()),
        None,
    )
    .await
    .unwrap();
    assert!(claude.supported);
    assert!(claude.project_supported);
    let project_ids: Vec<&str> = claude
        .skills
        .iter()
        .filter(|s| s.scope == AgentSkillScope::Project)
        .map(|s| s.id.as_str())
        .collect();
    assert!(project_ids.contains(&"release-check"));
    assert!(project_ids.contains(&"dimo-bot"));
    let release_skill = claude
        .skills
        .iter()
        .find(|s| s.scope == AgentSkillScope::Project && s.id == "release-check")
        .unwrap();
    assert_eq!(
        release_skill.description.as_deref(),
        Some("Verify release checklist.")
    );
    assert!(!release_skill.read_only);

    // Reading the Bot Home skill works through `read_agent_skill_with_storage` as well.
    let content = read_agent_skill_with_storage(
        "claude_code".to_string(),
        AgentSkillScope::Project,
        "release-check".to_string(),
        Some(bot_home_str.clone()),
        None,
    )
    .await
    .unwrap();
    assert!(content.content.contains("# Release"));

    // Hermes (no native project skill dirs) & unknown agents still discover Bot Home skills.
    let hermes =
        list_agent_skills_with_storage("hermes".to_string(), Some(bot_home_str.clone()), None)
            .await
            .unwrap();
    assert!(hermes.project_supported);
    assert!(
        hermes
            .skills
            .iter()
            .any(|s| s.scope == AgentSkillScope::Project && s.id == "release-check")
    );

    let unknown = list_agent_skills_with_storage(
        "custom-unregistered-bot-agent".to_string(),
        Some(bot_home_str),
        None,
    )
    .await
    .unwrap();
    assert!(unknown.supported);
    assert!(unknown.project_supported);
    assert!(
        unknown
            .skills
            .iter()
            .any(|s| s.scope == AgentSkillScope::Project && s.id == "release-check")
    );

    // Ordinary workspace without `bot.json` must NOT scan `<workspace>/skills/` for ClaudeCode.
    let plain_workspace = temp.path().join("plain-repo");
    std::fs::create_dir_all(plain_workspace.join("skills/not-a-claude-skill")).unwrap();
    std::fs::write(
        plain_workspace.join("skills/not-a-claude-skill/SKILL.md"),
        "---\nname: not-a-claude-skill\n---\n",
    )
    .unwrap();
    let plain = list_agent_skills_with_storage(
        "claude_code".to_string(),
        Some(plain_workspace.to_string_lossy().to_string()),
        None,
    )
    .await
    .unwrap();
    assert!(
        !plain
            .skills
            .iter()
            .any(|s| s.scope == AgentSkillScope::Project && s.id == "not-a-claude-skill")
    );
}
