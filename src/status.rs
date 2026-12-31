use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;
use serde::Deserialize;

use crate::backup::Moment;
use crate::config::{Config, Host, Name, Server};
use crate::database::DatabaseId;
use crate::known_servers;
use crate::proxy;
use crate::remote::Remote;
use crate::server::not_set_up;

const STATUS: &str = include_str!("server/status.sh");

#[derive(Args)]
pub struct Options {
    /// The server to show, such as 203.0.113.10 or ubuntu@203.0.113.10
    #[arg(long)]
    server: Option<Server>,
}

pub fn run(folder: &Path, options: &Options) -> Result<()> {
    let chosen = match &options.server {
        Some(server) => Some(server.clone()),
        None => Config::find(folder)?.map(|config| config.server),
    };
    if let Some(server) = chosen {
        show(&server)?;
        known_servers::remember(&server);
        return Ok(());
    }

    let servers = known_servers::all()?;
    let mut failures = 0;
    for (index, server) in servers.iter().enumerate() {
        if index > 0 {
            println!();
        }
        if let Err(error) = show(server) {
            eprintln!("{error:#}");
            failures += 1;
        }
    }
    if failures > 0 {
        bail!(
            "\nCouldn't show {failures} of {} servers. If you no longer use one, remove its line from {}.",
            servers.len(),
            known_servers::FILE
        );
    }
    Ok(())
}

fn show(server: &Server) -> Result<()> {
    let answer = Remote::new(server).read(STATUS, &[])?;
    if answer.is_empty() {
        return Err(not_set_up(server));
    }
    print!("{server}  {}", Report::read(&answer)?);
    Ok(())
}

#[derive(Deserialize)]
struct Answer {
    system: String,
    processor: Processor,
    memory: Amount,
    disk: Amount,
    images: Bytes,
    build_cache: Bytes,
    proxy: String,
    live: HashSet<String>,
    #[serde(default)]
    usage: HashMap<String, Usage>,
    containers: Vec<Container>,
    #[serde(default)]
    volumes: Vec<Volume>,
    #[serde(default)]
    backups: Vec<Backups>,
}

#[derive(Deserialize)]
struct Processor {
    percent: f64,
    cores: f64,
}

#[derive(Deserialize)]
struct Amount {
    used: Bytes,
    total: Bytes,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(try_from = "String")]
struct Bytes(f64);

#[derive(Deserialize)]
struct Usage {
    processor: f64,
    memory: Bytes,
}

#[derive(Deserialize)]
struct Container {
    name: String,
    status: String,
    app: Option<Name>,
    domain: Option<Host>,
    data: Option<Data>,
}

#[derive(Deserialize)]
struct Data {
    id: DatabaseId,
    series: String,
}

#[derive(Deserialize)]
struct Volume {
    app: Name,
    data: Data,
    size: Bytes,
    is_used: bool,
}

#[derive(Deserialize)]
struct Backups {
    app: Name,
    last: Option<Moment>,
    #[serde(default)]
    is_failing: bool,
}

struct Report {
    server: String,
    groups: BTreeMap<Owner, Group>,
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum Owner {
    App(Name),
    Goshen,
    Someone,
}

#[derive(Default)]
struct Group {
    domain: Option<Host>,
    parts: BTreeMap<Part, Resources>,
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum Part {
    Web { release: String },
    Worker { name: String, release: String },
    Data(String),
    Backups,
    Container(String),
}

#[derive(Default)]
struct Resources {
    usage: Option<Usage>,
    data: Option<Bytes>,
    status: String,
}

impl Report {
    fn read(answer: &str) -> Result<Self> {
        let mut answer: Answer = toml::from_str(answer)
            .map_err(|error| anyhow!("The server's answer is unexpected: {}", error.message()))?;
        let mut report = Self {
            server: answer.to_string(),
            groups: BTreeMap::new(),
        };
        for container in answer.containers {
            let usage = answer.usage.remove(&container.name).map(|usage| Usage {
                processor: usage.processor / answer.processor.cores,
                ..usage
            });
            let (owner, part, note) = container.place(&answer.live, &answer.proxy)?;
            let group = report.groups.entry(owner).or_default();
            group.domain = container.domain.or(group.domain.take());
            let resources = group.parts.entry(part).or_default();
            resources.usage = usage;
            resources.status = container.status + note;
        }
        for Volume {
            app,
            data,
            size,
            is_used,
        } in answer.volumes
        {
            let resources = report.part(app, data.part());
            resources.data = Some(size);
            if !is_used {
                "Not in use".clone_into(&mut resources.status);
            }
        }
        for Backups {
            app,
            last,
            is_failing,
        } in answer.backups
        {
            let last = last.map_or("No copy yet".to_owned(), |last| format!("Last copy {last}"));
            let note = if is_failing { ", last try failed" } else { "" };
            report.part(app, Part::Backups).status = last + note;
        }
        Ok(report)
    }

    fn part(&mut self, app: Name, part: Part) -> &mut Resources {
        let group = self.groups.entry(Owner::App(app)).or_default();
        group.parts.entry(part).or_default()
    }
}

impl Container {
    fn place(
        &self,
        live: &HashSet<String>,
        running_proxy: &str,
    ) -> Result<(Owner, Part, &'static str)> {
        let name = &self.name;
        Ok(match (&self.app, &self.data) {
            (Some(app), Some(data)) => (Owner::App(app.clone()), data.part(), ""),
            (Some(app), None) => {
                let (release, part) = released(name, app)?;
                let note = if live.contains(release) {
                    ""
                } else {
                    ", not live"
                };
                (Owner::App(app.clone()), part, note)
            }
            (None, _) if name == "goshen-proxy" => {
                let is_behind = proxy::is_behind(running_proxy);
                let note = if is_behind {
                    ", goshen deploy will update it"
                } else {
                    ""
                };
                (Owner::Goshen, Part::Container("proxy".to_owned()), note)
            }
            (None, _) => (Owner::Someone, Part::Container(name.clone()), ""),
        })
    }
}

fn released<'a>(container: &'a str, app: &Name) -> Result<(&'a str, Part)> {
    const TIME_LENGTH: usize = 14;
    let length = format!("goshen-{app}-").len() + TIME_LENGTH;
    let (release, worker) = container
        .split_at_checked(length)
        .with_context(|| format!("The server has an unknown container, {container}"))?;
    let owned = release.to_owned();
    let part = match worker.strip_prefix('-') {
        Some(name) => Part::Worker {
            name: name.to_owned(),
            release: owned,
        },
        None => Part::Web { release: owned },
    };
    Ok((release, part))
}

impl Data {
    fn part(&self) -> Part {
        Part::Data(self.id.title(&self.series))
    }
}

impl TryFrom<String> for Bytes {
    type Error = String;

    fn try_from(text: String) -> std::result::Result<Self, String> {
        bytes(&text)
            .map(Self)
            .ok_or_else(|| format!("\"{text}\" isn't a size"))
    }
}

fn bytes(text: &str) -> Option<f64> {
    let (amount, unit) = text.split_at(text.find(char::is_alphabetic)?);
    let scale: f64 = if unit.contains('i') { 1024.0 } else { 1000.0 };
    let power = ["B", "K", "M", "G", "T"]
        .into_iter()
        .zip(0..)
        .find_map(|(prefix, power)| unit.to_uppercase().starts_with(prefix).then_some(power))?;
    Some(amount.parse::<f64>().ok()? * scale.powi(power))
}

impl fmt::Display for Bytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut amount = self.0;
        let mut unit = "B";
        for larger in ["kB", "MB", "GB", "TB"] {
            if amount < 999.5 {
                break;
            }
            amount /= 1000.0;
            unit = larger;
        }
        let decimals = usize::from(unit != "B" && amount < 9.95);
        write!(formatter, "{amount:.decimals$} {unit}")
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} of {}", self.used, self.total)
    }
}

impl fmt::Display for Owner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::App(name) => name.fmt(formatter),
            Self::Goshen => formatter.write_str("Goshen"),
            Self::Someone => formatter.write_str("Not from Goshen"),
        }
    }
}

impl Part {
    fn title(&self) -> &str {
        match self {
            Self::Web { .. } => "web",
            Self::Backups => "backups",
            Self::Worker { name, .. } | Self::Data(name) | Self::Container(name) => name,
        }
    }
}

impl fmt::Display for Answer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Processor { percent, cores } = self.processor;
        let plural = if cores == 1.0 { "" } else { "s" };
        writeln!(formatter, "{}\n", self.system)?;
        writeln!(formatter, "  CPU     {percent}% of {cores} core{plural}")?;
        writeln!(formatter, "  Memory  {}", self.memory)?;
        writeln!(
            formatter,
            "  Disk    {}, with {} of images and {} of build cache",
            self.disk, self.images, self.build_cache
        )
    }
}

impl fmt::Display for Report {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(formatter, "{}", self.server)?;
        let width = self
            .groups
            .values()
            .flat_map(|group| group.parts.keys())
            .map(|part| part.title().len())
            .max()
            .unwrap_or_default();
        writeln!(
            formatter,
            "    {:width$}  {:>6}  {:>7}  {:>7}",
            "", "CPU", "MEMORY", "DATA"
        )?;
        for (owner, group) in &self.groups {
            match &group.domain {
                Some(domain) => writeln!(formatter, "  {owner}  {domain}")?,
                None => writeln!(formatter, "  {owner}")?,
            }
            for (part, resources) in &group.parts {
                let usage = resources.usage.as_ref();
                let line = format!(
                    "    {:width$}  {:>6}  {:>7}  {:>7}  {}",
                    part.title(),
                    shown(usage.map(|usage| format!("{:.1}%", usage.processor))),
                    shown(usage.map(|usage| usage.memory)),
                    shown(resources.data),
                    resources.status
                );
                writeln!(formatter, "{}", line.trim_end())?;
            }
        }
        Ok(())
    }
}

fn shown(value: Option<impl fmt::Display>) -> String {
    value.map_or_else(String::new, |value| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = r#"
proxy = "caddy:2.0.0-alpine"
processor = { percent = 4, cores = 2 }
system = "Ubuntu 24.04.5 LTS"
memory = { used = "2000000000B", total = "4000000000B" }
disk = { used = "18000000000B", total = "75000000000B" }
images = "3.214GB"
build_cache = "0B"
live = ["goshen-shop-20260102030405", ]
"#;

    #[test]
    fn a_report_says_what_everything_on_the_server_uses() {
        let answer = SERVER.to_owned()
            + r#"
usage."goshen-shop-20260102030405" = { processor = 3.00, memory = "100MiB" }
usage."goshen-shop-postgres" = { processor = 1.00, memory = "1.5GiB" }
containers = [
  { name = "goshen-shop-20260102030405", app = "shop", domain = "myapp.com", status = "Up 3 days" },
  { name = "goshen-shop-20260102030405-emails", app = "shop", domain = "myapp.com", status = "Restarting (1) 2 seconds ago" },
  { name = "goshen-shop-20260102030400", app = "shop", domain = "myapp.com", status = "Exited (0) 1 second ago" },
  { name = "goshen-shop-postgres", app = "shop", data = { id = "postgres", series = "19" }, status = "Up 5 days" },
  { name = "goshen-proxy", status = "Up 9 days" },
  { name = "registry", status = "Up 9 days" },
]
volumes = [
  { app = "shop", data = { id = "postgres", series = "19" }, size = "1.25GB", is_used = true },
  { app = "shop", data = { id = "storage", series = "1" }, size = "40MB", is_used = true },
  { app = "blog", data = { id = "redis.cache", series = "8" }, size = "512B", is_used = false },
]
backups = [
  { app = "blog", is_failing = true },
  { app = "shop", last = "2026-01-31T03-15-09Z" },
]
"#;
        let report = Report::read(&answer).unwrap().to_string();
        let expected = "\
Ubuntu 24.04.5 LTS

  CPU     4% of 2 cores
  Memory  2.0 GB of 4.0 GB
  Disk    18 GB of 75 GB, with 3.2 GB of images and 0 B of build cache

                      CPU   MEMORY     DATA
  blog
    redis.cache 8                     512 B  Not in use
    backups                                  No copy yet, last try failed
  shop  myapp.com
    web                                      Exited (0) 1 second ago, not live
    web              1.5%   105 MB           Up 3 days
    emails                                   Restarting (1) 2 seconds ago
    Postgres 19      0.5%   1.6 GB   1.2 GB  Up 5 days
    storage                           40 MB
    backups                                  Last copy 2026-01-31 at 03:15 UTC
  Goshen
    proxy                                    Up 9 days, goshen deploy will update it
  Not from Goshen
    registry                                 Up 9 days
";
        assert_eq!(report, expected);
    }

    #[test]
    fn an_app_already_at_an_ip_address_is_still_shown() {
        let answer = SERVER.to_owned()
            + r#"containers = [{ name = "goshen-shop-20260102030405", app = "shop", domain = "203.0.113.10", status = "Up" }]"#;
        let report = Report::read(&answer).unwrap().to_string();
        assert!(report.contains("shop  203.0.113.10"), "{report}");
    }

    #[test]
    fn sizes_from_docker_read_the_same_in_either_kind_of_unit() {
        for (text, shown) in [
            ("0B", "0 B"),
            ("999.9kB", "1.0 MB"),
            ("9.96MB", "10 MB"),
            ("1KiB", "1.0 kB"),
            ("7.816GiB", "8.4 GB"),
        ] {
            assert_eq!(Bytes::try_from(text.to_owned()).unwrap().to_string(), shown);
        }
        assert!(Bytes::try_from("N/A".to_owned()).is_err());
    }
}
