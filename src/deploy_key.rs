use std::fs;
use std::io::Write;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tempfile::{NamedTempFile, TempDir};

use crate::config::{Config, Name, Server};
use crate::remote::Address;

pub const VARIABLE: &str = "GOSHEN_DEPLOY_KEY";

const SEPARATOR: char = '\x1f';

#[derive(Deserialize, Serialize)]
pub struct DeployKey {
    app: Name,
    server: Server,
    address: Address,
    host_keys: Vec<String>,
    private_key: String,
}

impl DeployKey {
    pub fn new(config: &Config, address: Address, host_keys: &str, private_key: String) -> Self {
        Self {
            app: config.name.clone(),
            server: config.server.clone(),
            address,
            host_keys: host_keys.lines().map(str::to_owned).collect(),
            private_key,
        }
    }

    pub fn from_environment(config: &Config) -> Result<Option<Self>> {
        let Ok(text) = std::env::var(VARIABLE) else {
            return Ok(None);
        };
        if text.is_empty() {
            bail!("{VARIABLE} is empty. Run goshen connect github to set the repo's secret.");
        }
        let Ok(key) = toml::from_str::<Self>(&text) else {
            bail!("{VARIABLE} isn't a key Goshen made. Run goshen connect github to replace it.");
        };
        if key.app != config.name || key.server != config.server {
            bail!(
                "This key deploys {} to {}, but goshen.toml now says {} and {}. Run goshen connect github again.",
                key.app,
                key.server,
                config.name,
                config.server
            );
        }
        Ok(Some(key))
    }

    pub fn to_text(&self) -> Result<String> {
        toml::to_string(self).context("Can't write the deploy key")
    }

    pub fn address(&self) -> &Address {
        &self.address
    }

    pub fn open(&self) -> Result<OpenKey> {
        let known_hosts: String = self
            .host_keys
            .iter()
            .map(|key| format!("* {key}\n"))
            .collect();
        Ok(OpenKey {
            address: self.address.clone(),
            identity: private_file(&self.private_key)?,
            known_hosts: private_file(&known_hosts)?,
        })
    }
}

pub struct OpenKey {
    address: Address,
    identity: NamedTempFile,
    known_hosts: NamedTempFile,
}

impl OpenKey {
    pub fn ssh(&self, request: &str, arguments: &[&str]) -> Command {
        let mut words = String::new();
        for word in std::iter::once(&request).chain(arguments) {
            words.push_str(word);
            words.push(SEPARATOR);
        }
        let mut ssh = Command::new("ssh");
        ssh.args(["-F", "none", "-i"])
            .arg(self.identity.path())
            .arg("-o")
            .arg(format!(
                "UserKnownHostsFile=\"{}\"",
                self.known_hosts.path().display()
            ))
            .args([
                "-o",
                "GlobalKnownHostsFile=/dev/null",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "IdentityAgent=none",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=15",
                "-p",
                &self.address.port,
                "-l",
                &self.address.user,
                "--",
                &self.address.host,
            ])
            .arg(words);
        ssh
    }
}

fn private_file(text: &str) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new().context("Can't write a temporary file")?;
    file.write_all(text.as_bytes())?;
    Ok(file)
}

pub struct KeyPair {
    pub public: String,
    pub private: String,
}

impl KeyPair {
    pub fn generate() -> Result<Self> {
        let folder = TempDir::new().context("Can't make a temporary folder")?;
        let file = folder.path().join("key");
        let output = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
            .arg(&file)
            .output()
            .context("Can't run ssh-keygen")?;
        if !output.status.success() {
            bail!(
                "ssh-keygen couldn't make a key: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(Self {
            public: fs::read_to_string(file.with_extension("pub"))?
                .trim()
                .to_owned(),
            private: fs::read_to_string(file)?,
        })
    }
}
