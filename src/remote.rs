use std::io::Write;
use std::net::{IpAddr, ToSocketAddrs};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::{Name, Server};
use crate::deploy::RELEASE;
use crate::deploy_key::{self, DeployKey, OpenKey};
use crate::server::INSPECT;

const AS_ROOT: &str = r#"if [ "$(id -u)" = 0 ]; then exec "$@"; else exec sudo -n "$@"; fi"#;

#[derive(Clone, Deserialize, Serialize)]
pub struct Address {
    pub user: String,
    pub host: String,
    pub port: String,
}

pub struct Remote {
    destination: String,
    key: Option<OpenKey>,
}

impl Remote {
    pub fn new(server: &Server) -> Self {
        Self {
            destination: server.ssh_destination(),
            key: None,
        }
    }

    pub fn with_key(key: &DeployKey) -> Result<Self> {
        Ok(Self {
            destination: key.address().host.clone(),
            key: Some(key.open()?),
        })
    }

    pub fn uses_deploy_key(&self) -> bool {
        self.key.is_some()
    }

    pub fn inspect(&self, app: &Name) -> Result<String> {
        match &self.key {
            None => self.read(INSPECT, &[app.as_str()]),
            Some(key) => answer(key.ssh("inspect", &[])).with_context(|| {
                format!(
                    "Can't deploy to {} with {}. Check that this machine can reach it over SSH. If it can, run goshen connect again.",
                    self.destination,
                    deploy_key::VARIABLE
                )
            }),
        }
    }

    pub fn read(&self, script: &str, arguments: &[&str]) -> Result<String> {
        answer(self.ssh(script, arguments)).with_context(|| {
            format!(
                "Can't reach {} over SSH as root. Check the server's address, and that ssh {} works.",
                self.destination, self.destination
            )
        })
    }

    pub fn run(&self, script: &str, arguments: &[&str], input: &str, failure: &str) -> Result<()> {
        let mut child = self
            .ssh(script, arguments)
            .stdin(Stdio::piped())
            .spawn()
            .context("Can't run ssh")?;
        let written = child
            .stdin
            .take()
            .context("Can't write to ssh")?
            .write_all(input.as_bytes());
        if !child.wait()?.success() || written.is_err() {
            bail!("{failure}");
        }
        Ok(())
    }

    pub fn run_through(
        &self,
        script: &str,
        [from, to]: [&[&str]; 2],
        mut filter: Command,
        failure: &str,
    ) -> Result<()> {
        let mut source = self
            .ssh(script, from)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .context("Can't run ssh")?;
        let sent = source.stdout.take().context("Can't read from ssh")?;
        let name = filter.get_program().to_string_lossy().into_owned();
        let mut filter = filter
            .stdin(sent)
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("Can't run {name}. Check that it's installed."))?;
        let filtered = filter
            .stdout
            .take()
            .with_context(|| format!("Can't read from {name}"))?;
        let done = self
            .ssh(script, to)
            .stdin(filtered)
            .status()
            .context("Can't run ssh")?;
        let was_filtered = filter.wait()?.success();
        let was_sent = source.wait()?.success();
        if !(done.success() && was_filtered && was_sent) {
            bail!("{failure}");
        }
        Ok(())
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

    pub fn release(
        &self,
        app: &Name,
        settings: &[&str],
        write: impl FnOnce(&mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        let mut ssh = match &self.key {
            None => self.ssh(RELEASE, &[&[app.as_str()], settings].concat()),
            Some(key) => key.ssh("release", settings),
        };
        let mut child = ssh.stdin(Stdio::piped()).spawn().context("Can't run ssh")?;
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

    pub fn address(&self) -> Result<Address> {
        let settings = self.ssh_settings()?;
        let setting = |name: &str| {
            settings
                .lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
                .filter(|value| *value != "none")
        };
        if setting("proxyjump").or(setting("proxycommand")).is_some() {
            bail!(
                "Your SSH config reaches {} through another machine, which GitHub can't do.",
                self.destination
            );
        }
        let required = |name| {
            setting(name)
                .map(str::to_owned)
                .with_context(|| format!("ssh didn't say which {name} it uses"))
        };
        Ok(Address {
            user: required("user")?,
            host: required("hostname")?,
            port: required("port")?,
        })
    }

    pub fn machine(&self) -> Result<String> {
        let settings = self.ssh_settings()?;
        let place: Vec<_> = settings
            .lines()
            .filter(|line| line.starts_with("hostname ") || line.starts_with("port "))
            .collect();
        if place.is_empty() {
            bail!("ssh didn't say where {} is", self.destination);
        }
        Ok(place.join(" "))
    }

    pub fn addresses(&self) -> Vec<IpAddr> {
        if self.uses_deploy_key() {
            return addresses_of(&self.destination);
        }
        self.ssh_settings()
            .unwrap_or_default()
            .lines()
            .find_map(|line| line.strip_prefix("hostname "))
            .map_or(Vec::new(), addresses_of)
    }

    fn ssh_settings(&self) -> Result<String> {
        let output = Command::new("ssh")
            .args(["-G", "--", &self.destination])
            .output()
            .context("Can't run ssh")?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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

fn answer(mut ssh: Command) -> Result<String> {
    let output = ssh
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .context("Can't run ssh")?;
    if !output.status.success() {
        bail!("ssh stopped with {}", output.status);
    }
    String::from_utf8(output.stdout).context("The server's answer isn't text")
}

pub fn addresses_of(host: &str) -> Vec<IpAddr> {
    (host, 443).to_socket_addrs().map_or(Vec::new(), |found| {
        found.map(|address| address.ip()).collect()
    })
}

fn shell_quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}
