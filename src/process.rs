use std::process::{ChildStdin, Command, Stdio};

use anyhow::{Context, Result, bail};

pub fn read(command: &mut Command) -> Result<String> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .with_context(|| cannot_run(command))?;
    if !output.status.success() {
        let program = command.get_program().display();
        let errors = String::from_utf8_lossy(&output.stderr);
        match errors.trim() {
            "" => bail!("{program} stopped with {}", output.status),
            errors => bail!("{errors}"),
        }
    }
    String::from_utf8(output.stdout).with_context(|| {
        let program = command.get_program().display();
        format!("The answer from {program} isn't text")
    })
}

pub fn feed(
    command: &mut Command,
    write: impl FnOnce(&mut ChildStdin) -> Result<()>,
    failure: &str,
) -> Result<()> {
    let mut child = command
        .stdin(Stdio::piped())
        .spawn()
        .with_context(|| cannot_run(command))?;
    let mut input = child.stdin.take().context("The program takes no input")?;
    let written = write(&mut input);
    drop(input);
    if child.wait()?.success() {
        return written;
    }
    if let Err(error) = written {
        eprintln!("{error:#}");
    }
    bail!("{failure}")
}

fn cannot_run(command: &Command) -> String {
    format!("Can't run {}", command.get_program().display())
}
