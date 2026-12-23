mod config;
mod database;
mod deploy;
mod env_file;
mod init;
mod prompt;
mod remote;
mod removal;
mod server;
mod source;

use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

/// Deploy the app in this folder to a server you own.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Describe the app in goshen.toml and set up its server
    Init(init::Answers),
    /// Put the app live on the server goshen.toml names
    Deploy(deploy::Options),
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<()> {
    let folder = std::env::current_dir().context("Can't read the current folder")?;
    match command {
        Command::Init(answers) => init::run(&folder, answers),
        Command::Deploy(options) => deploy::run(&folder, &options),
    }
}
