use anyhow::{Result, anyhow};
use serde::Deserialize;

use crate::backup::Moment;
use crate::config::{Bucket, Name, Recipient, Server};
use crate::database::DatabaseId;

macro_rules! script {
    ($($name:literal),+) => {
        concat!($(include_str!(concat!("server/", $name, ".sh"))),+)
    };
}
pub(crate) use script;

pub const INSPECT: &str = script!("common", "inspect");

#[derive(Deserialize)]
pub struct State {
    pub setup: Setup,
    pub app: Option<LiveApp>,
    #[serde(default)]
    pub used: Vec<UsedDatabase>,
    #[serde(default)]
    pub running: Vec<RunningDatabase>,
    #[serde(default)]
    pub volumes: Vec<Volume>,
    pub backups: Option<LiveBackups>,
    #[serde(default)]
    pub variables: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Setup {
    Blank {
        system: String,
        listeners: Vec<String>,
    },
    Ready {
        proxy: String,
    },
}

#[derive(Deserialize)]
pub struct LiveApp {
    pub domain: Option<String>,
}

#[derive(Deserialize)]
pub struct UsedDatabase {
    pub id: DatabaseId,
    pub clients: Vec<Name>,
}

#[derive(Deserialize)]
pub struct RunningDatabase {
    pub id: DatabaseId,
    pub series: String,
}

#[derive(Deserialize)]
pub struct Volume {
    pub id: DatabaseId,
    pub series: String,
    pub size: String,
}

#[derive(Deserialize)]
pub struct LiveBackups {
    pub bucket: Bucket,
    pub recipient: Option<Recipient>,
    pub last: Option<LastBackup>,
    #[serde(default)]
    pub is_failing: bool,
}

#[derive(Deserialize)]
pub struct LastBackup {
    time: Moment,
    databases: Vec<DatabaseId>,
}

impl Volume {
    pub fn title(&self) -> String {
        self.id.title(&self.series)
    }
}

impl State {
    pub fn read(report: &str) -> Result<Self> {
        toml::from_str(report)
            .map_err(|error| anyhow!("The server's answer is unexpected: {}", error.message()))
    }

    pub fn proxy(&self, server: &Server) -> Result<&str> {
        match &self.setup {
            Setup::Ready { proxy } => Ok(proxy),
            Setup::Blank { .. } => Err(not_set_up(server)),
        }
    }

    pub fn is_running(&self) -> bool {
        self.app.is_some() || !self.running.is_empty()
    }

    pub fn clients(&self) -> impl Iterator<Item = (&DatabaseId, &Name)> {
        self.used
            .iter()
            .flat_map(|used| used.clients.iter().map(|client| (&used.id, client)))
    }

    pub fn running_series(&self, id: &DatabaseId) -> Option<&str> {
        self.running
            .iter()
            .find(|running| running.id == *id)
            .map(|running| running.series.as_str())
    }

    pub fn backup_of(&self, id: &DatabaseId) -> String {
        self.backups
            .as_ref()
            .and_then(|backups| backups.last.as_ref())
            .filter(|last| last.databases.contains(id))
            .map_or_else(
                || "Goshen has no backup of it.".to_owned(),
                |last| format!("Its last backup was on {}.", last.time),
            )
    }
}

pub fn not_set_up(server: &Server) -> anyhow::Error {
    anyhow!("{server} isn't set up yet. Run goshen init first.")
}
