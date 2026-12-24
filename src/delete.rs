use std::path::Path;

use anyhow::{Result, bail};
use clap::Args;

use crate::config::Config;
use crate::prompt::confirm;
use crate::remote::Remote;
use crate::removal::{Fate, choose};
use crate::server::{self, State};

const DELETE: &str = concat!(
    include_str!("server/common.sh"),
    include_str!("server/changes.sh"),
    include_str!("server/delete.sh")
);

#[derive(Args)]
pub struct Options {
    /// Leave the app's databases, storage and variables on the server, without asking
    #[arg(long)]
    keep_data: bool,
}

pub fn run(folder: &Path, options: &Options) -> Result<()> {
    let config = Config::read(folder)?;
    let name = &config.name;
    let remote = Remote::new(&config.server);
    let state = server::inspect(&remote, name)?;
    if state.app.is_none() && state.running.is_empty() && state.volumes.is_empty() {
        bail!(
            "{name} isn't on {}, so there's nothing to delete.",
            config.server
        );
    }
    if let Some((database, client)) = state.clients.first() {
        bail!(
            "{client} uses {name}'s {database}. Remove it from {client}'s goshen.toml and deploy {client} first. Nothing was changed."
        );
    }
    let fate = if options.keep_data {
        Fate::Keep
    } else {
        ask_fate(&config, &state)?
    };
    remote.run(
        DELETE,
        &[name.as_str(), fate.key()],
        "",
        "The app wasn't fully deleted. Fix the problem above and run goshen delete again.",
    )?;

    println!("\n{name} is off {}.", config.server);
    if matches!(fate, Fate::Keep) {
        println!("Its data and variables are still there. Run goshen deploy to bring it back.");
    }
    if let Some(backups) = &state.backups {
        println!(
            "Its backups have stopped. The copies already in {} stay there.",
            backups.bucket
        );
    }
    if let Some(domain) = state.app.and_then(|app| app.domain) {
        println!("If you're done with {domain}, remove its DNS records too.");
    }
    Ok(())
}

fn ask_fate(config: &Config, state: &State) -> Result<Fate> {
    const UNATTENDED: &str = "Pass --keep-data to take the app offline and keep its data, or run goshen delete in a terminal to choose. Nothing was changed.";
    let name = &config.name;
    if state.volumes.is_empty() {
        let question = format!(
            "Take {name} off {} and delete its variables?",
            config.server
        );
        if !confirm(&question, UNATTENDED)? {
            bail!("Nothing was changed.");
        }
        return Ok(Fate::Delete);
    }
    eprintln!(
        "This takes {name} off {}. It has data there:",
        config.server
    );
    for volume in &state.volumes {
        eprintln!(
            "  {} ({}). {}",
            volume.title(),
            volume.size,
            state.backup_of(&volume.id)
        );
    }
    eprintln!(
        "
  keep    Leave the data and variables on the server. Deploy the app again to reconnect them.
  delete  Delete them for good.
  cancel  Change nothing."
    );
    choose(name, "data and variables", UNATTENDED)
}
