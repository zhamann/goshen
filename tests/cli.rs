use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

fn goshen(folder: &Path, arguments: &[&str], answers: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_goshen"))
        .args(arguments)
        .current_dir(folder)
        .env("PATH", path_with_an_unreachable_server())
        .env("HOME", folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(answers.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn path_with_an_unreachable_server() -> String {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/unreachable");
    format!("{}:{}", fixture.display(), std::env::var("PATH").unwrap())
}

fn assert_refused(output: &Output, reason: &str) {
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(errors.contains(reason), "{errors}");
}

fn repo(files: &[(&str, &str)]) -> TempDir {
    let folder = TempDir::new().unwrap();
    let init = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&folder)
        .status()
        .unwrap();
    assert!(init.success());
    for (name, text) in files {
        fs::write(folder.path().join(name), text).unwrap();
    }
    folder
}

const SETTINGS: &str =
    "name = \"my-app\"\nserver = \"203.0.113.10\"\n\n[web]\ndomain = \"myapp.com\"\n";

const SCHEMA: &str =
    "#:schema https://raw.githubusercontent.com/zhamann/goshen/main/goshen.schema.json\n\n";

#[test]
fn init_asks_again_until_an_answer_works_and_writes_the_file() {
    let folder = TempDir::new().unwrap();
    let output = goshen(
        folder.path(),
        &["init"],
        "My App\nmy-app\nhttps://myapp.com\nmyapp.com\n203.0.113.10\noracle\npostgres redis\n",
    );
    assert_refused(&output, "Can't reach root@203.0.113.10");
    let written = fs::read_to_string(folder.path().join("goshen.toml")).unwrap();
    assert_eq!(
        written,
        format!("{SCHEMA}{SETTINGS}\n[postgres]\nversion = \"19\"\n\n[redis]\nversion = \"8\"\n")
    );
}

#[test]
fn init_keeps_a_file_that_is_already_there() {
    let folder = repo(&[("goshen.toml", SETTINGS)]);
    goshen(
        folder.path(),
        &["init"],
        "other
other.com
203.0.113.20
",
    );
    let kept = fs::read_to_string(folder.path().join("goshen.toml")).unwrap();
    assert_eq!(kept, SETTINGS);
}

#[test]
fn init_takes_every_answer_as_a_flag() {
    let folder = TempDir::new().unwrap();
    let flags = [
        "init",
        "--name",
        "my-app",
        "--domain",
        "myapp.com",
        "--server",
        "203.0.113.10",
    ];
    for _ in 0..2 {
        assert_refused(
            &goshen(folder.path(), &flags, ""),
            "Can't reach root@203.0.113.10",
        );
        let written = fs::read_to_string(folder.path().join("goshen.toml")).unwrap();
        assert_eq!(written, format!("{SCHEMA}{SETTINGS}"));
    }
    let other = goshen(folder.path(), &["init", "--name", "other"], "");
    assert_refused(&other, "already here with other settings");
}

#[test]
fn init_describes_a_database_with_no_website() {
    let folder = TempDir::new().unwrap();
    let flags = [
        "init",
        "--name",
        "analytics",
        "--domain",
        "none",
        "--server",
        "203.0.113.10",
    ];
    assert_refused(&goshen(folder.path(), &flags, ""), "nothing to run");
    assert!(!folder.path().join("goshen.toml").exists());

    let flags = [&flags[..], &["--database", "postgres"]].concat();
    for _ in 0..2 {
        assert_refused(
            &goshen(folder.path(), &flags, ""),
            "Can't reach root@203.0.113.10",
        );
        assert_eq!(
            fs::read_to_string(folder.path().join("goshen.toml")).unwrap(),
            format!(
                "{SCHEMA}name = \"analytics\"\nserver = \"203.0.113.10\"\n\n[postgres]\nversion = \"19\"\n"
            )
        );
    }
    assert_refused(
        &goshen(folder.path(), &["deploy"], ""),
        "Can't reach root@203.0.113.10",
    );
}

#[test]
fn init_with_nobody_to_answer_names_the_missing_flag() {
    let folder = TempDir::new().unwrap();
    let output = goshen(folder.path(), &["init", "--name", "my-app"], "");
    assert_refused(&output, "Pass --domain");
    assert!(!folder.path().join("goshen.toml").exists());
}

#[test]
fn logs_needs_a_part_that_could_exist() {
    let folder = repo(&[("goshen.toml", SETTINGS)]);
    assert_refused(
        &goshen(folder.path(), &["logs"], ""),
        "Can't reach root@203.0.113.10",
    );
    assert_refused(
        &goshen(folder.path(), &["logs", "$(id)"], ""),
        "a part is web",
    );
}

#[test]
fn status_and_logs_say_what_they_need_away_from_an_app() {
    let folder = TempDir::new().unwrap();
    let run = |arguments: &[&str]| goshen(folder.path(), arguments, "");
    assert_refused(&run(&["status"]), "Pass --server");
    assert_refused(&run(&["logs"]), "Pass --app");
    assert_refused(&run(&["logs", "--app", "shop"]), "Pass --server");
    assert_refused(&run(&["logs", "--server", "203.0.113.10"]), "--app");

    let servers = folder.path().join(".config/goshen/servers");
    fs::create_dir_all(servers.parent().unwrap()).unwrap();
    fs::write(&servers, "203.0.113.10\nubuntu@203.0.113.20\n").unwrap();
    let status = run(&["status"]);
    for reason in [
        "Can't reach root@203.0.113.10",
        "Can't reach ubuntu@203.0.113.20",
        "Couldn't show 2 of 2 servers",
    ] {
        assert_refused(&status, reason);
    }
    assert_refused(
        &run(&["logs", "--app", "shop"]),
        "isn't on any server Goshen could reach",
    );
    let chosen = run(&["status", "--server", "203.0.113.30"]);
    assert_refused(&chosen, "Can't reach root@203.0.113.30");
    assert!(!String::from_utf8_lossy(&chosen.stderr).contains("203.0.113.10"));

    fs::write(&servers, "-oProxyCommand=x\n").unwrap();
    assert_refused(&run(&["status"]), "servers has a mistake");
}

#[test]
fn deploy_without_a_file_points_to_init() {
    let folder = TempDir::new().unwrap();
    assert_refused(&goshen(folder.path(), &["deploy"], ""), "Run goshen init");
}

#[test]
fn deploy_refuses_a_setting_it_does_not_know() {
    let settings = format!("{SETTINGS}prot = 3000\n");
    let folder = repo(&[("goshen.toml", &settings), ("Dockerfile", "")]);
    assert_refused(
        &goshen(folder.path(), &["deploy"], ""),
        "unknown field `prot`",
    );
}

#[test]
fn deploy_refuses_secrets_git_does_not_ignore() {
    let folder = repo(&[
        ("goshen.toml", SETTINGS),
        ("Dockerfile", ""),
        (".env.production", "KEY=value"),
    ]);
    assert_refused(
        &goshen(folder.path(), &["deploy"], ""),
        "Add it to .gitignore",
    );
}

#[test]
fn deploy_needs_a_dockerfile() {
    let folder = repo(&[("goshen.toml", SETTINGS)]);
    assert_refused(&goshen(folder.path(), &["deploy"], ""), "no Dockerfile");
}

#[test]
fn deploy_runs_an_image_without_a_dockerfile_or_a_repo() {
    let folder = TempDir::new().unwrap();
    let write = |name: &str, text: &str| fs::write(folder.path().join(name), text).unwrap();
    let image = format!("{SETTINGS}image = \"nginx:1.31\"\n");
    write("goshen.toml", &image);
    assert_refused(
        &goshen(folder.path(), &["deploy"], ""),
        "Can't reach root@203.0.113.10",
    );
    write("goshen.toml", &format!("{image}context = \"..\"\n"));
    assert_refused(
        &goshen(folder.path(), &["deploy"], ""),
        "Goshen builds nothing",
    );

    let repo = repo(&[("goshen.toml", &image), (".env.production", "KEY=value")]);
    assert_refused(
        &goshen(repo.path(), &["deploy"], ""),
        "Add it to .gitignore",
    );
}

#[test]
fn deploy_runs_workers_without_a_website_but_needs_one_or_the_other() {
    let server = "name = \"my-app\"\nserver = \"203.0.113.10\"\n";
    for (parts, reason) in [
        (
            "[workers]\nbot = \"./bot\"\n",
            "Can't reach root@203.0.113.10",
        ),
        ("", "nothing to run"),
        ("[workers]\n", "nothing to run"),
        ("[postgres]\nfrom = \"shop\"\n", "nothing to run"),
        ("[workers]\nbot = \" \"\n", "needs a command"),
        ("[workers]\nbot = \"a\\nb\"\n", "needs a command"),
        ("[workers]\n\"../bot\" = \"./bot\"\n", "a name is up to 40"),
    ] {
        let folder = repo(&[
            ("goshen.toml", &format!("{server}{parts}")),
            ("Dockerfile", ""),
        ]);
        assert_refused(&goshen(folder.path(), &["deploy"], ""), reason);
    }
}

#[test]
fn deploy_refuses_storage_where_sqlite_already_is() {
    let settings = format!("{SETTINGS}storage = \"/data\"\n\n[sqlite]\n");
    let folder = repo(&[("goshen.toml", &settings), ("Dockerfile", "")]);
    assert_refused(
        &goshen(folder.path(), &["deploy"], ""),
        "[sqlite] already keeps /data",
    );
}

#[test]
fn deploy_refuses_build_values_docker_would_misread() {
    for (value, reason) in [
        ("\"--file\" = \"x\"", "variable's name"),
        ("KEY = \"a\\nb\"", "one line"),
    ] {
        let settings = format!("{SETTINGS}\n[web.build]\n{value}\n");
        let folder = repo(&[("goshen.toml", &settings), ("Dockerfile", "")]);
        assert_refused(&goshen(folder.path(), &["deploy"], ""), reason);
    }
}

#[test]
fn deploy_only_builds_from_a_folder_around_the_app() {
    for (context, reason) in [
        ("shared", "a folder this one is inside"),
        ("../none", "no folder at ../none"),
    ] {
        let settings = format!("{SETTINGS}context = \"{context}\"\n");
        let folder = repo(&[("goshen.toml", &settings), ("Dockerfile", "")]);
        fs::create_dir(folder.path().join("shared")).unwrap();
        assert_refused(&goshen(folder.path(), &["deploy"], ""), reason);
    }
}

#[test]
fn deploy_refuses_a_variable_that_goshen_sets() {
    let folder = repo(&[
        ("goshen.toml", &format!("{SETTINGS}\n[sqlite]\n")),
        ("Dockerfile", ""),
        (".gitignore", ".env*"),
        (".env.production", "DATABASE_URL=file:mine.db"),
    ]);
    assert_refused(
        &goshen(folder.path(), &["deploy"], ""),
        ".env.production sets DATABASE_URL",
    );
    let settings = format!("{SETTINGS}\n[postgres.reports]\nfrom = \"analytics\"\n");
    fs::write(folder.path().join("goshen.toml"), settings).unwrap();
    fs::write(
        folder.path().join(".env.production"),
        "REPORTS_DATABASE_URL=x",
    )
    .unwrap();
    assert_refused(
        &goshen(folder.path(), &["deploy"], ""),
        ".env.production sets REPORTS_DATABASE_URL",
    );
}

#[test]
fn deploy_refuses_a_domain_that_redirects_to_itself() {
    let settings = format!("{SETTINGS}redirects = [\"www.myapp.com\", \"myapp.com\"]\n");
    let folder = repo(&[("goshen.toml", &settings), ("Dockerfile", "")]);
    assert_refused(
        &goshen(folder.path(), &["deploy"], ""),
        "myapp.com is listed twice",
    );
}

#[test]
fn backups_need_something_to_copy_and_a_key_git_ignores() {
    let bucket = "[backups]\nbucket = \"https://s3.us-east-1.amazonaws.com/my-backups\"\n";
    let refuse = |settings: &str, ignored: &str, key: &str, reason: &str| {
        let folder = repo(&[
            ("goshen.toml", &format!("{SETTINGS}\n{settings}")),
            ("Dockerfile", ""),
            (".gitignore", ignored),
            (".env.backups", key),
        ]);
        for command in ["backup", "deploy"] {
            assert_refused(&goshen(folder.path(), &[command], ""), reason);
        }
    };
    let key = "ACCESS_KEY_ID=a\nSECRET_ACCESS_KEY=b\n";
    let sqlite = format!("[sqlite]\n{bucket}");
    refuse(&sqlite, ".env*", key, "Can't reach root@203.0.113.10");
    refuse(&sqlite, "", key, "Git doesn't ignore .env.backups");
    refuse(
        &sqlite,
        ".env*",
        "ACCESS_KEY_ID=a",
        "needs SECRET_ACCESS_KEY",
    );
    refuse(&sqlite, ".env*", "KEY=a", "sets KEY, but it's only for");
    for nothing in [
        "",
        "[redis]\nversion = \"8\"\n",
        "[postgres]\nfrom = \"shop\"\n",
    ] {
        refuse(
            &format!("{nothing}{bucket}"),
            ".env*",
            key,
            "nothing of my-app's to back up",
        );
    }
    refuse(
        "[sqlite]\n[backups]\nbucket = \"my-backups\"\n",
        ".env*",
        key,
        "a bucket is its storage service's address",
    );
}
