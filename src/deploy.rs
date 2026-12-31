use std::net::IpAddr;
use std::path::Path;

use anyhow::{Result, bail};
use clap::Args;

use crate::backup::{self, Schedule};
use crate::config::{Config, Domain, Name, Storage, Web};
use crate::database::{Database, DatabaseId, Link};
use crate::deploy_key::{self, DeployKey, OpenKey};
use crate::known_servers;
use crate::process::feed;
use crate::prompt::confirm;
use crate::proxy;
use crate::remote::{Remote, addresses_of};
use crate::removal::{self, Removal};
use crate::server::{LiveApp, State};
use crate::source::{SECRETS, Source};
use crate::variables;

pub const RELEASE: &str = concat!(
    include_str!("server/common.sh"),
    include_str!("server/databases.sh"),
    include_str!("server/changes.sh"),
    include_str!("server/release.sh")
);

#[derive(Args)]
pub struct Options {
    /// If a database is no longer in goshen.toml, stop it and keep its data without asking
    #[arg(long)]
    keep_data: bool,
}

enum Access {
    Owner(Remote),
    DeployKey(OpenKey),
}

impl Access {
    fn find(config: &Config, source: &Source) -> Result<Self> {
        match DeployKey::from_environment(config)? {
            Some(_) if source.has_variables() => bail!(
                "{SECRETS} can't be sent with {}. Run goshen deploy from your computer to change the app's variables.",
                deploy_key::VARIABLE
            ),
            Some(key) => Ok(Self::DeployKey(key.open()?)),
            None => Ok(Self::Owner(Remote::new(&config.server))),
        }
    }

    fn inspect(&self, app: &Name) -> Result<State> {
        match self {
            Self::Owner(remote) => remote.inspect(app),
            Self::DeployKey(key) => key.inspect(),
        }
    }

    fn release(&self, app: &Name, settings: &[&str], source: &Source) -> Result<()> {
        let mut ssh = match self {
            Self::Owner(remote) => remote.ssh(RELEASE, &[&[app.as_str()], settings].concat()),
            Self::DeployKey(key) => key.ssh("release", settings),
        };
        feed(
            &mut ssh,
            |ssh| source.send(ssh),
            "The deploy didn't go through.",
        )
    }

    fn addresses(&self) -> Vec<IpAddr> {
        match self {
            Self::Owner(remote) => remote
                .host_and_port()
                .map_or(Vec::new(), |[host, _]| addresses_of(&host)),
            Self::DeployKey(key) => addresses_of(&key.address.host),
        }
    }
}

pub fn run(folder: &Path, options: &Options) -> Result<()> {
    let config = Config::read(folder)?;
    let source = Source::read(folder, &config)?;
    let databases = config.databases();
    check_variables(&source, &config.database_ids())?;
    let schedule = Schedule::read(folder, &config)?;
    let access = Access::find(&config, &source)?;

    let state = access.inspect(&config.name)?;
    let Some(running_proxy) = &state.proxy else {
        bail!("{} isn't set up yet. Run goshen init first.", config.server);
    };
    if matches!(access, Access::Owner(_)) {
        known_servers::remember(&config.server);
    }
    if let Some(app) = &state.app {
        confirm_move(&config, app)?;
    }
    check_versions(&config, &databases, &state)?;
    match (&access, &schedule) {
        (Access::DeployKey(_), _) => backup::check_unchanged(&config, &state)?,
        (Access::Owner(_), Some(schedule)) => schedule.check_key(&state)?,
        (Access::Owner(_), None) => {}
    }
    variables::confirm_removals(&config, &source, &state)?;
    let removals = removal::decide(&config, &state, options.keep_data)?;

    let settings = settings(&config, &source, &databases, &removals)?;
    access.release(
        &config.name,
        &settings.each_ref().map(String::as_str),
        &source,
    )?;
    match &config.web {
        Some(web) => report_website(&config, web, &access.addresses()),
        None if config.runs_an_image() => println!("\n{}'s workers are running.", config.name),
        None => report_standalone(&config, &databases),
    }
    if let Access::Owner(remote) = &access {
        proxy::update(remote, &config.name, running_proxy)?;
    }
    let state = access.inspect(&config.name)?;
    report_kept_data(&config, &databases, &state);
    match access {
        Access::Owner(remote) => backup::apply(&remote, &config, schedule.as_ref(), &state)?,
        Access::DeployKey(_) if state.backups.is_some_and(|backups| backups.is_failing) => {
            eprintln!(
                "\n{}'s last nightly backup failed. Run goshen backup to try it again and see why.",
                config.name
            );
        }
        Access::DeployKey(_) => {}
    }
    Ok(())
}

fn settings(
    config: &Config,
    source: &Source,
    databases: &[Database],
    removals: &[Removal],
) -> Result<[String; 11]> {
    let web = config.web.as_ref();
    let redirects = web.iter().flat_map(|web| &web.redirects);
    let build = web.iter().flat_map(|web| &web.build);
    Ok([
        config.domain().map(Domain::to_string).unwrap_or_default(),
        web.and_then(|web| web.port)
            .map(|port| port.to_string())
            .unwrap_or_default(),
        web.and_then(|web| web.migrate.clone()).unwrap_or_default(),
        lines(databases, |database| {
            let Database { id, version } = database;
            format!("{} {version} {}", id.key(), database.series())
        }),
        lines(removals, |Removal { volume, fate }| {
            format!("{} {} {}", volume.id.key(), volume.series, fate.key())
        }),
        lines(redirects, Domain::to_string).replace('\n', " "),
        source.dockerfile()?.to_owned(),
        lines(build, |(name, value)| format!("{name}={value}")),
        config.storage().map(Storage::to_string).unwrap_or_default(),
        lines(&config.workers, |(name, command)| {
            format!("{name} {command}")
        }),
        lines(config.links(), |Link { id, app }| {
            format!("{} {app}", id.key())
        }),
    ])
}

fn lines<T>(items: impl IntoIterator<Item = T>, line: impl Fn(T) -> String) -> String {
    let lines: Vec<_> = items.into_iter().map(line).collect();
    lines.join("\n")
}

fn confirm_move(config: &Config, live: &LiveApp) -> Result<()> {
    let wanted = config.domain().map(Domain::as_str);
    if live.domain.as_deref() == wanted {
        return Ok(());
    }
    let place = live.domain.as_deref().map_or_else(
        || "with no website".to_owned(),
        |domain| format!("at {domain}"),
    );
    let change = wanted.map_or_else(
        || "take its website down".to_owned(),
        |domain| format!("move it to {domain}"),
    );
    if !confirm(
        &format!(
            "{} is already on this server {place}. Replace it and {change}?",
            config.name
        ),
        "Run goshen deploy in a terminal to decide.",
    )? {
        bail!("Nothing was changed. If this is a different app, give it another name.");
    }
    Ok(())
}

fn check_variables(source: &Source, databases: &[DatabaseId]) -> Result<()> {
    for database in databases {
        if let Some(variable) = database.variable()
            && source.defines(&variable)
        {
            bail!(
                "{SECRETS} sets {variable}, but Goshen sets it for {database}. Remove one of them."
            );
        }
    }
    Ok(())
}

fn check_versions(config: &Config, databases: &[Database], state: &State) -> Result<()> {
    for database in databases {
        let id = &database.id;
        if let Some((_, current)) = state.running.iter().find(|(running, _)| running == id)
            && *current != database.series()
        {
            bail!(
                "{} is running {id} {current}, and Goshen can't move its data to {} yet. Nothing was changed.\nTo move it yourself, see https://github.com/zhamann/goshen/blob/main/docs/databases.md#change-the-version",
                config.name,
                database.version
            );
        }
    }
    Ok(())
}

fn report_kept_data(config: &Config, databases: &[Database], state: &State) {
    let kept = state.volumes.iter().filter(|volume| {
        !databases
            .iter()
            .any(|database| database.id == volume.id && database.series() == volume.series)
    });
    for volume in kept {
        println!(
            "\nThe server still has {} data that {} no longer uses ({}). To delete it for good, run this there as root:\n  docker volume rm goshen-{}-{}-{}",
            volume.title(),
            config.name,
            volume.size,
            config.name,
            volume.id.key(),
            volume.series
        );
    }
}

fn report_standalone(config: &Config, databases: &[Database]) {
    let name = &config.name;
    for database in databases {
        println!("\n{name}'s {} is running.", database.id);
    }
    if let Some(shareable) = databases.iter().find(|database| database.id.name.is_none()) {
        println!(
            "To use it in an app on this server, add this to that app's goshen.toml and deploy it:\n  [{}]\n  from = \"{name}\"",
            shareable.id.key()
        );
    }
}

fn report_website(config: &Config, web: &Web, server: &[IpAddr]) {
    println!("\n{} is running at https://{}", config.name, web.domain);
    let (missing, existing): (Vec<_>, Vec<_>) = web
        .domains()
        .map(|domain| (domain, addresses_of(domain.as_str())))
        .partition(|(_, addresses)| addresses.is_empty());
    let elsewhere: Vec<_> = existing
        .iter()
        .filter(|(_, addresses)| !addresses.iter().any(|address| server.contains(address)))
        .map(|(domain, _)| domain.to_string())
        .collect();

    if !missing.is_empty() {
        println!("Add these DNS records. HTTPS starts once they take effect.");
        for (domain, _) in missing {
            match server.first() {
                Some(address) => println!("  {domain}  {}  {address}", record_type(address)),
                None => println!("  {domain}  A  {}", config.server),
            }
        }
    }
    if !elsewhere.is_empty() {
        println!(
            "These don't point straight at this server: {}. That's fine behind a service such as Cloudflare. Otherwise, update their DNS records.",
            elsewhere.join(", ")
        );
    }
    println!("A new domain can take a minute to get its HTTPS certificate.");
}

fn record_type(address: &IpAddr) -> &'static str {
    match address {
        IpAddr::V4(_) => "A",
        IpAddr::V6(_) => "AAAA",
    }
}
