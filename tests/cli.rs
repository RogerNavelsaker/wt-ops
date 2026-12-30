use std::process::Command;

fn run(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_wt-ops"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn output_formats() {
    for command in ["status", "prune"] {
        let owner = "wt-ops-nonexistent-owner-for-cli-test";
        let json = run(&[command, "--owner", owner, "--format", "json"]);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap(),
            serde_json::json!({"ok": true, "data": [], "error": null})
        );
        let robot = run(&[command, "--owner", owner, "--robot"]);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&robot).unwrap(),
            serde_json::json!({"ok": true, "data": [], "error": null})
        );
        let toon = run(&[command, "--owner", owner, "--format", "toon"]);
        assert_eq!(toon, "ok: true\ndata: []\nerror: null\n");
        assert_eq!(
            run(&[command, "--owner", owner, "--robot", "--format", "toon"]),
            robot
        );
    }
}

#[test]
fn generates_completions_for_supported_shells() {
    for shell in ["bash", "zsh", "fish", "nushell", "power-shell"] {
        let output = run(&["completions", shell]);
        assert!(output.contains("wt-ops"), "{shell}");
        assert!(output.contains("prune"), "{shell}");
    }
}

#[test]
fn reports_capabilities() {
    for args in [
        &["capabilities", "--format", "json"][..],
        &["--format", "json", "capabilities"][..],
        &["capabilities", "--robot"][..],
    ] {
        let output = run(args);
        let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["data"]["tool"], "wt-ops");
        assert!(parsed["data"]["commands"].is_array());
    }

    for args in [
        &["capabilities", "--format", "table"][..],
        &["--format", "table", "capabilities"][..],
    ] {
        let output = run(args);
        assert!(output.contains("wt-ops"));
        assert!(output.contains("status"));
    }
}

fn git(cwd: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn temp_workspace(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("wt-ops-cli-test-{name}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn status_and_prune_with_master_and_slash_branch() {
    let root = temp_workspace("master-prune");
    let bare = root.join(".bare-origin.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "master"]);

    let main_wt = root.join("owner/repo/master");
    std::fs::create_dir_all(main_wt.parent().unwrap()).unwrap();
    git(
        &root,
        &[
            "clone",
            bare.to_str().unwrap(),
            main_wt.to_str().unwrap(),
        ],
    );
    git(&main_wt, &["config", "user.email", "test@example.com"]);
    git(&main_wt, &["config", "user.name", "Test"]);
    std::fs::write(main_wt.join("README.md"), "init\n").unwrap();
    git(&main_wt, &["add", "README.md"]);
    git(&main_wt, &["commit", "-m", "init"]);
    git(&main_wt, &["push", "-u", "origin", "master"]);
    git(&main_wt, &["remote", "set-head", "origin", "master"]);

    // Create a slash-named worktree that is merged into master
    let feat_wt = root.join("owner/repo/feat/merged-slash");
    git(
        &main_wt,
        &[
            "worktree",
            "add",
            "-b",
            "feat/merged-slash",
            feat_wt.to_str().unwrap(),
            "master",
        ],
    );

    // Status should report the slash-named worktree as clean and merged
    let status_out = Command::new(env!("CARGO_BIN_EXE_wt-ops"))
        .env("WT_OPS_WORKSPACE_ROOT", &root)
        .args(["status", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        status_out.status.success(),
        "status failed: {}",
        String::from_utf8_lossy(&status_out.stderr)
    );
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(status_json["ok"], true);
    let data = status_json["data"].as_array().unwrap();
    assert_eq!(data.len(), 1);
    assert_eq!(data[0]["branch"], "feat/merged-slash");
    assert_eq!(data[0]["dirty"], false);
    assert_eq!(data[0]["merged_into_main"], true);

    // Prune --apply --yes should remove the merged worktree
    let prune_out = Command::new(env!("CARGO_BIN_EXE_wt-ops"))
        .env("WT_OPS_WORKSPACE_ROOT", &root)
        .args(["prune", "--apply", "--yes", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        prune_out.status.success(),
        "prune failed: {}",
        String::from_utf8_lossy(&prune_out.stderr)
    );
    let prune_json: serde_json::Value =
        serde_json::from_slice(&prune_out.stdout).unwrap();
    assert_eq!(prune_json["ok"], true);
    assert_eq!(
        prune_json["data"]["removed"],
        serde_json::json!([feat_wt.to_string_lossy()])
    );
    assert!(!feat_wt.exists());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn single_checkout_repo_ignores_submodules() {
    let root = temp_workspace("single-checkout");
    let repo = root.join("owner/single-repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("submodules/dep/.git")).unwrap();

    let status_out = Command::new(env!("CARGO_BIN_EXE_wt-ops"))
        .env("WT_OPS_WORKSPACE_ROOT", &root)
        .args(["status", "--format", "json"])
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(status_json["ok"], true);
    assert_eq!(status_json["data"], serde_json::json!([]));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn doctor_failure_json_and_quiet() {
    let missing = temp_workspace("doctor-missing").join("does-not-exist");

    let out = Command::new(env!("CARGO_BIN_EXE_wt-ops"))
        .env("WT_OPS_WORKSPACE_ROOT", &missing)
        .args(["doctor", "--format", "json"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["error"]["code"], "command_failed");

    let quiet_out = Command::new(env!("CARGO_BIN_EXE_wt-ops"))
        .env("WT_OPS_WORKSPACE_ROOT", &missing)
        .args(["doctor", "--format", "json", "--quiet"])
        .output()
        .unwrap();
    assert!(!quiet_out.status.success());
    assert!(quiet_out.stdout.is_empty());

    let _ = std::fs::remove_dir_all(missing.parent().unwrap());
}
