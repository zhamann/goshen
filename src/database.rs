use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Engine {
    Postgres,
    Mysql,
    Sqlite,
    Redis,
    Storage,
}

impl Engine {
    const DATABASES: [Self; 4] = [Self::Postgres, Self::Mysql, Self::Sqlite, Self::Redis];

    pub fn from_key(key: &str) -> Option<Self> {
        Self::DATABASES
            .into_iter()
            .chain([Self::Storage])
            .find(|engine| engine.key() == key)
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
            Self::Sqlite => "sqlite",
            Self::Redis => "redis",
            Self::Storage => "storage",
        }
    }

    pub fn newest_version(self) -> &'static str {
        match self {
            Self::Postgres => "19",
            Self::Mysql => "9.7",
            Self::Sqlite => "3",
            Self::Redis => "8",
            Self::Storage => "1",
        }
    }

    pub fn variable(self) -> Option<&'static str> {
        match self {
            Self::Postgres | Self::Mysql | Self::Sqlite => Some("DATABASE_URL"),
            Self::Redis => Some("REDIS_URL"),
            Self::Storage => None,
        }
    }
}

impl fmt::Display for Engine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Postgres => "Postgres",
            Self::Mysql => "MySQL",
            Self::Sqlite => "SQLite",
            Self::Redis => "Redis",
            Self::Storage => "storage",
        })
    }
}

impl FromStr for Engine {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        Self::DATABASES
            .into_iter()
            .find(|engine| engine.key() == text)
            .ok_or_else(|| {
                format!("\"{text}\" won't work: choose from postgres, mysql, sqlite and redis")
            })
    }
}

#[derive(Debug)]
pub struct Database {
    pub engine: Engine,
    pub version: String,
}

impl Database {
    pub fn series(&self) -> String {
        let numbers = match self.engine {
            Engine::Mysql => 2,
            Engine::Postgres | Engine::Sqlite | Engine::Redis | Engine::Storage => 1,
        };
        let parts: Vec<_> = self.version.split('.').take(numbers).collect();
        parts.join(".")
    }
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
            let version = version.to_owned();
            assert_eq!(Database { engine, version }.series(), series);
        }
    }
}
