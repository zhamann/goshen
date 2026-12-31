use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use clap::Args;

use crate::config::{Config, Domain, FILE, Name, Server};
use crate::database::{Engine, Engines};
use crate::known_servers;
use crate::prompt::{Audience, ask, confirm};
use crate::proxy;
use crate::remote::Remote;
use crate::server::{Setup, script};

const SETUP: &str = script!("common", "proxy", "setup");

const SCHEMA: &str = "https://raw.githubusercontent.com/zhamann/goshen/main/goshen.schema.json";

#[derive(Clone)]
struct Website(Option<Domain>);

impl FromStr for Website {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if text == "none" {
            return Ok(Self(None));
        }
        text.parse().map(|domain| Self(Some(domain)))
    }
}

#[derive(Args)]
pub struct Answers {
    /// The app's name on the server
    #[arg(long)]
    name: Option<Name>,
    /// The domain to serve the app at, such as myapp.com, or none if it has no website
    #[arg(long)]
    domain: Option<Website>,
    /// Where to deploy, such as 203.0.113.10 or ubuntu@203.0.113.10
    #[arg(long)]
    server: Option<Server>,
    /// A database the app needs: postgres, mysql, sqlite or redis. Repeat it for more than one
    #[arg(long = "database", value_name = "DATABASE")]
    databases: Vec<Engine>,
    /// Set up the server without asking
    #[arg(long)]
    yes: bool,
}

pub fn run(folder: &Path, answers: Answers) -> Result<()> {
    let agreed = answers.yes;
    let config = if folder.join(FILE).exists() {
        let config = Config::read(folder)?;
        answers.check_against(&config)?;
        config
    } else {
        let settings = answers.complete(folder)?;
        let config = Config::parse(&settings)?;
        File::create_new(folder.join(FILE))
            .and_then(|mut file| file.write_all(settings.as_bytes()))
            .with_context(|| format!("Can't write {FILE}"))?;
        println!("Wrote {FILE}");
        config
    };
    let remote = Remote::new(&config.server);
    println!("Connecting to {}", config.server);
    let state = remote.inspect(&config.name)?;
    match &state.setup {
        Setup::Ready { .. } => println!("{} is already set up.", config.server),
        Setup::Blank { system, listeners } => {
            check_fits(&config.server, system, listeners)?;
            if !agreed {
                confirm(
                    Audience::Anyone,
                    &format!(
                        "Set up {}? This installs Docker if it's missing and starts a web proxy on ports 80 and 443.",
                        config.server
                    ),
                    "Pass --yes once the server's owner agrees.",
                    "The server wasn't changed. Run goshen init again when you're ready.",
                )?;
            }
            remote.run(
                SETUP,
                &[config.name.as_str(), proxy::image()],
                "",
                "The server wasn't set up. Fix the problem above and run goshen init again.",
            )?;
        }
    }
    known_servers::remember(&config.server);
    println!("Run goshen deploy to put {} online.", config.name);
    Ok(())
}

impl Answers {
    fn check_against(&self, config: &Config) -> Result<()> {
        let agrees = self.name.as_ref().is_none_or(|name| *name == config.name)
            && self
                .domain
                .as_ref()
                .is_none_or(|Website(domain)| domain.as_ref() == config.domain())
            && self
                .server
                .as_ref()
                .is_none_or(|server| *server == config.server);
        let engines: Vec<_> = config
            .databases()
            .iter()
            .map(|database| database.id.engine)
            .collect();
        if !agrees || !self.databases.iter().all(|engine| engines.contains(engine)) {
            bail!(
                "{FILE} is already here with other settings. Edit it, then run goshen init with no settings."
            );
        }
        Ok(())
    }

    fn complete(self, folder: &Path) -> Result<String> {
        let is_conversation = self.name.is_none() || self.domain.is_none() || self.server.is_none();
        let suggested = suggested_name(folder);
        let ask_name = || {
            ask(
                Audience::Anyone,
                "App name",
                suggested.as_deref(),
                "Pass --name.",
            )
        };
        let ask_domain = || ask(Audience::Anyone, "Domain, or none", None, "Pass --domain.");
        let ask_server = || ask(Audience::Anyone, "Server address", None, "Pass --server.");
        let name = self.name.map_or_else(ask_name, Ok)?;
        let Website(domain) = self.domain.map_or_else(ask_domain, Ok)?;
        let server = self.server.map_or_else(ask_server, Ok)?;
        let engines = if is_conversation && self.databases.is_empty() {
            let Engines(engines) = ask(
                Audience::Anyone,
                "Databases (postgres, mysql, sqlite, redis)",
                Some("none"),
                "Pass --database for each one, with --name, --domain and --server.",
            )?;
            engines
        } else {
            self.databases
        };
        Ok(settings(&name, &server, domain.as_ref(), &engines))
    }
}

fn settings(name: &Name, server: &Server, domain: Option<&Domain>, engines: &[Engine]) -> String {
    let web = domain.map(|domain| format!("\n[web]\ndomain = \"{domain}\"\n"));
    let databases = Engine::ALL
        .into_iter()
        .filter(|engine| engines.contains(engine))
        .map(|engine| {
            let (key, version) = (engine.key(), engine.newest_version());
            if engine == Engine::Sqlite {
                format!("\n[{key}]\n")
            } else {
                format!("\n[{key}]\nversion = \"{version}\"\n")
            }
        });
    format!("#:schema {SCHEMA}\n\nname = \"{name}\"\nserver = \"{server}\"\n")
        + &web.into_iter().chain(databases).collect::<String>()
}

fn suggested_name(folder: &Path) -> Option<String> {
    let name = folder
        .file_name()?
        .to_str()?
        .to_lowercase()
        .replace([' ', '_', '.'], "-");
    Name::try_from(name).ok().map(|name| name.to_string())
}

fn check_fits(server: &Server, system: &str, listeners: &[String]) -> Result<()> {
    if !["ubuntu 24.04", "ubuntu 26.04"].contains(&system) {
        bail!("{server} runs {system}. Goshen works with Ubuntu 24.04 and 26.04.");
    }
    if !listeners.is_empty() {
        bail!(
            "{server} already uses port 80 or 443 for {}. Goshen needs both, so use a fresh server.",
            listeners.join(" and ")
        );
    }
    Ok(())
}
