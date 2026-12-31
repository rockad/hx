use clap::Parser;
use hx::cli::{Cli, Commands};
use hx::config::Config;
use hx::core::session::{get_conversation_mtime_and_steps, latest_conversation_id};
use hx::ui::palette::{PaletteAction, PaletteItem, PaletteState};
use hx::{build_agy_args, is_remote_control_active, resolve_effective_remote_control};
use rusqlite::Connection;

#[test]
fn test_config_remote_control_default_and_custom() {
    let default_config = Config::default();
    assert!(!default_config.general.remote_control);
    assert!(default_config.general.single_remote_control_instance);

    let toml_str = r#"
        [general]
        remote_control = true
        single_remote_control_instance = false
    "#;
    let config: Config = toml::from_str(toml_str).expect("toml parsing succeeds");
    assert!(config.general.remote_control);
    assert!(!config.general.single_remote_control_instance);
}

#[test]
fn test_is_remote_control_active_and_single_instance_gating() {
    // 1. Verify is_remote_control_active executes cleanly and returns a bool without panicking
    let _active = is_remote_control_active();

    // 2. Verify gating logic transitions
    // When remote control is requested and single_instance is enabled:
    // If active instance exists -> downgrade to false
    assert!(!resolve_effective_remote_control(true, true, true));
    // If no active instance -> allowed (true)
    assert!(resolve_effective_remote_control(true, true, false));

    // When single_instance is disabled -> always honor requested flag regardless of active instances
    assert!(resolve_effective_remote_control(true, false, true));
    assert!(resolve_effective_remote_control(true, false, false));

    // When remote control was not requested -> always false
    assert!(!resolve_effective_remote_control(false, true, true));
    assert!(!resolve_effective_remote_control(false, true, false));
    assert!(!resolve_effective_remote_control(false, false, true));
    assert!(!resolve_effective_remote_control(false, false, false));

    // 3. Verify build_agy_args omits --remote-control when effective_remote_control is false
    let forwarded_with_flag = vec![
        "--remote-control".to_string(),
        "-c".to_string(),
        "cid-999".to_string(),
    ];
    let args_downgraded = build_agy_args(
        "my-project",
        &forwarded_with_flag,
        Some("cid-999"),
        true,
        false,
    );
    assert!(
        !args_downgraded.contains(&"--remote-control".to_string()),
        "build_agy_args must not contain --remote-control when effective_remote_control is false"
    );

    // When effective_remote_control is true, --remote-control must be present
    let args_enabled = build_agy_args(
        "my-project",
        &forwarded_with_flag,
        Some("cid-999"),
        true,
        true,
    );
    assert!(
        args_enabled.contains(&"--remote-control".to_string()),
        "build_agy_args must contain --remote-control when effective_remote_control is true"
    );
}

#[test]
fn test_non_agy_harness_remote_control_isolation() {
    use hx::core::harness::{
        AgentHarness, AntigravityDriver, ClaudeCodeDriver, HarnessDriver, HarnessLaunchContext,
        HermesDriver, OpenCodeDriver, TerminalDriver,
    };

    // 1. Antigravity Driver MUST respect remote_control
    let agy_driver = AntigravityDriver;
    let ctx_agy_rc = HarnessLaunchContext {
        project: "test-proj".to_string(),
        remote_control: true,
        ..Default::default()
    };
    let cmd_agy_rc = agy_driver.build_command(&ctx_agy_rc);
    let args_agy_rc: Vec<String> = cmd_agy_rc
        .get_args()
        .map(|s| s.to_string_lossy().to_string())
        .collect();
    assert!(
        args_agy_rc.contains(&"--remote-control".to_string()),
        "Antigravity driver must include --remote-control when requested"
    );

    let ctx_agy_norc = HarnessLaunchContext {
        project: "test-proj".to_string(),
        remote_control: false,
        ..Default::default()
    };
    let cmd_agy_norc = agy_driver.build_command(&ctx_agy_norc);
    let args_agy_norc: Vec<String> = cmd_agy_norc
        .get_args()
        .map(|s| s.to_string_lossy().to_string())
        .collect();
    assert!(
        !args_agy_norc.contains(&"--remote-control".to_string()),
        "Antigravity driver must not include --remote-control when false"
    );

    // 2. Claude Code Driver MUST NOT inject Antigravity remote_control flag
    let claude_driver = ClaudeCodeDriver;
    let ctx_claude = HarnessLaunchContext {
        project: "test-proj".to_string(),
        remote_control: true,
        ..Default::default()
    };
    let cmd_claude = claude_driver.build_command(&ctx_claude);
    let args_claude: Vec<String> = cmd_claude
        .get_args()
        .map(|s| s.to_string_lossy().to_string())
        .collect();
    assert!(
        !args_claude.contains(&"--remote-control".to_string()),
        "Claude Code driver must never inject agy --remote-control"
    );

    // 3. Plain Terminal Driver MUST NOT inject remote_control
    let term_driver = TerminalDriver;
    let ctx_term = HarnessLaunchContext {
        project: "test-proj".to_string(),
        remote_control: true,
        ..Default::default()
    };
    let cmd_term = term_driver.build_command(&ctx_term);
    let args_term: Vec<String> = cmd_term
        .get_args()
        .map(|s| s.to_string_lossy().to_string())
        .collect();
    assert!(
        !args_term.contains(&"--remote-control".to_string()),
        "Plain Terminal driver must never inject agy --remote-control"
    );

    // 4. OpenCode Driver MUST NOT inject remote_control
    let opencode_driver = OpenCodeDriver;
    let ctx_opencode = HarnessLaunchContext {
        project: "test-proj".to_string(),
        remote_control: true,
        ..Default::default()
    };
    let cmd_opencode = opencode_driver.build_command(&ctx_opencode);
    let args_opencode: Vec<String> = cmd_opencode
        .get_args()
        .map(|s| s.to_string_lossy().to_string())
        .collect();
    assert!(
        !args_opencode.contains(&"--remote-control".to_string()),
        "OpenCode driver must never inject agy --remote-control"
    );

    // 5. Hermes Driver MUST NOT inject remote_control and passes --resume <id>
    let hermes_driver = HermesDriver;
    let ctx_hermes = HarnessLaunchContext {
        project: "test-proj".to_string(),
        conversation_id: Some("hermes-conv-42".to_string()),
        remote_control: true,
        ..Default::default()
    };
    let cmd_hermes = hermes_driver.build_command(&ctx_hermes);
    let args_hermes: Vec<String> = cmd_hermes
        .get_args()
        .map(|s| s.to_string_lossy().to_string())
        .collect();
    assert!(
        !args_hermes.contains(&"--remote-control".to_string()),
        "Hermes driver must never inject agy --remote-control"
    );
    assert_eq!(
        args_hermes,
        vec!["--resume".to_string(), "hermes-conv-42".to_string()],
        "Hermes driver must pass --resume <id> when conversation_id is Some"
    );

    // 6. Verify loose parsing for harnesses
    assert_eq!(
        AgentHarness::from_str_loose("term"),
        AgentHarness::PlainTerminal
    );
    assert_eq!(
        AgentHarness::from_str_loose("claude"),
        AgentHarness::ClaudeCode
    );
    assert_eq!(
        AgentHarness::from_str_loose("agy"),
        AgentHarness::Antigravity
    );
    assert_eq!(AgentHarness::from_str_loose("hermes"), AgentHarness::Hermes);
}

#[test]
fn test_cli_remote_control_flags() {
    // Global flag
    let cli = Cli::try_parse_from(["hx", "--remote-control"]).expect("parsing succeeds");
    assert!(cli.remote_control);

    // Run command with global --remote-control
    let cli_run = Cli::try_parse_from(["hx", "--remote-control", "run", "-c", "cid-123"])
        .expect("parsing succeeds");
    assert!(cli_run.remote_control);
    match cli_run.command {
        Some(Commands::Run { args, .. }) => {
            assert_eq!(args, vec!["-c", "cid-123"]);
        }
        other => panic!("expected Commands::Run, got {:?}", other),
    }

    // Run command with forwarded trailing flag after --
    let cli_run_forwarded =
        Cli::try_parse_from(["hx", "run", "--", "--remote-control", "-c", "cid-123"])
            .expect("parsing succeeds");
    match cli_run_forwarded.command {
        Some(Commands::Run { args, .. }) => {
            assert!(args.contains(&"--remote-control".to_string()));
            assert!(args.contains(&"cid-123".to_string()));
        }
        other => panic!("expected Commands::Run, got {:?}", other),
    }

    // Attach command with forwarded --remote-control
    let cli_attach =
        Cli::try_parse_from(["hx", "attach", "--", "--remote-control"]).expect("parsing succeeds");
    match cli_attach.command {
        Some(Commands::Attach { args }) => {
            assert!(args.contains(&"--remote-control".to_string()));
        }
        other => panic!("expected Commands::Attach, got {:?}", other),
    }
}

#[test]
fn test_palette_reload_active_session() {
    let items = PaletteItem::all();
    let reload_item = items
        .iter()
        .find(|item| item.action == PaletteAction::ReloadActiveSession);
    assert!(
        reload_item.is_some(),
        "ReloadActiveSession must be in PaletteItem::all()"
    );
    let item = reload_item.unwrap();
    assert!(item.title.contains("Reload Active Session"));
    assert!(item.shortcut.contains("Palette"));

    // Verify filter matching
    let mut state = PaletteState::new();
    state.query = "reload".to_string();
    state.filter();
    assert_eq!(
        state.selected_action(),
        Some(PaletteAction::ReloadActiveSession)
    );

    state.query = "sync".to_string();
    state.filter();
    assert_eq!(
        state.selected_action(),
        Some(PaletteAction::ReloadActiveSession)
    );

    state.query = "refresh".to_string();
    state.filter();
    assert_eq!(
        state.selected_action(),
        Some(PaletteAction::ReloadActiveSession)
    );

    state.query = "resume".to_string();
    state.filter();
    assert_eq!(
        state.selected_action(),
        Some(PaletteAction::ReloadActiveSession)
    );
}

#[test]
fn test_latest_conversation_id_and_mtime_steps() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute(
        "CREATE TABLE conversation_summaries (
            conversation_id TEXT PRIMARY KEY,
            project_id TEXT,
            workspace_uris TEXT,
            title TEXT,
            preview TEXT,
            last_modified_time TEXT,
            parent_conversation_id TEXT,
            nesting_depth INTEGER,
            step_count INTEGER
        )",
        [],
    )
    .unwrap();

    // Insert root session
    conn.execute(
        "INSERT INTO conversation_summaries (conversation_id, project_id, workspace_uris, title, preview, last_modified_time, parent_conversation_id, nesting_depth, step_count)
         VALUES ('cid-100', 'proj-alpha', '[\"file:///home/user/projects/proj-alpha\"]', 'First Session', '', '2026-10-13 12:00:00', '', 0, 5)",
        [],
    )
    .unwrap();

    // Insert subagent session (must be skipped by latest_conversation_id)
    conn.execute(
        "INSERT INTO conversation_summaries (conversation_id, project_id, workspace_uris, title, preview, last_modified_time, parent_conversation_id, nesting_depth, step_count)
         VALUES ('cid-sub', 'proj-alpha', '[\"file:///home/user/projects/proj-alpha\"]', 'Subagent Session', '', '2026-10-13 12:10:00', 'cid-100', 1, 2)",
        [],
    )
    .unwrap();

    // Insert newer root session
    conn.execute(
        "INSERT INTO conversation_summaries (conversation_id, project_id, workspace_uris, title, preview, last_modified_time, parent_conversation_id, nesting_depth, step_count)
         VALUES ('cid-200', 'proj-alpha', '[\"file:///home/user/projects/proj-alpha\"]', 'Second Session', '', '2026-10-13 12:15:00', '', 0, 12)",
        [],
    )
    .unwrap();

    let latest_project = latest_conversation_id(&conn, Some("proj-alpha"));
    assert_eq!(latest_project.as_deref(), Some("cid-200"));

    let latest_global = latest_conversation_id(&conn, None);
    assert_eq!(latest_global.as_deref(), Some("cid-200"));

    // Check step count and mtime retrieval
    let (steps, epoch) = get_conversation_mtime_and_steps(Some(&conn), "cid-200");
    assert_eq!(steps, Some(12));
    assert!(epoch.is_some());
}

#[test]
fn test_watcher_phase1_bound_id_exclusion() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute(
        "CREATE TABLE conversation_summaries (
            conversation_id TEXT PRIMARY KEY,
            project_id TEXT,
            workspace_uris TEXT,
            title TEXT,
            preview TEXT,
            last_modified_time TEXT,
            parent_conversation_id TEXT,
            nesting_depth INTEGER,
            step_count INTEGER
        )",
        [],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO conversation_summaries (conversation_id, project_id, workspace_uris, title, preview, last_modified_time, parent_conversation_id, nesting_depth, step_count)
         VALUES ('cid-tab1', 'my-proj', '[\"file:///home/user/my-proj\"]', 'Existing Tab 1 Title', '', '2026-10-13 14:00:00', '', 0, 5)",
        [],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO conversation_summaries (conversation_id, project_id, workspace_uris, title, preview, last_modified_time, parent_conversation_id, nesting_depth, step_count)
         VALUES ('cid-tab2', 'my-proj', '[\"file:///home/user/my-proj\"]', 'New Tab 2 Title', '', '2026-10-13 14:05:00', '', 0, 1)",
        [],
    )
    .unwrap();

    // Query mimicking Phase 1 with bound_ids containing cid-tab2:
    let bound_ids: std::collections::HashSet<String> =
        vec!["cid-tab2".to_string()].into_iter().collect();
    let placeholders: Vec<String> = (0..bound_ids.len())
        .map(|i| format!("?{}", i + 4))
        .collect();
    let bound_clause = format!(" AND conversation_id NOT IN ({})", placeholders.join(","));

    let sql = format!(
        "
        SELECT conversation_id, title 
        FROM conversation_summaries 
        WHERE (workspace_uris LIKE ?1 OR project_id = ?2)
          AND (last_modified_time >= ?3 OR substr(last_modified_time, 1, 19) >= substr(?3, 1, 19))
          AND title IS NOT NULL AND title != ''{}
        ORDER BY last_modified_time DESC 
        LIMIT 1;
    ",
        bound_clause
    );

    let mut stmt = conn.prepare(&sql).unwrap();
    let pattern = "%my-proj%".to_string();
    let proj = "my-proj".to_string();
    let start_time = "2026-10-13 13:50:00".to_string();
    let mut params: Vec<rusqlite::types::Value> =
        vec![pattern.into(), proj.into(), start_time.into()];
    for id in bound_ids {
        params.push(id.into());
    }

    let (cid, title): (String, String) = stmt
        .query_row(rusqlite::params_from_iter(params.iter()), |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();

    // Because cid-tab2 was in bound_ids, it selected cid-tab1 instead!
    assert_eq!(cid, "cid-tab1");
    assert_eq!(title, "Existing Tab 1 Title");
}

#[test]
fn test_sanitize_title_length_and_characters() {
    assert_eq!(hx::sanitize_title("Short"), "Short");
    assert_eq!(
        hx::sanitize_title("This is a title that is quite long and descriptive"),
        "This is a title that is quite"
    );
    assert_eq!(hx::sanitize_title("   "), "agy");
    assert_eq!(
        hx::sanitize_title("Hello / World : Test !"),
        "Hello  World  Test"
    );
}

// -----------------------------------------------------------------------------
// Tab Sync & Hook Parsing Integration & Unit Tests
// -----------------------------------------------------------------------------

struct TestTmuxSession {
    session_name: String,
    window_id: String,
}

impl TestTmuxSession {
    fn new(prefix: &str, initial_win_name: &str) -> Option<Self> {
        let unique_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let session_name = format!("{}-{}", prefix, unique_id);

        let status = std::process::Command::new("tmux")
            .args([
                "new-session",
                "-d",
                "-s",
                &session_name,
                "-n",
                initial_win_name,
            ])
            .status()
            .ok()?;
        if !status.success() {
            return None;
        }

        let output = std::process::Command::new("tmux")
            .args([
                "display-message",
                "-p",
                "-t",
                &format!("{}:1", session_name),
                "#{window_id}",
            ])
            .output()
            .ok()?;
        if !output.status.success() {
            let _ = std::process::Command::new("tmux")
                .args(["kill-session", "-t", &session_name])
                .status();
            return None;
        }

        let window_id = String::from_utf8(output.stdout).ok()?.trim().to_string();
        Some(Self {
            session_name,
            window_id,
        })
    }

    fn window_name(&self) -> String {
        let output = std::process::Command::new("tmux")
            .args([
                "display-message",
                "-p",
                "-t",
                &self.window_id,
                "#{window_name}",
            ])
            .output()
            .expect("tmux display-message window_name");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn user_renamed(&self) -> String {
        let output = std::process::Command::new("tmux")
            .args([
                "display-message",
                "-p",
                "-t",
                &self.window_id,
                "#{@user_renamed}",
            ])
            .output()
            .expect("tmux display-message user_renamed");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }
}

impl Drop for TestTmuxSession {
    fn drop(&mut self) {
        let _ = std::process::Command::new("tmux")
            .args(["kill-session", "-t", &self.session_name])
            .status();
        let _ = hx::core::TabRegistry::unbind_window_static(&self.window_id);
    }
}

#[test]
fn test_parse_rename_command_variants() {
    use hx::parse_rename_command;

    // Direct /rename and /title prefixes
    assert_eq!(
        parse_rename_command("/rename my-awesome-feature"),
        Some("my-awesome-feature")
    );
    assert_eq!(
        parse_rename_command("/title my-awesome-feature"),
        Some("my-awesome-feature")
    );
    assert_eq!(
        parse_rename_command("/rename: my-awesome-feature"),
        Some("my-awesome-feature")
    );
    assert_eq!(
        parse_rename_command("/title: my-awesome-feature"),
        Some("my-awesome-feature")
    );
    assert_eq!(
        parse_rename_command("  /rename   spaced-feature   "),
        Some("spaced-feature")
    );

    // Negative cases: empty or non-command prompts
    assert_eq!(parse_rename_command("/rename"), None);
    assert_eq!(parse_rename_command("/title"), None);
    assert_eq!(parse_rename_command("/rename:"), None);
    assert_eq!(parse_rename_command("/renamed something"), None);
    assert_eq!(parse_rename_command("/titles something"), None);
    assert_eq!(
        parse_rename_command("Please /rename the database connection"),
        None
    );
    assert_eq!(
        parse_rename_command("Fix authentication bug in token parser"),
        None
    );
}

#[test]
fn test_hook_parsing_rename_updates_window_and_tab_registry() {
    use hx::core::{AgentHarness, TabRegistry};
    use hx::run_hook_core;

    let Some(session) = TestTmuxSession::new("hx-test-hook-rename", "+ new") else {
        eprintln!("tmux unavailable; skipping live hook rename test");
        return;
    };

    let conv_id = format!("conv-rename-{}", session.session_name);
    TabRegistry::bind_full_atomic_static(
        &session.window_id,
        &conv_id,
        Some("test-proj"),
        Some("+ new"),
        Some(AgentHarness::Antigravity),
    )
    .expect("bind TabRegistry");

    let payload = serde_json::json!({
        "conversationId": conv_id,
        "prompt": "/rename my-awesome-feature",
        "hookEventName": "turn"
    })
    .to_string();

    let res = run_hook_core(&payload, None, true, Some(&session.window_id));
    assert!(res.is_ok(), "run_hook_core should succeed: {:?}", res);

    // 1. Verify tmux window name is updated
    assert_eq!(session.window_name(), "my-awesome-feature");

    // 2. Verify tmux window option @user_renamed is set to 1
    assert_eq!(session.user_renamed(), "1");

    // 3. Verify TabRegistry title in SQLite is updated
    let reg_title = TabRegistry::get_title_static(&session.window_id);
    assert_eq!(reg_title.as_deref(), Some("my-awesome-feature"));
}

#[test]
fn test_hook_parsing_initial_prompt_renames_new_tab() {
    use hx::core::{AgentHarness, TabRegistry};
    use hx::{derive_title_from_prompt, run_hook_core};

    let Some(session) = TestTmuxSession::new("hx-test-hook-init", "+ new") else {
        eprintln!("tmux unavailable; skipping live initial prompt test");
        return;
    };

    let conv_id = format!("conv-init-{}", session.session_name);
    TabRegistry::bind_full_atomic_static(
        &session.window_id,
        &conv_id,
        Some("test-proj"),
        Some("+ new"),
        Some(AgentHarness::Antigravity),
    )
    .expect("bind TabRegistry");

    let prompt = "Implement OAuth2 login with Google authentication provider";
    let expected_derived = derive_title_from_prompt(prompt);
    assert_ne!(expected_derived, "+ new");

    let payload = serde_json::json!({
        "conversationId": conv_id,
        "prompt": prompt,
        "hookEventName": "turn"
    })
    .to_string();

    let res = run_hook_core(&payload, None, true, Some(&session.window_id));
    assert!(res.is_ok(), "run_hook_core should succeed: {:?}", res);

    // 1. Verify tmux window name was renamed to derived prompt title
    assert_eq!(session.window_name(), expected_derived);

    // 2. Verify TabRegistry title in SQLite matches derived title
    let reg_title = TabRegistry::get_title_static(&session.window_id);
    assert_eq!(reg_title.as_deref(), Some(expected_derived.as_str()));
}

#[test]
fn test_hook_parsing_subsequent_prompt_keeps_title_stable() {
    use hx::core::{AgentHarness, TabRegistry};
    use hx::run_hook_core;

    let Some(session) = TestTmuxSession::new("hx-test-hook-stable", "feature-login") else {
        eprintln!("tmux unavailable; skipping live subsequent prompt test");
        return;
    };

    let conv_id = format!("conv-subseq-{}", session.session_name);
    TabRegistry::bind_full_atomic_static(
        &session.window_id,
        &conv_id,
        Some("test-proj"),
        Some("feature-login"),
        Some(AgentHarness::Antigravity),
    )
    .expect("bind TabRegistry");

    // Subsequent turn prompt (window name is already "feature-login", not "+ new")
    let payload = serde_json::json!({
        "conversationId": conv_id,
        "prompt": "Can you also add integration tests for refresh token expiration?",
        "hookEventName": "turn"
    })
    .to_string();

    let res = run_hook_core(&payload, None, true, Some(&session.window_id));
    assert!(res.is_ok(), "run_hook_core should succeed: {:?}", res);

    // 1. Verify tmux window name did NOT churn
    assert_eq!(session.window_name(), "feature-login");

    // 2. Verify TabRegistry title remains stable
    let reg_title = TabRegistry::get_title_static(&session.window_id);
    assert_eq!(reg_title.as_deref(), Some("feature-login"));
}

#[test]
fn test_run_rename_updates_tab_registry_and_user_renamed() {
    use hx::core::{AgentHarness, TabRegistry};
    use hx::run_rename;

    let Some(session) = TestTmuxSession::new("hx-test-run-rename", "initial-tab") else {
        eprintln!("tmux unavailable; skipping live run_rename test");
        return;
    };

    let conv_id = format!("conv-rename-manual-{}", session.session_name);
    TabRegistry::bind_full_atomic_static(
        &session.window_id,
        &conv_id,
        Some("test-proj"),
        Some("initial-tab"),
        Some(AgentHarness::Antigravity),
    )
    .expect("bind TabRegistry");

    // Call run_rename with target pointing to the test window
    let res = run_rename(
        Some("custom-renamed-tab".to_string()),
        Some(session.window_id.clone()),
        "test-proj",
    );
    assert!(res.is_ok(), "run_rename should succeed: {:?}", res);

    // 1. Verify tmux window name updated
    assert_eq!(session.window_name(), "custom-renamed-tab");

    // 2. Verify tmux window option @user_renamed is set to 1
    assert_eq!(session.user_renamed(), "1");

    // 3. Verify TabRegistry title in SQLite updated
    let reg_title = TabRegistry::get_title_static(&session.window_id);
    assert_eq!(reg_title.as_deref(), Some("custom-renamed-tab"));
}
