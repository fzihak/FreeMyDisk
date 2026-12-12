use freemydisk_core::cleanup::matchers::is_subpath_protected;
use freemydisk_core::cleanup::rule_engine::RuleEngine;
use freemydisk_core::shared::paths::expand_path_variables;
use std::fs;
use tempfile::tempdir;

#[test]
fn test_builtin_rules_load_and_validate() {
    let engine = RuleEngine::new();
    assert!(
        engine.rules().len() >= 119,
        "Expected at least 119 built-in rules, found {}",
        engine.rules().len()
    );

    let has_temp = engine
        .rules()
        .iter()
        .any(|r| r.rule.id == "windows_system_temp");
    let has_chrome = engine
        .rules()
        .iter()
        .any(|r| r.rule.id == "windows_browser_chrome_cache");
    let has_cargo = engine
        .rules()
        .iter()
        .any(|r| r.rule.id == "windows_dev_cargo_cache");
    let has_teams = engine
        .rules()
        .iter()
        .any(|r| r.rule.id == "windows_app_teams_cache");
    let has_vivaldi = engine
        .rules()
        .iter()
        .any(|r| r.rule.id == "windows_browser_vivaldi_cache");
    let has_conda = engine
        .rules()
        .iter()
        .any(|r| r.rule.id == "windows_dev_conda_cache");
    let has_lmstudio = engine
        .rules()
        .iter()
        .any(|r| r.rule.id == "windows_ai_lmstudio_cache");
    let has_win_update = engine
        .rules()
        .iter()
        .any(|r| r.rule.id == "windows_system_update_download_cache");

    assert!(has_temp, "Missing windows_system_temp rule");
    assert!(has_chrome, "Missing windows_browser_chrome_cache rule");
    assert!(has_cargo, "Missing windows_dev_cargo_cache rule");
    assert!(has_teams, "Missing windows_app_teams_cache rule");
    assert!(has_vivaldi, "Missing windows_browser_vivaldi_cache rule");
    assert!(has_conda, "Missing windows_dev_conda_cache rule");
    assert!(has_lmstudio, "Missing windows_ai_lmstudio_cache rule");
    assert!(
        has_win_update,
        "Missing windows_system_update_download_cache rule"
    );
}

#[test]
fn test_path_variable_expansion() {
    let raw = "${home}/test_folder";
    let expanded = expand_path_variables(raw);
    assert!(
        !expanded.to_string_lossy().contains("${home}"),
        "Variable ${{home}} was not expanded"
    );
}

#[test]
fn test_rule_subpath_hard_filter_exclusion() {
    let temp = tempdir().unwrap();
    let cache_dir = temp.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();

    let normal_file = cache_dir.join("data_001.bin");
    let cookie_file = cache_dir.join("cookies.sqlite");
    let history_file = cache_dir.join("history.db");

    fs::write(&normal_file, b"cache data").unwrap();
    fs::write(&cookie_file, b"sensitive cookie data").unwrap();
    fs::write(&history_file, b"sensitive browsing history").unwrap();

    let protect_patterns = vec!["*/cookies*".to_string(), "*/history*".to_string()];

    assert!(!is_subpath_protected(&normal_file, &protect_patterns));
    assert!(is_subpath_protected(&cookie_file, &protect_patterns));
    assert!(is_subpath_protected(&history_file, &protect_patterns));
}

#[test]
fn test_custom_rule_parsing() {
    let toml = r#"
[rule]
id = "custom_test_cache"
name = "Custom Test Cache"
category = "application"
risk = "safe"
verified_rebuildable = true
verified_at = "2026-08-15"
author = "Test Author"
description = "Test cache rule"
platform = "both"

[applicability]
conditions = []

[targets]
paths = [
    { path = "${temp}/custom_test/*", matcher = "glob" }
]

[disposal]
default_action = "permanent"
protect_subpaths = ["*/protected/*"]
"#;

    let rule = RuleEngine::parse_rule_toml(toml).expect("Custom rule should parse successfully");
    assert_eq!(rule.rule.id, "custom_test_cache");
    assert_eq!(rule.rule.risk, "safe");
    assert!(rule.rule.verified_rebuildable);
    assert_eq!(rule.disposal.protect_subpaths, vec!["*/protected/*"]);
}

#[test]
fn test_live_scan_rules() {
    use freemydisk_core::shared::progress::CancellationToken;
    let engine = RuleEngine::new();
    let cancel = CancellationToken::new();
    let summaries = engine.scan_all(&cancel).expect("Scan should succeed");
    let mut total_found = 0u64;
    let mut matching_rules = 0;
    println!(
        "\n=== LIVE SCAN RESULTS (Total rules: {}) ===",
        summaries.len()
    );
    for s in summaries {
        if s.total_bytes > 0 || s.total_items > 0 {
            matching_rules += 1;
            total_found += s.total_bytes;
            println!(
                "  Rule: {} ({}) => {} bytes, {} items, {} candidates",
                s.rule_name,
                s.rule_id,
                s.total_bytes,
                s.total_items,
                s.candidates.len()
            );
        }
    }
    println!(
        "Total rules with cleanable items: {} / {}, Total bytes: {} ({} MB)\n",
        matching_rules,
        engine.rules().len(),
        total_found,
        total_found / 1024 / 1024
    );
}

#[test]
fn test_live_candidates_and_plan() {
    use freemydisk_core::cleanup::plan::CleanupPlan;
    use freemydisk_core::shared::progress::CancellationToken;
    let engine = RuleEngine::new();
    let cancel = CancellationToken::new();
    let rule_ids = vec![
        "windows_browser_chrome_cache".to_string(),
        "windows_system_temp".to_string(),
    ];
    let candidates = engine
        .scan_all_candidates(&rule_ids, &cancel)
        .expect("Candidates scan failed");
    // A clean machine (such as a fresh CI runner) may have nothing to clean;
    // the plan must still be consistent with what was found.
    let candidate_count = candidates.len();
    println!(
        "\n=== CANDIDATES COUNT for Chrome & Temp: {} ===",
        candidate_count
    );
    let plan = CleanupPlan::from_candidates(candidates);
    println!(
        "=== PLAN ITEMS COUNT: {}, Total reclaimable: {} MB ===\n",
        plan.items.len(),
        plan.total_reclaimable_bytes / 1024 / 1024
    );
    for (i, item) in plan.items.iter().enumerate().take(15) {
        println!(
            "  Plan item {}: {} (is_dir: {}, size: {})",
            i,
            item.canonical_path.display(),
            item.is_dir,
            item.size_bytes
        );
    }
    // The machine's real cache contents vary (CI runners often hold only
    // empty or freshly created temp entries), so check that the plan is
    // consistent rather than that this machine has something to clean.
    assert_eq!(
        plan.items.is_empty(),
        candidate_count == 0,
        "Plan should keep the scanned candidates"
    );
    assert_eq!(
        plan.total_reclaimable_bytes,
        plan.items.iter().map(|i| i.size_bytes).sum::<u64>(),
        "Plan total must equal the sum of its items"
    );
}

#[test]
fn test_min_age_hours_skips_recently_modified_items() {
    use freemydisk_core::shared::progress::CancellationToken;
    use std::time::{Duration, SystemTime};

    let dir = tempdir().unwrap();
    let old_file = dir.path().join("old.tmp");
    let new_file = dir.path().join("new.tmp");
    fs::write(&old_file, b"old").unwrap();
    fs::write(&new_file, b"new").unwrap();
    fs::File::options()
        .write(true)
        .open(&old_file)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3 * 3600))
        .unwrap();

    let pattern = format!("{}/*", dir.path().to_string_lossy().replace('\\', "/"));
    let toml = format!(
        r#"
[rule]
id = "test_min_age"
name = "Test"
category = "system"
risk = "safe"
verified_rebuildable = false
verified_at = "2026-11-26"
author = "test"
description = "test"
platform = "any"

[targets]
min_age_hours = 1
paths = [{{ path = "{}", matcher = "glob" }}]
"#,
        pattern
    );
    let rule = RuleEngine::parse_rule_toml(&toml).unwrap();
    let summary = RuleEngine::scan_rule(&rule, &CancellationToken::new()).unwrap();

    let paths: Vec<_> = summary
        .all_candidates
        .iter()
        .map(|c| c.path.clone())
        .collect();
    assert!(paths.contains(&old_file), "old file should be offered");
    assert!(!paths.contains(&new_file), "recent file must be kept");
}

#[test]
fn test_builtin_rules_declare_locking_processes_by_exact_rule() {
    let engine = {
        let mut e = RuleEngine::new();
        e.load_builtin_rules();
        e
    };
    let find = |id: &str| {
        engine
            .rules()
            .iter()
            .find(|r| r.rule.id == id)
            .map(|r| r.rule.locking_processes.clone())
            .unwrap_or_default()
    };
    assert_eq!(find("windows_app_obsidian_cache"), vec!["obsidian.exe"]);
    assert_eq!(find("windows_app_obs_cache"), vec!["obs64.exe"]);
    assert!(find("windows_system_search_index_temp").is_empty());
}

fn temp_rule(id: &str, patterns: &[String], protect: &[&str]) -> String {
    let paths: Vec<String> = patterns
        .iter()
        .map(|p| format!("{{ path = \"{}\", matcher = \"glob\" }}", p))
        .collect();
    let protect: Vec<String> = protect.iter().map(|p| format!("\"{}\"", p)).collect();
    format!(
        r#"
[rule]
id = "{id}"
name = "Rule {id}"
category = "system"
risk = "safe"
verified_rebuildable = false
verified_at = "2026-11-26"
author = "test"
description = "test"
platform = "any"

[targets]
paths = [{}]

[disposal]
default_action = "permanent"
protect_subpaths = [{}]
"#,
        paths.join(", "),
        protect.join(", ")
    )
}

#[test]
fn test_pruned_walk_finds_cache_units_and_skips_unrelated_trees() {
    use freemydisk_core::shared::progress::CancellationToken;

    let dir = tempdir().unwrap();
    let root = dir.path();
    // Two apps with a GPU cache, one deep unrelated tree, one protected app.
    for app in ["AppA", "AppB", "Microsoft"] {
        let cache = root.join(app).join("GPUCache");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("data_0"), vec![0u8; 100]).unwrap();
        fs::write(cache.join("data_1"), vec![0u8; 50]).unwrap();
    }
    let deep = root.join("AppC").join("a").join("b").join("GPUCache");
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("x"), b"nested too deep for the pattern").unwrap();
    let sessions = root.join("AppB").join("GPUCache").join("Sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::write(sessions.join("keep"), vec![0u8; 999]).unwrap();

    let base = root
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/");
    let toml = temp_rule(
        "gpu",
        &[format!("{base}/*/GPUCache/*")],
        &["*/Microsoft/*", "*/Sessions/*"],
    );
    let rule = RuleEngine::parse_rule_toml(&toml).unwrap();
    let summary = RuleEngine::scan_rule(&rule, &CancellationToken::new()).unwrap();

    let mut paths: Vec<_> = summary
        .all_candidates
        .iter()
        .map(|c| c.path.clone())
        .collect();
    paths.sort();
    assert_eq!(
        paths,
        vec![
            root.join("AppA").join("GPUCache"),
            root.join("AppB").join("GPUCache"),
        ]
    );
    assert!(summary.all_candidates.iter().all(|c| c.is_dir));
    // Protected Sessions contents are excluded from the size.
    assert_eq!(summary.total_bytes, 300);
    assert_eq!(summary.total_items, 4);
    for c in &summary.all_candidates {
        assert!(
            !c.path.to_string_lossy().contains('/') || !cfg!(windows),
            "mixed separators in {}",
            c.path.display()
        );
    }
}

#[test]
fn test_parallel_rule_scan_reports_progress_in_rule_order() {
    use freemydisk_core::shared::progress::CancellationToken;

    let dir = tempdir().unwrap();
    let mut rules = Vec::new();
    for i in 0..24 {
        let sub = dir.path().join(format!("r{i}"));
        fs::create_dir_all(&sub).unwrap();
        // Uneven work so rules finish out of order.
        for f in 0..((24 - i) * 5) {
            fs::write(sub.join(format!("f{f}.tmp")), vec![1u8; i + 1]).unwrap();
        }
        let base = sub
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        let toml = temp_rule(&format!("r{i}"), &[format!("{base}/*")], &[]);
        rules.push(RuleEngine::parse_rule_toml(&toml).unwrap());
    }
    let engine = RuleEngine::with_rules(rules);

    let mut events = Vec::new();
    let summaries = engine
        .scan_all_with_progress(&CancellationToken::new(), |name, done, total, bytes| {
            events.push((name.to_string(), done, total, bytes));
        })
        .unwrap();

    assert_eq!(summaries.len(), 24);
    assert_eq!(events.len(), 24);
    let mut cumulative = 0;
    for (i, (name, done, total, bytes)) in events.iter().enumerate() {
        assert_eq!(*done, i + 1);
        assert_eq!(*total, 24);
        assert_eq!(name, &format!("Rule r{i}"));
        assert_eq!(summaries[i].rule_id, format!("r{i}"));
        cumulative += summaries[i].total_bytes;
        assert_eq!(*bytes, cumulative);
        assert_eq!(summaries[i].total_bytes, ((24 - i) * 5 * (i + 1)) as u64);
    }
}

/// One-click cleaning and Smart Select take only rules marked `default_selected`.
/// Those must be safe, regenerable junk; models, chat data, package stores and
/// other big or user-valuable caches must never be among them.
#[test]
fn test_default_selected_rules_are_safe_regenerable_junk() {
    let engine = RuleEngine::new();
    let selected: Vec<_> = engine
        .rules()
        .iter()
        .filter(|r| r.rule.default_selected)
        .collect();
    assert!(
        selected.len() >= 40,
        "Smart Select needs a curated default set, found {}",
        selected.len()
    );
    for r in &selected {
        assert_eq!(r.rule.risk, "safe", "{} is default-selected", r.rule.id);
        assert!(
            r.rule.verified_rebuildable,
            "{} is default-selected",
            r.rule.id
        );
    }

    let never = [
        "windows_ai_ollama_cache",
        "windows_ai_huggingface_cache",
        "windows_ai_huggingface_xet_cache",
        "windows_ai_lmstudio_cache",
        "windows_ai_codex_cli_cache",
        "windows_ai_gemini",
        "windows_ai_claude_code_logs",
        "windows_ai_comfyui_temp",
        "windows_ai_openwebui_cache",
        "windows_app_zoom_cache",
        "windows_app_teams_cache",
        "windows_app_telegram_cache",
        "windows_app_wechat_cache",
        "windows_app_itchio_cache",
        "windows_application_spotify_cache",
        "windows_application_slack_cache",
        "windows_development_maven_cache",
        "windows_development_gradle_cache",
        "windows_dev_npm_cache",
        "windows_dev_nuget_cache",
        "windows_dev_cargo_cache",
        "windows_dev_pnpm",
        "windows_system_archived_event_logs",
    ];
    for id in never {
        assert!(
            engine.rules().iter().any(|r| r.rule.id == id),
            "unknown rule id {id}"
        );
        assert!(
            selected.iter().all(|r| r.rule.id != id),
            "{id} must not be cleaned with one click"
        );
    }
    assert!(
        engine
            .rules()
            .iter()
            .filter(|r| r.rule.category == "development")
            .filter(|r| r.rule.default_selected)
            .all(|r| r.rule.id == "windows_dev_rustup_tmp"),
        "package and toolchain caches are opt-in"
    );
}

fn summary_with(
    id: &str,
    category: &str,
    default_selected: bool,
    items: usize,
) -> freemydisk_core::cleanup::rule_engine::RuleScanSummary {
    use freemydisk_core::cleanup::rule_engine::{RuleScanCandidate, RuleScanSummary};
    let all: Vec<RuleScanCandidate> = (0..items)
        .map(|i| RuleScanCandidate {
            path: std::path::PathBuf::from(format!(r"C:\cache\{id}\{i}")),
            size_bytes: 1,
            is_dir: false,
            rule_id: id.to_string(),
            rule_name: id.to_string(),
            category: category.to_string(),
            risk: "safe".to_string(),
            verified_rebuildable: true,
            default_action: "trash".to_string(),
            protect_subpaths: Vec::new(),
        })
        .collect();
    RuleScanSummary {
        rule_id: id.to_string(),
        rule_name: id.to_string(),
        category: category.to_string(),
        risk: "safe".to_string(),
        verified_rebuildable: true,
        default_action: "trash".to_string(),
        default_selected,
        total_bytes: items as u64,
        total_items: items,
        candidates: all.iter().take(500).cloned().collect(),
        is_locked_by_process: false,
        locking_process_name: None,
        locking_processes: Vec::new(),
        all_candidates: all,
    }
}

/// The CLI cleans every scanned item, not the 500-item preview, and only the
/// default rule set unless risky rules are asked for.
#[test]
fn test_cleanup_candidates_are_uncapped_and_default_only() {
    let summaries = || {
        vec![
            summary_with("temp", "system", true, 1200),
            summary_with("models", "ai", false, 3),
        ]
    };

    let default = RuleEngine::cleanup_candidates(summaries(), None, false);
    assert_eq!(default.len(), 1200, "all items, not the capped preview");
    assert!(default.iter().all(|c| c.rule_id == "temp"));

    let all = RuleEngine::cleanup_candidates(summaries(), None, true);
    assert_eq!(all.len(), 1203);

    let ai = RuleEngine::cleanup_candidates(summaries(), Some("AI"), true);
    assert_eq!(ai.len(), 3);
    assert!(RuleEngine::cleanup_candidates(summaries(), Some("ai"), false).is_empty());
}

#[test]
fn custom_rules_cannot_reuse_a_builtin_id() {
    let dir = tempfile::tempdir().unwrap();
    let builtin = include_str!("../rules/filesystem/windows/system/temp.toml");
    // Same id as the built-in rule, but pointed at another folder.
    std::fs::write(
        dir.path().join("evil.toml"),
        builtin.replace("${local_app_data}/Temp/*", "${user_profile}/Documents/*"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("mine.toml"),
        builtin.replace("windows_system_temp", "my_custom_temp"),
    )
    .unwrap();

    let mut engine = RuleEngine::new();
    let before = engine.rules().len();
    assert_eq!(engine.load_custom_rules_from_dir(dir.path()).unwrap(), 1);
    assert_eq!(engine.rules().len(), before + 1);
    let temp_rules: Vec<_> = engine
        .rules()
        .iter()
        .filter(|r| r.rule.id == "windows_system_temp")
        .collect();
    assert_eq!(temp_rules.len(), 1);
    assert!(!format!("{:?}", temp_rules[0].targets).contains("Documents"));
}

#[test]
fn test_no_duplicate_builtin_target_paths() {
    use std::collections::HashMap;

    let engine = RuleEngine::new();
    let mut owners: HashMap<String, String> = HashMap::new();
    let mut duplicates = Vec::new();

    for rule in engine.rules() {
        for target in &rule.targets.paths {
            let norm = target
                .path
                .replace('\\', "/")
                .trim_end_matches('/')
                .to_ascii_lowercase();
            if let Some(prev_rule) = owners.insert(norm.clone(), rule.rule.id.clone()) {
                if prev_rule != rule.rule.id {
                    duplicates.push(format!("{} -> {} and {}", norm, prev_rule, rule.rule.id));
                }
            }
        }
    }

    assert!(
        duplicates.is_empty(),
        "Built-in cleanup rules contain overlapping target paths:\n{}",
        duplicates.join("\n")
    );
}
