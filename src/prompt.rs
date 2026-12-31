use std::fmt::Display;
use std::io::{self, Write};
use std::str::FromStr;

use anyhow::{Context, Result, bail};

pub fn ask<T>(question: &str, default: Option<&str>, unattended: &str) -> Result<T>
where
    T: FromStr,
    T::Err: Display,
{
    loop {
        let hint = default.map_or(String::new(), |default| format!(" [{default}]"));
        let answer = read_answer(&format!("{question}{hint}: "), unattended)?;
        let text = match default {
            Some(default) if answer.is_empty() => default,
            _ => &answer,
        };
        match text.parse() {
            Ok(value) => return Ok(value),
            Err(problem) => eprintln!("{problem}"),
        }
    }
}

pub fn confirm(question: &str, unattended: &str, refused: &str) -> Result<()> {
    let answer = read_answer(&format!("{question} [y/N] "), unattended)?;
    match answer.to_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        _ => bail!("{refused}"),
    }
}

fn read_answer(prompt: &str, unattended: &str) -> Result<String> {
    eprint!("{prompt}");
    io::stderr().flush()?;
    let mut line = String::new();
    let length = io::stdin()
        .read_line(&mut line)
        .context("Can't read your answer")?;
    if length == 0 {
        bail!("\nNobody answered. {unattended}");
    }
    Ok(line.trim().to_owned())
}
