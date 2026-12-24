use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::config::Config;
use crate::env_file;
use crate::prompt::confirm;
use crate::remote::Remote;
use crate::server::State;
use crate::source::{SECRETS, Source, check_secrets_are_ignored};

const VARIABLES: &str = include_str!("server/variables.sh");

pub fn run(folder: &Path) -> Result<()> {
    let config = Config::read(folder)?;
    let answer = Remote::new(&config.server).read(VARIABLES, &[config.name.as_str()])?;
    let variables = answer
        .split_terminator('\0')
        .map(|variable| {
            variable
                .split_once('=')
                .context("The server has a variable with no value")
        })
        .collect::<Result<Vec<_>>>()?;
    if variables.is_empty() {
        bail!("{} has no variables on {}.", config.name, config.server);
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(folder.join(SECRETS))
        .and_then(|mut file| file.write_all(env_file::format(&variables).as_bytes()))
        .with_context(|| {
            format!("Can't write {SECRETS}. If it's already here, move it away first")
        })?;
    println!(
        "Wrote {}'s variables to {SECRETS}. Edit it and run goshen deploy to change them.",
        config.name
    );
    check_secrets_are_ignored(folder)
}

pub fn confirm_removals(config: &Config, source: &Source, state: &State) -> Result<()> {
    if !source.has_variables() {
        return Ok(());
    }
    let removed: Vec<_> = state
        .variables
        .iter()
        .filter(|name| !source.defines(name))
        .map(String::as_str)
        .collect();
    if removed.is_empty() {
        return Ok(());
    }
    let question = format!(
        "{SECRETS} doesn't have {}, which {} uses now. Deploy without?",
        removed.join(", "),
        config.name
    );
    let next = format!(
        "To keep them, move {SECRETS} away and run goshen variables, which gets the ones on the server. To remove them, run goshen deploy in a terminal. Nothing was changed."
    );
    if !confirm(&question, &next)? {
        bail!("{next}");
    }
    Ok(())
}
