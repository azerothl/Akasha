//! Same black-box contract in both hosts. No account, model, daemon or OS bus.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Command, Output, Stdio};

const EXE: &str = env!("CARGO_BIN_EXE_akasha");
const BRIEF: &str = "Revoir le libellé de la page d'accueil.";
const PROPOSAL: &str = "Écrire « Accueil ». Exemple littéral : {\"tool\":\"demo\"}";

fn command() -> Command {
    let mut cmd = Command::new(EXE);
    cmd.arg("coding")
        .env("AKASHA_DATA_DIR", "relative-path-would-fail-bootstrap")
        .env("AOS_MCP_TOOLS", "notes.list;tasks.list")
        .env("AOS_MCP_CAPS", "tool.invoke:notes");
    cmd
}

fn cli(args: &[&str], input: &str) -> Output {
    let mut child = command()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn run(args: &[&str], input: &str) -> String {
    let output = cli(args, input);
    assert!(output.status.success(), "{:?}", output.stderr);
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn setup() -> (tempfile::TempDir, String, Value) {
    let root = tempfile::Builder::new()
        .prefix("handoff test ")
        .tempdir()
        .unwrap();
    std::fs::write(root.path().join("unselected.txt"), "UNSELECTED_SENTINEL").unwrap();
    let parent = root.path().to_owned();
    #[cfg(unix)]
    let parent = parent.canonicalize().unwrap();
    let dir = run(&["share", parent.to_str().unwrap()], BRIEF);
    let config = run(&["config", &dir, "zcode"], "");
    assert_eq!(config, run(&["config", &dir, "claude"], ""));
    assert_eq!(config, run(&["config", &dir, "mcp"], ""));
    let cfg: Value = serde_json::from_str(&config).unwrap();
    let server = cfg["mcpServers"]["akasha_coding"].clone();
    assert_eq!(server["args"][2], dir);
    let toml = run(&["config", &dir, "codex"], "");
    assert!(toml.contains("[mcp_servers.akasha_coding]"));
    assert!(toml.contains(&format!("args = {}", server["args"])));
    assert!(toml.contains(&format!("command = {}", server["command"])));
    assert!(!config.contains(BRIEF));
    (root, dir, server)
}

struct Client(Child, BufReader<ChildStdout>);

impl Client {
    fn new(cfg: &Value) -> Self {
        let mut child = Command::new(cfg["command"].as_str().unwrap())
            .args(
                cfg["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap()),
            )
            .env("AKASHA_DATA_DIR", "relative-path-would-fail-bootstrap")
            .env("AOS_BUS_ADDR", "invalid-bus")
            .env("AOS_MCP_TOOLS", "notes.list;tasks.list")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self(child, out);
        assert!(client.ask("tools/list", json!({}))["error"].is_object());
        let init=client.ask("initialize",json!({"protocolVersion":"2025-06-18","clientInfo":{"name":"fake","version":"1"},"capabilities":{}}));
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        client
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.0.stdin.as_mut().unwrap(), "{msg}").unwrap();
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc":"2.0","id":"r","method":method,"params":params}));
        let mut data = String::new();
        self.1.read_line(&mut data).unwrap();
        assert!(!data.contains("UNSELECTED_SENTINEL"));
        let response: Value = serde_json::from_str(&data).expect("protocol response only");
        assert_eq!(response["id"], "r");
        response
    }

    fn tool(&mut self, name: &str, args: Value) -> Value {
        self.ask("tools/call", json!({"name":name,"arguments":args}))["result"].clone()
    }

    fn read(&mut self) {
        let response = self.tool("akasha_coding_read", json!({}));
        assert_eq!(response["isError"], false);
        assert_eq!(response["content"][0]["text"], BRIEF);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

#[test]
fn round_trip_is_scoped_and_single_use() {
    let (root, dir, server) = setup();
    let mut c = Client::new(&server);
    let mut second = Client::new(&server);
    assert_eq!(run(&["review", &dir], ""), r#"{"state":"pending"}"#);
    let tools = c.ask("tools/list", json!({}))["result"]["tools"].clone();
    assert_eq!(tools.as_array().unwrap().len(), 2);
    assert_eq!(tools[0]["name"], "akasha_coding_read");
    assert_eq!(tools[1]["name"], "akasha_coding_propose");
    let other = root.path().join("unselected.txt");
    for (name, args) in [
        ("akasha_mem_list", json!({})),
        ("akasha_infer", json!({})),
        ("harness.run", json!({})),
        ("akasha_coding_read", json!({"path":other})),
        ("akasha_coding_read", json!({"session":"other"})),
        ("akasha_coding_propose", json!({"proposal":"before read"})),
    ] {
        assert_eq!(c.tool(name, args)["isError"], true);
    }
    c.read();
    second.read();
    for args in [
        json!({"proposal":"a","path":other}),
        json!({"proposal":""}),
        json!({"proposal":"é".repeat(12_001)}),
        json!({"proposal":"\u{1b}[2J"}),
    ] {
        assert_eq!(c.tool("akasha_coding_propose", args)["isError"], true);
    }
    // A JSON-RPC notification cannot commit a proposal.
    c.send(json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":"akasha_coding_propose","arguments":{"proposal":"silent"}}}));
    assert_eq!(
        c.tool("akasha_coding_propose", json!({"proposal":PROPOSAL}))["isError"],
        false
    );
    assert_eq!(
        second.tool("akasha_coding_propose", json!({"proposal":"late"}))["isError"],
        true
    );
    assert_eq!(c.tool("akasha_coding_read", json!({}))["isError"], true);
    assert!(!cli(&["revoke", &dir], "").status.success());
    let review: Value = serde_json::from_str(&run(&["review", &dir], "")).unwrap();
    assert_eq!(
        review,
        json!({"state":"proposed","trusted":false,"applied":false,"proposal":PROPOSAL})
    );
    assert_eq!(
        std::fs::read_to_string(other).unwrap(),
        "UNSELECTED_SENTINEL"
    );
}

#[test]
fn revoke_closes_an_already_initialized_connection() {
    let (_root, dir, server) = setup();
    let mut c = Client::new(&server);
    c.read();
    run(&["revoke", &dir], "");
    assert_eq!(c.tool("akasha_coding_read", json!({}))["isError"], true);
    assert_eq!(
        c.tool("akasha_coding_propose", json!({"proposal":PROPOSAL}))["isError"],
        true
    );
    assert!(!cli(&["config", &dir, "codex"], "").status.success());
    assert_eq!(run(&["review", &dir], ""), r#"{"state":"revoked"}"#);
}

#[test]
fn changed_or_expired_session_is_refused() {
    let (_root, dir, server) = setup();
    let mut c = Client::new(&server);
    let file = std::path::Path::new(&dir).join("brief.json");
    let mut brief: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    brief["brief"] = json!("UNSELECTED_SENTINEL");
    std::fs::write(&file, brief.to_string()).unwrap();
    assert_eq!(c.tool("akasha_coding_read", json!({}))["isError"], true);
    assert!(
        !cli(&["serve", &dir, server["args"][3].as_str().unwrap()], "")
            .status
            .success()
    );
    brief["created"] = json!(0);
    std::fs::write(file, brief.to_string()).unwrap();
    assert!(!cli(&["config", &dir, "zcode"], "").status.success());
}

#[test]
fn empty_oversize_or_malformed_exchange_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().to_str().unwrap();
    assert!(!cli(&["share", parent], " ").status.success());
    assert!(!cli(&["share", parent], &"x".repeat(24_001))
        .status
        .success());
    assert!(!cli(&["share", "."], BRIEF).status.success());
    assert!(!cli(&["serve", parent], "").status.success());
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn symlinked_records_are_refused() {
    let (root, dir, server) = setup();
    let mut c = Client::new(&server);
    let file = std::path::Path::new(&dir).join("brief.json");
    let target = root.path().join("moved.json");
    std::fs::rename(&file, &target).unwrap();
    std::os::unix::fs::symlink(&target, &file).unwrap();
    assert_eq!(c.tool("akasha_coding_read", json!({}))["isError"], true);
    assert!(!cli(&["config", &dir, "mcp"], "").status.success());
}

#[test]
fn oversized_rpc_frame_closes_server_without_touching_the_exchange() {
    let (_root, dir, server) = setup();
    let pin = server["args"][3].as_str().unwrap();
    // Exactly 160001 bytes: the reader consumes the full input, then rejects the frame.
    let output = cli(&["serve", &dir, pin], &"x".repeat(160001));
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(run(&["review", &dir], ""), r#"{"state":"pending"}"#);
    let mut client = Client::new(&server);
    client.read();
}

#[cfg(unix)]
#[test]
fn symlinked_parent_does_not_redirect_a_share_or_a_live_session() {
    let (root, dir, server) = setup();
    let other = tempfile::tempdir().unwrap();
    let alias = other.path().canonicalize().unwrap().join("alias");
    std::os::unix::fs::symlink(root.path(), &alias).unwrap();
    let nested = root.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    assert!(
        !cli(&["share", alias.join("nested").to_str().unwrap()], BRIEF)
            .status
            .success()
    );
    assert_eq!(std::fs::read_dir(&nested).unwrap().count(), 0);
    let alias_dir = alias.join(std::path::Path::new(&dir).file_name().unwrap());
    assert!(!cli(
        &[
            "serve",
            alias_dir.to_str().unwrap(),
            server["args"][3].as_str().unwrap()
        ],
        ""
    )
    .status
    .success());
}

#[test]
fn identical_briefs_in_the_same_parent_do_not_share_responses() {
    let (_root, dir, server) = setup();
    let parent = std::path::Path::new(&dir)
        .parent()
        .unwrap()
        .to_str()
        .unwrap();
    let second = run(&["share", parent], BRIEF);
    assert_ne!(dir, second);
    let mut c = Client::new(&server);
    c.read();
    assert_eq!(
        c.tool("akasha_coding_propose", json!({"proposal":PROPOSAL}))["isError"],
        false
    );
    assert_eq!(run(&["review", &second], ""), r#"{"state":"pending"}"#);
    run(&["revoke", &second], "");
    assert_eq!(
        serde_json::from_str::<Value>(&run(&["review", &dir], "")).unwrap()["proposal"],
        PROPOSAL
    );
}
