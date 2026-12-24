use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{self, DeserializeSeed, Error as _, MapAccess, SeqAccess, Unexpected, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::database::{Database, DatabaseId, Engine, Link};

pub const FILE: &str = "goshen.toml";

const SCHEMA: &str = "https://raw.githubusercontent.com/zhamann/goshen/main/goshen.schema.json";

const SQLITE_FOLDER: &str = "/data";

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The app's name on the server. Each app needs its own
    pub name: Name,
    /// The server's address, such as 203.0.113.10 or ubuntu@203.0.113.10. A host from your SSH config works too
    pub server: Server,
    /// The app's website
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web: Option<Web>,
    /// Programs that run beside the website, each with a name and its command
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workers: BTreeMap<Name, String>,
    /// A Postgres database. The app gets its address in DATABASE_URL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postgres: Option<Section>,
    /// A MySQL database. The app gets its address in DATABASE_URL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mysql: Option<Section>,
    /// A SQLite database in /data. The app gets its address in DATABASE_URL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sqlite: Option<Sqlite>,
    /// A Redis database. The app gets its address in REDIS_URL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redis: Option<Section>,
    /// Nightly backups of the app's databases and storage
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backups: Option<Backups>,
}

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, expecting = "a [backups] section")]
pub struct Backups {
    /// Where to send backups, such as https://s3.us-east-1.amazonaws.com/my-backups
    pub bucket: Bucket,
    /// An age public key to encrypt backups with
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient: Option<Recipient>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(into = "toml::Table")]
pub struct Section {
    unnamed: Option<Origin>,
    named: BTreeMap<Name, Origin>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "Settings")]
enum Origin {
    Own(Version),
    Shared(Name),
}

#[derive(Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema), schemars(extend("minProperties" = 1)))]
#[serde(deny_unknown_fields)]
struct Settings {
    /// The version to run, such as "19", for a database of the app's own
    version: Option<Version>,
    /// The app whose database to use, instead of a version
    from: Option<Name>,
}

impl TryFrom<Settings> for Origin {
    type Error = &'static str;

    fn try_from(settings: Settings) -> std::result::Result<Self, Self::Error> {
        match (settings.version, settings.from) {
            (Some(version), None) => Ok(Self::Own(version)),
            (None, Some(app)) => Ok(Self::Shared(app)),
            _ => Err(
                "a database needs either version, for its own data, or from, to use another app's",
            ),
        }
    }
}

impl<'de> Deserialize<'de> for Section {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_map(SectionVisitor)
    }
}

struct SectionVisitor;

impl<'de> Visitor<'de> for SectionVisitor {
    type Value = Section;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a section with version or from in it")
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        mut entries: A,
    ) -> std::result::Result<Section, A::Error> {
        let mut settings = None;
        let mut named = BTreeMap::new();
        while let Some(key) = entries.next_key::<String>()? {
            entries.next_value_seed(SectionEntry {
                key,
                settings: &mut settings,
                named: &mut named,
            })?;
        }
        let unnamed = if settings.is_none() && !named.is_empty() {
            None
        } else {
            let settings = settings.unwrap_or_default();
            Some(Origin::try_from(settings).map_err(A::Error::custom)?)
        };
        Ok(Section { unnamed, named })
    }
}

struct SectionEntry<'a> {
    key: String,
    settings: &'a mut Option<Settings>,
    named: &'a mut BTreeMap<Name, Origin>,
}

impl<'de> DeserializeSeed<'de> for SectionEntry<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for SectionEntry<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("text in quotes")
    }

    fn visit_str<E: de::Error>(self, text: &str) -> std::result::Result<(), E> {
        let settings = self.settings.get_or_insert_default();
        match self.key.as_str() {
            "version" => settings.version = Some(text.parse().map_err(E::custom)?),
            "from" => settings.from = Some(text.parse().map_err(E::custom)?),
            key => return Err(E::unknown_field(key, &["version", "from"])),
        }
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, table: A) -> std::result::Result<(), A::Error> {
        let name = Name::try_from(self.key).map_err(A::Error::custom)?;
        let origin = Origin::deserialize(MapAccessDeserializer::new(table))?;
        self.named.insert(name, origin);
        Ok(())
    }
}

impl From<Section> for toml::Table {
    fn from(section: Section) -> Self {
        let mut table = section.unnamed.map(Self::from).unwrap_or_default();
        for (name, origin) in section.named {
            table.insert(name.0, toml::Value::Table(origin.into()));
        }
        table
    }
}

impl From<Origin> for toml::Table {
    fn from(origin: Origin) -> Self {
        let (key, value) = match origin {
            Origin::Own(version) => ("version", version.0),
            Origin::Shared(app) => ("from", app.0),
        };
        Self::from_iter([(key.to_owned(), toml::Value::String(value))])
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, expecting = "a [sqlite] section")]
pub struct Sqlite {}

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, expecting = "a [web] section")]
pub struct Web {
    /// The website's domain, such as myapp.com
    pub domain: Domain,
    /// Other domains that redirect to it, such as www.myapp.com
    #[serde(
        default,
        deserialize_with = "domain_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub redirects: Vec<Domain>,
    /// A published image to run instead of building the app, such as nginx:1.31
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<Image>,
    /// A folder in the container that keeps its files between deploys, such as /app/uploads
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage: Option<Storage>,
    /// The folder to build from, when the app needs files from outside its own, such as ../..
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<PathBuf>,
    /// The port the app listens on. The default is the one the Dockerfile exposes, or 3000
    #[serde(
        default,
        deserialize_with = "port",
        skip_serializing_if = "Option::is_none"
    )]
    pub port: Option<NonZeroU16>,
    /// A command to run before each new version goes live, such as a database migration
    #[serde(skip_serializing_if = "Option::is_none")]
    pub migrate: Option<String>,
    /// Values the Dockerfile takes as ARGs. They're saved in Git and the image, so never put a secret here
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub build: BTreeMap<Variable, String>,
}

fn domain_list<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Vec<Domain>, D::Error> {
    struct List;

    impl<'de> Visitor<'de> for List {
        type Value = Vec<Domain>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a list, such as [\"www.myapp.com\"]")
        }

        fn visit_seq<A: SeqAccess<'de>>(
            self,
            domains: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            Vec::deserialize(SeqAccessDeserializer::new(domains))
        }
    }

    deserializer.deserialize_seq(List)
}

fn port<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<NonZeroU16>, D::Error> {
    struct Port;

    impl Visitor<'_> for Port {
        type Value = NonZeroU16;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a number from 1 to 65535, without quotes")
        }

        fn visit_i64<E: de::Error>(self, number: i64) -> std::result::Result<Self::Value, E> {
            u16::try_from(number)
                .and_then(NonZeroU16::try_from)
                .map_err(|_| E::invalid_value(Unexpected::Signed(number), &self))
        }
    }

    deserializer.deserialize_i64(Port).map(Some)
}

impl Web {
    pub fn domains(&self) -> impl Iterator<Item = &Domain> {
        std::iter::once(&self.domain).chain(&self.redirects)
    }

    fn check(&self) -> Result<()> {
        let domains: Vec<_> = self.domains().collect();
        if let Some(repeated) = domains
            .iter()
            .enumerate()
            .find_map(|(index, domain)| domains[..index].contains(domain).then_some(domain))
        {
            bail!("{repeated} is listed twice under [web].");
        }
        if let Some((name, _)) = self.build.iter().find(|(_, value)| value.contains('\n')) {
            bail!("{name} under [web.build] has to fit on one line.");
        }
        if self.image.is_some() && (self.context.is_some() || !self.build.is_empty()) {
            bail!(
                "With image under [web], Goshen builds nothing. Remove context and [web.build], or remove image to build the app."
            );
        }
        Ok(())
    }
}

impl Config {
    pub fn read(folder: &Path) -> Result<Self> {
        Self::find(folder)?
            .with_context(|| format!("There's no {FILE} here. Run goshen init to make one."))
    }

    pub fn find(folder: &Path) -> Result<Option<Self>> {
        let text = match fs::read_to_string(folder.join(FILE)) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context(format!("Can't read {FILE}")),
        };
        let config: Self =
            toml::from_str(&text).with_context(|| format!("{FILE} has a mistake"))?;
        config.check()?;
        Ok(Some(config))
    }

    pub fn new(
        name: Name,
        server: Server,
        domain: Option<Domain>,
        engines: &[Engine],
    ) -> Result<Self> {
        let versioned = |engine: Engine| {
            engines.contains(&engine).then(|| Section {
                unnamed: Some(Origin::Own(Version(engine.newest_version().to_owned()))),
                named: BTreeMap::new(),
            })
        };
        let config = Self {
            name,
            server,
            web: domain.map(|domain| Web {
                domain,
                redirects: Vec::new(),
                image: None,
                storage: None,
                context: None,
                port: None,
                migrate: None,
                build: BTreeMap::new(),
            }),
            workers: BTreeMap::new(),
            postgres: versioned(Engine::Postgres),
            mysql: versioned(Engine::Mysql),
            sqlite: engines.contains(&Engine::Sqlite).then_some(Sqlite {}),
            redis: versioned(Engine::Redis),
            backups: None,
        };
        config.check()?;
        Ok(config)
    }

    pub fn to_text(&self) -> Result<String> {
        let settings = toml::to_string(self).context("Can't write the settings as TOML")?;
        Ok(format!("#:schema {SCHEMA}\n\n{settings}"))
    }

    fn check(&self) -> Result<()> {
        match &self.web {
            Some(web) => web.check()?,
            None if self.workers.is_empty() && !self.has_database_server() => {
                bail!("{FILE} has nothing to run. Add a [web], [workers] or database section.")
            }
            None => {}
        }
        for (name, command) in &self.workers {
            if command.trim().is_empty() || command.contains('\n') {
                bail!("{name} under [workers] needs a command that fits on one line.");
            }
        }
        if self.sqlite.is_some()
            && let Some(storage) = self.storage()
            && storage.as_str() == SQLITE_FOLDER
        {
            bail!("[sqlite] already keeps {SQLITE_FOLDER}, so remove storage under [web].");
        }
        self.check_databases()?;
        if self.backups.is_some()
            && !self
                .databases()
                .iter()
                .any(|database| database.id.engine.is_backed_up())
        {
            bail!(
                "{FILE} has [backups], but nothing of {}'s to back up. Goshen backs up Postgres, MySQL, SQLite and storage that belong to the app.",
                self.name
            );
        }
        Ok(())
    }

    fn check_databases(&self) -> Result<()> {
        if let Some(Link { id, .. }) = self.links().iter().find(|link| link.app == self.name) {
            bail!(
                "[{}] uses a database from {}, which is this app. Name another app, or set version instead.",
                id.key(),
                self.name
            );
        }
        let ids = self.database_ids();
        for (index, id) in ids.iter().enumerate() {
            if let Some(variable) = id.variable()
                && let Some(other) = ids[..index]
                    .iter()
                    .find(|other| other.variable().as_ref() == Some(&variable))
            {
                bail!(
                    "[{}] and [{}] would both set {variable}. Give one another name, such as [{}.reports].",
                    other.key(),
                    id.key(),
                    other.engine.key()
                );
            }
        }
        if self
            .databases()
            .iter()
            .any(|database| database.id.engine == Engine::Mysql && !database.version.contains('.'))
        {
            bail!("MySQL needs a version with two numbers, such as \"9.7\".");
        }
        Ok(())
    }

    fn origins(&self) -> impl Iterator<Item = (DatabaseId, &Origin)> {
        [
            (Engine::Postgres, &self.postgres),
            (Engine::Mysql, &self.mysql),
            (Engine::Redis, &self.redis),
        ]
        .into_iter()
        .filter_map(|(engine, section)| Some((engine, section.as_ref()?)))
        .flat_map(|(engine, section)| {
            let unnamed = section
                .unnamed
                .iter()
                .map(move |origin| (DatabaseId::unnamed(engine), origin));
            let named = section.named.iter().map(move |(name, origin)| {
                let name = Some(name.clone());
                (DatabaseId { engine, name }, origin)
            });
            unnamed.chain(named)
        })
    }

    fn has_database_server(&self) -> bool {
        self.origins()
            .any(|(_, origin)| matches!(origin, Origin::Own(_)))
    }

    pub fn runs_an_image(&self) -> bool {
        self.web.is_some() || !self.workers.is_empty()
    }

    pub fn databases(&self) -> Vec<Database> {
        let folders = [
            (Engine::Sqlite, self.sqlite.is_some()),
            (Engine::Storage, self.storage().is_some()),
        ];
        let servers = self.origins().filter_map(|(id, origin)| match origin {
            Origin::Own(version) => Some(Database {
                id,
                version: version.to_string(),
            }),
            Origin::Shared(_) => None,
        });
        servers
            .chain(
                folders
                    .into_iter()
                    .filter(|(_, wanted)| *wanted)
                    .map(|(engine, _)| Database {
                        id: DatabaseId::unnamed(engine),
                        version: engine.newest_version().to_owned(),
                    }),
            )
            .collect()
    }

    pub fn links(&self) -> Vec<Link> {
        self.origins()
            .filter_map(|(id, origin)| match origin {
                Origin::Shared(app) => Some(Link {
                    id,
                    app: app.clone(),
                }),
                Origin::Own(_) => None,
            })
            .collect()
    }

    pub fn database_ids(&self) -> Vec<DatabaseId> {
        let own = self.databases().into_iter().map(|database| database.id);
        own.chain(self.links().into_iter().map(|link| link.id))
            .collect()
    }

    pub fn domain(&self) -> Option<&Domain> {
        self.web.as_ref().map(|web| &web.domain)
    }

    pub fn context(&self) -> Option<&Path> {
        self.web.as_ref()?.context.as_deref()
    }

    pub fn storage(&self) -> Option<&Storage> {
        self.web.as_ref()?.storage.as_ref()
    }
}

macro_rules! checked_text {
    ($type:ident, $is_valid:ident, $rule:literal) => {
        #[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
        #[cfg_attr(test, derive(schemars::JsonSchema))]
        #[serde(try_from = "String")]
        pub struct $type(String);

        impl $type {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $type {
            type Error = String;

            fn try_from(text: String) -> std::result::Result<Self, String> {
                if $is_valid(&text) {
                    Ok(Self(text))
                } else {
                    Err(format!("\"{text}\" won't work: {}", $rule))
                }
            }
        }

        impl FromStr for $type {
            type Err = String;

            fn from_str(text: &str) -> std::result::Result<Self, String> {
                Self::try_from(text.to_owned())
            }
        }

        impl fmt::Display for $type {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

checked_text!(
    Name,
    is_name,
    "a name is up to 40 lowercase letters, numbers and dashes, starting with a letter"
);
checked_text!(
    Domain,
    is_domain,
    "a domain is a name such as myapp.com or shop.myapp.com, not an IP address, in lowercase with no https:// or path"
);
checked_text!(
    Host,
    is_host,
    "a host is a domain or an IP address, such as myapp.com or 203.0.113.10"
);
checked_text!(
    Server,
    is_server,
    "a server is an address SSH can reach, such as 203.0.113.10 or ubuntu@203.0.113.10"
);

checked_text!(
    Image,
    is_image,
    "an image looks like nginx:1.31 or ghcr.io/owner/app:2"
);

checked_text!(
    Storage,
    is_storage,
    "storage is a folder's full path in the container, such as /app/uploads"
);

checked_text!(
    Part,
    is_part,
    "a part is web, a worker's name or a database, such as postgres"
);

checked_text!(
    Version,
    is_version,
    "a version is numbers separated by dots, such as 19 or 9.7"
);

checked_text!(
    Variable,
    is_variable,
    "a variable's name is letters, numbers and underscores, and doesn't start with a number"
);

checked_text!(
    Bucket,
    is_bucket,
    "a bucket is its storage service's address and its name, such as https://s3.us-east-1.amazonaws.com/my-backups"
);

checked_text!(
    Recipient,
    is_recipient,
    "a recipient is an age public key, which starts with age1"
);

impl Bucket {
    pub fn endpoint_and_name(&self) -> (&str, &str) {
        self.0.rsplit_once('/').unwrap_or_default()
    }

    pub fn provider_and_region(&self) -> (&'static str, &str) {
        let (endpoint, _) = self.endpoint_and_name();
        let (_, host) = endpoint.split_once("://").unwrap_or_default();
        if host.ends_with(".r2.cloudflarestorage.com") {
            return ("Cloudflare", "auto");
        }
        let provider = if host.contains(".amazonaws.com") {
            "AWS"
        } else {
            "Other"
        };
        let region = match host.split('.').collect::<Vec<_>>()[..] {
            ["s3", region, _, _, ..] => region,
            _ => "us-east-1",
        };
        (provider, region)
    }
}

impl Server {
    pub fn ssh_destination(&self) -> String {
        if self.0.contains('@') {
            self.0.clone()
        } else {
            format!("root@{}", self.0)
        }
    }
}

fn is_name(text: &str) -> bool {
    text.len() <= 40
        && text.starts_with(|first: char| first.is_ascii_lowercase())
        && !text.ends_with('-')
        && text.chars().all(is_label_character)
}

fn is_part(text: &str) -> bool {
    text.split('.').all(is_name)
}

fn is_domain(text: &str) -> bool {
    is_host(text) && text.parse::<Ipv4Addr>().is_err()
}

fn is_host(text: &str) -> bool {
    text.len() <= 253
        && text.contains('.')
        && text.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(is_label_character)
        })
}

fn is_image(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_alphanumeric())
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._/:@-".contains(character))
}

fn is_bucket(text: &str) -> bool {
    let address = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"));
    let Some((host, bucket)) = address.and_then(|address| address.split_once('/')) else {
        return false;
    };
    let (host, port) = host.split_once(':').unwrap_or((host, "443"));
    is_host(host)
        && port.parse::<NonZeroU16>().is_ok()
        && (3..=63).contains(&bucket.len())
        && bucket.starts_with(|first: char| first.is_ascii_alphanumeric())
        && bucket
            .chars()
            .all(|character| is_label_character(character) || character == '.')
}

fn is_recipient(text: &str) -> bool {
    text.strip_prefix("age1").is_some_and(|key| {
        !key.is_empty()
            && key
                .chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
    })
}

fn is_storage(text: &str) -> bool {
    text.strip_prefix('/').is_some_and(|path| {
        path.split('/').all(|part| {
            !["", ".", ".."].contains(&part)
                && part
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
        })
    })
}

fn is_version(text: &str) -> bool {
    text.len() <= 20
        && text.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
        })
}

pub fn is_variable(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn is_label_character(character: char) -> bool {
    character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
}

fn is_server(text: &str) -> bool {
    let (user, host) = text.split_once('@').unwrap_or(("root", text));
    [user, host].iter().all(|part| {
        part.starts_with(|first: char| first.is_ascii_alphanumeric() || first == '_')
            && part
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character))
    })
}

#[cfg(test)]
mod tests {
    use schemars::generate::SchemaSettings;
    use schemars::transform::RecursiveTransform;
    use schemars::{JsonSchema, Schema, SchemaGenerator};

    use super::*;

    impl JsonSchema for Section {
        fn schema_name() -> std::borrow::Cow<'static, str> {
            "Section".into()
        }

        fn json_schema(generator: &mut SchemaGenerator) -> Schema {
            let named = Settings::json_schema(generator);
            let mut section = named.clone();
            section.insert("additionalProperties".to_owned(), named.into());
            section
        }
    }

    fn remove_null(schema: &mut Schema) {
        if let Some(kinds) = schema.get_mut("type")
            && let Some([kind, _null]) = kinds.as_array().map(Vec::as_slice)
        {
            *kinds = kind.clone();
        }
    }

    #[test]
    fn the_published_schema_matches_the_settings() {
        let schema = SchemaSettings::draft07()
            .with(|settings| settings.inline_subschemas = true)
            .with_transform(RecursiveTransform(remove_null))
            .into_generator()
            .into_root_schema_for::<Config>();
        let current = serde_json::to_string_pretty(&schema).unwrap() + "\n";
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("goshen.schema.json");
        if fs::read_to_string(&file).ok().as_ref() != Some(&current) {
            fs::write(&file, current).unwrap();
            panic!("goshen.schema.json was out of date. It's now rewritten, so commit it.");
        }
    }

    #[test]
    fn names_are_safe_to_use_for_containers_and_files() {
        for name in ["my-app", "a", "app2"] {
            assert!(is_name(name), "{name}");
        }
        for name in ["", "My-App", "2app", "-app", "app-", "a/b", "a b", "../app"] {
            assert!(!is_name(name), "{name}");
        }
    }

    #[test]
    fn domains_are_names_with_no_scheme_path_or_port() {
        for domain in [
            "myapp.com",
            "www.my-app.co.uk",
            "my-app.203-0-113-10.sslip.io",
        ] {
            assert!(is_domain(domain), "{domain}");
        }
        for domain in [
            "",
            "localhost",
            "https://myapp.com",
            "myapp.com/blog",
            "myapp.com:80",
            "MyApp.com",
            "myapp..com",
            "*.myapp.com",
            "203.0.113.10",
        ] {
            assert!(!is_domain(domain), "{domain}");
        }
    }

    #[test]
    fn servers_never_read_as_ssh_options() {
        for server in ["203.0.113.10", "ubuntu@203.0.113.10", "my-server"] {
            assert!(is_server(server), "{server}");
        }
        for server in ["", "-oProxyCommand=x", "root@-x", "a b", "a@b@c"] {
            assert!(!is_server(server), "{server}");
        }
    }

    #[test]
    fn images_never_add_to_the_dockerfile() {
        for image in ["nginx", "nginx:1.31", "ghcr.io/owner/app@sha256:0a1b"] {
            assert!(is_image(image), "{image}");
        }
        for image in [
            "",
            "nginx AS web",
            "nginx\nRUN id",
            "--platform=x",
            "$IMAGE",
        ] {
            assert!(!is_image(image), "{image}");
        }
    }

    #[test]
    fn storage_is_one_folder_and_never_all_of_the_container() {
        for path in ["/data", "/home/node/.n8n"] {
            assert!(is_storage(path), "{path}");
        }
        for path in ["", "/", "data", "/data/", "/a/../..", "/data:ro", "/a b"] {
            assert!(!is_storage(path), "{path}");
        }
    }

    #[test]
    fn buckets_from_every_service_are_reached_in_their_own_region() {
        for (bucket, endpoint, provider, region) in [
            (
                "https://0a1b.r2.cloudflarestorage.com/my-backups",
                "https://0a1b.r2.cloudflarestorage.com",
                "Cloudflare",
                "auto",
            ),
            (
                "https://0a1b.eu.r2.cloudflarestorage.com/my-backups",
                "https://0a1b.eu.r2.cloudflarestorage.com",
                "Cloudflare",
                "auto",
            ),
            (
                "https://s3.eu-west-2.amazonaws.com/my-backups",
                "https://s3.eu-west-2.amazonaws.com",
                "AWS",
                "eu-west-2",
            ),
            (
                "https://s3.amazonaws.com/my-backups",
                "https://s3.amazonaws.com",
                "AWS",
                "us-east-1",
            ),
            (
                "https://s3.us-west-004.backblazeb2.com/my-backups",
                "https://s3.us-west-004.backblazeb2.com",
                "Other",
                "us-west-004",
            ),
            (
                "http://203.0.113.10:9000/my-backups",
                "http://203.0.113.10:9000",
                "Other",
                "us-east-1",
            ),
        ] {
            let bucket: Bucket = bucket.parse().unwrap();
            assert_eq!(bucket.endpoint_and_name(), (endpoint, "my-backups"));
            assert_eq!(bucket.provider_and_region(), (provider, region));
        }
        for bucket in [
            "my-backups",
            "s3://my-backups",
            "https://s3.eu-west-2.amazonaws.com",
            "https://s3.eu-west-2.amazonaws.com/",
            "https://s3.eu-west-2.amazonaws.com/my-backups/shop",
            "https://key:secret@s3.eu-west-2.amazonaws.com/my-backups",
            "https://s3.eu-west-2.amazonaws.com/my backups",
            "https://s3.eu-west-2.amazonaws.com/..",
        ] {
            assert!(!is_bucket(bucket), "{bucket}");
        }
    }

    #[test]
    fn databases_never_share_a_variable() {
        let check = |databases: &str| {
            let text = format!(
                "name = \"my-app\"\nserver = \"203.0.113.10\"\n[web]\ndomain = \"myapp.com\"\n{databases}"
            );
            toml::from_str::<Config>(&text)
                .map_err(|error| error.to_string())
                .and_then(|config| config.check().map_err(|error| error.to_string()))
        };
        for databases in [
            "[postgres]\nversion = \"19\"\n[redis]\nversion = \"8\"",
            "[postgres]\nversion = \"19\"\n[postgres.reports]\nfrom = \"analytics\"",
            "[sqlite]\n[mysql.old]\nversion = \"8.4\"",
        ] {
            assert_eq!(check(databases), Ok(()), "{databases}");
        }
        for (databases, reason) in [
            (
                "[postgres]\nversion = \"19\"\n[sqlite]",
                "both set DATABASE_URL",
            ),
            (
                "[postgres.old]\nversion = \"19\"\n[mysql.old]\nfrom = \"shop\"",
                "both set OLD_DATABASE_URL",
            ),
            ("[postgres]", "either version"),
            (
                "[postgres]\nversion = \"19\"\nfrom = \"shop\"",
                "either version",
            ),
            ("[postgres]\nvresion = \"19\"", "unknown field `vresion`"),
            ("[postgres]\nfrom = \"my-app\"", "which is this app"),
            ("[mysql.old]\nversion = \"8\"", "two numbers"),
        ] {
            let error = check(databases).unwrap_err();
            assert!(error.contains(reason), "{databases}: {error}");
        }
    }

    #[test]
    fn a_mistake_is_shown_on_its_own_line_in_plain_words() {
        for (settings, line, reason) in [
            (
                r#"port = "3000""#,
                r#"port = "3000""#,
                "a number from 1 to 65535",
            ),
            ("port = 0", "port = 0", "a number from 1 to 65535"),
            ("port = 65536", "port = 65536", "a number from 1 to 65535"),
            (
                r#"redirects = "a.com""#,
                r#"redirects = "a.com""#,
                "expected a list",
            ),
            (
                r#"redirects = ["a"]"#,
                r#"redirects = ["a"]"#,
                "a domain looks like",
            ),
            ("[postgres]\nversion = 19", "version = 19", "text in quotes"),
            (
                "[postgres]\nversion = \"new\"",
                "version = \"new\"",
                "a version is numbers",
            ),
            (
                "[redis]\nvresion = \"8\"",
                "vresion = \"8\"",
                "unknown field `vresion`",
            ),
            (
                "[redis.old]\nvresion = \"8\"",
                "vresion = \"8\"",
                "unknown field `vresion`",
            ),
            (
                "[redis.Old]\nversion = \"8\"",
                "[redis.Old]",
                "a name is up to 40",
            ),
            ("[postgres]", "[postgres]", "either version"),
        ] {
            let text = format!(
                "name = \"my-app\"\nserver = \"203.0.113.10\"\n[web]\ndomain = \"myapp.com\"\n{settings}"
            );
            let error = toml::from_str::<Config>(&text).unwrap_err().to_string();
            assert!(error.contains(&format!("| {line}\n")), "{line}: {error}");
            assert!(error.contains(reason), "{line}: {error}");
        }
    }

    #[test]
    fn a_server_without_a_user_is_reached_as_root() {
        let destination = |text: &str| Server(text.into()).ssh_destination();
        assert_eq!(destination("203.0.113.10"), "root@203.0.113.10");
        assert_eq!(destination("ubuntu@203.0.113.10"), "ubuntu@203.0.113.10");
    }
}
