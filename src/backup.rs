use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::config::{Backups, Config, FILE, Recipient};
use crate::env_file;
use crate::remote::Remote;
use crate::server::State;
use crate::source::check_secrets_are_ignored;

pub const SECRETS: &str = ".env.backups";

const BACKUP: &str = concat!(
    include_str!("server/common.sh"),
    include_str!("server/archive.sh"),
    include_str!("server/backup.sh")
);

const SCHEDULE: &str = concat!(
    include_str!("server/common.sh"),
    include_str!("server/archive.sh"),
    include_str!("server/schedule.sh")
);

const KEY_NAMES: [&str; 2] = ["ACCESS_KEY_ID", "SECRET_ACCESS_KEY"];

pub struct Schedule<'a> {
    settings: &'a Backups,
    key: Option<String>,
}

impl<'a> Schedule<'a> {
    pub fn read(folder: &Path, config: &'a Config) -> Result<Option<Self>> {
        let Some(settings) = &config.backups else {
            return Ok(None);
        };
        Ok(Some(Self {
            settings,
            key: read_key(folder)?,
        }))
    }

    pub fn check_key(&self, state: &State) -> Result<()> {
        if self.key.is_none() && state.backups.is_none() {
            bail!(
                "Backups need a key to {}. Put its {} and {} in {SECRETS}. Nothing was changed.",
                self.settings.bucket,
                KEY_NAMES[0],
                KEY_NAMES[1]
            );
        }
        Ok(())
    }

    fn send(&self, remote: &Remote, config: &Config, when: &str, failure: &str) -> Result<()> {
        let Backups { bucket, recipient } = self.settings;
        let (endpoint, name) = bucket.endpoint_and_name();
        let (provider, region) = bucket.provider_and_region();
        let recipient = recipient.as_ref().map(Recipient::as_str);
        let settings = [
            bucket.as_str(),
            recipient.unwrap_or_default(),
            endpoint,
            name,
            provider,
            region,
        ];
        remote.run(
            SCHEDULE,
            &[config.name.as_str(), when, &settings.join("\n"), BACKUP],
            self.key.as_deref().unwrap_or_default(),
            failure,
        )
    }
}

pub fn run(folder: &Path) -> Result<()> {
    let config = Config::read(folder)?;
    let Some(schedule) = Schedule::read(folder, &config)? else {
        bail!(
            "{FILE} has no [backups], so Goshen doesn't know where to send a copy. See https://github.com/zhamann/goshen/blob/main/docs/backups.md"
        );
    };
    check_secrets_are_ignored(folder)?;
    let remote = Remote::new(&config.server);
    let state = remote.inspect(&config.name)?;
    if state.app.is_none() {
        bail!(
            "{} isn't on {} yet. Run goshen deploy first.",
            config.name,
            config.server
        );
    }
    schedule.check_key(&state)?;
    schedule.send(
        &remote,
        &config,
        "now",
        "The backup didn't go through. Fix the problem above and run goshen backup again.",
    )
}

pub fn check_unchanged(config: &Config, state: &State) -> Result<()> {
    let wanted = config
        .backups
        .as_ref()
        .map(|backups| (&backups.bucket, &backups.recipient));
    let current = state
        .backups
        .as_ref()
        .map(|backups| (&backups.bucket, &backups.recipient));
    if wanted != current {
        bail!(
            "A deploy key can't change {}'s backups. Run goshen deploy from your computer to do that. Nothing was changed.",
            config.name
        );
    }
    Ok(())
}

pub fn apply(
    remote: &Remote,
    config: &Config,
    schedule: Option<&Schedule>,
    state: &State,
) -> Result<()> {
    let name = &config.name;
    match (schedule, &state.backups) {
        (Some(schedule), current) => {
            schedule.send(
                remote,
                config,
                "if-needed",
                &format!(
                    "{name} is live, but its backups aren't working. Fix the problem above and run goshen backup."
                ),
            )?;
            if current.is_none() {
                println!("{name} is now backed up every night.");
            }
        }
        (None, Some(current)) => {
            remote.run(
                SCHEDULE,
                &[name.as_str(), "", "", ""],
                "",
                &format!("{name} is live, but its backups couldn't be turned off. Run goshen deploy again."),
            )?;
            println!(
                "\n{name} is no longer backed up. The copies already in {} stay there.",
                current.bucket
            );
        }
        (None, None) => {}
    }
    Ok(())
}

fn read_key(folder: &Path) -> Result<Option<String>> {
    let text = match fs::read_to_string(folder.join(SECRETS)) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context(format!("Can't read {SECRETS}")),
    };
    let variables = env_file::parse(&text).with_context(|| format!("{SECRETS} has a mistake"))?;
    if let Some((unknown, _)) = variables
        .iter()
        .find(|(name, _)| !KEY_NAMES.contains(&name.as_str()))
    {
        bail!(
            "{SECRETS} sets {unknown}, but it's only for {} and {}.",
            KEY_NAMES[0],
            KEY_NAMES[1]
        );
    }
    let value_of = |wanted: &str| {
        variables
            .iter()
            .rev()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty() && !value.contains('\n'))
            .with_context(|| format!("{SECRETS} needs {wanted}, on one line"))
    };
    let [id, secret] = KEY_NAMES;
    Ok(Some(format!("{}\n{}", value_of(id)?, value_of(secret)?)))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(try_from = "String")]
pub struct Moment(String);

impl Moment {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for Moment {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        Self::try_from(text.to_owned())
    }
}

impl TryFrom<String> for Moment {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        const SHAPE: &str = "0000-00-00T00-00-00Z";
        let fits = text.len() == SHAPE.len()
            && text.chars().zip(SHAPE.chars()).all(|(character, shape)| {
                if shape == '0' {
                    character.is_ascii_digit()
                } else {
                    character == shape
                }
            });
        if fits {
            Ok(Self(text))
        } else {
            Err(format!(
                "\"{text}\" isn't a backup's name, such as 2026-01-31T03-15-00Z"
            ))
        }
    }
}

impl fmt::Display for Moment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (day, time) = self.0.split_at(10);
        write!(formatter, "{day} at {} UTC", time[1..6].replace('-', ":"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_safe_in_a_path_and_reads_as_a_time() {
        let moment: Moment = "2026-01-31T03-15-09Z".parse().unwrap();
        assert_eq!(moment.to_string(), "2026-01-31 at 03:15 UTC");
        for text in [
            "",
            "latest",
            "2026-01-31",
            "2026-01-31T03:15:09Z",
            "../../other-app/copy",
        ] {
            assert!(text.parse::<Moment>().is_err(), "{text}");
        }
    }
}
