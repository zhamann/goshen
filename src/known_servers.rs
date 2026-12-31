use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};

use crate::config::Server;
use crate::remote::Remote;

pub const FILE: &str = "~/.config/goshen/servers";

pub fn all() -> Result<Vec<Server>> {
    let servers = read()?;
    if servers.is_empty() {
        bail!(
            "Goshen hasn't used a server from this computer yet. Pass --server with its address, such as --server 203.0.113.10."
        );
    }
    Ok(servers)
}

pub fn remember(server: &Server) {
    if let Err(error) = add(server) {
        eprintln!("Goshen couldn't remember {server} in {FILE}: {error:#}");
    }
}

fn add(server: &Server) -> Result<()> {
    let known = read()?;
    if known.contains(server) {
        return Ok(());
    }
    let place = Remote::new(server).host_and_port()?;
    let mut lines = String::new();
    for other in known {
        if Remote::new(&other).host_and_port()? != place {
            lines += &format!("{other}\n");
        }
    }
    lines += &format!("{server}\n");
    let path = path()?;
    fs::create_dir_all(path.parent().context("The file has no folder")?)?;
    fs::write(path, lines)?;
    Ok(())
}

fn read() -> Result<Vec<Server>> {
    let text = match fs::read_to_string(path()?) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).context(format!("Can't read {FILE}")),
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            line.parse()
                .map_err(|problem: String| anyhow!("{FILE} has a mistake: {problem}"))
        })
        .collect()
}

fn path() -> Result<PathBuf> {
    let home = std::env::home_dir().context("This computer has no home folder set in HOME")?;
    Ok(home.join(".config/goshen/servers"))
}
