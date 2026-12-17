//! ChatGPT credentials from `codex app-server`, as macOS gets them.
//!
//! The app-server owns the login (`~/.codex/auth.json`) and its refresh;
//! the helper asks it for the current access token (`getAuthStatus`), and
//! for a renewed one only when the server turned the old one down. It also
//! reads Codex's network requirements: a policy that keeps `chatgpt.com`
//! out keeps Skydive out. The asking is one future: dropping it stops the
//! app-server.

use std::process::Stdio;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// The host every request of the helper goes to.
const HOST: &str = "chatgpt.com";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credentials {
    pub access_token: String,
    pub account_id: String,
}

/// Why there are no credentials to use.
#[derive(Debug)]
pub enum Unavailable {
    /// Codex is not signed in with ChatGPT.
    SignIn,
    /// Codex's network requirements leave `chatgpt.com` out.
    NetworkRequirements,
    /// The app-server could not be asked, or answered nonsense.
    Failed(anyhow::Error),
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unavailable::SignIn => f.write_str("Codex is not signed in with ChatGPT"),
            Unavailable::NetworkRequirements => {
                f.write_str("Codex network requirements block chatgpt.com")
            }
            Unavailable::Failed(err) => write!(f, "{err:#}"),
        }
    }
}

/// The codex binary: `CODEX_CLI_PATH` (set by ChatGPT Community's launcher),
/// otherwise `codex` from PATH.
fn codex_binary() -> String {
    std::env::var("CODEX_CLI_PATH").unwrap_or_else(|_| "codex".to_string())
}

struct AppServer {
    /// Killed when dropped.
    _child: Child,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    next_id: u64,
}

/// An error the app-server answered with.
#[derive(Debug)]
struct Rejected(Value);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "codex app-server rejected the request: {}", self.0)
    }
}

impl std::error::Error for Rejected {}

impl AppServer {
    fn spawn() -> Result<Self> {
        let mut child = Command::new(codex_binary())
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("starting codex app-server")?;
        let stdin = child.stdin.take().context("the app-server's stdin")?;
        let stdout = child.stdout.take().context("the app-server's stdout")?;
        Ok(Self {
            _child: child,
            stdin,
            stdout: BufReader::new(stdout).lines(),
            next_id: 1,
        })
    }

    async fn send(&mut self, message: Value) -> Result<()> {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({ "id": id, "method": method, "params": params }))
            .await?;
        loop {
            let Some(line) = self.stdout.next_line().await? else {
                bail!("codex app-server exited before answering {method}");
            };
            let message: Value =
                serde_json::from_str(&line).context("an invalid app-server line")?;
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue; // notifications and other traffic
            }
            if let Some(error) = message.get("error") {
                return Err(Rejected(error.clone()).into());
            }
            return message
                .get("result")
                .cloned()
                .ok_or_else(|| anyhow!("{method}: response without result"));
        }
    }

    async fn start() -> Result<Self> {
        let mut server = Self::spawn()?;
        server
            .request(
                "initialize",
                json!({
                    "clientInfo": { "name": "codex-skydive-linux", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": { "experimentalApi": true },
                }),
            )
            .await?;
        server.send(json!({ "method": "initialized" })).await?;
        Ok(server)
    }
}

/// The signed-in ChatGPT account. `renew` asks the app-server for a fresh
/// token, after the server refused the one it had.
pub async fn credentials(renew: bool) -> Result<Credentials, Unavailable> {
    let mut server = AppServer::start().await.map_err(Unavailable::Failed)?;
    // An older app-server does not know the method: no requirements.
    match server.request("configRequirements/read", json!({})).await {
        Ok(requirements) if blocks_chatgpt(&requirements) => {
            return Err(Unavailable::NetworkRequirements);
        }
        Ok(_) => {}
        Err(err) if err.downcast_ref::<Rejected>().is_some() => {}
        Err(err) => return Err(Unavailable::Failed(err)),
    }
    let status = server
        .request(
            "getAuthStatus",
            json!({ "includeToken": true, "refreshToken": renew }),
        )
        .await
        .map_err(Unavailable::Failed)?;
    let method = status.get("authMethod").and_then(Value::as_str);
    let token = status.get("authToken").and_then(Value::as_str);
    match (method, token) {
        (Some("chatgpt" | "chatgptAuthTokens"), Some(token)) => Ok(Credentials {
            account_id: account_id(token).map_err(Unavailable::Failed)?,
            access_token: token.to_string(),
        }),
        _ => Err(Unavailable::SignIn),
    }
}

/// Whether Codex's network requirements keep `chatgpt.com` out:
/// `requirements.network {enabled, domains}` with the host denied, or an
/// allow list without it.
fn blocks_chatgpt(result: &Value) -> bool {
    let network = &result["requirements"]["network"];
    if network["enabled"].as_bool() != Some(true) {
        return false;
    }
    let matches = |pattern: &str| {
        let pattern = pattern.trim().trim_start_matches("*.").to_ascii_lowercase();
        pattern == "*" || HOST == pattern || HOST.ends_with(&format!(".{pattern}"))
    };
    let listed = |list: &Value| {
        list.as_array().map(|list| {
            list.iter()
                .filter_map(|entry| entry.as_str().or_else(|| entry["domain"].as_str()))
                .any(matches)
        })
    };
    let domains = &network["domains"];
    if listed(&domains["deny"]) == Some(true) {
        return true;
    }
    if let Some(entries) = domains.as_array() {
        for entry in entries {
            let domain = entry["domain"]
                .as_str()
                .or_else(|| entry["pattern"].as_str());
            if domain.is_some_and(matches) {
                return entry["action"].as_str() == Some("deny")
                    || entry["allow"].as_bool() == Some(false);
            }
        }
    }
    listed(&domains["allow"]) == Some(false)
}

/// `chatgpt_account_id` from the access token's auth claim.
fn account_id(token: &str) -> Result<String> {
    let payload = token
        .split('.')
        .nth(1)
        .ok_or_else(|| anyhow!("access token is not a JWT"))?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .context("decoding the access token")?;
    let claims: Value = serde_json::from_slice(&bytes)?;
    claims["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("access token has no chatgpt_account_id"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_is_read_from_the_token() {
        let claims = json!({ "https://api.openai.com/auth": { "chatgpt_account_id": "acct" } });
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string());
        assert_eq!(account_id(&format!("h.{payload}.s")).unwrap(), "acct");
        assert!(account_id("not a token").is_err());
    }

    #[test]
    fn network_requirements_that_keep_chatgpt_out() {
        let network = |network: Value| json!({ "requirements": { "network": network } });
        assert!(!blocks_chatgpt(&json!({})));
        assert!(!blocks_chatgpt(&network(
            json!({"enabled": false, "domains": {"allow": []}})
        )));
        assert!(blocks_chatgpt(&network(
            json!({"enabled": true, "domains": {"deny": ["*.chatgpt.com"]}})
        )));
        assert!(blocks_chatgpt(&network(
            json!({"enabled": true, "domains": {"allow": ["github.com"]}})
        )));
        assert!(!blocks_chatgpt(&network(
            json!({"enabled": true, "domains": {"allow": ["chatgpt.com"]}})
        )));
        assert!(blocks_chatgpt(&network(
            json!({"enabled": true, "domains": [{"domain": "chatgpt.com", "action": "deny"}]})
        )));
    }
}
