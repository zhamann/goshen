use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, ToSocketAddrs};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::{Name, Server};
use crate::process::{feed, read};
use crate::server::{INSPECT, State};

const AS_ROOT: &str = r#"if [ "$(id -u)" = 0 ]; then exec "$@"; else exec sudo -n "$@"; fi"#;

#[derive(Clone, Deserialize, Serialize)]
pub struct Address {
    pub user: String,
    pub host: String,
    pub port: String,
}

pub struct Remote {
    destination: String,
}

impl Remote {
    pub fn new(server: &Server) -> Self {
        Self {
            destination: server.ssh_destination(),
        }
    }

    pub fn inspect(&self, app: &Name) -> Result<State> {
        State::read(&self.read(INSPECT, &[app.as_str()])?)
    }

    pub fn read(&self, script: &str, arguments: &[&str]) -> Result<String> {
        read(self.ssh(script, arguments).stderr(Stdio::inherit())).with_context(|| {
            format!(
                "Can't reach {} over SSH as root. Check the server's address, and that ssh {} works.",
                self.destination, self.destination
            )
        })
    }

    pub fn run(&self, script: &str, arguments: &[&str], input: &str, failure: &str) -> Result<()> {
        feed(
            &mut self.ssh(script, arguments),
            |ssh| Ok(ssh.write_all(input.as_bytes())?),
            failure,
        )
    }

    pub fn show(&self, script: &str, arguments: &[&str]) -> Result<()> {
        let mut child = self
            .ssh(script, arguments)
            .stdin(Stdio::piped())
            .spawn()
            .context("Can't run ssh")?;
        let open_until_done = child.stdin.take();
        let status = child.wait()?;
        drop(open_until_done);
        match status.code() {
            Some(0) => Ok(()),
            Some(255) => bail!(
                "Can't reach {} over SSH. Check the server's address, and that ssh {} works.",
                self.destination,
                self.destination
            ),
            _ => bail!("The app's output couldn't be shown."),
        }
    }

    pub fn address(&self) -> Result<Address> {
        let mut settings = self.ssh_settings()?;
        if settings.contains_key("proxyjump") || settings.contains_key("proxycommand") {
            bail!(
                "Your SSH config reaches {} through another machine, which GitHub can't do.",
                self.destination
            );
        }
        let mut setting = |name| {
            settings
                .remove(name)
                .with_context(|| format!("ssh didn't say which {name} it uses"))
        };
        Ok(Address {
            user: setting("user")?,
            host: setting("hostname")?,
            port: setting("port")?,
        })
    }

    pub fn host_and_port(&self) -> Result<[String; 2]> {
        let mut settings = self.ssh_settings()?;
        let place = [settings.remove("hostname"), settings.remove("port")];
        let [Some(host), Some(port)] = place else {
            bail!("ssh didn't say where {} is", self.destination);
        };
        Ok([host, port])
    }

    fn ssh_settings(&self) -> Result<HashMap<String, String>> {
        let output = Command::new("ssh")
            .args(["-G", "--", &self.destination])
            .output()
            .context("Can't run ssh")?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter(|(_, value)| *value != "none")
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect())
    }

    pub fn ssh(&self, script: &str, arguments: &[&str]) -> Command {
        let words = [
            "sh", "-c", AS_ROOT, "goshen", "bash", "-c", script, "goshen",
        ];
        let command: Vec<String> = words
            .iter()
            .chain(arguments)
            .map(|word| format!("'{}'", word.replace('\'', r"'\''")))
            .collect();
        let mut ssh = Command::new("ssh");
        ssh.args(["-o", "ConnectTimeout=15", "--", &self.destination])
            .arg(command.join(" "));
        ssh
    }
}

pub fn addresses_of(host: &str) -> Vec<IpAddr> {
    (host, 443).to_socket_addrs().map_or(Vec::new(), |found| {
        found.map(|address| address.ip()).collect()
    })
}
