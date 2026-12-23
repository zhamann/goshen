use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use tar::{Builder, Header};

use crate::env_file;

pub const SECRETS: &str = ".env.production";

pub struct Source {
    folder: PathBuf,
    files: Vec<PathBuf>,
    variables: Option<Vec<(String, String)>>,
}

impl Source {
    pub fn read(folder: &Path) -> Result<Self> {
        let files = files_git_would_commit(folder)?;
        if files.iter().any(|file| file == Path::new(SECRETS)) {
            bail!(
                "Git doesn't ignore {SECRETS}, so its secrets could be committed. Add it to .gitignore first."
            );
        }
        if !files.iter().any(|file| file == Path::new("Dockerfile")) {
            bail!("There's no Dockerfile here. Goshen needs one to build the app.");
        }
        Ok(Self {
            folder: folder.to_owned(),
            files,
            variables: read_variables(folder)?,
        })
    }

    pub fn has_variables(&self) -> bool {
        self.variables.is_some()
    }

    pub fn defines(&self, key: &str) -> bool {
        self.variables
            .iter()
            .flatten()
            .any(|(defined, _)| defined == key)
    }

    pub fn send(&self, output: impl Write) -> Result<()> {
        let mut archive = Builder::new(output);
        archive.follow_symlinks(false);
        archive.mode(tar::HeaderMode::Deterministic);
        for file in &self.files {
            archive
                .append_path_with_name(self.folder.join(file), Path::new("source").join(file))
                .with_context(|| format!("Can't send {}", file.display()))?;
        }
        if let Some(variables) = &self.variables {
            let text: String = variables
                .iter()
                .map(|(key, value)| format!("{key}={value}\0"))
                .collect();
            append_text(&mut archive, "variables", &text)?;
        }
        append_text(&mut archive, "complete", "")?;
        archive.into_inner()?.flush()?;
        Ok(())
    }
}

fn append_text(archive: &mut Builder<impl Write>, name: &str, text: &str) -> Result<()> {
    let mut header = Header::new_gnu();
    header.set_size(text.len() as u64);
    header.set_mode(0o600);
    archive.append_data(&mut header, name, text.as_bytes())?;
    Ok(())
}

fn read_variables(folder: &Path) -> Result<Option<Vec<(String, String)>>> {
    match fs::read_to_string(folder.join(SECRETS)) {
        Ok(text) => env_file::parse(&text)
            .map(Some)
            .with_context(|| format!("{SECRETS} has a mistake")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context(format!("Can't read {SECRETS}")),
    }
}

fn files_git_would_commit(folder: &Path) -> Result<Vec<PathBuf>> {
    let listing = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--deduplicate",
        ])
        .current_dir(folder)
        .output()
        .context("Can't run git")?;
    if !listing.status.success() {
        bail!(
            "This folder isn't in a Git repository. Goshen sends the files Git knows about, so run git init first."
        );
    }
    let files = listing
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(OsStr::from_bytes(path)))
        .filter(|path| folder.join(path).symlink_metadata().is_ok())
        .collect();
    Ok(files)
}
