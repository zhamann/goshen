use std::iter::Peekable;
use std::path::Path;
use std::str::Chars;

use anyhow::{Context, Result, bail};

use crate::config::Variable;
use crate::files::read_if_present;

pub type Variables = Vec<(String, String)>;

pub fn read(folder: &Path, name: &str) -> Result<Option<Variables>> {
    read_if_present(&folder.join(name), name)?
        .map(|text| parse(&text))
        .transpose()
        .with_context(|| format!("{name} has a mistake"))
}

fn parse(text: &str) -> Result<Variables> {
    let mut variables = Vec::new();
    let mut rest = text.chars().peekable();
    loop {
        while rest.next_if(|next| next.is_whitespace()).is_some() {}
        match rest.peek() {
            None => return Ok(variables),
            Some('#') => skip_line(&mut rest),
            Some(_) => variables.push(variable(&mut rest)?),
        }
    }
}

pub fn format(variables: &[(&str, &str)]) -> String {
    variables
        .iter()
        .map(|(key, value)| {
            let value = value.replace('\\', r"\\").replace('"', "\\\"");
            format!("{key}=\"{value}\"\n")
        })
        .collect()
}

fn variable(rest: &mut Peekable<Chars>) -> Result<(String, String)> {
    let mut key = String::new();
    while let Some(next) = rest.next_if(|next| !matches!(next, '=' | '\n')) {
        key.push(next);
    }
    let key = key.trim();
    let key = key.strip_prefix("export ").unwrap_or(key).trim().to_owned();
    if rest.next() != Some('=') || key.parse::<Variable>().is_err() {
        bail!("Each line needs to look like KEY=value, but one starts with \"{key}\"");
    }
    while rest.next_if(|next| matches!(next, ' ' | '\t')).is_some() {}
    let value = match rest.peek() {
        Some(&quote @ ('"' | '\'')) => {
            rest.next();
            let Some(value) = quoted(rest, quote) else {
                bail!("{key} starts with a quote that's never closed");
            };
            skip_line(rest);
            value
        }
        _ => unquoted(rest),
    };
    if value.contains('\0') {
        bail!("{key} contains a null character, which a variable can't hold");
    }
    Ok((key, value))
}

fn quoted(rest: &mut Peekable<Chars>, quote: char) -> Option<String> {
    let mut value = String::new();
    loop {
        match rest.next()? {
            next if next == quote => return Some(value),
            '\\' if quote == '"' => match rest.next()? {
                'n' => value.push('\n'),
                'r' => value.push('\r'),
                't' => value.push('\t'),
                escaped @ ('"' | '\\') => value.push(escaped),
                other => value.extend(['\\', other]),
            },
            next => value.push(next),
        }
    }
}

fn unquoted(rest: &mut Peekable<Chars>) -> String {
    let mut line = String::new();
    while let Some(next) = rest.next_if(|next| *next != '\n') {
        line.push(next);
    }
    let value = line
        .split_once(" #")
        .map_or(line.as_str(), |(value, _)| value);
    value.trim().to_owned()
}

fn skip_line(rest: &mut Peekable<Chars>) {
    while rest.next_if(|next| *next != '\n').is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value_of(line: &str) -> String {
        let variables = parse(line).unwrap();
        assert_eq!(variables.len(), 1, "{line}");
        variables[0].1.clone()
    }

    #[test]
    fn values_reach_the_app_exactly() {
        for (line, value) in [
            ("KEY=value", "value"),
            ("export KEY = value ", "value"),
            ("KEY=", ""),
            ("KEY=a=b", "a=b"),
            ("KEY=pa$$word", "pa$$word"),
            ("KEY=a#b", "a#b"),
            ("KEY=value # note", "value"),
            ("KEY=\"a # b\" # note", "a # b"),
            ("KEY='a\\nb'", "a\\nb"),
            ("KEY=\"a\\nb\"", "a\nb"),
            ("KEY=\"a\nb\"", "a\nb"),
            ("KEY=\"say \\\"hi\\\"\"", "say \"hi\""),
            ("KEY=value\r\n", "value"),
        ] {
            assert_eq!(value_of(line), value, "{line}");
        }
    }

    #[test]
    fn a_written_file_reads_back_the_same() {
        let variables = [
            ("EMPTY", ""),
            ("PASSWORD", "pa$$ \"quoted\" `x` # 'y'"),
            ("KEY", "first\r\nsecond\n"),
            ("PATH_LIKE", "C:\\new\\"),
        ];
        let read = parse(&format(&variables)).unwrap();
        assert_eq!(
            read,
            variables.map(|(key, value)| (key.to_owned(), value.to_owned()))
        );
    }

    #[test]
    fn blank_lines_and_comments_are_skipped() {
        let variables = parse("# note\n\nA=1\n  # B=2\nC=3\n").unwrap();
        assert_eq!(
            variables,
            [("A".into(), "1".into()), ("C".into(), "3".into())]
        );
    }

    #[test]
    fn mistakes_stop_the_deploy() {
        for text in ["KEY", "1KEY=a", "A B=c", "KEY=\"open"] {
            assert!(parse(text).is_err(), "{text}");
        }
    }
}
