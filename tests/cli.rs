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
