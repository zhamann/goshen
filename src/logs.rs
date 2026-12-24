use std::path::Path;

use anyhow::Result;
use clap::Args;

use crate::config::{Config, Part};
use crate::remote::Remote;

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
}

pub fn run(folder: &Path, options: &Options) -> Result<()> {
    let config = Config::read(folder)?;
    let part = options.part.as_ref().map(Part::as_str).unwrap_or_default();
    let follow = if options.follow { "follow" } else { "" };
    Remote::new(&config.server).show(LOGS, &[config.name.as_str(), part, follow])
}
