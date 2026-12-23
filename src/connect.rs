use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use clap::Subcommand;

use crate::config::Config;
use crate::deploy;
use crate::deploy_key::{DeployKey, KeyPair, VARIABLE};
use crate::remote::Remote;
use crate::server;

const CONNECT: &str = include_str!("server/connect.sh");
const GATE: &str = include_str!("server/gate.sh");

const WORKFLOW: &str = ".github/workflows/deploy.yml";

#[derive(Subcommand)]
pub enum Service {
    /// Deploy on every push to the repo's main branch, using GitHub Actions
    Github,
}

pub fn run(folder: &Path, service: &Service) -> Result<()> {
    match service {
        Service::Github => connect_github(folder),
    }
}

fn connect_github(folder: &Path) -> Result<()> {
    let config = Config::read(folder)?;
    if !git(folder, &["rev-parse", "--show-prefix"])?.is_empty() {
        bail!("Run this at the top of the Git repo, where GitHub looks for workflows.");
    }
    let repo = github_repo(folder)?;
    let remote = Remote::new(&config.server);
    let address = remote.address()?;
    if !server::inspect(&remote, &config.name)?.has_proxy {
        bail!("{} isn't set up yet. Run goshen init first.", config.server);
    }

    let pair = KeyPair::generate()?;
    let host_keys = remote.read(
        CONNECT,
        &[
            config.name.as_str(),
            &pair.public,
            GATE,
            server::INSPECT,
            deploy::RELEASE,
        ],
    )?;
    let key = DeployKey::new(&config, address, &host_keys, pair.private);
    set_secret(folder, &repo, &key.to_text()?)?;
    println!(
        "{repo} now has a key that can only deploy {} to {}.",
        config.name, config.server
    );

    let branch = main_branch(folder);
    write_workflow(folder, &branch)?;
    println!("Commit it and push to {branch}. Every push to {branch} then deploys the app.");
    Ok(())
}

fn github_repo(folder: &Path) -> Result<String> {
    let Ok(output) = Command::new("gh")
        .args(["repo", "view", "--json", "nameWithOwner"])
        .args(["--jq", ".nameWithOwner"])
        .current_dir(folder)
        .output()
    else {
        bail!(
            "This needs the GitHub CLI. Install it from https://cli.github.com, then run gh auth login."
        );
    };
    if !output.status.success() {
        bail!(
            "The GitHub CLI can't find this repo on GitHub: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn set_secret(folder: &Path, repo: &str, value: &str) -> Result<()> {
    let mut child = Command::new("gh")
        .args(["secret", "set", VARIABLE, "--repo", repo])
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .context("Can't run gh")?;
    let written = child
        .stdin
        .take()
        .context("Can't write to gh")?
        .write_all(value.as_bytes());
    if !child.wait()?.success() || written.is_err() {
        bail!(
            "GitHub didn't take the key, so nothing deploys yet. You need admin access to {repo}. Then run goshen connect github again."
        );
    }
    Ok(())
}

fn main_branch(folder: &Path) -> String {
    git(
        folder,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .ok()
    .and_then(|branch| Some(branch.strip_prefix("origin/")?.to_owned()))
    .unwrap_or_else(|| "main".to_owned())
}

fn write_workflow(folder: &Path, branch: &str) -> Result<()> {
    let path = folder.join(WORKFLOW);
    let install = format!(
        "cargo install --locked --git {} --tag v{}",
        env!("CARGO_PKG_REPOSITORY"),
        env!("CARGO_PKG_VERSION")
    );
    if path.exists() {
        println!("Kept {WORKFLOW} as it is. Check that it installs this version of Goshen:");
        println!("  {install}");
        return Ok(());
    }
    let text = include_str!("deploy.yml")
        .replace("$BRANCH", branch)
        .replace("$INSTALL", &install);
    fs::create_dir_all(path.parent().context("The workflow has no folder")?)
        .and_then(|()| fs::write(&path, text))
        .with_context(|| format!("Can't write {WORKFLOW}"))?;
    println!("Wrote {WORKFLOW}");
    Ok(())
}

fn git(folder: &Path, arguments: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(folder)
        .output()
        .context("Can't run git")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}
