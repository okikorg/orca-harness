//! `--provider`, `--list-providers` and `--list-models --json` through the
//! real binary, with a saved config pointing at a different provider and a
//! local fake endpoint. The environment is cleared so no real key leaks in.

#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

static NEXT: AtomicU64 = AtomicU64::new(1);
const SAVED_KEY: &str = "sk-or-test-secret-value";

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    /// Saved provider vercel, a saved openrouter key and model.
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "orcacode-provider-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::create_dir_all(root.join("ws")).unwrap();
        std::fs::write(
            root.join("config/config.json"),
            json!({
                "provider": "vercel",
                "api_keys": {"openrouter": SAVED_KEY},
                "models": {"openrouter": "saved/model", "local": "saved-local"},
            })
            .to_string(),
        )
        .unwrap();
        Self { root }
    }

    fn config(&self) -> String {
        std::fs::read_to_string(self.root.join("config/config.json")).unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_env(args, &[])
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_orcacode"))
            .args(args)
            .current_dir(self.root.join("ws"))
            .env_clear()
            .env("HOME", &self.root)
            .env("ORCA_CONFIG_DIR", self.root.join("config"))
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// One request the fake endpoint received: lowercased head and raw body.
type Seen = Arc<Mutex<Vec<(String, String)>>>;

/// Serves `GET /v1/models` with a two-model catalog and answers any POST
/// with a one-line streamed reply. Every request is recorded so tests can
/// check the key and model that actually went over the wire.
fn fake_endpoint() -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let record = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut raw = Vec::new();
            let mut buf = [0u8; 8192];
            let head = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break None;
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..split]).to_string();
                    let length: usize = head
                        .to_lowercase()
                        .lines()
                        .find_map(|l| {
                            l.strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap_or(0);
                    while raw.len() < split + 4 + length {
                        let n = stream.read(&mut buf).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let body = String::from_utf8_lossy(&raw[split + 4..]).to_string();
                    record.lock().unwrap().push((head.to_lowercase(), body));
                    break Some(head);
                }
            };
            let Some(head) = head else { continue };
            let (kind, body) = if head.starts_with("GET") {
                (
                    "application/json",
                    json!({"data": [
                        {"id": "m-one", "name": "Model One", "context_length": 128000,
                         "reasoning": {"supported_efforts": ["low", "high"]}},
                        {"id": "m-two"},
                    ]})
                    .to_string(),
                )
            } else {
                (
                    "text/event-stream",
                    format!(
                        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                        json!({"choices": [{"index": 0, "delta": {"content": "hi"}}]}),
                        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
                    ),
                )
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, seen)
}

/// The last chat request: its authorization header (if any) and model.
fn last_post(seen: &Seen) -> (Option<String>, Value) {
    let seen = seen.lock().unwrap();
    let (head, body) = seen
        .iter()
        .rev()
        .find(|(head, _)| head.starts_with("post"))
        .expect("no chat request reached the endpoint");
    let auth = head
        .lines()
        .find_map(|line| line.strip_prefix("authorization:"))
        .map(|value| value.trim().to_string());
    (
        auth,
        serde_json::from_str::<Value>(body).unwrap()["model"].clone(),
    )
}

#[test]
fn list_providers_json_reports_auth_configuration_and_saved_models() {
    let fixture = Fixture::new();
    let before = fixture.config();
    let output = fixture.run(&["--list-providers", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(!text.contains(SAVED_KEY), "a key value was printed");
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["active"], "vercel");
    let by = |label: &str| {
        doc["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["label"] == label)
            .unwrap_or_else(|| panic!("{label} missing"))
            .clone()
    };
    assert_eq!(by("openrouter")["configured"], true);
    assert_eq!(by("openrouter")["model"], "saved/model");
    assert_eq!(by("vercel")["configured"], false);
    assert_eq!(by("vercel")["auth"], "api_key");
    assert_eq!(by("openai-codex")["auth"], "oauth");
    assert_eq!(by("openai-codex")["configured"], false);
    assert_eq!(by("local")["configured"], true);
    assert_eq!(by("local")["model"], "saved-local");
    assert_eq!(by("custom")["configured"], false);
    assert_eq!(by("custom")["auth"], "api_key");
    assert_eq!(by("custom")["model"], Value::Null);
    assert_eq!(doc["providers"].as_array().unwrap().len(), 8);

    // --provider changes what is active for this invocation only.
    let output = fixture.run(&["--provider", "anthropic", "--list-providers", "--json"]);
    let doc: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(doc["active"], "anthropic");
    assert_eq!(fixture.config(), before, "config.json must not change");
}

#[test]
fn list_models_json_uses_the_requested_provider() {
    let fixture = Fixture::new();
    let (url, _) = fake_endpoint();
    let output = fixture.run(&[
        "--provider",
        "local",
        "--base-url",
        &url,
        "--list-models",
        "--json",
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    let doc: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(
        doc,
        json!({"provider": "local", "models": [
            {"id": "m-one", "name": "Model One", "contextWindow": 128000, "efforts": ["low", "high"]},
            {"id": "m-two", "name": null, "contextWindow": null, "efforts": null},
        ]})
    );
    // Plain text is unchanged without --json.
    let output = fixture.run(&["--provider", "local", "--base-url", &url, "--list-models"]);
    assert!(
        stdout(&output).starts_with("m-one  128k ctx\nm-two"),
        "{}",
        stdout(&output)
    );

    // A failing listing exits non-zero with the error on stderr.
    let output = fixture.run(&[
        "--provider",
        "local",
        "--base-url",
        "http://127.0.0.1:1/v1",
        "--list-models",
        "--json",
    ]);
    assert!(!output.status.success());
    assert!(stdout(&output).is_empty());
    assert!(stderr(&output).contains("error"), "{}", stderr(&output));
}

#[test]
fn headless_runs_on_the_requested_provider_and_reports_its_label() {
    let fixture = Fixture::new();
    let before = fixture.config();
    let (url, seen) = fake_endpoint();
    for (provider, model) in [("local", "saved-local"), ("openrouter", "saved/model")] {
        let output = fixture.run(&[
            "--provider",
            provider,
            "--base-url",
            &url,
            "-p",
            "hello",
            "--json",
            "--no-session",
        ]);
        assert!(output.status.success(), "{provider}: {}", stderr(&output));
        let metadata: Value =
            serde_json::from_str(stdout(&output).lines().next().unwrap()).unwrap();
        assert_eq!(metadata["type"], "metadata");
        assert_eq!(metadata["provider"], provider);
        assert_eq!(metadata["model"], model, "saved model for {provider}");
        assert!(!stdout(&output).contains(SAVED_KEY));
        assert!(!stderr(&output).contains(SAVED_KEY));
        // What actually went over the wire: the chosen provider's model and
        // key. Local needs no key; openrouter sends its saved one.
        let (auth, sent_model) = last_post(&seen);
        assert_eq!(sent_model, model, "{provider} request model");
        let expected =
            (provider == "openrouter").then(|| format!("bearer {}", SAVED_KEY.to_lowercase()));
        assert_eq!(auth, expected, "{provider} authorization");
    }
    assert_eq!(fixture.config(), before, "config.json must not change");
}

/// The custom provider: base URL, key and model all come from config.json,
/// and the request uses the OpenAI chat-completions wire.
#[test]
fn custom_provider_uses_the_configured_endpoint_key_and_model() {
    let fixture = Fixture::new();
    let (url, seen) = fake_endpoint();
    let write = |custom: Value| {
        std::fs::write(
            fixture.root.join("config/config.json"),
            json!({"provider": "vercel", "custom": custom}).to_string(),
        )
        .unwrap();
    };
    let run = ["-p", "hello", "--json", "--no-session"];
    let with_provider = [&["--provider", "custom"][..], &run[..]].concat();

    // Key in the section, model from the section.
    write(json!({"base_url": url, "api_key": "sk-custom-in-config", "model": "gw-model"}));
    let before = fixture.config();
    let output = fixture.run(&with_provider);
    assert!(output.status.success(), "{}", stderr(&output));
    let metadata: Value = serde_json::from_str(stdout(&output).lines().next().unwrap()).unwrap();
    assert_eq!(metadata["provider"], "custom");
    assert_eq!(metadata["model"], "gw-model");
    assert!(!stdout(&output).contains("sk-custom-in-config"));
    let (auth, model) = last_post(&seen);
    assert_eq!(auth.as_deref(), Some("bearer sk-custom-in-config"));
    assert_eq!(model, "gw-model");
    let head = seen.lock().unwrap().last().unwrap().0.clone();
    assert!(
        head.starts_with("post /v1/chat/completions "),
        "chat-completions wire under the configured base URL: {head}"
    );
    assert_eq!(fixture.config(), before, "config.json must not change");

    // The variable named by api_key_env wins over a saved key, then the
    // fixed ORCA_CUSTOM_API_KEY; --model and --api-key win over everything.
    write(
        json!({"base_url": url, "api_key": "sk-saved", "api_key_env": "GATEWAY_KEY",
                 "model": "gw-model"}),
    );
    let env = [
        ("GATEWAY_KEY", "sk-from-named-env"),
        ("ORCA_CUSTOM_API_KEY", "sk-from-fixed-env"),
    ];
    let output = fixture.run_env(&with_provider, &env);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        last_post(&seen).0.as_deref(),
        Some("bearer sk-from-named-env")
    );
    let output = fixture.run_env(&with_provider, &env[1..]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        last_post(&seen).0.as_deref(),
        Some("bearer sk-from-fixed-env")
    );
    let flags = [
        &with_provider[..],
        &["--model", "flag-model", "--api-key", "sk-flag"][..],
    ]
    .concat();
    let output = fixture.run_env(&flags, &env);
    assert!(output.status.success(), "{}", stderr(&output));
    let (auth, model) = last_post(&seen);
    assert_eq!(auth.as_deref(), Some("bearer sk-flag"));
    assert_eq!(model, "flag-model");

    // Listed as configured, with its model, and its catalog is reachable.
    let output = fixture.run(&["--list-providers", "--json"]);
    let doc: Value = serde_json::from_str(&stdout(&output)).unwrap();
    let custom = doc["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["label"] == "custom")
        .unwrap()
        .clone();
    assert_eq!(custom["configured"], true);
    assert_eq!(custom["model"], "gw-model");
    assert!(!stdout(&output).contains("sk-saved"));
    let output = fixture.run(&["--provider", "custom", "--list-models", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let doc: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(doc["provider"], "custom");
    assert_eq!(doc["models"][0]["id"], "m-one");

    // Saved as the active provider, it needs no flag at all.
    std::fs::write(
        fixture.root.join("config/config.json"),
        json!({"provider": "custom", "api_keys": {"custom": "sk-tui-saved"},
               "models": {"custom": "picked-model"},
               "custom": {"base_url": url, "model": "gw-model"}})
        .to_string(),
    )
    .unwrap();
    let output = fixture.run(&run);
    assert!(output.status.success(), "{}", stderr(&output));
    let (auth, model) = last_post(&seen);
    assert_eq!(auth.as_deref(), Some("bearer sk-tui-saved"));
    assert_eq!(model, "picked-model");
}

#[test]
fn custom_provider_without_a_base_url_or_model_says_what_to_set() {
    let fixture = Fixture::new();
    let run = ["--provider", "custom", "-p", "hi", "--json", "--no-session"];
    let output = fixture.run(&run);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("the custom provider has no base URL: set custom.base_url in"),
        "{}",
        stderr(&output)
    );
    let (url, seen) = fake_endpoint();
    let with_url = [&run[..], &["--base-url", &url][..]].concat();
    let output = fixture.run(&with_url);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("the custom provider has no model: set custom.model in"),
        "{}",
        stderr(&output)
    );
    assert!(
        seen.lock().unwrap().is_empty(),
        "no request without a model"
    );
    // --base-url and --model on the command line are enough for one run.
    let output = fixture.run(&[&with_url[..], &["--model", "m-one"][..]].concat());
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(last_post(&seen), (None, json!("m-one")));
}

#[test]
fn bad_provider_flags_exit_one_with_a_clear_message() {
    let fixture = Fixture::new();
    for (args, expected) in [
        (
            &["--provider", "nope", "--list-providers"][..],
            "unknown provider: nope",
        ),
        (
            &["--provider", "vercel", "--openrouter", "--list-models"][..],
            "cannot be combined with --openrouter",
        ),
        (
            &["--provider", "openai", "--anthropic", "--list-models"][..],
            "cannot be combined with --anthropic",
        ),
    ] {
        let output = fixture.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(
            stderr(&output).contains(expected),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    // Agreeing flags are fine.
    let output = fixture.run(&[
        "--provider",
        "openrouter",
        "--openrouter",
        "--list-providers",
        "--json",
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn explicit_provider_ignores_standing_model_and_base_url_env() {
    let fixture = Fixture::new();
    let (url, seen) = fake_endpoint();
    let env = [
        ("ORCA_MODEL", "model-for-another-provider"),
        ("ORCA_BASE_URL", "http://127.0.0.1:1/v1"),
    ];
    // --provider: both env vars ignored; saved model, explicit --base-url.
    let output = fixture.run_env(
        &[
            "--provider",
            "local",
            "--base-url",
            &url,
            "-p",
            "hi",
            "--json",
            "--no-session",
        ],
        &env,
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(last_post(&seen).1, "saved-local");

    // --model still wins over the saved model.
    let output = fixture.run_env(
        &[
            "--provider",
            "local",
            "--base-url",
            &url,
            "--model",
            "flag-model",
            "-p",
            "hi",
            "--json",
            "--no-session",
        ],
        &env,
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(last_post(&seen).1, "flag-model");

    // Without --provider the env vars keep their old meaning.
    let output = fixture.run_env(
        &["-p", "hi", "--json", "--no-session"],
        &[("ORCA_MODEL", "env-model"), ("ORCA_BASE_URL", &url)],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(last_post(&seen).1, "env-model");
}
