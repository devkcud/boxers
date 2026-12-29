use anyhow::{Context, Result, ensure};
use reqwest::blocking::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Server {
    child: Child,
    client: Client,
    origin: String,
    token: String,
}

fn cli(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_boxers"));
    cmd.env_clear()
        .env("HOME", home)
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .arg("--json");
    cmd
}

impl Server {
    fn start(home: &Path) -> Result<Self> {
        let mut server = Self {
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .build()?,
            child: cli(home)
                .args(["web", "--port", "0"])
                .stdout(Stdio::piped())
                .spawn()?,
            origin: String::new(),
            token: String::new(),
        };
        let mut line = String::new();
        BufReader::new(server.child.stdout.take().unwrap()).read_line(&mut line)?;
        let info: Value = serde_json::from_str(&line)?;
        let (origin, token) = info["url"]
            .as_str()
            .context("missing URL")?
            .split_once("/#")
            .context("missing session key")?;
        ensure!(origin.starts_with("http://127.0.0.1:"));
        uuid::Uuid::try_parse(token)?;
        server.origin = origin.into();
        server.token = token.into();
        Ok(server)
    }

    fn post(&self) -> RequestBuilder {
        self.client
            .post(format!("{}/api", self.origin))
            .header("Content-Type", "application/json")
    }

    fn call(&self, action: Value, status: u16) -> Result<Value> {
        let result = self
            .post()
            .bearer_auth(&self.token)
            .header("Origin", &self.origin)
            .body(action.to_string())
            .send()?;
        assert_eq!(result.status(), status, "{action}");
        Ok(serde_json::from_slice(&result.bytes()?)?)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn web_requires_a_private_session() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let web = Server::start(temp.path())?;
    for path in [
        "/",
        "/app.js",
        "/style.css",
        "/boxers.svg",
        "/empty.svg",
        "/public-sans.woff2",
    ] {
        let page = web.client.get(format!("{}{path}", web.origin)).send()?;
        assert!(page.status().is_success());
        assert_eq!(page.headers()["cache-control"], "no-store");
        assert!(
            page.headers()["content-security-policy"]
                .to_str()?
                .contains("frame-ancestors 'none'")
        );
        let bytes = page.bytes()?;
        assert!(!bytes.is_empty());
        assert!(!String::from_utf8_lossy(&bytes).contains(&web.token));
    }
    let body = json!({"action":"create", "name":"blocked", "runner":"wine"});
    for request in [
        web.post(),
        web.post().bearer_auth("wrong"),
        web.post()
            .bearer_auth(&web.token)
            .header("Origin", "https://example.org"),
        web.post()
            .bearer_auth(&web.token)
            .header("Host", "example.org"),
    ] {
        let response = request.body(body.to_string()).send()?;
        assert_eq!(response.status(), 403);
        assert!(
            !response
                .headers()
                .contains_key("access-control-allow-origin")
        );
    }
    let huge = web
        .post()
        .bearer_auth(&web.token)
        .body(" ".repeat(17000))
        .send()?;
    assert_eq!(huge.status(), 413);
    web.call(json!({"action":"shell"}), 400)?;
    assert_eq!(web.call(json!({"action":"list"}), 200)?["boxes"], json!([]));
    Ok(())
}

#[test]
fn web_and_cli_share_boxes_and_protections() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    let web = Server::start(home)?;
    let action = json!({"action":"create","name":"game","runner":"wine"});
    let id = web.call(action.clone(), 200)?["id"].clone();
    web.call(action, 400)?;
    let output = cli(home)
        .args([
            "config",
            "set",
            "game",
            "environment.PRIVATE",
            "do-not-share",
        ])
        .output()?;
    ensure!(output.status.success());
    web.call(
        json!({"action":"settings","id":id,"audio":false,"backend":"headless"}),
        200,
    )?;
    web.call(
        json!({"action":"settings","id":id,"network":true,"extra":true}),
        400,
    )?;
    web.call(
        json!({"action":"add","id":id,"name":"play","path":r"C:\Games\test.exe"}),
        200,
    )?;
    let list = web.call(json!({"action":"list"}), 200)?;
    assert!(!list.to_string().contains("do-not-share"));
    let b = &list["boxes"][0];
    assert_eq!(b["apps"][0]["name"], "play");
    assert_eq!(b["network"], false);
    assert_eq!(b["audio"], false);
    assert_eq!(b["backend"], "headless");
    let output = cli(home).args(["config", "show", "game"]).output()?;
    let cfg: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(cfg["environment"]["PRIVATE"], "do-not-share");
    assert_eq!(cfg["audio"]["enabled"], false);
    web.call(
        json!({"action":"remove","id":id,"app":"play","confirm":false}),
        400,
    )?;
    web.call(
        json!({"action":"remove","id":id,"app":"play","confirm":true}),
        200,
    )?;
    web.call(json!({"action":"rename","id":id,"name":"changed"}), 200)?;
    web.call(json!({"action":"destroy","id":id,"confirm":"game"}), 400)?;
    let delete = json!({"action":"destroy","id":id,"confirm":"changed"});
    let clone = json!({"action":"clone","id":id,"name":"duplicate"});
    let root = File::open(b["root"].as_str().unwrap())?;
    root.lock_shared()?;
    web.call(delete.clone(), 400)?;
    web.call(clone.clone(), 400)?;
    drop(root);
    let copy = web.call(clone, 200)?;
    assert_ne!(copy["id"], id);
    web.call(delete, 200)?;
    web.call(
        json!({"action":"launch","id":id,"target":{"app":"play"}}),
        400,
    )?;
    assert_eq!(
        web.call(json!({"action":"list"}), 200)?["boxes"][0]["id"],
        copy["id"]
    );
    Ok(())
}
