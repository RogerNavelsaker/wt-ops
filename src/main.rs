use clap::{Args as ClapArgs, Parser, Subcommand};
use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const WORKSPACE_ROOT: &str = "/workspace";

#[derive(Parser, Debug)]
#[command(name = "wt-ops", version, about = "Parallel worktree hygiene and cleanup companion for /workspace/<owner>/<repo>/<branch>.")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Parallel worktree status (dirty, merged-into-main) across /workspace/<owner>/<repo>/<branch>.
    Status(FilterArgs),
    /// Report (or remove with --apply --yes) clean worktrees whose branch is merged into main.
    Prune(PruneArgs),
}

#[derive(ClapArgs, Debug)]
struct FilterArgs {
    #[arg(short, long = "owner")]
    owners: Vec<String>,
    #[arg(short, long, default_value_t = 12)]
    jobs: usize,
    #[arg(long)]
    json: bool,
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
    #[arg(long)]
    json: bool,
}

fn run_git(args: &[&str], cwd: &Path) -> Result<String, String> {
    let out = Command::new("git").args(args).current_dir(cwd).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn discover_worktrees(owners: &[String]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let Ok(owner_entries) = fs::read_dir(WORKSPACE_ROOT) else { return paths };
    for o in owner_entries.flatten() {
        let oname = o.file_name().to_string_lossy().into_owned();
        if !o.path().is_dir() || oname.starts_with('.') || (!owners.is_empty() && !owners.contains(&oname)) {
            continue;
        }
        let Ok(repo_entries) = fs::read_dir(o.path()) else { continue };
        for r in repo_entries.flatten() {
            if !r.path().is_dir() || r.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(wt_entries) = fs::read_dir(r.path()) else { continue };
            for w in wt_entries.flatten() {
                let wp = w.path();
                if wp.is_dir() && wp.join(".git").exists() && w.file_name() != "main" {
                    paths.push(wp);
                }
            }
        }
    }
    paths.sort();
    paths
}

fn inspect_wt(path: &Path) -> serde_json::Value {
    let branch = run_git(&["rev-parse", "--abbrev-ref", "HEAD"], path).unwrap_or_else(|_| "?".into());
    let dirty = run_git(&["status", "--porcelain"], path).map(|s| !s.is_empty()).unwrap_or(true);
    let merged = run_git(&["merge-base", "--is-ancestor", "HEAD", "origin/main"], path).is_ok();
    serde_json::json!({
        "path": path.to_string_lossy(),
        "branch": branch,
        "dirty": dirty,
        "merged_into_main": merged,
    })
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Status(args) => {
            let wts = discover_worktrees(&args.owners);
            let pool = rayon::ThreadPoolBuilder::new().num_threads(args.jobs.max(1)).build().unwrap();
            let results: Vec<serde_json::Value> = pool.install(|| wts.par_iter().map(|p| inspect_wt(p)).collect());
            if args.json {
                println!("{}", serde_json::to_string_pretty(&results).unwrap());
            } else {
                for r in &results {
                    println!(
                        "{} [{}] dirty={} merged={}",
                        r["path"].as_str().unwrap_or(""),
                        r["branch"].as_str().unwrap_or(""),
                        r["dirty"],
                        r["merged_into_main"]
                    );
                }
            }
            ExitCode::SUCCESS
        }
        Commands::Prune(args) => {
            let wts = discover_worktrees(&args.owners);
            let pool = rayon::ThreadPoolBuilder::new().num_threads(args.jobs.max(1)).build().unwrap();
            let results: Vec<serde_json::Value> = pool.install(|| wts.par_iter().map(|p| inspect_wt(p)).collect());
            let candidates: Vec<&serde_json::Value> = results
                .iter()
                .filter(|r| !r["dirty"].as_bool().unwrap_or(true) && r["merged_into_main"].as_bool().unwrap_or(false))
                .collect();
            if args.apply && args.yes {
                for c in &candidates {
                    if let Some(p) = c["path"].as_str() {
                        let parent = Path::new(p).parent().unwrap_or(Path::new(WORKSPACE_ROOT)).join("main");
                        let _ = run_git(&["worktree", "remove", p], &parent);
                        println!("removed {p}");
                    }
                }
            } else if args.json {
                println!("{}", serde_json::to_string_pretty(&candidates).unwrap());
            } else {
                println!("Dry-run: {} clean merged worktrees eligible for prune:", candidates.len());
                for c in &candidates {
                    println!("  {} [{}]", c["path"].as_str().unwrap_or(""), c["branch"].as_str().unwrap_or(""));
                }
            }
            ExitCode::SUCCESS
        }
    }
}
