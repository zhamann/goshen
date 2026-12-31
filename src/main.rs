#![warn(clippy::too_many_lines)]

mod backup;
mod config;
mod connect;
mod database;
mod delete;
mod deploy;
mod deploy_key;
mod env_file;
mod files;
mod init;
mod known_servers;
mod logs;
mod process;
mod prompt;
mod proxy;
mod remote;
mod removal;
mod restore;
mod server;
mod source;
mod status;
mod variables;

use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

/// Deploy web apps to your own server.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Write goshen.toml and set up the server
    Init(init::Answers),
    /// Build the app on the server and put it online
    Deploy(deploy::Options),
    /// Show the app's latest output
    Logs(logs::Options),
    /// Get the app's variables from the server and write them to .env.production
    Variables,
    /// Back up the app's databases and storage now
    Backup,
    /// Put the app's data back from a backup
    Restore(restore::Options),
    /// Show what everything on the server is using, from any folder
    Status(status::Options),
    /// Take the app off the server
    Delete(delete::Options),
    /// Deploy on every push to the repo's main branch, using GitHub Actions
    Connect,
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
        Command::Logs(options) => logs::run(&folder, &options),
        Command::Variables => variables::run(&folder),
        Command::Backup => backup::run(&folder),
        Command::Restore(options) => restore::run(&folder, &options),
        Command::Status(options) => status::run(&folder, &options),
        Command::Delete(options) => delete::run(&folder, &options),
        Command::Connect => connect::run(&folder),
    }
}
