use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

use crate::config::{Name, Version};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Engine {
    Postgres,
    Mysql,
    Sqlite,
    Redis,
    Storage,
}

struct Facts {
    key: &'static str,
    title: &'static str,
    newest_version: &'static str,
    variable: Option<&'static str>,
}

impl Engine {
    pub const ALL: [Self; 5] = [
        Self::Postgres,
        Self::Mysql,
        Self::Sqlite,
        Self::Redis,
        Self::Storage,
    ];

    const fn facts(self) -> Facts {
        let (key, title, newest_version, variable) = match self {
            Self::Postgres => ("postgres", "Postgres", "19", Some("DATABASE_URL")),
            Self::Mysql => ("mysql", "MySQL", "9.7", Some("DATABASE_URL")),
            Self::Sqlite => ("sqlite", "SQLite", "3", Some("DATABASE_URL")),
            Self::Redis => ("redis", "Redis", "8", Some("REDIS_URL")),
            Self::Storage => ("storage", "storage", "1", None),
        };
        Facts {
            key,
            title,
            newest_version,
            variable,
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|engine| engine.key() == key)
    }

    pub fn key(self) -> &'static str {
        self.facts().key
    }

    pub fn newest_version(self) -> &'static str {
        self.facts().newest_version
    }
}

impl fmt::Display for Engine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.facts().title)
    }
}

impl FromStr for Engine {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        Self::from_key(text)
            .filter(|engine| *engine != Self::Storage)
            .ok_or_else(|| {
                format!("\"{text}\" won't work: choose from postgres, mysql, sqlite and redis")
            })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(try_from = "String")]
pub struct DatabaseId {
    pub engine: Engine,
    pub name: Option<Name>,
}

impl DatabaseId {
    pub fn unnamed(engine: Engine) -> Self {
        Self { engine, name: None }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let (engine, name) = match key.split_once('.') {
            Some((engine, name)) => (engine, Some(name.parse().ok()?)),
            None => (key, None),
        };
        Some(Self {
            engine: Engine::from_key(engine)?,
            name,
        })
    }

    pub fn key(&self) -> String {
        let engine = self.engine.key();
        self.name
            .as_ref()
            .map_or_else(|| engine.to_owned(), |name| format!("{engine}.{name}"))
    }

    pub fn title(&self, series: &str) -> String {
        if self.engine == Engine::Storage {
            self.to_string()
        } else {
            format!("{self} {series}")
        }
    }

    pub fn variable(&self) -> Option<String> {
        let variable = self.engine.facts().variable?;
        Some(self.name.as_ref().map_or_else(
            || variable.to_owned(),
            |name| {
                let prefix = name.as_str().to_uppercase().replace('-', "_");
                format!("{prefix}_{variable}")
            },
        ))
    }
}

impl TryFrom<String> for DatabaseId {
    type Error = String;

    fn try_from(key: String) -> Result<Self, String> {
        Self::from_key(&key).ok_or_else(|| format!("{key} is an unknown database"))
    }
}

impl fmt::Display for DatabaseId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name {
            Some(_) => formatter.write_str(&self.key()),
            None => self.engine.fmt(formatter),
        }
    }
}

#[derive(Debug)]
pub struct Database {
    pub id: DatabaseId,
    pub version: Version,
}

impl Database {
    pub fn series(&self) -> String {
        let numbers = match self.id.engine {
            Engine::Mysql => 2,
            Engine::Postgres | Engine::Sqlite | Engine::Redis | Engine::Storage => 1,
        };
        let parts: Vec<_> = self.version.as_str().split('.').take(numbers).collect();
        parts.join(".")
    }
}

#[derive(Debug)]
pub struct Link {
    pub id: DatabaseId,
    pub app: Name,
}

#[derive(Clone, Debug)]
pub struct Engines(pub Vec<Engine>);

impl FromStr for Engines {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if text == "none" {
            return Ok(Self(Vec::new()));
        }
        text.split([' ', ','])
            .filter(|word| !word.is_empty())
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_is_the_versions_that_can_read_the_same_data() {
        for (engine, version, series) in [
            (Engine::Postgres, "19", "19"),
            (Engine::Postgres, "19.1", "19"),
            (Engine::Mysql, "8.4.13", "8.4"),
            (Engine::Mysql, "9.7", "9.7"),
            (Engine::Redis, "8.12", "8"),
        ] {
            let database = Database {
                id: DatabaseId::unnamed(engine),
                version: version.parse().unwrap(),
            };
            assert_eq!(database.series(), series);
        }
    }

    #[test]
    fn a_named_database_puts_its_name_in_front_of_the_variable() {
        for (key, variable) in [
            ("postgres", Some("DATABASE_URL")),
            ("mysql.page-views", Some("PAGE_VIEWS_DATABASE_URL")),
            ("redis.cache", Some("CACHE_REDIS_URL")),
            ("storage", None),
        ] {
            let id = DatabaseId::from_key(key).unwrap();
            assert_eq!(id.key(), key);
            assert_eq!(id.variable().as_deref(), variable);
        }
        for key in ["oracle", "postgres.", "postgres.../x"] {
            assert!(DatabaseId::from_key(key).is_none(), "{key}");
        }
    }
}
