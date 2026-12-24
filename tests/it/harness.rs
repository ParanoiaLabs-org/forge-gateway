//! A throwaway Forgejo plus an in-process gateway.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use forge_gateway::app::App;
use forge_gateway::{config, http, util};
use http_body_util::{BodyExt, Full};
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{json, Value};

pub const OWNER: &str = "alex";
pub const BOT: &str = "agent-claude";
pub const AGENT: &str = "claude";

pub struct Fixture {
    pub dir: PathBuf,
    forgejo: Child,
    forgejo_bin: PathBuf,
    pub forgejo_url: String,
    pub forgejo_port: u16,
    pub gw_url: String,
    pub gw_port: u16,
    pub owner_token: String,
    pub agent_secret: String,
    pub admin_secret: String,
    pub app: Arc<App>,
    client: Client<HttpConnector, Full<Bytes>>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.forgejo.kill();
        let _ = self.forgejo.wait();
        if std::env::var_os("FGW_KEEP_TMP").is_none() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn current_user() -> String {
    let out = Command::new("id").arg("-un").output().expect("id -un");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Environment for child processes: no proxies, no user config, no prompts.
fn clean_env(cmd: &mut Command, home: &Path) {
    for var in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy", "ALL_PROXY", "all_proxy", "GIT_SSL_CAINFO"] {
        cmd.env_remove(var);
    }
    cmd.env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("xdg-config"))
        .env("XDG_DATA_HOME", home.join("xdg-data"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Test Agent")
        .env("GIT_AUTHOR_EMAIL", "agent@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test Agent")
        .env("GIT_COMMITTER_EMAIL", "agent@example.invalid");
}

impl Fixture {
    /// `None` when `FORGEJO_BIN` is not set, so plain `cargo test` still passes.
    pub async fn start() -> Option<Fixture> {
        let forgejo_bin = PathBuf::from(std::env::var_os("FORGEJO_BIN")?);
        let dir = std::env::temp_dir().join(format!("fgw-it-{}", util::hex(&util::random_bytes::<6>())));
        let work = dir.join("forgejo");
        std::fs::create_dir_all(work.join("custom/conf")).unwrap();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::write(dir.join("home/gitconfig"), "[init]\n\tdefaultBranch = main\n[protocol]\n\tversion = 2\n").unwrap();
        let forgejo_port = free_port();
        let forgejo_url = format!("http://127.0.0.1:{forgejo_port}");
        let ini = format!(
            "APP_NAME = fgw-test\nRUN_MODE = prod\nRUN_USER = {user}\nI_AM_BEING_UNSAFE_RUNNING_AS_ROOT = true\nWORK_PATH = {work}\n\
             [server]\nHTTP_ADDR = 127.0.0.1\nHTTP_PORT = {port}\nROOT_URL = {url}/\nDISABLE_SSH = true\nOFFLINE_MODE = true\n\
             [database]\nDB_TYPE = sqlite3\nPATH = {work}/forgejo.db\n\
             [security]\nINSTALL_LOCK = true\nSECRET_KEY = not-a-real-secret-key\n\
             [service]\nDISABLE_REGISTRATION = true\n\
             [log]\nLEVEL = Warn\n\
             [repository]\nROOT = {work}/repos\n\
             [actions]\nENABLED = false\n",
            user = current_user(),
            work = work.display(),
            port = forgejo_port,
            url = forgejo_url,
        );
        let ini_path = work.join("custom/conf/app.ini");
        std::fs::write(&ini_path, ini).unwrap();

        let home = dir.join("home");
        let admin = |args: &[&str]| -> String {
            let mut cmd = Command::new(&forgejo_bin);
            clean_env(&mut cmd, &home);
            let out = cmd
                .arg("-w").arg(&work).arg("-c").arg(&ini_path)
                .args(args)
                .output()
                .expect("running forgejo");
            assert!(out.status.success(), "forgejo {args:?} failed: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        admin(&["migrate"]);
        admin(&["admin", "user", "create", "--username", OWNER, "--email", "alex@example.invalid", "--random-password", "--admin", "--must-change-password=false"]);
        admin(&["admin", "user", "create", "--username", BOT, "--email", "bot@example.invalid", "--random-password", "--must-change-password=false"]);
        let last_line = |s: String| s.lines().last().unwrap_or("").trim().to_string();
        let owner_token = last_line(admin(&["admin", "user", "generate-access-token", "--username", OWNER, "--token-name", "test", "--scopes", "all", "--raw"]));
        let bot_token = last_line(admin(&["admin", "user", "generate-access-token", "--username", BOT, "--token-name", "gateway", "--scopes", "write:repository,write:issue,read:user", "--raw"]));
        assert_eq!(owner_token.len(), 40, "unexpected token output");

        let mut cmd = Command::new(&forgejo_bin);
        clean_env(&mut cmd, &home);
        let forgejo = cmd
            .arg("-w").arg(&work).arg("-c").arg(&ini_path).arg("web")
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(dir.join("forgejo.log")).map(Stdio::from).unwrap_or(Stdio::null()))
            .spawn()
            .expect("starting forgejo web");

        // Gateway, in process.
        std::fs::write(dir.join("bot.token"), &bot_token).unwrap();
        let agent_secret = format!("fga_{}", util::b64url(&util::random_bytes::<32>()));
        let admin_secret = format!("fgadmin_{}", util::b64url(&util::random_bytes::<32>()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_port = listener.local_addr().unwrap().port();
        let gw_url = format!("http://127.0.0.1:{gw_port}");
        let cfg = json!({
            "listen": format!("127.0.0.1:{gw_port}"),
            "public_url": gw_url,
            "forgejo_url": forgejo_url,
            "state_dir": dir.join("state"),
            "admin_secret_hash": util::sha256_hex(admin_secret.as_bytes()),
            "limits": { "max_inline_bundle_bytes": 65536, "max_api_response_bytes": 65536 },
            "agents": { AGENT: {
                "secret_hash": util::sha256_hex(agent_secret.as_bytes()),
                "forgejo_user": BOT,
                "forgejo_token_file": dir.join("bot.token"),
                "repos": [format!("{OWNER}/demo"), format!("{OWNER}/demo256")],
                "permissions": ["read", "push", "pulls", "issues"],
            }}
        });
        let settings = config::resolve(serde_json::from_value(cfg).unwrap()).unwrap();
        let app = App::new(settings).unwrap();
        tokio::spawn(http::server::serve(app.clone(), listener));

        let fx = Fixture {
            dir,
            forgejo,
            forgejo_bin,
            forgejo_url,
            forgejo_port,
            gw_url,
            gw_port,
            owner_token,
            agent_secret,
            admin_secret,
            app,
            client: Client::builder(TokioExecutor::new()).build(HttpConnector::new()),
        };
        fx.wait_until_up().await;
        fx.create_repo("demo", None).await;
        fx.create_repo("secret", None).await;
        Some(fx)
    }

    async fn wait_until_up(&self) {
        for _ in 0..300 {
            if let Ok((200, _)) = self.try_http("GET", &format!("{}/api/v1/version", self.forgejo_url), &[], Vec::new()).await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("forgejo did not come up; see {}", self.dir.join("forgejo.log").display());
    }

    /// Forgejo's git hooks start with `#!/usr/bin/env bash`. A Nix build
    /// sandbox has no `/usr/bin/env`, so there the hooks get an absolute
    /// bash path instead. Anywhere else this does nothing. Newer Forgejo
    /// keeps one shared hooks directory, older ones a set per repository;
    /// both places are covered.
    fn fix_hook_shebangs(&self) {
        if Path::new("/usr/bin/env").exists() {
            return;
        }
        let bash = std::env::var_os("PATH")
            .and_then(|paths| std::env::split_paths(&paths).map(|d| d.join("bash")).find(|p| p.exists()))
            .expect("bash on PATH");
        let mut pending = vec![self.dir.join("forgejo/data/home/hooks"), self.dir.join("forgejo/repos")];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n != "objects" && n != "refs") {
                        pending.push(path);
                    }
                } else if path.components().any(|c| c.as_os_str().to_string_lossy().starts_with("hooks") || c.as_os_str().to_string_lossy().ends_with(".d")) {
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        if let Some(rest) = text.strip_prefix("#!/usr/bin/env bash") {
                            std::fs::write(&path, format!("#!{}{rest}", bash.display())).unwrap();
                        }
                    }
                }
            }
        }
    }

    /// Create a private repo owned by OWNER with one commit on `main`, and
    /// give the bot write access. The first commit is pushed by the owner
    /// straight to Forgejo, so the repo starts the same way on every
    /// Forgejo version.
    pub async fn create_repo(&self, name: &str, object_format: Option<&str>) {
        let mut body = json!({ "name": name, "auto_init": false, "default_branch": "main", "private": true });
        if let Some(fmt) = object_format {
            body["object_format_name"] = json!(fmt);
        }
        let (status, reply) = self.forgejo("POST", "/user/repos", Some(body)).await;
        assert_eq!(status, 201, "creating repo: {reply}");
        self.fix_hook_shebangs();

        let seed = self.scratch(&format!("seed-{name}"));
        let format_arg = format!("--object-format={}", object_format.unwrap_or("sha1"));
        self.git_ok(&seed, &["init", "-q", "-b", "main", &format_arg, "."]).await;
        self.commit(&seed, "README.md", &format!("# {name}\n")).await;
        self.git_ok(&seed, &["push", "-q", &self.direct_repo(name), "main"]).await;

        let (status, _) = self
            .forgejo("PUT", &format!("/repos/{OWNER}/{name}/collaborators/{BOT}"), Some(json!({ "permission": "write" })))
            .await;
        assert_eq!(status, 204, "adding the bot as collaborator");
    }

    async fn try_http(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Vec<u8>) -> Result<(u16, Vec<u8>), String> {
        let mut req = hyper::Request::builder().method(method).uri(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let req = req.body(Full::new(Bytes::from(body))).map_err(|e| e.to_string())?;
        let reply = self.client.request(req).await.map_err(|e| e.to_string())?;
        let status = reply.status().as_u16();
        let bytes = reply.into_body().collect().await.map_err(|e| e.to_string())?.to_bytes();
        Ok((status, bytes.to_vec()))
    }

    pub async fn http(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Vec<u8>) -> (u16, Vec<u8>) {
        self.try_http(method, url, headers, body).await.expect("http request")
    }

    pub async fn http_json(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<Value>) -> (u16, Value) {
        let mut all: Vec<(&str, &str)> = headers.to_vec();
        let payload = match &body {
            Some(v) => {
                all.push(("content-type", "application/json"));
                serde_json::to_vec(v).unwrap()
            }
            None => Vec::new(),
        };
        let (status, bytes) = self.http(method, url, &all, payload).await;
        let value = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (status, value)
    }

    /// Talk to Forgejo directly as the repo owner, to set up and to verify.
    pub async fn forgejo(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let auth = format!("token {}", self.owner_token);
        self.http_json(method, &format!("{}/api/v1{path}", self.forgejo_url), &[("authorization", &auth)], body).await
    }

    /// Call the gateway's agent REST API with the agent secret.
    pub async fn agent(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let auth = format!("Bearer {}", self.agent_secret);
        self.http_json(method, &format!("{}/agent/v1/{path}", self.gw_url), &[("authorization", &auth)], body).await
    }

    /// Mint a link over REST and return `(id, token)`.
    pub async fn mint(&self, request: Value) -> (String, String) {
        let (status, reply) = self.agent("POST", "links", Some(request)).await;
        assert_eq!(status, 201, "mint failed: {reply}");
        (reply["id"].as_str().unwrap().to_string(), reply["token"].as_str().unwrap().to_string())
    }

    pub fn path_link(&self, token: &str) -> String {
        format!("{}/c/{token}", self.gw_url)
    }

    pub fn credential_link(&self, token: &str) -> String {
        format!("http://link:{token}@127.0.0.1:{}", self.gw_port)
    }

    /// Forgejo's own clone URL with the owner's credentials, for verification.
    pub fn direct_repo(&self, repo: &str) -> String {
        format!("http://{OWNER}:{}@127.0.0.1:{}/{OWNER}/{repo}.git", self.owner_token, self.forgejo_port)
    }

    pub fn scratch(&self, name: &str) -> PathBuf {
        let path = self.dir.join("work").join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    pub async fn run(&self, program: &str, cwd: &Path, args: &[&str]) -> Output {
        let mut cmd = Command::new(program);
        clean_env(&mut cmd, &self.dir.join("home"));
        cmd.current_dir(cwd).args(args);
        tokio::task::spawn_blocking(move || cmd.output().expect("spawning command")).await.unwrap()
    }

    pub async fn git(&self, cwd: &Path, args: &[&str]) -> Output {
        self.run("git", cwd, args).await
    }

    /// Run git and require success; returns trimmed stdout.
    pub async fn git_ok(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.git(cwd, args).await;
        assert!(out.status.success(), "git {args:?} failed:\n{}", text(&out));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// The commit a ref points at on Forgejo itself, or `None`.
    pub async fn forge_ref(&self, repo: &str, refname: &str) -> Option<String> {
        let out = self.git_ok(&self.dir, &["ls-remote", &self.direct_repo(repo), refname]).await;
        out.split_whitespace().next().map(str::to_string)
    }

    /// Clone `demo` through a link and return the checkout path.
    pub async fn clone_demo(&self, token: &str, name: &str) -> PathBuf {
        let parent = self.scratch(name);
        let url = format!("{}/{OWNER}/demo.git", self.path_link(token));
        self.git_ok(&parent, &["clone", "-q", &url, "demo"]).await;
        parent.join("demo")
    }

    /// Add a file and commit on the current branch; returns the commit id.
    pub async fn commit(&self, repo: &Path, file: &str, content: &str) -> String {
        std::fs::write(repo.join(file), content).unwrap();
        self.git_ok(repo, &["add", file]).await;
        self.git_ok(repo, &["commit", "-q", "-m", &format!("add {file}")]).await;
        self.git_ok(repo, &["rev-parse", "HEAD"]).await
    }

    #[allow(dead_code)]
    pub fn forgejo_bin(&self) -> &Path {
        &self.forgejo_bin
    }
}

pub fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// Start a fixture or return from the test as skipped.
#[macro_export]
macro_rules! fixture {
    () => {
        match $crate::harness::Fixture::start().await {
            Some(fx) => fx,
            None => {
                eprintln!("skipped: set FORGEJO_BIN to run this test");
                return;
            }
        }
    };
}
