use std::str::FromStr;

use anyhow::{Result, bail};

use crate::config::{Config, FILE};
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
            state.used.contains(&volume.engine)
                && !wanted
                    .iter()
                    .any(|database| database.engine == volume.engine)
                && state.is_current(volume)
        })
        .map(|volume| {
            let fate = if keep_data {
                Fate::Keep
            } else {
                ask_about(config, volume)?
            };
            Ok(Removal { volume, fate })
        })
        .collect()
}

fn ask_about(config: &Config, volume: &Volume) -> Result<Fate> {
    const UNATTENDED: &str = "Pass --keep-data to stop the database and keep its data, or run goshen deploy in a terminal to choose. Nothing was changed.";
    let Volume {
        engine,
        series,
        size,
    } = volume;
    let name = &config.name;
    eprintln!(
        "{FILE} no longer has {engine}. {name}'s {engine} {series} data takes up {size}, and Goshen has no backup of it.
  keep    Stop using it but leave the data on the server. Put {engine} back in {FILE} to reconnect it.
  delete  Delete the data for good.
  cancel  Change nothing."
    );
    match ask("Choice", Some("cancel"), UNATTENDED)? {
        Choice::Keep => Ok(Fate::Keep),
        Choice::Cancel => bail!("Nothing was changed."),
        Choice::Delete => {
            let typed: String = ask(
                &format!("Type {name} to delete its {engine} data for good"),
                None,
                UNATTENDED,
            )?;
            if typed != name.as_str() {
                bail!("That isn't {name}, so nothing was changed.");
            }
            Ok(Fate::Delete)
        }
    }
}
