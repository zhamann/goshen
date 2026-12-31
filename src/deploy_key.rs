use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tempfile::{NamedTempFile, TempDir};

use crate::config::{Config, Name, Server};
use crate::process::read;
use crate::remote::Address;
use crate::server::State;

pub const VARIABLE: &str = "GOSHEN_DEPLOY_KEY";

const SEPARATOR: &str = "\x1f";

#[derive(Deserialize, Serialize)]
pub struct DeployKey {
    pub app: Name,
    pub server: Server,
    pub address: Address,
    pub host_keys: Vec<String>,
    pub private_key: String,
}

impl DeployKey {
    pub fn from_environment(config: &Config) -> Result<Option<Self>> {
        let Ok(text) = std::env::var(VARIABLE) else {
            return Ok(None);
        };
        if text.is_empty() {
            bail!("{VARIABLE} is empty. Run goshen connect to set the repo's secret.");
        }
        let Ok(key) = toml::from_str::<Self>(&text) else {
            bail!("{VARIABLE} isn't a key Goshen made. Run goshen connect to replace it.");
        };
        if (&key.app, &key.server) != (&config.name, &config.server) {
            bail!(
                "This key deploys {} to {}, but goshen.toml now says {} and {}. Run goshen connect again.",
                key.app,
                key.server,
                config.name,
                config.server
            );
        }
        Ok(Some(key))
    }

    pub fn open(self) -> Result<OpenKey> {
        let known_hosts: Vec<_> = self
            .host_keys
            .iter()
            .map(|key| format!("* {key}\n"))
            .collect();
        Ok(OpenKey {
            identity: private_file(&self.private_key)?,
            known_hosts: private_file(&known_hosts.concat())?,
            address: self.address,
        })
    }
}

pub struct OpenKey {
    pub address: Address,
    identity: NamedTempFile,
    known_hosts: NamedTempFile,
}

impl OpenKey {
    pub fn inspect(&self) -> Result<State> {
        let report = read(self.ssh("inspect", &[]).stderr(Stdio::inherit())).with_context(|| {
            format!(
                "Can't deploy to {} with {VARIABLE}. Check that this machine can reach it over SSH. If it can, run goshen connect again.",
                self.address.host
            )
        })?;
        State::read(&report).context(
            "The scripts this key runs on the server are from another version of Goshen. Nothing was changed. Run goshen connect with this version to update them",
        )
    }

    pub fn ssh(&self, request: &str, arguments: &[&str]) -> Command {
        let words = [&[request], arguments, &[""]].concat();
        let known_hosts = self.known_hosts.path().display();
        let mut ssh = Command::new("ssh");
        ssh.args(["-F", "none", "-i"]).arg(self.identity.path());
        for option in [
            &format!("UserKnownHostsFile=\"{known_hosts}\""),
            "GlobalKnownHostsFile=/dev/null",
            "StrictHostKeyChecking=yes",
            "IdentitiesOnly=yes",
            "IdentityAgent=none",
            "BatchMode=yes",
            "ConnectTimeout=15",
        ] {
            ssh.args(["-o", option]);
        }
        let Address { user, host, port } = &self.address;
        ssh.args(["-p", port, "-l", user, "--", host])
            .arg(words.join(SEPARATOR));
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
        read(
            Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
                .arg(&file),
        )
        .context("ssh-keygen couldn't make a key")?;
        Ok(Self {
            public: fs::read_to_string(file.with_extension("pub"))?
                .trim()
                .to_owned(),
            private: fs::read_to_string(file)?,
        })
    }
}
