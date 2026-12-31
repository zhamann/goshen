use anyhow::{Context, Result, anyhow};

use crate::backup::Moment;
use crate::config::Name;
use crate::database::DatabaseId;

pub const INSPECT: &str = concat!(
    include_str!("server/common.sh"),
    include_str!("server/inspect.sh")
);

#[derive(Default)]
pub struct State {
    pub system: String,
    pub proxy: Option<String>,
    pub web_listeners: Vec<String>,
    pub app: Option<LiveApp>,
    pub used: Vec<DatabaseId>,
    pub running: Vec<(DatabaseId, String)>,
    pub clients: Vec<(DatabaseId, Name)>,
    pub volumes: Vec<Volume>,
    pub backups: Option<LiveBackups>,
    pub variables: Vec<String>,
}

#[derive(Default)]
pub struct LiveBackups {
    pub bucket: String,
    pub recipient: Option<String>,
    pub last: Option<(Moment, Vec<DatabaseId>)>,
    pub is_failing: bool,
}

pub struct LiveApp {
    pub domain: Option<String>,
}

pub struct Volume {
    pub id: DatabaseId,
    pub series: String,
    pub size: String,
}

impl Volume {
    pub fn title(&self) -> String {
        self.id.title(&self.series)
    }
}

impl State {
    pub fn read(report: &str) -> Result<Self> {
        let mut state = Self::default();
        for (key, value) in report.lines().filter_map(|line| line.split_once('=')) {
            match key {
                "system" => value.clone_into(&mut state.system),
                "proxy" => state.proxy = Some(value.to_owned()),
                "listener" => state.web_listeners.push(value.to_owned()),
                "domain" => {
                    state.app = Some(LiveApp {
                        domain: (!value.is_empty()).then(|| value.to_owned()),
                    });
                }
                "uses" => state.used.push(database(value)?),
                "database" => {
                    let (name, series) = value.split_once(' ').context("Unexpected database")?;
                    state.running.push((database(name)?, series.to_owned()));
                }
                "client" => {
                    let (name, app) = value.split_once(' ').context("Unexpected client")?;
                    let app = app.parse().map_err(|problem: String| anyhow!(problem))?;
                    state.clients.push((database(name)?, app));
                }
                "volume" => state.volumes.push(volume(value)?),
                "backups" => {
                    let (bucket, recipient) = value.split_once(' ').unwrap_or((value, ""));
                    state.backups = Some(LiveBackups {
                        bucket: bucket.to_owned(),
                        recipient: (!recipient.is_empty()).then(|| recipient.to_owned()),
                        ..LiveBackups::default()
                    });
                }
                "backup" => {
                    let (moment, saved) = value.split_once(' ').context("Unexpected backup")?;
                    let moment = moment.parse().map_err(|problem: String| anyhow!(problem))?;
                    let saved = saved.split(' ').map(database).collect::<Result<_>>()?;
                    backups(&mut state)?.last = Some((moment, saved));
                }
                "variable" => state.variables.push(value.to_owned()),
                "backup-failed" => backups(&mut state)?.is_failing = true,
                _ => {}
            }
        }
        Ok(state)
    }

    pub fn is_running(&self) -> bool {
        self.app.is_some() || !self.running.is_empty()
    }

    pub fn is_current(&self, volume: &Volume) -> bool {
        self.running
            .iter()
            .find(|(id, _)| *id == volume.id)
            .is_none_or(|(_, series)| *series == volume.series)
    }

    pub fn backup_of(&self, id: &DatabaseId) -> String {
        self.backups
            .as_ref()
            .and_then(|backups| backups.last.as_ref())
            .filter(|(_, saved)| saved.contains(id))
            .map_or_else(
                || "Goshen has no backup of it.".to_owned(),
                |(moment, _)| format!("Its last backup was on {moment}."),
            )
    }
}

fn backups(state: &mut State) -> Result<&mut LiveBackups> {
    state.backups.as_mut().context("Unexpected backup")
}

fn volume(text: &str) -> Result<Volume> {
    let words: Vec<_> = text.split(' ').collect();
    let [name, series, size] = words[..] else {
        return Err(anyhow!("The server described a volume as \"{text}\""));
    };
    Ok(Volume {
        id: database(name)?,
        series: series.to_owned(),
        size: size.to_owned(),
    })
}

pub fn database(name: &str) -> Result<DatabaseId> {
    DatabaseId::from_key(name)
        .with_context(|| format!("The server has an unknown database, {name}"))
}
