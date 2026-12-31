use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::str::FromStr;

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;

use crate::backup::Moment;
use crate::config::Config;
use crate::prompt::ask;
use crate::remote::Remote;
use crate::removal::confirm_by_name;
use crate::server::State;

const RESTORE: &str = concat!(
    include_str!("server/common.sh"),
    include_str!("server/archive.sh"),
    include_str!("server/restore.sh")
);

#[derive(Args)]
pub struct Options {
    /// The backup to use: latest, or a name such as 2026-01-31T03-15-00Z
    backup: Option<Choice>,
    /// Check that the backup loads, without changing the app or its data
    #[arg(long)]
    test: bool,
    /// The file with your age private key, if the backup is encrypted
    #[arg(long, value_name = "FILE")]
    identity: Option<PathBuf>,
}

#[derive(Clone)]
enum Choice {
    Latest,
    At(Moment),
}

impl FromStr for Choice {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if text == "latest" {
            return Ok(Self::Latest);
        }
        text.parse().map(Self::At)
    }
}

struct Copy {
    moment: Moment,
    is_encrypted: bool,
    size: String,
}

impl Copy {
    fn file(&self) -> String {
        let extension = if self.is_encrypted { "tar.age" } else { "tar" };
        format!("{}.{extension}", self.moment.as_str())
    }
}

impl FromStr for Copy {
    type Err = anyhow::Error;

    fn from_str(line: &str) -> Result<Self> {
        let unexpected = || format!("The bucket has something Goshen didn't put there: {line}");
        let (size, file) = line.trim().split_once(' ').with_context(unexpected)?;
        let (moment, extension) = file.split_once('.').with_context(unexpected)?;
        Ok(Self {
            moment: moment
                .parse()
                .map_err(|problem: String| anyhow!(problem))
                .with_context(unexpected)?,
            is_encrypted: match extension {
                "tar" => false,
                "tar.age" => true,
                _ => bail!(unexpected()),
            },
            size: size.to_owned(),
        })
    }
}

pub fn run(folder: &Path, options: &Options) -> Result<()> {
    let config = Config::read(folder)?;
    let name = &config.name;
    let remote = Remote::new(&config.server);
    let state = remote.inspect(name)?;
    if state.backups.is_none() {
        bail!(
            "{name}'s backups aren't on. Add [backups] to goshen.toml and run goshen deploy first."
        );
    }
    let copies = remote
        .read(RESTORE, &[name.as_str(), "list"])?
        .lines()
        .map(str::parse)
        .collect::<Result<Vec<Copy>>>()?;
    let copy = choose(&copies, options.backup.as_ref())?;
    if copy.is_encrypted && options.identity.is_none() {
        bail!(
            "This backup is encrypted. Pass --identity with the file that has your age private key. Nothing was changed."
        );
    }
    if !options.test {
        confirm(&config, &state, copy)?;
    }

    let file = copy.file();
    let action = if options.test { "test" } else { "restore" };
    let restore = [name.as_str(), action, &file];
    let failure = if options.test {
        "The backup didn't pass. The app and its data weren't touched."
    } else {
        "The data wasn't restored."
    };
    match &options.identity {
        Some(identity) if copy.is_encrypted => {
            let fetch = remote.ssh(RESTORE, &[name.as_str(), "fetch", &file]);
            decrypt(fetch, identity, remote.ssh(RESTORE, &restore), failure)?;
        }
        _ => remote.run(RESTORE, &restore, "", failure)?,
    }
    if options.test {
        println!("\nThe backup from {} works.", copy.moment);
    } else {
        println!(
            "\n{name} has its data from {} back. If the app has changed since then, run goshen deploy to migrate the data.",
            copy.moment
        );
    }
    Ok(())
}

fn decrypt(mut fetch: Command, identity: &Path, mut restore: Command, failure: &str) -> Result<()> {
    let mut encrypted = fetch
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("Can't run ssh")?;
    let mut age = Command::new("age")
        .args(["--decrypt", "--identity"])
        .arg(identity)
        .stdin(encrypted.stdout.take().context("Can't read from ssh")?)
        .stdout(Stdio::piped())
        .spawn()
        .context("Can't run age. Check that it's installed.")?;
    let restored = restore
        .stdin(age.stdout.take().context("Can't read from age")?)
        .status()
        .context("Can't run ssh")?;
    if [restored, age.wait()?, encrypted.wait()?]
        .iter()
        .all(ExitStatus::success)
    {
        return Ok(());
    }
    bail!("{failure}")
}

fn choose<'a>(copies: &'a [Copy], wanted: Option<&Choice>) -> Result<&'a Copy> {
    let latest = copies
        .last()
        .context("There are no backups in the bucket yet. Run goshen backup to make one.")?;
    let asked;
    let wanted = if let Some(wanted) = wanted {
        wanted
    } else {
        for copy in copies {
            eprintln!("  {}  {}", copy.moment.as_str(), copy.size);
        }
        asked = ask(
            "Backup to use",
            None,
            "Pass a backup's name, or latest. Nothing was changed.",
        )?;
        &asked
    };
    match wanted {
        Choice::Latest => Ok(latest),
        Choice::At(moment) => copies
            .iter()
            .find(|copy| copy.moment == *moment)
            .with_context(|| {
                format!(
                    "There's no backup called {}. Run goshen restore to see them all.",
                    moment.as_str()
                )
            }),
    }
}

fn confirm(config: &Config, state: &State, copy: &Copy) -> Result<()> {
    let name = &config.name;
    eprintln!(
        "This replaces {name}'s data with the backup from {} ({}). Anything saved since then is lost for good, and {name} is offline while it runs.",
        copy.moment, copy.size
    );
    let mut clients: Vec<_> = state.clients.iter().map(|(_, app)| app.as_str()).collect();
    clients.dedup();
    if !clients.is_empty() {
        eprintln!("These apps use its database too: {}.", clients.join(", "));
    }
    confirm_by_name(
        name,
        "replace its data",
        "Replacing data takes a person. Run goshen restore in a terminal, or pass --test to only check the backup. Nothing was changed.",
    )
}
