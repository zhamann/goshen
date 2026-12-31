use std::str::FromStr;

use anyhow::{Result, bail};

use crate::config::{Config, FILE, Name};
use crate::prompt::ask;
use crate::server::{State, Volume};

#[derive(Clone, Copy)]
pub enum Fate {
    Keep,
    Delete,
}

impl Fate {
    pub fn key(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Delete => "delete",
        }
    }
}

pub struct Removal<'a> {
    pub volume: &'a Volume,
    pub fate: Fate,
}

enum Choice {
    Keep,
    Delete,
    Cancel,
}

impl FromStr for Choice {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        match text {
            "keep" => Ok(Self::Keep),
            "delete" => Ok(Self::Delete),
            "cancel" => Ok(Self::Cancel),
            _ => Err("Type keep, delete or cancel.".to_owned()),
        }
    }
}

pub fn decide<'a>(config: &Config, state: &'a State, keep_data: bool) -> Result<Vec<Removal<'a>>> {
    let wanted = config.databases();
    state
        .volumes
        .iter()
        .filter(|volume| {
            state.used.iter().any(|used| used.id == volume.id)
                && !wanted.iter().any(|database| database.id == volume.id)
                && state
                    .running_series(&volume.id)
                    .is_none_or(|series| series == volume.series)
        })
        .map(|volume| {
            if let Some((_, client)) = state.clients().find(|(id, _)| **id == volume.id) {
                bail!(
                    "{client} uses {}'s {}, so it has to stay. Remove it from {client}'s {FILE} and deploy {client} first. Nothing was changed.",
                    config.name,
                    volume.id
                );
            }
            let fate = if keep_data {
                Fate::Keep
            } else {
                ask_about(config, state, volume)?
            };
            Ok(Removal { volume, fate })
        })
        .collect()
}

fn ask_about(config: &Config, state: &State, volume: &Volume) -> Result<Fate> {
    const UNATTENDED: &str = "Pass --keep-data to stop the database and keep its data, or run goshen deploy in a terminal to choose. Nothing was changed.";
    let Volume { id, size, .. } = volume;
    let title = volume.title();
    let name = &config.name;
    eprintln!(
        "{FILE} no longer has {id}. {name}'s {title} data takes up {size}. {}
  keep    Stop using it but leave the data on the server. Put {id} back in {FILE} to reconnect it.
  delete  Delete the data for good.
  cancel  Change nothing.",
        state.backup_of(id)
    );
    choose(name, &format!("{id} data"), UNATTENDED)
}

pub fn choose(name: &Name, data: &str, unattended: &str) -> Result<Fate> {
    match ask("Choice", Some("cancel"), unattended)? {
        Choice::Keep => Ok(Fate::Keep),
        Choice::Cancel => bail!("Nothing was changed."),
        Choice::Delete => {
            confirm_by_name(name, &format!("delete its {data} for good"), unattended)?;
            Ok(Fate::Delete)
        }
    }
}

pub fn confirm_by_name(name: &Name, change: &str, unattended: &str) -> Result<()> {
    let typed: String = ask(&format!("Type {name} to {change}"), None, unattended)?;
    if typed != name.as_str() {
        bail!("That isn't {name}, so nothing was changed.");
    }
    Ok(())
}
