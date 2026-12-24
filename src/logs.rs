use std::path::Path;

use anyhow::{Context, Result, bail};
use clap::Args;

use crate::config::{Config, FILE, Name, Part, Server};
use crate::known_servers;
use crate::remote::Remote;
use crate::server;

const LOGS: &str = concat!(
    include_str!("server/common.sh"),
    include_str!("server/logs.sh")
);

#[derive(Args)]
pub struct Options {
    /// Show only this part of the app: web, a worker's name or a database, such as postgres
    part: Option<Part>,
    /// Keep showing new output until you press Ctrl-C
    #[arg(long, short)]
    follow: bool,
    /// The app to show, when you're not in its folder
    #[arg(long)]
    app: Option<Name>,
    /// The server the app is on, if Goshen can't tell
    #[arg(long, requires = "app")]
    server: Option<Server>,
}

pub fn run(folder: &Path, options: &Options) -> Result<()> {
    let (app, server) = match (&options.app, &options.server) {
        (Some(app), Some(server)) => (app.clone(), server.clone()),
        (Some(app), None) => (app.clone(), server_running(app)?),
        (None, _) => {
            let config = Config::find(folder)?.with_context(|| {
                format!("There's no {FILE} here. Pass --app with the app's name. goshen status lists the apps on your servers.")
            })?;
            (config.name, config.server)
        }
    };
    let part = options.part.as_ref().map(Part::as_str).unwrap_or_default();
    let follow = if options.follow { "follow" } else { "" };
    Remote::new(&server).show(LOGS, &[app.as_str(), part, follow])
}

fn server_running(app: &Name) -> Result<Server> {
    let mut found = Vec::new();
    let mut unreachable = false;
    for server in known_servers::all()? {
        match server::inspect(&Remote::new(&server), app) {
            Ok(state) if state.is_running() => found.push(server),
            Ok(_) => {}
            Err(error) => {
                eprintln!("{error:#}");
                unreachable = true;
            }
        }
    }
    match &found[..] {
        [server] => Ok(server.clone()),
        [] if unreachable => {
            bail!(
                "{app} isn't on any server Goshen could reach. If you know its server, pass --server."
            )
        }
        [] => bail!(
            "{app} isn't on any server you've used from this computer. Run goshen status to see what is, or pass --server."
        ),
        _ => {
            let servers: Vec<_> = found.iter().map(Server::as_str).collect();
            bail!(
                "{app} is on {}. Pass --server with the one you want.",
                servers.join(" and ")
            )
        }
    }
}
