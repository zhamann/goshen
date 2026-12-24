use std::net::IpAddr;
use std::path::Path;

use anyhow::{Result, bail};
use clap::Args;

use crate::backup::{self, Schedule};
use crate::config::{Config, Domain, Storage, Web};
use crate::database::{Database, DatabaseId};
use crate::deploy_key::{self, DeployKey};
use crate::known_servers;
use crate::prompt::confirm;
use crate::proxy;
use crate::remote::{Remote, addresses_of};
use crate::removal;
use crate::server::{self, LiveApp, State};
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

pub fn run(folder: &Path, options: &Options) -> Result<()> {
    let config = Config::read(folder)?;
    let source = Source::read(folder, &config)?;
    let databases = config.databases();
    check_variables(&source, &config.database_ids())?;
    let schedule = Schedule::read(folder, &config)?;
    let remote = match DeployKey::from_environment(&config)? {
        Some(_) if source.has_variables() => bail!(
            "{SECRETS} can't be sent with {}. Run goshen deploy from your computer to change the app's variables.",
            deploy_key::VARIABLE
        ),
        Some(key) => Remote::with_key(&key)?,
        None => Remote::new(&config.server),
    };

    let state = server::inspect(&remote, &config.name)?;
    let Some(running_proxy) = &state.proxy else {
        bail!("{} isn't set up yet. Run goshen init first.", config.server);
    };
    if !remote.uses_deploy_key() {
        known_servers::remember(&config.server);
    }
    if let Some(app) = &state.app {
        confirm_move(&config, app)?;
    }
    check_versions(&config, &databases, &state)?;
    if remote.uses_deploy_key() {
        backup::check_unchanged(&config, &state)?;
    } else if let Some(schedule) = &schedule {
        schedule.check_key(&state)?;
    }
    variables::confirm_removals(&config, &source, &state)?;
    let removals = removal::decide(&config, &state, options.keep_data)?;

    let web = config.web.as_ref();
    let port = web
        .and_then(|web| web.port)
        .map_or(String::new(), |port| port.to_string());
    let wanted: Vec<_> = databases
        .iter()
        .map(|database| {
            format!(
                "{} {} {}",
                database.id.key(),
                database.version,
                database.series()
            )
        })
        .collect();
    let removed: Vec<_> = removals
        .iter()
        .map(|removal| {
            format!(
                "{} {} {}",
                removal.volume.id.key(),
                removal.volume.series,
                removal.fate.key()
            )
        })
        .collect();
    let redirects: Vec<_> = web
        .iter()
        .flat_map(|web| &web.redirects)
        .map(Domain::as_str)
        .collect();
    let build: Vec<_> = web
        .iter()
        .flat_map(|web| &web.build)
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    let links: Vec<_> = config
        .links()
        .iter()
        .map(|link| format!("{} {}", link.id.key(), link.app))
        .collect();
    let workers: Vec<_> = config
        .workers
        .iter()
        .map(|(name, command)| format!("{name} {command}"))
        .collect();
    remote.release(
        &config.name,
        &[
            config.domain().map(Domain::as_str).unwrap_or_default(),
            &port,
            web.and_then(|web| web.migrate.as_deref())
                .unwrap_or_default(),
            &wanted.join("\n"),
            &removed.join("\n"),
            &redirects.join(" "),
            source.dockerfile()?,
            &build.join("\n"),
            config.storage().map(Storage::as_str).unwrap_or_default(),
            &workers.join("\n"),
            &links.join("\n"),
        ],
        |output| source.send(output),
    )?;
    match web {
        Some(web) => report_website(&config, web, &remote),
        None if config.runs_an_image() => println!("\n{}'s workers are running.", config.name),
        None => report_standalone(&config, &databases),
    }
    if !remote.uses_deploy_key() {
        proxy::update(&remote, &config.name, running_proxy)?;
    }
    let state = server::inspect(&remote, &config.name)?;
    report_kept_data(&config, &databases, &state);
    if !remote.uses_deploy_key() {
        return backup::apply(&remote, &config, schedule.as_ref(), &state);
    }
    if state.backups.is_some_and(|backups| backups.is_failing) {
        eprintln!(
            "\n{}'s last nightly backup failed. Run goshen backup to try it again and see why.",
            config.name
        );
    }
    Ok(())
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

fn report_website(config: &Config, web: &Web, remote: &Remote) {
    println!("\n{} is running at https://{}", config.name, web.domain);
    let server = remote.addresses();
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
