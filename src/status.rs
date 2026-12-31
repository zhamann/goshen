use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;

use crate::backup::Moment;
use crate::config::{Config, Host, Name, Server};
use crate::database::DatabaseId;
use crate::known_servers;
use crate::proxy;
use crate::remote::Remote;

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
    let Some(report) = Report::read(&answer)? else {
        bail!("{server} isn't set up yet. Run goshen init first.");
    };
    print!("{server}  {report}");
    Ok(())
}

#[derive(Default)]
struct Report {
    system: String,
    processor: Processor,
    memory: Usage,
    disk: Usage,
    images: Bytes,
    build_cache: Bytes,
    groups: BTreeMap<Owner, Group>,
}

#[derive(Default)]
struct Processor {
    percent: f64,
    cores: f64,
}

#[derive(Default)]
struct Usage {
    used: Bytes,
    total: Bytes,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Bytes(f64);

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
    processor: Option<f64>,
    memory: Option<Bytes>,
    data: Option<Bytes>,
    status: String,
}

impl Report {
    fn read(answer: &str) -> Result<Option<Self>> {
        let rows: Vec<(&str, Vec<&str>)> = answer
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key, value.split('\t').collect()))
            .collect();
        let mut report = Self::default();
        let mut live = HashSet::new();
        let mut running = HashMap::new();
        let mut is_proxy_behind = false;
        for (key, values) in &rows {
            match (*key, &values[..]) {
                ("system", [system]) => (*system).clone_into(&mut report.system),
                ("processor", [percent, cores]) => {
                    report.processor = Processor {
                        percent: number(percent)?,
                        cores: number(cores)?,
                    };
                }
                ("memory", [used, total]) => report.memory = Usage::read(used, total)?,
                ("disk", [used, total]) => report.disk = Usage::read(used, total)?,
                ("docker", ["Images", size]) => report.images = Bytes::read(size)?,
                ("docker", ["Build Cache", size]) => report.build_cache = Bytes::read(size)?,
                ("proxy", [image]) => is_proxy_behind = proxy::is_behind(image),
                ("live", [release]) => {
                    live.insert(*release);
                }
                ("usage", [_, "--", _]) => {}
                ("usage", [container, processor, memory]) => {
                    let (used, _) = memory.split_once(" / ").context("Unexpected memory use")?;
                    let processor = number(processor.trim_end_matches('%'))?;
                    running.insert(*container, (processor, Bytes::read(used)?));
                }
                _ => {}
            }
        }

        for (key, values) in &rows {
            match (*key, &values[..]) {
                ("container", [container, app, role, engine, series, domain, state]) => {
                    let usage = running.get(container);
                    let mut status = (*state).to_owned();
                    let (owner, part) = match (*app, *role) {
                        ("", _) if *container == "goshen-proxy" => {
                            if is_proxy_behind {
                                status += ", goshen deploy will update it";
                            }
                            (Owner::Goshen, Part::Container("proxy".to_owned()))
                        }
                        ("", _) => (Owner::Someone, Part::Container((*container).to_owned())),
                        (_, "database") => {
                            let title = database(engine)?.title(series);
                            (Owner::app(app)?, Part::Data(title))
                        }
                        _ => {
                            let (release, part) = released(container, app)?;
                            if !live.contains(release) {
                                status += ", not live";
                            }
                            (Owner::app(app)?, part)
                        }
                    };
                    let group = report.groups.entry(owner).or_default();
                    if !domain.is_empty() {
                        group.domain = Some(checked(domain)?);
                    }
                    let resources = group.parts.entry(part).or_default();
                    resources.processor =
                        usage.map(|(processor, _)| processor / report.processor.cores);
                    resources.memory = usage.map(|(_, memory)| *memory);
                    resources.status = status;
                }
                ("volume", [app, engine, series, size, containers]) if !app.is_empty() => {
                    let part = Part::Data(database(engine)?.title(series));
                    let group = report.groups.entry(Owner::app(app)?).or_default();
                    let resources = group.parts.entry(part).or_default();
                    resources.data = Some(Bytes::read(size)?);
                    if *containers == "0" {
                        "Not in use".clone_into(&mut resources.status);
                    }
                }
                ("backup", [app, last, result]) => {
                    let mut status = if last.is_empty() {
                        "No copy yet".to_owned()
                    } else {
                        format!("Last copy {}", checked::<Moment>(last)?)
                    };
                    if *result == "failed" {
                        status += ", last try failed";
                    }
                    let group = report.groups.entry(Owner::app(app)?).or_default();
                    group.parts.entry(Part::Backups).or_default().status = status;
                }
                _ => {}
            }
        }
        let is_set_up = report.groups.contains_key(&Owner::Goshen);
        Ok(is_set_up.then_some(report))
    }
}

fn released<'a>(container: &'a str, app: &str) -> Result<(&'a str, Part)> {
    const TIME_LENGTH: usize = 14;
    let unexpected = || format!("The server has an unknown container, {container}");
    let release_length = "goshen-".len() + app.len() + "-".len() + TIME_LENGTH;
    let (release, worker) = container
        .split_at_checked(release_length)
        .with_context(unexpected)?;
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

fn checked<T: std::str::FromStr<Err = String>>(text: &str) -> Result<T> {
    text.parse().map_err(|problem: String| anyhow!(problem))
}

fn number(text: &str) -> Result<f64> {
    text.parse()
        .with_context(|| format!("The server sent \"{text}\" where a number belongs"))
}

impl Owner {
    fn app(name: &str) -> Result<Self> {
        Ok(Self::App(checked(name)?))
    }
}

impl Usage {
    fn read(used: &str, total: &str) -> Result<Self> {
        Ok(Self {
            used: Bytes(number(used)?),
            total: Bytes(number(total)?),
        })
    }
}

impl Bytes {
    fn read(text: &str) -> Result<Self> {
        let unit_start = text
            .find(|character: char| character.is_ascii_alphabetic())
            .unwrap_or(text.len());
        let (amount, unit) = text.split_at(unit_start);
        let size = match unit {
            "B" => 1.0,
            "kB" => 1e3,
            "MB" => 1e6,
            "GB" => 1e9,
            "TB" => 1e12,
            "KiB" => 1024.0,
            "MiB" => 1024.0 * 1024.0,
            "GiB" => 1024.0 * 1024.0 * 1024.0,
            "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
            _ => bail!("The server sent \"{text}\" where a size belongs"),
        };
        Ok(Self(number(amount)? * size))
    }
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

impl fmt::Display for Usage {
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

impl fmt::Display for Report {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Processor { percent, cores } = self.processor;
        let plural = if cores == 1.0 { "" } else { "s" };
        writeln!(formatter, "{}\n", self.system)?;
        writeln!(formatter, "  CPU     {percent}% of {cores} core{plural}")?;
        writeln!(formatter, "  Memory  {}", self.memory)?;
        writeln!(
            formatter,
            "  Disk    {}, with {} of images and {} of build cache\n",
            self.disk, self.images, self.build_cache
        )?;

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
                let line = format!(
                    "    {:width$}  {:>6}  {:>7}  {:>7}  {}",
                    part.title(),
                    shown(resources.processor.map(|percent| format!("{percent:.1}%"))),
                    shown(resources.memory),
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

fn database(name: &str) -> Result<DatabaseId> {
    DatabaseId::from_key(name)
        .with_context(|| format!("The server has an unknown database, {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_what_everything_on_the_server_uses() {
        let answer = "\
usage=goshen-shop-20260102030405\t3.00%\t100MiB / 3.8GiB
usage=goshen-shop-postgres\t1.00%\t1.5GiB / 3.8GiB
usage=goshen-shop-20260102030405-emails\t--\t-- / --
processor=4\t2
system=Ubuntu 24.04.5 LTS
memory=2000000000\t4000000000
disk=18000000000\t75000000000
container=goshen-shop-20260102030405\tshop\tweb\t\t\tmyapp.com\tUp 3 days
container=goshen-shop-20260102030405-emails\tshop\tworker\t\t\tmyapp.com\tRestarting (1) 2 seconds ago
container=goshen-shop-20260102030400\tshop\tweb\t\t\tmyapp.com\tExited (0) 1 second ago
container=goshen-shop-postgres\tshop\tdatabase\tpostgres\t19\t\tUp 5 days
container=goshen-proxy\t\t\t\t\t\tUp 9 days
container=registry\t\t\t\t\t\tUp 9 days
live=goshen-shop-20260102030405
proxy=caddy:2.0.0-alpine
docker=Images\t3.214GB
docker=Containers\t4.096kB
docker=Build Cache\t0B
volume=\t\t\t12kB\t1
volume=shop\tpostgres\t19\t1.25GB\t1
volume=shop\tstorage\t1\t40MB\t2
volume=blog\tredis.cache\t8\t512B\t0
backup=blog\t\tfailed
backup=shop\t2026-01-31T03-15-09Z\tinactive
";
        let report = Report::read(answer).unwrap().unwrap().to_string();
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
        let answer = "\
container=goshen-shop-20260102030405\tshop\tweb\t\t\t203.0.113.10\tUp 3 days
container=goshen-proxy\t\t\t\t\t\tUp 9 days
";
        let report = Report::read(answer).unwrap().unwrap().to_string();
        assert!(report.contains("shop  203.0.113.10"), "{report}");
    }

    #[test]
    fn a_server_without_the_proxy_is_not_set_up() {
        for answer in ["", "container=registry\t\t\t\t\t\tUp 9 days\n"] {
            assert!(Report::read(answer).unwrap().is_none(), "{answer}");
        }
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
            assert_eq!(Bytes::read(text).unwrap().to_string(), shown);
        }
        assert!(Bytes::read("N/A").is_err());
    }
}
