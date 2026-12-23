use std::net::IpAddr;
use std::path::Path;

use anyhow::{Result, bail};
use clap::Args;

use crate::config::{Config, Domain};
use crate::database::Database;
use crate::deploy_key::{self, DeployKey};
use crate::prompt::confirm;
use crate::remote::{Remote, addresses_of};
use crate::removal;
use crate::server::{self, State, Volume};
use crate::source::{SECRETS, Source};

pub const RELEASE: &str = concat!(
    include_str!("server/common.sh"),
    include_str!("server/databases.sh"),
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
    let source = Source::read(folder, config.web.context.as_deref())?;
    let databases = config.databases();
    check_variables(&source, &databases)?;
    let remote = match DeployKey::from_environment(&config)? {
        Some(_) if source.has_variables() => bail!(
            "{SECRETS} can't be sent with {}. Run goshen deploy from your computer to change the app's variables.",
            deploy_key::VARIABLE
        ),
        Some(key) => Remote::with_key(&key)?,
        None => Remote::new(&config.server),
    };

    let state = server::inspect(&remote, &config.name)?;
    if !state.has_proxy {
        bail!("{} isn't set up yet. Run goshen init first.", config.server);
    }
    if let Some(current) = &state.app_domain
        && current != config.web.domain.as_str()
        && !confirm(
            &format!(
                "{} is already on this server at {current}. Replace it and move it to {}?",
                config.name, config.web.domain
            ),
            "Run goshen deploy in a terminal to decide.",
        )?
    {
        bail!("Nothing was changed. If this is a different app, give it another name.");
    }

    check_versions(&config, &databases, &state)?;
    let removals = removal::decide(&config, &state, options.keep_data)?;

    let port = config
        .web
        .port
        .map_or(String::new(), |port| port.to_string());
    let wanted: Vec<_> = databases
        .iter()
        .map(|database| {
            format!(
                "{} {} {}",
                database.engine.key(),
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
                removal.volume.engine.key(),
                removal.volume.series,
                removal.fate.key()
            )
        })
        .collect();
    let redirects: Vec<_> = config.web.redirects.iter().map(Domain::as_str).collect();
    let build: Vec<_> = config
        .web
        .build
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    remote.release(
        &config.name,
        &[
            config.web.domain.as_str(),
            &port,
            config.web.migrate.as_deref().unwrap_or_default(),
            &wanted.join("\n"),
            &removed.join("\n"),
            &redirects.join(" "),
            source.dockerfile()?,
            &build.join("\n"),
        ],
        |output| source.send(output),
    )?;
    report(&config, &remote);
    report_kept_data(
        &config,
        &databases,
        &server::inspect(&remote, &config.name)?,
    );
    Ok(())
}

fn check_variables(source: &Source, databases: &[Database]) -> Result<()> {
    for database in databases {
        let variable = database.engine.variable();
        if source.defines(variable) {
            bail!(
                "{SECRETS} sets {variable}, but Goshen sets it for {}. Remove one of them.",
                database.engine
            );
        }
    }
    Ok(())
}

fn check_versions(config: &Config, databases: &[Database], state: &State) -> Result<()> {
    for database in databases {
        let engine = database.engine;
        if let Some((_, current)) = state.running.iter().find(|(running, _)| *running == engine)
            && *current != database.series()
        {
            bail!(
                "{} is running {engine} {current}, and Goshen can't move its data to {} yet. Nothing was changed.\nTo move it yourself, see https://github.com/zhamann/goshen/blob/main/docs/databases.md#change-the-version",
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
            .any(|database| database.engine == volume.engine && database.series() == volume.series)
    });
    for Volume {
        engine,
        series,
        size,
    } in kept
    {
        println!(
            "\nThe server still has {engine} {series} data that {} no longer uses ({size}). To delete it for good, run this there as root:\n  docker volume rm goshen-{}-{}-{series}",
            config.name,
            config.name,
            engine.key()
        );
    }
}

fn report(config: &Config, remote: &Remote) {
    println!(
        "\n{} is running at https://{}",
        config.name, config.web.domain
    );
    let server = remote.addresses();
    let (missing, existing): (Vec<_>, Vec<_>) = config
        .web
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
