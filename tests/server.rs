use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use tempfile::TempDir;

const SITE: &str = "FROM busybox:1.38.0-musl
COPY version /version
CMD mkdir -p /www && printf '%s|%s' \"$(cat /version)\" \"$SECRET\" > /www/index.html && exec httpd -f -p \"$PORT\" -h /www
";
const OLD_PROXY: &str = "caddy:2.11.8-alpine";
const SECRET: &str = "pa$$ \"quoted\" `x`\nsecond line";

struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        drop(
            Command::new("docker")
                .args(["rm", "--force", "--volumes", &self.0])
                .output(),
        );
    }
}

struct Server {
    container: Container,
    files: TempDir,
}

impl Server {
    fn start() -> Self {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/server");
        let container = docker(
            "run --detach --privileged --network goshen-test --publish 127.0.0.1::22 --publish 127.0.0.1::443 goshen-test-server",
        );
        let server = Self {
            container: Container(container),
            files: TempDir::new().unwrap(),
        };
        server.accept_key(&fixture);
        server
    }

    fn accept_key(&self, fixture: &Path) {
        let folder = self.files.path();
        let key = folder.join("key");
        output(
            "ssh-keygen",
            &["-q", "-t", "ed25519", "-N", "", "-f", key.to_str().unwrap()],
        );
        let public = fs::read_to_string(folder.join("key.pub")).unwrap();
        self.shell(&format!(
            "umask 022; install -d -m 700 -o admin -g admin /home/admin/.ssh && echo '{}' > /home/admin/.ssh/authorized_keys && until ss -Hltn 'sport = :22' | grep -q .; do sleep 0.2; done",
            public.trim()
        ));
        fs::write(
            folder.join("config"),
            format!(
                "Host *\n  HostName 127.0.0.1\n  Port {}\n  IdentityFile {}\n  IdentitiesOnly yes\n  StrictHostKeyChecking no\n  UserKnownHostsFile /dev/null\n  LogLevel ERROR\n",
                self.port(22),
                key.display()
            ),
        )
        .unwrap();
        fs::create_dir(folder.join("bin")).unwrap();
        for program in ["ssh", "gh"] {
            let copy = folder.join("bin").join(program);
            fs::copy(fixture.join(program), &copy).unwrap();
            fs::set_permissions(copy, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn port(&self, inside: u16) -> String {
        let address = docker(&format!("port {} {inside}", self.container.0));
        address.rsplit_once(':').unwrap().1.to_owned()
    }

    fn shell(&self, script: &str) -> String {
        run_in(&self.container, "bash", script)
    }

    fn goshen(&self, arguments: &[&str], app: &App, answers: &str) -> Output {
        self.goshen_with(arguments, app, answers, &[])
    }

    fn goshen_with(
        &self,
        arguments: &[&str],
        app: &App,
        answers: &str,
        variables: &[(&str, &str)],
    ) -> Output {
        let mut child = self.start_goshen(arguments, app, variables);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(answers.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn goshen_in_a_terminal(&self, arguments: &[&str], app: &App, typed: &str) -> Output {
        const END_OF_INPUT: &str = "\u{4}";
        let mut keyboard = File::from(openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap());
        grantpt(&keyboard).unwrap();
        unlockpt(&keyboard).unwrap();
        let name = ptsname(&keyboard, Vec::new()).unwrap();
        let terminal = File::options()
            .read(true)
            .write(true)
            .open(name.to_str().unwrap())
            .unwrap();
        keyboard
            .write_all(format!("{typed}{END_OF_INPUT}").as_bytes())
            .unwrap();
        self.command(arguments, app)
            .stdin(terminal)
            .output()
            .unwrap()
    }

    fn start_goshen(&self, arguments: &[&str], app: &App, variables: &[(&str, &str)]) -> Child {
        self.command(arguments, app)
            .envs(variables.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn command(&self, arguments: &[&str], app: &App) -> Command {
        let path = std::env::var("PATH").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_goshen"));
        command
            .args(arguments)
            .current_dir(&app.folder)
            .env(
                "PATH",
                format!("{}:{path}", self.files.path().join("bin").display()),
            )
            .env("HOME", self.files.path())
            .env("GOSHEN_TEST_SSH_CONFIG", self.files.path().join("config"))
            .env("GOSHEN_TEST_SECRET", self.files.path().join("secret"));
        command
    }

    fn init(&self, app: &App, answers: &str) -> Output {
        self.goshen(&["init"], app, answers)
    }

    fn deploy(&self, app: &App, answers: &str) -> Output {
        self.goshen(&["deploy"], app, answers)
    }

    fn deploy_in_a_terminal(&self, app: &App, typed: &str) -> Output {
        self.goshen_in_a_terminal(&["deploy"], app, typed)
    }

    fn deploy_from_github(&self, app: &App) -> Output {
        let secret = self.secret();
        self.goshen_with(&["deploy"], app, "", &[("GOSHEN_DEPLOY_KEY", &secret)])
    }

    fn secret(&self) -> String {
        fs::read_to_string(self.files.path().join("secret")).unwrap()
    }

    fn send_with_deploy_key(&self, request: &str, archive: &[u8]) -> Output {
        let secret: toml::Table = self.secret().parse().unwrap();
        let key = self.files.path().join("deploy-key");
        fs::write(&key, secret["private_key"].as_str().unwrap()).unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        let mut child = Command::new("ssh")
            .args(["-F", "none", "-o", "IdentitiesOnly=yes"])
            .args(["-o", "IdentityAgent=none", "-o", "BatchMode=yes"])
            .args(["-o", "StrictHostKeyChecking=no"])
            .args(["-o", "UserKnownHostsFile=/dev/null", "-i"])
            .arg(key)
            .args(["-p", &self.port(22), "admin@127.0.0.1", request])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdin.take().unwrap().write_all(archive));
        child.wait_with_output().unwrap()
    }

    fn known_servers(&self) -> PathBuf {
        self.files.path().join(".config/goshen/servers")
    }

    fn can_also_reach(&self, name: &str, other: &Self) {
        let config = self.files.path().join("config");
        let hosts = fs::read_to_string(&config).unwrap();
        let host = format!(
            "Host {name}\n  Port {}\n  IdentityFile {}\n",
            other.port(22),
            other.files.path().join("key").display()
        );
        fs::write(config, host + &hosts).unwrap();
    }

    fn visit(&self, domain: &str) -> String {
        self.request(domain, "/", &["--fail"])
    }

    fn redirect_from(&self, domain: &str, path: &str) -> String {
        self.request(
            domain,
            path,
            &["--write-out", "%{http_code} %{redirect_url}"],
        )
    }

    fn request(&self, domain: &str, path: &str, options: &[&str]) -> String {
        let port = self.port(443);
        let resolve = format!("{domain}:{port}:127.0.0.1");
        let url = format!("https://{domain}:{port}{path}");
        output(
            "curl",
            &[
                options,
                &["--silent", "--show-error", "--insecure"],
                &["--retry", "20", "--retry-delay", "1", "--retry-all-errors"],
                &["--resolve", &resolve, &url],
            ]
            .concat(),
        )
    }
}

struct App {
    repo: TempDir,
    folder: PathBuf,
}

impl App {
    fn new(name: &str, domain: &str) -> Self {
        Self::in_folder("", name, domain)
    }

    fn in_folder(place: &str, name: &str, domain: &str) -> Self {
        let repo = TempDir::new().unwrap();
        output("git", &["init", "--quiet", repo.path().to_str().unwrap()]);
        let folder = repo.path().join(place);
        fs::create_dir_all(&folder).unwrap();
        let app = Self { repo, folder };
        app.write(
            "goshen.toml",
            &format!(
                "name = \"{name}\"\nserver = \"admin@server\"\n\n[web]\ndomain = \"{domain}\"\n"
            ),
        );
        app.write(".gitignore", ".env*\n");
        app.write("Dockerfile", SITE);
        app.write("version", "one");
        app
    }

    fn redirect_from(&self, domains: &str) {
        let settings = fs::read_to_string(self.folder.join("goshen.toml")).unwrap();
        self.write(
            "goshen.toml",
            &format!("{settings}redirects = [{domains}]\n"),
        );
    }

    fn counter(databases: &str) -> Self {
        let app = Self::new("counter", "counter.goshen.internal");
        app.write("Dockerfile", include_str!("counter/Dockerfile"));
        app.write("count", include_str!("counter/count"));
        app.set_databases(databases);
        app
    }

    fn set_databases(&self, databases: &str) {
        self.set("migrate = \"sh /count migrate\"", databases);
    }

    fn set(&self, web: &str, databases: &str) {
        self.write(
            "goshen.toml",
            &format!("name = \"counter\"\nserver = \"admin@server\"\n\n[web]\ndomain = \"counter.goshen.internal\"\n{web}\n\n{databases}"),
        );
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.folder.join(name), text).unwrap();
    }
}

fn docker(command: &str) -> String {
    output("docker", &command.split(' ').collect::<Vec<_>>())
}

fn run_in(Container(container): &Container, shell: &str, script: &str) -> String {
    let command = ["exec", container, "timeout", "20", shell, "-ec", script];
    output("docker", &command)
}

fn output(program: &str, arguments: &[&str]) -> String {
    let output = Command::new(program).args(arguments).output().unwrap();
    assert!(
        output.status.success(),
        "{program} {arguments:?}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn assert_succeeded(output: &Output) {
    assert!(output.status.success(), "{}", everything(output));
}

fn assert_refused(output: &Output, reason: &str) {
    assert!(!output.status.success());
    assert!(
        everything(output).contains(reason),
        "{}",
        everything(output)
    );
}

fn everything(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn a_server_is_left_alone_until_it_fits_and_someone_agrees() {
    let server = Server::start();
    let shop = App::new("shop", "shop.goshen.internal");

    server.shell("systemd-run --quiet --unit busy perl -e 'socket(WEB, 2, 1, 0); bind(WEB, pack(q(Snx12), 2, 80)) or die; listen(WEB, 1); sleep'; until ss -Hltn 'sport = :80' | grep -q .; do sleep 0.2; done");
    assert_refused(
        &server.init(&shop, "y\n"),
        "already uses port 80 or 443 for perl",
    );
    server.shell("systemctl stop busy");

    assert_refused(&server.init(&shop, "n\n"), "The server wasn't changed");
    assert_refused(&server.init(&shop, ""), "Pass --yes");
    assert_refused(&server.deploy(&shop, ""), "Run goshen init first");
    assert_eq!(server.shell("command -v docker || true"), "");
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn a_blank_server_runs_apps_and_keeps_them_up() {
    let server = Server::start();
    let shop = App::new("shop", "shop.goshen.internal");
    shop.write(
        ".env.production",
        "SECRET='pa$$ \"quoted\" `x`\nsecond line'\n",
    );

    shop.redirect_from("\"www.shop.goshen.internal\"");

    assert_succeeded(&server.goshen(&["init", "--yes"], &shop, ""));
    assert_succeeded(&server.init(&shop, ""));
    assert_succeeded(&server.deploy(&shop, ""));
    assert_eq!(
        server.visit("shop.goshen.internal"),
        format!("one|{SECRET}")
    );

    assert_eq!(
        server.redirect_from("www.shop.goshen.internal", "/a?b=c"),
        "301 https://shop.goshen.internal/a?b=c"
    );

    let blog = App::new("blog", "shop.goshen.internal");
    assert_refused(&server.deploy(&blog, ""), "already belongs to shop");
    let blog = App::new("blog", "www.shop.goshen.internal");
    assert_refused(&server.deploy(&blog, ""), "already belongs to shop");
    let blog = App::new("blog", "blog.goshen.internal");
    assert_succeeded(&server.deploy(&blog, ""));
    assert_eq!(server.visit("blog.goshen.internal"), "one|");

    shop.write("version", "two");
    shop.write("Dockerfile", "FROM busybox:1.38.0-musl\nRUN exit 1\n");
    assert_refused(&server.deploy(&shop, ""), "The build failed");
    shop.write(
        "Dockerfile",
        "FROM busybox:1.38.0-musl\nCMD echo no database; exit 1\n",
    );
    let crash = server.deploy(&shop, "");
    assert_refused(&crash, "stopped right after it started");
    assert_refused(&crash, "no database");
    assert_eq!(
        server.visit("shop.goshen.internal"),
        format!("one|{SECRET}")
    );

    shop.write("Dockerfile", SITE);
    fs::remove_file(shop.folder.join(".env.production")).unwrap();
    assert_succeeded(&server.deploy(&shop, ""));
    assert_eq!(
        server.visit("shop.goshen.internal"),
        format!("two|{SECRET}")
    );
    let fetched = server.goshen(&["variables"], &shop, "");
    assert_succeeded(&fetched);
    assert!(!everything(&fetched).contains("quoted"));
    assert_refused(&server.goshen(&["variables"], &shop, ""), "Can't write");
    assert_succeeded(&server.deploy(&shop, ""));
    assert_eq!(
        server.visit("shop.goshen.internal"),
        format!("two|{SECRET}")
    );
    shop.write(".env.production", "OTHER=new\n");
    for piped in ["", "y\n"] {
        assert_refused(&server.deploy(&shop, piped), "doesn't have SECRET");
    }
    assert_refused(
        &server.deploy_in_a_terminal(&shop, "n\n"),
        "Nothing was changed",
    );
    assert_eq!(
        server.visit("shop.goshen.internal"),
        format!("two|{SECRET}")
    );
    shop.write(".env.production", "");
    assert_succeeded(&server.deploy_in_a_terminal(&shop, "y\n"));
    assert_eq!(server.visit("shop.goshen.internal"), "two|");
    assert_eq!(server.visit("blog.goshen.internal"), "one|");

    let renamed = App::new("shop", "store.goshen.internal");
    renamed.write(".env.production", "");
    assert_refused(&server.deploy(&renamed, "n\n"), "Nothing was changed");
    assert_succeeded(&server.deploy(&renamed, "y\n"));
    assert_eq!(server.visit("store.goshen.internal"), "one|");

    let count = |command: &str| server.shell(&format!("docker {command} | wc -l"));
    assert_eq!(
        count("ps --all --quiet --filter label=goshen.app=shop"),
        "1"
    );
    assert_eq!(count("image ls --quiet goshen/shop"), "1");
    assert_eq!(server.shell("find /var/lib/goshen -name 'release.*'"), "");
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn a_deploy_from_a_computer_updates_the_proxy_or_leaves_it_running() {
    let server = Server::start();
    let shop = App::new("shop", "shop.goshen.internal");
    let proxy = || server.shell("docker inspect --format '{{.Config.Image}}' goshen-proxy");
    let containers = || server.shell("docker ps --all --quiet | wc -l");
    let status = || everything(&server.goshen(&["status"], &shop, ""));
    assert_succeeded(&server.goshen(&["init", "--yes"], &shop, ""));
    assert_succeeded(&server.goshen(&["connect"], &shop, ""));
    let current = proxy();
    let go_back = || {
        server.shell(&format!(
            "docker pull --quiet {OLD_PROXY} && docker stop --time 1 goshen-proxy && docker rm goshen-proxy && docker run --detach --name goshen-proxy --publish 80:80 --publish 443:443 --volume /var/lib/goshen/proxy:/etc/caddy:ro --volume goshen-proxy-data:/data {OLD_PROXY}"
        ));
    };
    go_back();
    assert!(status().contains("goshen deploy will update it"));

    assert_succeeded(&server.deploy_from_github(&shop));
    assert_eq!(proxy(), OLD_PROXY);
    let updated = server.deploy(&shop, "");
    assert_succeeded(&updated);
    assert!(everything(&updated).contains("Updating the proxy"));
    assert_eq!(proxy(), current);
    assert_eq!(server.visit("shop.goshen.internal"), "one|");
    assert_eq!(containers(), "2");
    assert!(!status().contains("goshen deploy will update it"));
    assert!(!everything(&server.deploy(&shop, "")).contains("Updating the proxy"));

    go_back();
    server.shell("docker network connect goshen-shop goshen-proxy && sed -i '1i {\\nadmin off\\n}' /var/lib/goshen/proxy/Caddyfile");
    shop.write("version", "two");
    let refused = server.deploy(&shop, "");
    assert_refused(&refused, "the old one is back");
    assert_refused(&refused, "shop is live, but");
    assert_eq!(proxy(), OLD_PROXY);
    assert_eq!(server.visit("shop.goshen.internal"), "two|");
    assert_eq!(containers(), "2");
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn github_can_deploy_its_own_app_and_nothing_else() {
    let server = Server::start();
    let shop = App::new("shop", "shop.goshen.internal");
    shop.write(".env.production", "SECRET=kept\n");
    assert_refused(
        &server.goshen(&["connect"], &shop, ""),
        "Run goshen init first",
    );
    assert_succeeded(&server.goshen(&["init", "--yes"], &shop, ""));
    assert_succeeded(&server.deploy(&shop, ""));

    assert_succeeded(&server.goshen(&["connect"], &shop, ""));
    let workflow = fs::read_to_string(shop.folder.join(".github/workflows/deploy.yml"));
    assert!(workflow.unwrap().contains(concat!(
        "npm install --global goshen@",
        env!("CARGO_PKG_VERSION")
    )));
    let replaced = server.secret();
    let again = server.goshen(&["connect"], &shop, "");
    assert_succeeded(&again);
    assert!(everything(&again).contains("Kept .github/workflows/deploy.yml"));
    assert_ne!(server.secret(), replaced);
    assert_eq!(
        server.shell("grep -c goshen-deploy-shop /home/admin/.ssh/authorized_keys"),
        "1"
    );
    assert_succeeded(&server.goshen(&["init"], &shop, ""));

    let checkout = App::new("shop", "shop.goshen.internal");
    checkout.write("version", "two");
    let pushed = server.deploy_from_github(&checkout);
    assert_succeeded(&pushed);
    assert!(!everything(&pushed).contains("kept"));
    assert_eq!(server.visit("shop.goshen.internal"), "two|kept");

    checkout.write(".env.production", "SECRET=changed\n");
    assert_refused(&server.deploy_from_github(&checkout), "from your computer");
    let blog = App::new("blog", "blog.goshen.internal");
    assert_refused(&server.deploy_from_github(&blog), "This key deploys shop");
    let moved = App::new("shop", "store.goshen.internal");
    assert_refused(&server.deploy_from_github(&moved), "in a terminal");

    let release = |domain: &str, port: &str, databases: &str, removals: &str| {
        format!(
            "release\x1f{domain}\x1f{port}\x1f\x1f{databases}\x1f{removals}\x1f\x1fDockerfile\x1f\x1f\x1f\x1f\x1f"
        )
    };
    let shop_domain = "shop.goshen.internal";
    for request in [
        "id".to_owned(),
        "inspect; id".to_owned(),
        "$(id)\"; id; \"".to_owned(),
        release(shop_domain, "80\n}\nevil.com {", "", ""),
        release("shop.goshen.internal {\n", "", "", ""),
        release("../blog", "", "", ""),
        release(shop_domain, "", "postgres 19 ../../blog", ""),
        release(shop_domain, "", "evil/image 1 1", ""),
        release(shop_domain, "", "", "postgres 19 delete"),
        release(shop_domain, "", "", "").replace("Dockerfile\x1f", "Dockerfile\x1f--privileged"),
        release(shop_domain, "", "", "").replace("Dockerfile\x1f\x1f", "Dockerfile\x1f\x1f/a:/b"),
        release(shop_domain, "", "", "")
            .replace("Dockerfile\x1f\x1f\x1f", "Dockerfile\x1f\x1f\x1f../blog id"),
        release("", "", "", ""),
        release(shop_domain, "", "", "").replace(
            "Dockerfile\x1f\x1f\x1f\x1f",
            "Dockerfile\x1f\x1f\x1f\x1fpostgres ../blog",
        ),
    ] {
        let answer = server.send_with_deploy_key(&request, &[]);
        assert_refused(&answer, "This key can only deploy shop");
        assert!(!everything(&answer).contains("uid="), "{request}");
    }
    let outside = release(shop_domain, "", "", "").replace("Dockerfile", "../../../deploy.lock");
    assert_refused(
        &server.send_with_deploy_key(&outside, &trapped_archive("true")),
        "links to something outside",
    );
    for (trap, reason) in [
        (
            "rm source/Dockerfile && ln -s /etc/shadow source/Dockerfile",
            "Dockerfile links to something outside",
        ),
        (
            "rm -r source && ln -s /var/lib/goshen source",
            "Dockerfile links to something outside",
        ),
        (
            "ln -s /etc/shadow variables",
            "can't change shop's variables",
        ),
        (
            "printf 'LD_PRELOAD=/data/evil.so' > variables",
            "can't change shop's variables",
        ),
    ] {
        let archive = trapped_archive(trap);
        let answer = server.send_with_deploy_key(&release(shop_domain, "", "", ""), &archive);
        assert_refused(&answer, reason);
        assert!(!everything(&answer).contains("root:"), "{trap}");
    }
    server.shell("echo 'echo proxy=running' > /var/lib/goshen/apps/shop/github/inspect");
    assert_refused(
        &server.deploy_from_github(&App::new("shop", shop_domain)),
        "Run goshen connect",
    );
    assert_eq!(server.visit("shop.goshen.internal"), "two|kept");
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn an_app_can_share_its_repo_and_build_from_all_of_it() {
    let server = Server::start();
    let shop = App::in_folder("apps/shop", "shop", "shop.goshen.internal");
    let settings = fs::read_to_string(shop.folder.join("goshen.toml")).unwrap();
    shop.write(
        "goshen.toml",
        &format!("{settings}context = \"../..\"\n\n[web.build]\nGREETING = \"hi there, $you\"\n"),
    );
    shop.write(".env.production", "SECRET=kept\n");
    shop.write(
        "Dockerfile",
        &SITE.replace(
            "COPY version /version",
            "ARG GREETING\nCOPY shared/version /shared\nRUN printf '%s %s' \"$GREETING\" \"$(cat /shared)\" > /version",
        ),
    );
    fs::remove_file(shop.folder.join("version")).unwrap();
    let shared = shop.repo.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::write(shared.join("version"), "one").unwrap();

    assert_succeeded(&server.goshen(&["init", "--yes"], &shop, ""));
    assert_succeeded(&server.deploy(&shop, ""));
    assert_eq!(
        server.visit("shop.goshen.internal"),
        "hi there, $you one|kept"
    );

    assert_succeeded(&server.goshen(&["connect"], &shop, ""));
    let workflow = shop.repo.path().join(".github/workflows/deploy-shop.yml");
    let workflow = fs::read_to_string(workflow).unwrap();
    assert!(workflow.contains("working-directory: apps/shop/"));
    assert!(workflow.contains("secrets.GOSHEN_DEPLOY_KEY_SHOP }}"));
    assert!(!workflow.contains("paths:"));
    assert!(!workflow.replace("${{", "").contains('$'));

    fs::write(shared.join("version"), "two").unwrap();
    fs::remove_file(shop.folder.join(".env.production")).unwrap();
    fs::remove_file(server.known_servers()).unwrap();
    assert_succeeded(&server.deploy_from_github(&shop));
    assert!(!server.known_servers().exists());
    assert_eq!(
        server.visit("shop.goshen.internal"),
        "hi there, $you two|kept"
    );
}

const WORKERS: &str = "FROM busybox:1.38.0-musl
COPY version /version
RUN mkdir /files && chown nobody /files
USER nobody
HEALTHCHECK --interval=1s --retries=1 CMD false
CMD mkdir -p /tmp/www && cp /version /tmp/www/index.html && ln -s /files /tmp/www/files && exec httpd -f -p \"$PORT\" -h /tmp/www
";
const JOB: &str = "echo working && echo $(cat /version) started >> /files/log && sh -c 'trap \"sleep 1; echo $(cat /version) finished >> /files/log; exit\" TERM; while :; do sleep 0.2; done' && true";

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn workers_and_storage_go_live_with_the_website() {
    let server = Server::start();
    let shop = App::new("shop", "shop.goshen.internal");
    let set = |storage: &str, job: &str| {
        shop.write(
            "goshen.toml",
            &format!("name = \"shop\"\nserver = \"admin@server\"\n\n[web]\ndomain = \"shop.goshen.internal\"\n{storage}\n\n[workers]\njob = '''{job}'''\n"),
        );
    };
    let log = || server.request("shop.goshen.internal", "/files/log", &["--fail"]);
    let running = || {
        server.shell("docker ps --filter label=goshen.app=shop --format '{{.Label \"goshen.role\"}} {{.Status}}' | sort")
    };
    let stored = "storage = \"/files\"";
    shop.write("Dockerfile", WORKERS);
    set(stored, JOB);
    assert_succeeded(&server.goshen(&["init", "--yes"], &shop, ""));
    assert_succeeded(&server.deploy(&shop, ""));
    assert_eq!(server.visit("shop.goshen.internal"), "one");
    assert_eq!(log(), "one started");
    let status = running();
    assert_eq!(status.lines().count(), 2, "{status}");
    assert!(
        status
            .lines()
            .any(|line| line.starts_with("worker Up") && !line.contains("health")),
        "{status}"
    );

    shop.write("version", "two");
    assert_succeeded(&server.deploy(&shop, ""));
    assert_eq!(server.visit("shop.goshen.internal"), "two");
    assert_eq!(log(), "one started\none finished\ntwo started");
    assert_eq!(running().lines().count(), 2);

    let logs = everything(&server.goshen(&["logs"], &shop, ""));
    assert!(logs.contains("Z job | working"), "{logs}");
    let logs = everything(&server.goshen(&["logs", "job"], &shop, ""));
    assert!(logs.contains("Z working"), "{logs}");

    shop.write("version", "three");
    set(stored, "echo no queue; exit 1");
    let crash = server.deploy(&shop, "");
    assert_refused(&crash, "The job worker stopped right after it started");
    assert_refused(&crash, "no queue");
    assert_eq!(server.visit("shop.goshen.internal"), "two");
    assert_eq!(running().lines().count(), 2);

    let guide = guide_commands_for("shop", "## Back up");
    server.shell(&guide[1]);
    assert!(
        server
            .shell("tar --list --file /root/shop-storage.tar.gz")
            .contains("./log")
    );
    assert_eq!(running().lines().count(), 2);

    set("", JOB);
    assert_refused(&server.deploy(&shop, ""), "Pass --keep-data");
    let kept = server.goshen(&["deploy", "--keep-data"], &shop, "");
    assert_succeeded(&kept);
    assert!(everything(&kept).contains("docker volume rm goshen-shop-storage-1"));
    set(stored, JOB);
    assert_succeeded(&server.deploy(&shop, ""));
    assert!(log().starts_with("one started\none finished\ntwo started"));
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn an_app_can_be_workers_alone_or_a_published_image() {
    let server = Server::start();
    let bot = App::new("bot", "bot.goshen.internal");
    let workers = "name = \"bot\"\nserver = \"admin@server\"\n\n[workers]\nchat = \"echo $(cat /version) && sleep 1000\"\n";
    let logs = || {
        server.shell("docker logs $(docker ps --quiet --filter label=goshen.app=bot --filter label=goshen.role=worker)")
    };
    bot.write("goshen.toml", workers);
    assert_succeeded(&server.goshen(&["init", "--yes"], &bot, ""));
    assert_succeeded(&server.deploy(&bot, ""));
    assert_eq!(logs(), "one");
    assert_refused(
        &server.goshen(&["logs", "web"], &bot, ""),
        "Choose from: chat.",
    );
    let mut following = server.start_goshen(&["logs", "--follow"], &bot, &[]);
    let mut line = String::new();
    BufReader::new(following.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(line.ends_with("Z one\n"), "{line}");
    assert_eq!(server.shell("pgrep --count --exact docker"), "1");
    output("pkill", &["-P", &following.id().to_string()]);
    following.wait().unwrap();
    server.shell("while pgrep --exact docker; do sleep 0.2; done");
    bot.write("version", "two");
    assert_succeeded(&server.goshen(&["connect"], &bot, ""));
    assert_succeeded(&server.deploy_from_github(&bot));
    assert_eq!(logs(), "two");

    let page = App::new("page", "page.goshen.internal");
    fs::remove_dir_all(page.folder.join(".git")).unwrap();
    fs::remove_file(page.folder.join("Dockerfile")).unwrap();
    let settings = fs::read_to_string(page.folder.join("goshen.toml")).unwrap();
    page.write(
        "goshen.toml",
        &format!("{settings}image = \"caddy:2.11.9-alpine\"\nport = 80\n"),
    );
    assert_succeeded(&server.deploy(&page, ""));
    assert!(server.visit("page.goshen.internal").contains("Caddy"));
    assert_eq!(logs(), "two");

    let leave = |image: &str| {
        assert_succeeded(&server.goshen_in_a_terminal(&["delete"], &page, "y\n"));
        server.shell(&format!("docker image ls --quiet {image}"))
    };
    assert_ne!(leave("caddy:2.11.9-alpine"), "");
    page.write(
        "goshen.toml",
        &format!("{settings}image = \"{OLD_PROXY}\"\nport = 80\n"),
    );
    server.shell(&format!("docker pull --quiet {OLD_PROXY}"));
    assert_succeeded(&server.deploy(&page, ""));
    assert_eq!(leave(OLD_PROXY), "");

    let website = App::new("bot", "bot.goshen.internal");
    assert_refused(&server.deploy(&website, "n\n"), "with no website");
    assert_succeeded(&server.deploy(&website, "y\n"));
    assert_eq!(server.visit("bot.goshen.internal"), "one|");
    assert_refused(&server.deploy(&bot, "n\n"), "take its website down");
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn status_and_logs_work_from_any_folder() {
    let first = Server::start();
    let second = Server::start();
    first.can_also_reach("second", &second);
    let shop = App::new("shop", "shop.goshen.internal");
    let settings = fs::read_to_string(shop.folder.join("goshen.toml")).unwrap();
    shop.write(
        "goshen.toml",
        &format!("{settings}\n[workers]\njob = \"echo from the first && sleep 1000\"\n\n{REDIS}"),
    );
    let blog = App::new("blog", "blog.goshen.internal");
    let moved = App::new("shop", "shop.goshen.internal");
    moved.write(
        "goshen.toml",
        "name = \"shop\"\nserver = \"admin@second\"\n\n[workers]\njob = \"echo from the second && sleep 1000\"\n",
    );
    let elsewhere = App::new("unused", "unused.goshen.internal");
    fs::remove_file(elsewhere.folder.join("goshen.toml")).unwrap();
    let run = |arguments: &[&str], app: &App| {
        let output = first.goshen(arguments, app, "");
        assert_succeeded(&output);
        everything(&output)
    };
    let line = |text: &str, start: &str| {
        text.lines()
            .find(|line| line.trim_start().starts_with(start))
            .unwrap_or_else(|| panic!("no {start} in\n{text}"))
            .to_owned()
    };

    assert_refused(
        &first.goshen(&["status"], &shop, ""),
        "Run goshen init first",
    );
    assert!(!first.known_servers().exists());
    run(&["init", "--yes"], &shop);
    run(&["deploy"], &shop);
    run(&["deploy"], &blog);
    first.shell("docker run --detach --name neighbor busybox:1.38.0-musl sleep 1000");

    let status = run(&["status"], &blog);
    for start in [
        "CPU",
        "Memory",
        "Disk",
        "blog  blog.goshen",
        "shop  shop.goshen",
    ] {
        line(&status, start);
    }
    for start in ["web", "job", "Redis 8", "proxy", "neighbor"] {
        let line = line(&status, start);
        assert!(line.contains('%') && line.contains("  Up "), "{line}");
        assert!(!line.contains("not live"), "{line}");
        assert_eq!(
            line.matches('B').count(),
            if start == "Redis 8" { 2 } else { 1 }
        );
    }

    run(&["init", "--yes"], &moved);
    run(&["deploy"], &moved);
    let known = || fs::read_to_string(first.known_servers()).unwrap();
    assert_eq!(known(), "admin@server\nadmin@second\n");
    let status = run(&["status"], &elsewhere);
    line(&status, "admin@server");
    line(&status, "admin@second");
    assert_eq!(
        status.matches("shop\n").count() + status.matches("shop  ").count(),
        2,
        "{status}"
    );

    run(&["logs", "--app", "blog"], &elsewhere);
    assert_refused(
        &first.goshen(&["logs", "--app", "shop"], &elsewhere, ""),
        "shop is on admin@server and admin@second",
    );
    assert_refused(
        &first.goshen(&["logs", "--app", "shpo"], &elsewhere, ""),
        "shpo isn't on any server",
    );
    let logs = run(
        &["logs", "job", "--app", "shop", "--server", "admin@second"],
        &elsewhere,
    );
    assert!(logs.contains("from the second"), "{logs}");

    run(&["status", "--server", "admin@renamed"], &elsewhere);
    assert_eq!(known(), "admin@second\nadmin@renamed\n");

    run(&["delete", "--keep-data"], &shop);
    let status = run(&["status"], &shop);
    assert!(line(&status, "Redis 8").ends_with("Not in use"), "{status}");
    assert!(run(&["logs", "--app", "shop"], &elsewhere).contains("from the second"));
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn a_deleted_app_leaves_nothing_but_the_data_someone_keeps() {
    let server = Server::start();
    let app = App::counter(POSTGRES_19);
    app.set(
        "migrate = \"sh /count migrate\"\nredirects = [\"www.counter.goshen.internal\"]",
        POSTGRES_19,
    );
    app.write(".env.production", "SECRET=kept\n");
    let neighbor = App::new("counter-two", "two.goshen.internal");
    let delete = |typed: &str| server.goshen_in_a_terminal(&["delete"], &app, typed);
    let left = |command: &str| server.shell(&format!("{command} | grep counter || true"));
    assert_succeeded(&server.goshen(&["init", "--yes"], &app, ""));
    assert_refused(&delete(""), "nothing to delete");
    assert_succeeded(&server.deploy(&app, ""));
    assert_succeeded(&server.deploy(&neighbor, ""));
    assert_succeeded(&server.goshen(&["connect"], &app, ""));
    let secret = server.secret();
    assert_succeeded(&server.goshen(&["connect"], &neighbor, ""));

    for (answers, reason) in [
        ("", "Pass --keep-data"),
        ("cancel\n", "Nothing was changed"),
        ("delete\nconter\n", "nothing was changed"),
    ] {
        assert_refused(&delete(answers), reason);
    }
    assert_refused(
        &server.goshen(&["delete"], &app, "delete\ncounter\n"),
        "takes a person's answer in a terminal",
    );
    assert_eq!(server.visit("counter.goshen.internal"), "1");
    server.redirect_from("www.counter.goshen.internal", "/");
    let domains_with_https =
        || server.shell("docker exec goshen-proxy ls /data/caddy/certificates/local");
    assert_eq!(domains_with_https().lines().count(), 3);

    let kept = delete("keep\n");
    assert_succeeded(&kept);
    for part in [
        "deploy key no longer works",
        "DNS records for counter.goshen.internal www.counter.goshen.internal",
        "starts with GOSHEN_DEPLOY_KEY",
        "still on the server",
    ] {
        assert!(everything(&kept).contains(part), "{part}");
    }
    assert!(!everything(&kept).contains("backups"));
    assert_eq!(domains_with_https(), "two.goshen.internal");
    assert_eq!(server.shell("docker image ls --quiet postgres"), "");
    assert_refused(
        &server.goshen_with(&["deploy"], &app, "", &[("GOSHEN_DEPLOY_KEY", &secret)]),
        "can't be sent with",
    );
    let containers = "docker ps --all --format '{{.Names}}'";
    assert_eq!(left(containers).lines().count(), 1);
    assert_eq!(
        left("docker network ls --format '{{.Name}}'"),
        "goshen-counter-two"
    );
    assert_eq!(
        left("cat /home/admin/.ssh/authorized_keys").lines().count(),
        1
    );
    assert_eq!(server.visit("two.goshen.internal"), "one|");

    fs::remove_file(app.folder.join(".env.production")).unwrap();
    assert_refused(
        &server.goshen_with(&["deploy"], &app, "", &[("GOSHEN_DEPLOY_KEY", &secret)]),
        "Can't deploy to",
    );
    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(server.visit("counter.goshen.internal"), "2");
    assert_succeeded(&delete("delete\ncounter\n"));
    assert_eq!(left("docker volume ls --quiet"), "");
    assert_eq!(
        left("docker image ls --format '{{.Repository}}'"),
        "goshen/counter-two"
    );
    assert_eq!(left("ls /var/lib/goshen/apps"), "counter-two");
    assert_eq!(server.visit("two.goshen.internal"), "one|");
    assert_refused(&delete(""), "nothing to delete");
}

fn trapped_archive(trap: &str) -> Vec<u8> {
    let folder = TempDir::new().unwrap();
    let script = format!(
        "mkdir source && echo 'FROM scratch' > source/Dockerfile && touch complete && {trap} && tar -cf - *"
    );
    let output = Command::new("sh")
        .args(["-ec", &script])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert!(output.status.success());
    output.stdout
}

const POSTGRES_18: &str = "[postgres]\nversion = \"18\"\n";
const POSTGRES_19: &str = "[postgres]\nversion = \"19\"\n";
const BACKUP_STAMPS: &str = "ls /var/lib/systemd/timers | grep goshen || true";
const REDIS: &str = "[redis]\nversion = \"8\"\n";

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn postgres_and_redis_keep_their_data_until_someone_deletes_it() {
    let server = Server::start();
    let app = App::counter(&format!("{POSTGRES_19}{REDIS}"));
    let counts = || server.visit("counter.goshen.internal");
    assert_succeeded(&server.goshen(&["init", "--yes"], &app, ""));

    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "1|1");
    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "2|2");

    let logs = everything(&server.goshen(&["logs", "postgres"], &app, ""));
    assert!(logs.contains("ready to accept connections"), "{logs}");

    let backups = guide_commands("## Back up");
    let backup = backups[0].lines().find(|line| line.contains("postgres"));
    assert!(server.shell(backup.unwrap()).contains("COPY public.starts"));

    app.set_databases(&format!("[postgres]\nversion = \"19.999\"\n\n{REDIS}"));
    assert_refused(&server.deploy(&app, ""), "Check that this version exists");
    assert_eq!(
        server.shell("docker ps --quiet --filter name=goshen-counter-postgres | wc -l"),
        "1"
    );

    app.set("migrate = \"exit 1\"", &format!("{POSTGRES_19}{REDIS}"));
    assert_refused(&server.deploy(&app, ""), "The migration failed");
    assert_eq!(counts(), "2|2");

    app.set_databases(REDIS);
    for piped in ["", "delete\ncounter\n"] {
        assert_refused(&server.deploy(&app, piped), "Pass --keep-data");
    }
    assert_refused(
        &server.deploy_in_a_terminal(&app, "cancel\n"),
        "Nothing was changed",
    );
    assert_eq!(counts(), "2|2");
    let kept = server.goshen(&["deploy", "--keep-data"], &app, "");
    assert_succeeded(&kept);
    assert!(everything(&kept).contains("docker volume rm goshen-counter-postgres-19"));
    assert_eq!(counts(), "none|3");

    app.set_databases(&format!("{POSTGRES_19}{REDIS}"));
    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "3|4");

    app.set_databases(REDIS);
    let delete = |typed: &str| server.deploy_in_a_terminal(&app, &format!("delete\n{typed}\n"));
    assert_refused(&delete("conter"), "nothing was changed");
    assert_eq!(counts(), "3|4");
    assert_succeeded(&delete("counter"));
    assert_eq!(counts(), "none|5");
    assert_eq!(
        server.shell("docker volume ls --quiet --filter label=goshen.app=counter"),
        "goshen-counter-redis-8"
    );
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn the_guide_moves_postgres_data_to_a_new_major_version() {
    let server = Server::start();
    let app = App::counter(POSTGRES_18);
    let counts = || server.visit("counter.goshen.internal");
    assert_succeeded(&server.goshen(&["init", "--yes"], &app, ""));
    assert_succeeded(&server.deploy(&app, ""));
    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "2");

    app.set_databases(POSTGRES_19);
    assert_refused(&server.deploy(&app, ""), "can't move its data to 19");
    assert_eq!(counts(), "2");

    let guide = guide_commands("### Postgres");
    server.shell(&guide[0]);
    assert_succeeded(&server.deploy(&app, ""));
    server.shell(&guide[1]);
    assert_eq!(counts(), "3");
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn mysql_and_sqlite_keep_their_data_and_can_replace_each_other() {
    let server = Server::start();
    let app = App::counter("[mysql]\nversion = \"9.7\"\n");
    let counts = || server.visit("counter.goshen.internal");
    assert_succeeded(&server.goshen(&["init", "--yes"], &app, ""));

    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "1");
    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "2");

    let backups = guide_commands("## Back up");
    let backup = backups[0].lines().find(|line| line.contains("mysql"));
    assert!(
        server
            .shell(backup.unwrap())
            .contains("INSERT INTO `starts`")
    );

    app.set_databases("[sqlite]\n");
    assert_succeeded(&server.deploy_in_a_terminal(&app, "delete\ncounter\n"));
    assert_eq!(counts(), "1");
    assert_eq!(
        server.shell("docker volume ls --quiet --filter label=goshen.app=counter"),
        "goshen-counter-sqlite-3"
    );

    let backup = backups[0].lines().find(|line| line.contains("sqlite"));
    assert!(
        server
            .shell(backup.unwrap())
            .contains("INSERT INTO starts VALUES(1)")
    );

    let restarted = "2";
    app.write("Dockerfile", "FROM alpine:3.25\nCMD exit 1\n");
    app.set("", "[sqlite]\n");
    assert_refused(&server.deploy(&app, ""), "stopped right after it started");
    assert_eq!(counts(), restarted);

    app.write("Dockerfile", include_str!("counter/Dockerfile"));
    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "3");
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn apps_share_a_database_and_nothing_else() {
    let server = Server::start();
    let counter = |name: &str, databases: &str| {
        let app = App::new(name, &format!("{name}.goshen.internal"));
        app.write("Dockerfile", include_str!("counter/Dockerfile"));
        app.write("count", include_str!("counter/count"));
        app.write(
            "goshen.toml",
            &format!("name = \"{name}\"\nserver = \"admin@server\"\n\n[web]\ndomain = \"{name}.goshen.internal\"\nmigrate = \"sh /count migrate\"\n\n{databases}"),
        );
        app
    };
    let shared = "[postgres]\nfrom = \"analytics\"\n";
    let analytics = App::new("analytics", "unused.goshen.internal");
    let describe = |databases: &str| {
        analytics.write(
            "goshen.toml",
            &format!("name = \"analytics\"\nserver = \"admin@server\"\n\n{databases}"),
        );
    };
    fs::remove_dir_all(analytics.folder.join(".git")).unwrap();
    fs::remove_file(analytics.folder.join("Dockerfile")).unwrap();
    describe(POSTGRES_19);
    let shop = counter("shop", shared);

    assert_succeeded(&server.goshen(&["init", "--yes"], &analytics, ""));
    assert_refused(
        &server.deploy(&shop, ""),
        "Deploy analytics with [postgres]",
    );
    let started = server.deploy(&analytics, "");
    assert_succeeded(&started);
    assert!(everything(&started).contains("from = \"analytics\""));
    let logs = everything(&server.goshen(&["logs"], &analytics, ""));
    assert!(logs.contains("ready to accept connections"), "{logs}");

    assert_succeeded(&server.deploy(&shop, ""));
    assert_eq!(server.visit("shop.goshen.internal"), "1");
    let admin = counter(
        "admin",
        "[postgres.reports]\nfrom = \"analytics\"\n\n[redis.cache]\nversion = \"8\"\n",
    );
    admin.write(
        "Dockerfile",
        &include_str!("counter/Dockerfile").replace(
            "[\"sh\", \"/count\"]",
            "DATABASE_URL=$REPORTS_DATABASE_URL REDIS_URL=$CACHE_REDIS_URL exec sh /count",
        ),
    );
    assert_succeeded(&server.deploy(&admin, ""));
    assert_eq!(server.visit("admin.goshen.internal"), "2|1");

    let web = |app: &str| {
        server.shell(&format!(
            "docker ps --quiet --filter label=goshen.app={app} --filter label=goshen.role=web"
        ))
    };
    let reaches = |host: &str| {
        server.shell(&format!(
            "docker exec {} ping -c 1 -W 2 {host} > /dev/null 2>&1 && echo yes || echo no",
            web("shop")
        ))
    };
    let address = server.shell(&format!(
        "docker inspect --format '{{{{range .NetworkSettings.Networks}}}}{{{{.IPAddress}}}}{{{{end}}}}' {}",
        web("admin")
    ));
    assert_eq!(reaches("goshen-analytics-postgres"), "yes");
    assert_eq!(reaches(&address), "no");

    describe(REDIS);
    for flags in [&["deploy"][..], &["deploy", "--keep-data"]] {
        assert_refused(
            &server.goshen(flags, &analytics, ""),
            "uses analytics's Postgres, so it has to stay",
        );
    }

    describe(POSTGRES_19);
    server.shell("docker stop goshen-analytics-postgres && docker rm goshen-analytics-postgres");
    assert_succeeded(&server.deploy(&analytics, ""));
    server.shell(&format!("docker restart {}", web("shop")));
    assert_eq!(server.visit("shop.goshen.internal"), "3");

    let blog = counter("blog", "");
    assert_succeeded(&server.deploy(&blog, ""));
    assert_succeeded(&server.goshen(&["connect"], &blog, ""));
    assert_succeeded(&server.deploy_from_github(&blog));
    let greedy = counter("blog", shared);
    assert_refused(
        &server.deploy_from_github(&greedy),
        "A deploy key can't connect blog to analytics's postgres",
    );
    let networks = || {
        server.shell("docker inspect --format '{{range $name, $_ := .NetworkSettings.Networks}}{{$name}} {{end}}' goshen-analytics-postgres")
    };
    assert_eq!(networks(), "goshen-admin goshen-analytics goshen-shop");
    assert_succeeded(&server.deploy(&greedy, ""));
    assert_succeeded(&server.deploy_from_github(&greedy));
    assert_eq!(server.visit("blog.goshen.internal"), "5");

    let shop_alone = counter("shop", "");
    assert_succeeded(&server.deploy(&shop_alone, ""));
    assert_eq!(server.visit("shop.goshen.internal"), "none");
    assert_eq!(networks(), "goshen-admin goshen-analytics goshen-blog");

    let refused = server.goshen(&["delete", "--keep-data"], &analytics, "");
    assert_refused(&refused, "uses analytics's Postgres");
    assert_succeeded(&server.goshen_in_a_terminal(&["delete"], &blog, "y\n"));
    assert_succeeded(&server.goshen(&["delete", "--keep-data"], &admin, ""));
    assert_eq!(networks(), "goshen-analytics");
    assert_succeeded(&server.goshen_in_a_terminal(&["delete"], &analytics, "delete\nanalytics\n"));
    assert_eq!(
        server.shell("docker volume ls --quiet --filter label=goshen.app"),
        "goshen-admin-redis.cache-8"
    );
    assert_eq!(server.visit("shop.goshen.internal"), "none");
}

const BACKUP_KEY: &str = "ACCESS_KEY_ID=backups\nSECRET_ACCESS_KEY='s3 $ecret'\n";

struct Bucket {
    container: Container,
    url: String,
}

impl Bucket {
    fn start() -> Self {
        let container = docker("run --detach --network goshen-test goshen-test-bucket");
        let address = docker(&format!(
            "inspect --format {{{{range.NetworkSettings.Networks}}}}{{{{.IPAddress}}}}{{{{end}}}} {container}"
        ));
        let bucket = Self {
            container: Container(container),
            url: format!("http://{address}:9000/copies"),
        };
        bucket.shell("until nc -z 127.0.0.1 9000; do sleep 0.1; done");
        bucket
    }

    fn shell(&self, script: &str) -> String {
        run_in(&self.container, "sh", script)
    }

    fn copies(&self) -> Vec<String> {
        self.shell("ls /srv/copies/counter")
            .lines()
            .map(|file| file.split('.').next().unwrap().to_owned())
            .collect()
    }

    fn put_copy(&self, moment: &str, script: &str) {
        self.shell(&format!(
            "mkdir /tmp/copy; cd /tmp/copy; {script}; tar -cf /srv/copies/counter/{moment}.tar *; rm -r /tmp/copy"
        ));
    }

    fn settings(&self) -> String {
        format!("[backups]\nbucket = \"{}\"\n", self.url)
    }
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn backups_run_by_themselves_until_someone_turns_them_off() {
    let server = Server::start();
    let bucket = Bucket::start();
    let app = App::counter(REDIS);
    let counts = || server.visit("counter.goshen.internal");
    let backup = || server.goshen(&["backup"], &app, "");
    let timer = || server.shell("systemctl is-enabled goshen-backup@counter.timer || true");
    let off = format!("{POSTGRES_19}{REDIS}");
    let on = format!("{off}{}", bucket.settings());
    app.set_databases(&off);
    assert_succeeded(&server.goshen(&["init", "--yes"], &app, ""));
    assert_refused(&backup(), "has no [backups]");
    app.set_databases(&on);
    assert_refused(&backup(), "Run goshen deploy first");
    assert_refused(&server.deploy(&app, ""), "Backups need a key");
    app.write(
        ".env.backups",
        "ACCESS_KEY_ID=backups\nSECRET_ACCESS_KEY=wrong\n",
    );
    let refused = server.deploy(&app, "");
    assert_refused(&refused, "live, but its backups aren't working");
    assert!(!everything(&refused).contains("wrong"));
    assert_eq!(counts(), "1|1");
    assert_ne!(timer(), "enabled");
    assert_succeeded(&server.goshen(&["delete", "--keep-data"], &app, ""));

    app.write(".env.backups", BACKUP_KEY);
    let deployed = server.deploy(&app, "");
    assert_succeeded(&deployed);
    assert!(everything(&deployed).contains("now backed up every night"));
    assert!(everything(&deployed).contains("Leaving out redis"));
    assert_eq!(timer(), "enabled");
    assert_ne!(server.shell(BACKUP_STAMPS), "");
    assert_eq!(bucket.copies().len(), 1);
    fs::remove_file(app.folder.join(".env.backups")).unwrap();
    server.shell("systemctl start goshen-backup@counter.service");
    assert_eq!(bucket.copies().len(), 2);
    assert_eq!(
        server.shell("find /var/lib/goshen -path '*backups/work*'"),
        ""
    );

    assert_succeeded(&server.goshen(&["connect"], &app, ""));
    app.set_databases(&off);
    assert_refused(
        &server.deploy_from_github(&app),
        "can't change counter's backups",
    );
    assert_eq!(counts(), "2|2");
    bucket.shell("mv /srv/copies /srv/away");
    server.shell("! systemctl start goshen-backup@counter.service 2> /dev/null");
    let status = everything(&server.goshen(&["status"], &app, ""));
    assert!(status.contains("Last copy 20"), "{status}");
    assert!(status.contains("last try failed"), "{status}");
    bucket.shell("mv /srv/away /srv/copies");
    app.set_databases(&on);
    let warned = server.deploy_from_github(&app);
    assert_succeeded(&warned);
    assert!(everything(&warned).contains("last nightly backup failed"));
    let retried = server.deploy(&app, "");
    assert_succeeded(&retried);
    assert!(everything(&retried).contains("Backed up counter"));
    let status = everything(&server.goshen(&["status"], &app, ""));
    assert!(status.contains("Last copy 20"), "{status}");
    assert!(!status.contains("last try failed"), "{status}");

    app.set_databases(&off);
    let stopped = server.deploy(&app, "");
    assert_succeeded(&stopped);
    assert!(everything(&stopped).contains("no longer backed up"));
    assert!(!everything(&stopped).contains("backup failed"));
    assert_ne!(timer(), "enabled");
    assert_eq!(server.shell(BACKUP_STAMPS), "");
    assert_eq!(bucket.copies().len(), 3);
    assert_eq!(
        server.shell("ls -d /var/lib/goshen/apps/counter/backups || true"),
        ""
    );
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn only_a_person_can_replace_data_and_only_with_a_copy_that_loads() {
    let server = Server::start();
    let bucket = Bucket::start();
    let app = App::counter(POSTGRES_19);
    let counts = || server.visit("counter.goshen.internal");
    let restore = |arguments: &[&str], answers: &str| {
        server.goshen_in_a_terminal(&[&["restore"], arguments].concat(), &app, answers)
    };
    assert_succeeded(&server.goshen(&["init", "--yes"], &app, ""));
    app.set_databases(&format!("{POSTGRES_19}{}", bucket.settings()));
    app.write(".env.backups", BACKUP_KEY);
    assert_succeeded(&server.deploy(&app, ""));
    let first = bucket.copies()[0].clone();
    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "2");

    let tested = restore(&["latest", "--test"], "");
    assert_succeeded(&tested);
    assert!(everything(&tested).contains("postgres loads. Tables: 1"));
    bucket.put_copy("2020-01-01T00-00-00Z", "echo x > postgres.dump");
    bucket.put_copy(
        "2020-01-02T00-00-00Z",
        "touch complete; echo x > postgres.dump",
    );
    for (arguments, answers, reason) in [
        (&["2020-01-03T00-00-00Z"][..], "", "no backup called"),
        (&[], "", "Pass a backup's name"),
        (&["latest"], "conter\n", "nothing was changed"),
        (&["2020-01-01T00-00-00Z"], "counter\n", "isn't a whole copy"),
        (
            &["2020-01-02T00-00-00Z"],
            "counter\n",
            "doesn't load, so nothing was changed",
        ),
    ] {
        assert_refused(&restore(arguments, answers), reason);
    }
    for piped in ["", "counter\n"] {
        assert_refused(
            &server.goshen(&["restore", "latest"], &app, piped),
            "takes a person",
        );
    }
    assert_eq!(counts(), "2");
    let databases = || {
        server.shell("docker exec goshen-counter-postgres psql --username app --tuples-only --no-align --command \"SELECT datname FROM pg_database WHERE datname LIKE 'app%'\"")
    };
    assert_eq!(databases(), "app");
    server.shell("docker exec goshen-counter-postgres psql --username app --command 'INSERT INTO starts VALUES (1), (1), (1)'");
    assert_succeeded(&restore(&[], &format!("{first}\ncounter\n")));
    assert_eq!(counts(), "2");
    assert_eq!(databases(), "app");

    let identity = server.files.path().join("identity");
    let key = output("age-keygen", &[]);
    fs::write(&identity, &key).unwrap();
    let (_, recipient) = key.split_once("public key: ").unwrap();
    let recipient = recipient.lines().next().unwrap();
    app.set_databases(&format!(
        "{POSTGRES_19}{}recipient = \"{recipient}\"\n",
        bucket.settings()
    ));
    assert_succeeded(&server.goshen(&["backup"], &app, ""));
    assert!(bucket.shell("head -c 21 /srv/copies/counter/*.age") == "age-encryption.org/v1");
    assert_refused(&restore(&["latest", "--test"], ""), "Pass --identity");
    let unlock = ["latest", "--identity", identity.to_str().unwrap()];
    assert_succeeded(&restore(&[&unlock[..], &["--test"]].concat(), ""));
    assert_succeeded(&restore(&unlock, "counter\n"));
    assert_eq!(counts(), "3");
}

#[test]
#[ignore = "needs Docker; run it with bin/test-server"]
fn files_and_mysql_come_back_exactly_as_they_were() {
    let server = Server::start();
    let bucket = Bucket::start();
    let app = App::counter("");
    let counts = || server.visit("counter.goshen.internal");
    let run = |script: &str| {
        let script = script.replace('\'', r"'\''");
        server.shell(&format!(
            "docker exec $(docker ps --quiet --filter label=goshen.app=counter --filter label=goshen.role=web) sh -ec '{script}'"
        ))
    };
    assert_succeeded(&server.goshen(&["init", "--yes"], &app, ""));
    let backups = bucket.settings();
    app.write(".env.backups", BACKUP_KEY);
    app.set(
        "migrate = \"sh /count migrate\"\nstorage = \"/files\"",
        &format!("[mysql]\nversion = \"9.7\"\n{backups}"),
    );
    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "1");

    run(
        "cd /files && mkdir -m 750 'a b' && echo cat > \"a b/it's \\\"one\\\"
.txt\" && ln -s /etc/shadow link && echo 'SQLite format 3 is a file format' > note && touch .hidden",
    );
    run(
        "cd /files && sqlite3 'a b/live.db' 'PRAGMA journal_mode = wal; CREATE TABLE sales (id INT); INSERT INTO sales VALUES (7)' > /dev/null && (sleep 1000 | sqlite3 'a b/live.db' -cmd 'INSERT INTO sales VALUES (8); SELECT * FROM sales' > /dev/null 2>&1 &) && until [ -s 'a b/live.db-wal' ]; do sleep 0.1; done",
    );
    let files = || {
        run(
            "cd /files && find . ! -name '*-wal' ! -name '*-shm' ! -name live.db -exec stat -c '%n %U %a %F' {} + | sort && cat note a*/it* && sqlite3 'a b/live.db' 'SELECT sum(id) FROM sales'",
        )
    };
    let before = files();
    assert!(before.ends_with("cat\n15"), "{before}");
    let saved = server.goshen(&["backup"], &app, "");
    assert_succeeded(&saved);
    assert!(everything(&saved).contains("can't read ./note, so it's copied as it is"));

    run("cd /files && rm -r 'a b' note && echo new > new");
    assert_succeeded(&server.deploy(&app, ""));
    assert_eq!(counts(), "2");
    let tested = server.goshen(&["restore", "latest", "--test"], &app, "");
    assert_succeeded(&tested);
    assert!(everything(&tested).contains("mysql loads. Tables: 1"));
    assert_eq!(run("cat /files/new"), "new");
    assert_succeeded(&server.goshen_in_a_terminal(&["restore", "latest"], &app, "counter\n"));
    assert_eq!(counts(), "2");
    assert_eq!(files(), before);

    app.set(
        "migrate = \"sh /count migrate\"",
        &format!("[sqlite]\n{backups}"),
    );
    let asked = server.deploy(&app, "");
    assert_refused(&asked, "Pass --keep-data");
    assert!(everything(&asked).contains("Its last backup was on 20"));
    assert_succeeded(&server.goshen(&["deploy", "--keep-data"], &app, ""));
    assert_eq!(counts(), "1");
    run("echo kept > /data/note");
    assert_succeeded(&server.goshen(&["backup"], &app, ""));
    assert_succeeded(&server.deploy(&app, ""));
    run("rm /data/note");
    assert_eq!(counts(), "2");
    assert_succeeded(&server.goshen_in_a_terminal(&["restore", "latest"], &app, "counter\n"));
    assert_eq!(counts(), "2");
    assert_eq!(run("cat /data/note"), "kept");

    let deleted = server.goshen_in_a_terminal(&["delete"], &app, "delete\ncounter\n");
    assert_succeeded(&deleted);
    assert!(everything(&deleted).contains("Its backups have stopped"));
    assert!(everything(&deleted).contains(&format!("{}/counter", bucket.url)));
    assert_eq!(server.shell(BACKUP_STAMPS), "");
    assert_eq!(
        server.shell("systemctl list-units --all --plain --no-legend 'goshen-backup@*'"),
        ""
    );
    assert_eq!(bucket.copies().len(), 3);
}

fn guide_commands(heading: &str) -> Vec<String> {
    guide_commands_for("counter", heading)
}

fn guide_commands_for(app: &str, heading: &str) -> Vec<String> {
    let guide = include_str!("../docs/databases.md").replace("my-app", app);
    let (_, section) = guide.split_once(heading).unwrap();
    section
        .split("```bash\n")
        .skip(1)
        .take(2)
        .map(|block| block.split("```").next().unwrap().to_owned())
        .collect()
}
