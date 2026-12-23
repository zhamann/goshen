use std::io::Write;
use std::net::{IpAddr, ToSocketAddrs};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::config::Server;

const AS_ROOT: &str = r#"if [ "$(id -u)" = 0 ]; then exec "$@"; else exec sudo -n "$@"; fi"#;

pub struct Remote {
    destination: String,
}

impl Remote {
    pub fn new(server: &Server) -> Self {
        Self {
            destination: server.ssh_destination(),
        }
    }

    pub fn read(&self, script: &str, arguments: &[&str]) -> Result<String> {
        let output = self
            .ssh(script, arguments)
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()
            .context("Can't run ssh")?;
        if !output.status.success() {
            bail!(
                "Can't reach {} over SSH as root. Check the server address in goshen.toml, and that ssh {} works.",
                self.destination,
                self.destination
            );
        }
        String::from_utf8(output.stdout).context("The server's answer isn't text")
    }

    pub fn run(&self, script: &str) -> Result<()> {
        let status = self
            .ssh(script, &[])
            .stdin(Stdio::null())
            .status()
            .context("Can't run ssh")?;
        if !status.success() {
            bail!("The server wasn't set up. Fix the problem above and run goshen init again.");
        }
        Ok(())
    }

    pub fn send(
        &self,
        script: &str,
        arguments: &[&str],
        write: impl FnOnce(&mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        let mut child = self
            .ssh(script, arguments)
            .stdin(Stdio::piped())
            .spawn()
            .context("Can't run ssh")?;
        let mut input = child.stdin.take().context("Can't write to ssh")?;
        let written = write(&mut input);
        drop(input);
        let status = child.wait()?;
        if !status.success() {
            if let Err(error) = written {
                eprintln!("{error:#}");
            }
            bail!("The deploy didn't go through.");
        }
        written
    }

    pub fn addresses(&self) -> Vec<IpAddr> {
        let Ok(settings) = Command::new("ssh")
            .args(["-G", "--", &self.destination])
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&settings.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("hostname "))
            .map_or(Vec::new(), addresses_of)
    }

    fn ssh(&self, script: &str, arguments: &[&str]) -> Command {
        let words = [
            "sh", "-c", AS_ROOT, "goshen", "bash", "-c", script, "goshen",
        ];
        let command: Vec<String> = words
            .iter()
            .chain(arguments)
            .map(|word| shell_quoted(word))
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

fn shell_quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}
