use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use tar::{Builder, Header};

use crate::backup;
use crate::config::{Config, Image};
use crate::env_file;

pub const SECRETS: &str = ".env.production";

enum Content {
    Files {
        context: PathBuf,
        dockerfile: PathBuf,
        files: Vec<PathBuf>,
    },
    Image(Image),
    Nothing,
}

pub struct Source {
    content: Content,
    variables: Option<Vec<(String, String)>>,
}

impl Source {
    pub fn read(folder: &Path, config: &Config) -> Result<Self> {
        let (context, app) = split_at_context(folder, config.context())?;
        let files = files_git_would_commit(&context)?;
        check_secrets(files.as_deref(), &app)?;
        let content = match config.web.as_ref().and_then(|web| web.image.clone()) {
            Some(image) => Content::Image(image),
            None if config.runs_an_image() => {
                files_to_build(context, app.join("Dockerfile"), files)?
            }
            None => Content::Nothing,
        };
        Ok(Self {
            content,
            variables: read_variables(folder)?,
        })
    }

    pub fn dockerfile(&self) -> Result<&str> {
        match &self.content {
            Content::Files { dockerfile, .. } => dockerfile
                .to_str()
                .context("The path to the Dockerfile has characters Goshen can't send"),
            Content::Image(_) => Ok("Dockerfile"),
            Content::Nothing => Ok(""),
        }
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
        match &self.content {
            Content::Files { context, files, .. } => {
                for file in files {
                    archive
                        .append_path_with_name(context.join(file), Path::new("source").join(file))
                        .with_context(|| format!("Can't send {}", file.display()))?;
                }
            }
            Content::Image(image) => {
                append_text(
                    &mut archive,
                    "source/Dockerfile",
                    &format!("FROM {image}\n"),
                )?;
            }
            Content::Nothing => {}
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

pub fn check_secrets_are_ignored(folder: &Path) -> Result<()> {
    check_secrets(files_git_would_commit(folder)?.as_deref(), Path::new(""))
}

fn check_secrets(files: Option<&[PathBuf]>, app: &Path) -> Result<()> {
    for secrets in [SECRETS, backup::SECRETS] {
        if files.is_some_and(|files| files.contains(&app.join(secrets))) {
            bail!(
                "Git doesn't ignore {secrets}, so its secrets could be committed. Add it to .gitignore first."
            );
        }
    }
    Ok(())
}

fn files_to_build(
    context: PathBuf,
    dockerfile: PathBuf,
    files: Option<Vec<PathBuf>>,
) -> Result<Content> {
    let Some(files) = files else {
        bail!(
            "This folder isn't in a Git repository. Goshen sends the files Git knows about, so run git init first."
        );
    };
    if !files.contains(&dockerfile) {
        bail!(
            "There's no Dockerfile here. Goshen needs one to build the app, or an image under [web] to run instead."
        );
    }
    Ok(Content::Files {
        context,
        dockerfile,
        files,
    })
}

pub fn split_at_context(folder: &Path, context: Option<&Path>) -> Result<(PathBuf, PathBuf)> {
    let Some(context) = context else {
        return Ok((folder.to_owned(), PathBuf::new()));
    };
    let folder = folder.canonicalize()?;
    let context = folder.join(context).canonicalize().with_context(|| {
        format!(
            "There's no folder at {}, web.context's path",
            context.display()
        )
    })?;
    let Ok(app) = folder.strip_prefix(&context) else {
        bail!("web.context has to be a folder this one is inside, such as \"../..\".");
    };
    let app = app.to_owned();
    Ok((context, app))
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

fn files_git_would_commit(folder: &Path) -> Result<Option<Vec<PathBuf>>> {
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
        return Ok(None);
    }
    let files = listing
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(OsStr::from_bytes(path)))
        .filter(|path| folder.join(path).symlink_metadata().is_ok())
        .collect();
    Ok(Some(files))
}
