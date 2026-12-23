use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use clap::Subcommand;

use crate::config::Config;
use crate::deploy;
use crate::deploy_key::{DeployKey, KeyPair, VARIABLE};
use crate::remote::Remote;
use crate::server;
use crate::source::split_at_context;

const CONNECT: &str = include_str!("server/connect.sh");
const GATE: &str = include_str!("server/gate.sh");

#[derive(Subcommand)]
pub enum Service {
    /// Deploy on pushes to the repo's main branch, using GitHub Actions
    Github,
}

pub fn run(folder: &Path, service: &Service) -> Result<()> {
    match service {
        Service::Github => connect_github(folder),
    }
}

fn connect_github(folder: &Path) -> Result<()> {
    let config = Config::read(folder)?;
    let place = Place::find(folder, &config)?;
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
    set_secret(folder, &repo, &place.secret, &key.to_text()?)?;
    println!(
        "{repo} now has a key that can only deploy {} to {}.",
        config.name, config.server
    );

    let branch = main_branch(folder);
    place.write_workflow(&config, &branch)?;
    println!("Commit it and push to {branch}. Pushes to {branch} then deploy the app.");
    Ok(())
}

struct Place {
    repo: PathBuf,
    app: String,
    context: String,
    workflow: String,
    secret: String,
}

impl Place {
    fn find(folder: &Path, config: &Config) -> Result<Self> {
        let (context, _) = split_at_context(folder, config.web.context.as_deref())?;
        let app = git(folder, &["rev-parse", "--show-prefix"])?;
        let is_whole_repo = app.is_empty();
        Ok(Self {
            repo: git(folder, &["rev-parse", "--show-toplevel"])?.into(),
            context: git(&context, &["rev-parse", "--show-prefix"])?,
            app,
            workflow: if is_whole_repo {
                ".github/workflows/deploy.yml".to_owned()
            } else {
                format!(".github/workflows/deploy-{}.yml", config.name)
            },
            secret: if is_whole_repo {
                VARIABLE.to_owned()
            } else {
                let name = config.name.as_str().to_uppercase().replace('-', "_");
                format!("{VARIABLE}_{name}")
            },
        })
    }

    fn write_workflow(&self, config: &Config, branch: &str) -> Result<()> {
        let path = self.repo.join(&self.workflow);
        let install = format!("npm install --global goshen@{}", env!("CARGO_PKG_VERSION"));
        if path.exists() {
            println!(
                "Kept {} as it is. Check that it installs this version of Goshen:",
                self.workflow
            );
            println!("  {install}");
            return Ok(());
        }
        let paths = if self.context.is_empty() {
            String::new()
        } else {
            format!("\n    paths: ['{}**']", self.context)
        };
        let folder = if self.app.is_empty() {
            String::new()
        } else {
            format!("\n        working-directory: {}", self.app)
        };
        let text = include_str!("deploy.yml")
            .replace("$NAME", config.name.as_str())
            .replace("$BRANCH", branch)
            .replace("$PATHS", &paths)
            .replace("$INSTALL", &install)
            .replace("$FOLDER", &folder)
            .replace("$SECRET", &self.secret);
        fs::create_dir_all(path.parent().context("The workflow has no folder")?)
            .and_then(|()| fs::write(&path, text))
            .with_context(|| format!("Can't write {}", self.workflow))?;
        println!("Wrote {}", self.workflow);
        Ok(())
    }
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

fn set_secret(folder: &Path, repo: &str, name: &str, value: &str) -> Result<()> {
    let mut child = Command::new("gh")
        .args(["secret", "set", name, "--repo", repo])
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
