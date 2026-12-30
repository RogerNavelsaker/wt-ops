use clap::{Args as ClapArgs, CommandFactory, FromArgMatches, Parser, Subcommand};
use rayon::prelude::*;
use rhizome::capabilities::{format_capabilities, from_clap};
use rhizome::completions::{CompletionShell, generate_completions};
use rhizome::output::{Envelope, ErrorCode, OutputArgs, OutputMode, emit_failure};
use rhizome::ui::{DiagnosticLevel, Icon, Style, diagnostic, table};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const WORKSPACE_ROOT: &str = "/workspace";

#[derive(Parser, Debug)]
#[command(
    name = "wt-ops",
    version,
    about = "Parallel worktree hygiene and cleanup companion for /workspace/<owner>/<repo>/<branch>."
)]
struct Cli {
    #[command(flatten)]
    output: OutputArgs,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Parallel worktree status (dirty, merged-into-main) across /workspace/<owner>/<repo>/<branch>.
    Status(FilterArgs),
    /// Report (or remove with --apply --yes) clean worktrees whose branch is merged into main.
    Prune(PruneArgs),
    /// Generate shell completions.
    Completions { shell: CompletionShell },
    /// Report machine-readable CLI capabilities.
    Capabilities,
    /// Check environment prerequisites (git availability and /workspace readability).
    Doctor,
}

#[derive(ClapArgs, Debug)]
struct FilterArgs {
    #[arg(short, long = "owner")]
    owners: Vec<String>,
    #[arg(short, long, default_value_t = 12)]
    jobs: usize,
}

#[derive(ClapArgs, Debug)]
struct PruneArgs {
    #[arg(short, long = "owner")]
    owners: Vec<String>,
    #[arg(long)]
    apply: bool,
    #[arg(long)]
    yes: bool,
    #[arg(short, long, default_value_t = 12)]
    jobs: usize,
}

fn run_git(args: &[&str], cwd: &Path) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn workspace_root() -> PathBuf {
    std::env::var_os("WT_OPS_WORKSPACE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(WORKSPACE_ROOT))
}

fn discover_worktrees(owners: &[String]) -> Vec<PathBuf> {
    discover_worktrees_in(&workspace_root(), owners)
}

fn discover_worktrees_in(root: &Path, owners: &[String]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let Ok(owner_entries) = fs::read_dir(root) else {
        return paths;
    };
    for o in owner_entries.flatten() {
        let oname = o.file_name().to_string_lossy().into_owned();
        if !o.path().is_dir()
            || oname.starts_with('.')
            || (!owners.is_empty() && !owners.contains(&oname))
        {
            continue;
        }
        let Ok(repo_entries) = fs::read_dir(o.path()) else {
            continue;
        };
        for r in repo_entries.flatten() {
            if !r.path().is_dir() || r.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if r.path().join(".git").exists() {
                continue;
            }
            collect_worktrees_recursive(&r.path(), &mut paths);
        }
    }
    paths.sort();
    paths
}

fn collect_worktrees_recursive(dir: &Path, paths: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if p.join(".git").exists() {
            if name_str != "main" && name_str != "master" {
                paths.push(p);
            }
        } else {
            collect_worktrees_recursive(&p, paths);
        }
    }
}

fn find_main_worktree(wt_path: &Path) -> PathBuf {
    if let Ok(out) = run_git(&["worktree", "list", "--porcelain"], wt_path) {
        for line in out.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                return PathBuf::from(path);
            }
        }
    }
    if let Ok(common_dir) = run_git(&["rev-parse", "--git-common-dir"], wt_path) {
        let p = PathBuf::from(&common_dir);
        let abs = if p.is_absolute() { p } else { wt_path.join(p) };
        if abs.file_name().is_some_and(|n| n == ".git")
            && let Some(parent) = abs.parent()
        {
            return parent.to_path_buf();
        }
    }
    wt_path
        .parent()
        .unwrap_or(Path::new(WORKSPACE_ROOT))
        .join("main")
}

fn default_remote_branch(path: &Path) -> String {
    if let Ok(sym) = run_git(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"], path)
        && !sym.is_empty()
    {
        return sym;
    }
    for candidate in ["origin/main", "origin/master"] {
        if run_git(&["rev-parse", "--verify", "--quiet", candidate], path).is_ok() {
            return candidate.to_owned();
        }
    }
    "origin/main".to_owned()
}

fn inspect_wt(path: &Path) -> serde_json::Value {
    let mut errors = Vec::new();
    let branch = match run_git(&["rev-parse", "--abbrev-ref", "HEAD"], path) {
        Ok(b) => b,
        Err(e) => {
            errors.push(format!("branch: {e}"));
            "?".to_owned()
        }
    };
    let dirty = match run_git(&["status", "--porcelain"], path) {
        Ok(s) => Some(!s.is_empty()),
        Err(e) => {
            errors.push(format!("status: {e}"));
            None
        }
    };
    let default_branch = default_remote_branch(path);
    let merged = match run_git(
        &["merge-base", "--is-ancestor", "HEAD", &default_branch],
        path,
    ) {
        Ok(_) => Some(true),
        Err(e) if e.is_empty() => Some(false),
        Err(e) => {
            errors.push(format!("merge-base: {e}"));
            None
        }
    };
    let mut obj = serde_json::json!({
        "path": path.to_string_lossy(),
        "branch": branch,
        "dirty": dirty,
        "merged_into_main": merged,
    });
    if !errors.is_empty() {
        obj["errors"] = serde_json::json!(errors);
    }
    obj
}

fn output_mode(args: &OutputArgs) -> OutputMode {
    args.resolve()
}

fn print_machine_output<T: serde::Serialize>(data: T, mode: OutputMode, quiet: bool) {
    if quiet {
        return;
    }
    match mode {
        OutputMode::Json | OutputMode::Robot | OutputMode::Toon => {
            println!("{}", Envelope::success(data).serialize(mode).unwrap());
        }
        OutputMode::Table => unreachable!(),
    }
}

fn thread_pool(jobs: usize) -> Result<rayon::ThreadPool, ExitCode> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(jobs.max(1))
        .build()
        .map_err(|error| {
            eprintln!(
                "{}",
                diagnostic(
                    DiagnosticLevel::Error,
                    &format!("could not create thread pool: {error}"),
                    Style::for_stderr()
                )
            );
            ExitCode::FAILURE
        })
}

fn main() -> ExitCode {
    let matches = Cli::command()
        .mut_arg("robot", |a| a.global(true))
        .mut_arg("format", |a| a.global(true))
        .mut_arg("quiet", |a| a.global(true))
        .get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    match cli.command {
        Commands::Status(args) => {
            let wts = discover_worktrees(&args.owners);
            let pool = match thread_pool(args.jobs) {
                Ok(pool) => pool,
                Err(code) => return code,
            };
            let results: Vec<serde_json::Value> =
                pool.install(|| wts.par_iter().map(|p| inspect_wt(p)).collect());
            let all_errors: Vec<String> = results
                .iter()
                .filter_map(|r| {
                    let path = r["path"].as_str().unwrap_or("");
                    let errs: Vec<&str> = r
                        .get("errors")
                        .and_then(|e| e.as_array())
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str())
                        .collect();
                    if errs.is_empty() {
                        None
                    } else {
                        Some(format!("{path}: {}", errs.join("; ")))
                    }
                })
                .collect();
            let has_any_errors = !all_errors.is_empty();
            let mode = output_mode(&cli.output);
            if mode != OutputMode::Table {
                if has_any_errors {
                    if !cli.output.quiet {
                        let _ = emit_failure(mode, ErrorCode::CommandFailed, all_errors.join("; "), cli.output.quiet);
                    }
                } else {
                    print_machine_output(&results, mode, cli.output.quiet);
                }
            } else if !cli.output.quiet {
                let style = Style::for_stdout();
                for r in &results {
                    let has_errors = r
                        .get("errors")
                        .and_then(|e| e.as_array())
                        .is_some_and(|a| !a.is_empty());
                    let is_dirty = r["dirty"].as_bool().unwrap_or(true);
                    let icon = if has_errors || is_dirty {
                        Icon::Warn
                    } else {
                        Icon::Ok
                    };
                    if has_errors {
                        let errs: Vec<&str> = r["errors"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v.as_str())
                            .collect();
                        println!(
                            "{} {} [{}] error: {}",
                            style.icon(icon),
                            r["path"].as_str().unwrap_or(""),
                            r["branch"].as_str().unwrap_or(""),
                            errs.join("; ")
                        );
                    } else {
                        println!(
                            "{} {} [{}] dirty={} merged={}",
                            style.icon(icon),
                            r["path"].as_str().unwrap_or(""),
                            r["branch"].as_str().unwrap_or(""),
                            r["dirty"],
                            r["merged_into_main"]
                        );
                    }
                }
            }
            if has_any_errors {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Commands::Completions { shell } => {
            generate_completions(&mut Cli::command(), shell, &mut std::io::stdout());
            ExitCode::SUCCESS
        }
        Commands::Capabilities => {
            let caps = from_clap("wt-ops", &Cli::command());
            println!(
                "{}",
                format_capabilities(&caps, output_mode(&cli.output)).unwrap()
            );
            ExitCode::SUCCESS
        }
        Commands::Doctor => run_doctor(&cli.output),
        Commands::Prune(args) => {
            let wts = discover_worktrees(&args.owners);
            let pool = match thread_pool(args.jobs) {
                Ok(pool) => pool,
                Err(code) => return code,
            };
            let results: Vec<serde_json::Value> =
                pool.install(|| wts.par_iter().map(|p| inspect_wt(p)).collect());
            let candidates: Vec<&serde_json::Value> = results
                .iter()
                .filter(|r| {
                    r["dirty"].as_bool() == Some(false)
                        && r["merged_into_main"].as_bool() == Some(true)
                })
                .collect();
            let mode = output_mode(&cli.output);
            if args.apply && args.yes {
                let paths: Vec<String> = candidates
                    .iter()
                    .filter_map(|c| c["path"].as_str().map(str::to_owned))
                    .collect();
                apply_prune(&paths, mode, cli.output.quiet)
            } else if mode != OutputMode::Table {
                print_machine_output(&candidates, mode, cli.output.quiet);
                ExitCode::SUCCESS
            } else if !cli.output.quiet {
                let style = Style::for_stdout();
                println!(
                    "{} Dry-run: {} clean merged worktrees eligible for prune:",
                    style.icon(Icon::Info),
                    candidates.len()
                );
                if !candidates.is_empty() {
                    let rows: Vec<Vec<String>> = candidates
                        .iter()
                        .map(|c| {
                            vec![
                                c["path"].as_str().unwrap_or("").to_owned(),
                                c["branch"].as_str().unwrap_or("").to_owned(),
                            ]
                        })
                        .collect();
                    println!("{}", table(&["Path", "Branch"], &rows));
                }
                ExitCode::SUCCESS
            } else {
                ExitCode::SUCCESS
            }
        }
    }
}

fn run_doctor(output: &OutputArgs) -> ExitCode {
    let git_check = Command::new("git")
        .arg("--version")
        .output()
        .map_err(|e| e.to_string())
        .and_then(|out| {
            if out.status.success() {
                Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        });
    let root = workspace_root();
    let workspace_check = fs::read_dir(&root).map(|_| ()).map_err(|e| e.to_string());
    let ok = git_check.is_ok() && workspace_check.is_ok();
    let mode = output_mode(output);

    if mode != OutputMode::Table {
        if ok {
            print_machine_output(
                serde_json::json!({
                    "git": git_check.as_deref().unwrap_or(""),
                    "workspace_root": root.to_string_lossy(),
                    "workspace_readable": true,
                }),
                mode,
                output.quiet,
            );
        } else if !output.quiet {
            let mut errs = Vec::new();
            if let Err(e) = &git_check {
                errs.push(format!("git: {e}"));
            }
            if let Err(e) = &workspace_check {
                errs.push(format!("{}: {e}", root.display()));
            }
            let _ = emit_failure(mode, ErrorCode::CommandFailed, errs.join("; "), output.quiet);
        }
    } else if !output.quiet {
        let style = Style::for_stdout();
        match &git_check {
            Ok(v) => println!("{} git: {v}", style.icon(Icon::Ok)),
            Err(e) => println!("{} git: {e}", style.icon(Icon::Warn)),
        }
        match &workspace_check {
            Ok(()) => println!("{} {}: readable", style.icon(Icon::Ok), root.display()),
            Err(e) => println!("{} {}: {e}", style.icon(Icon::Warn), root.display()),
        }
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn apply_prune(paths: &[String], mode: OutputMode, quiet: bool) -> ExitCode {
    let mut removed = Vec::new();
    let mut errors = Vec::new();

    for p in paths {
        let main_dir = find_main_worktree(Path::new(p));
        match run_git(&["worktree", "remove", p], &main_dir) {
            Ok(_) => {
                removed.push(p.clone());
                if mode == OutputMode::Table && !quiet {
                    println!("removed {p}");
                }
            }
            Err(err) => {
                errors.push(format!("{p}: {err}"));
                if mode == OutputMode::Table {
                    eprintln!(
                        "{}",
                        diagnostic(
                            DiagnosticLevel::Error,
                            &format!("failed to remove {p}: {err}"),
                            Style::for_stderr()
                        )
                    );
                }
            }
        }
    }

    if mode != OutputMode::Table && !quiet {
        if errors.is_empty() {
            print_machine_output(serde_json::json!({ "removed": removed }), mode, quiet);
        } else {
            let _ = emit_failure(mode, ErrorCode::CommandFailed, errors.join("; "), quiet);
        }
    }

    if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("wt-ops-test-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovers_nested_slash_branch_worktrees() {
        let root = temp_dir("discover");
        let repo = root.join("owner/repo");
        fs::create_dir_all(repo.join("main/.git")).unwrap();
        fs::create_dir_all(repo.join("feat/x/.git")).unwrap();
        fs::create_dir_all(repo.join("fix/nested/deep/.git")).unwrap();
        fs::create_dir_all(repo.join(".hidden/.git")).unwrap();

        let found = discover_worktrees_in(&root, &[]);
        assert_eq!(
            found,
            vec![repo.join("feat/x"), repo.join("fix/nested/deep")]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_failure_returns_nonzero_exit_code() {
        let root = temp_dir("prune-fail");
        let missing = root.join("owner/repo/feat/missing");
        let code = apply_prune(
            &[missing.to_string_lossy().into_owned()],
            OutputMode::Json,
            true,
        );
        assert_eq!(code, ExitCode::FAILURE);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn piped_stdout_defaults_to_json() {
        let mode = OutputArgs::default().resolve_for_terminal(false);
        assert_eq!(mode, OutputMode::Json);
    }
}
