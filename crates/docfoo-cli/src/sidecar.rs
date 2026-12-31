use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{CliError, Result};
use crate::workspace::Workspace;

/// Outer ceiling for one completion (pi's own transport timeouts fire first).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);
/// How often a waiter re-checks the cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(100);
/// Maximum process starts for one command before giving up.
const MAX_SPAWNS: u32 = 3;

#[derive(Debug)]
pub enum SidecarError {
    Spawn(String),
    Transport(String),
    Model(String),
    Cancelled,
}

impl std::fmt::Display for SidecarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SidecarError::Spawn(message)
            | SidecarError::Transport(message)
            | SidecarError::Model(message) => write!(f, "{message}"),
            SidecarError::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl std::error::Error for SidecarError {}

impl From<SidecarError> for CliError {
    fn from(error: SidecarError) -> Self {
        CliError::Message(error.to_string())
    }
}

struct PendingEntry {
    sender: Sender<Value>,
}

#[derive(Default)]
struct PendingMap {
    entries: Mutex<HashMap<String, PendingEntry>>,
}

impl PendingMap {
    fn register(&self, request_id: &str, sender: Sender<Value>) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(request_id.to_string(), PendingEntry { sender });
        }
    }

    fn remove(&self, request_id: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(request_id);
        }
    }

    fn route(&self, value: &Value) -> bool {
        let frame_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if frame_type == "fatal" {
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the sidecar failed");
            self.fail_all(message);
            return true;
        }
        let is_delta = matches!(
            frame_type,
            "stream_delta" | "auth_event" | "auth_prompt" | "auth_prompt_cancel"
        );
        let is_final = matches!(
            frame_type,
            "complete_response"
                | "models_response"
                | "auth_status_response"
                | "auth_set_response"
                | "auth_logout_response"
                | "auth_login_response"
                | "pong"
                | "error_response"
        );
        if !is_delta && !is_final {
            return false;
        }
        let request_id = value
            .get("requestId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if request_id.is_empty() {
            return false;
        }
        let sender = {
            let Ok(mut entries) = self.entries.lock() else {
                return false;
            };
            if is_delta {
                entries.get(request_id).map(|entry| entry.sender.clone())
            } else {
                entries.remove(request_id).map(|entry| entry.sender)
            }
        };
        if let Some(sender) = sender {
            let _ = sender.send(value.clone());
        }
        true
    }

    /// Fail every waiter (sidecar exit, fatal frame) so no request hangs.
    fn fail_all(&self, reason: &str) {
        let drained: Vec<PendingEntry> = match self.entries.lock() {
            Ok(mut entries) => entries.drain().map(|(_, entry)| entry).collect(),
            Err(_) => Vec::new(),
        };
        for entry in drained {
            let _ = entry.sender.send(json!({
                "type": "transport_error",
                "success": false,
                "error": reason,
            }));
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<Value>,
    pub max_tokens: Option<u32>,
    /// Only scans opt in; KG/query empty-response handling remains strict.
    pub allow_empty_response: bool,
    pub reasoning: Option<String>,
    pub stream: bool,
    pub response_format: Option<Value>,
}

impl CompletionRequest {
    pub fn new(model: impl Into<String>, messages: Vec<Value>) -> Self {
        Self {
            model: model.into(),
            messages,
            max_tokens: None,
            allow_empty_response: false,
            reasoning: None,
            stream: false,
            response_format: None,
        }
    }

    fn to_payload(&self) -> Value {
        let mut payload = json!({
            "type": "complete",
            "model": self.model,
            "messages": self.messages,
            "stream": self.stream,
        });
        if let Some(max_tokens) = self.max_tokens {
            payload["maxTokens"] = json!(max_tokens);
        }
        if self.allow_empty_response {
            payload["allowEmptyResponse"] = json!(true);
        }
        if let Some(reasoning) = &self.reasoning {
            payload["reasoning"] = json!(reasoning);
        }
        if let Some(format) = &self.response_format {
            payload["responseFormat"] = format.clone();
        }
        payload
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        rename = "contextWindow",
        skip_serializing_if = "Option::is_none"
    )]
    pub context_window: Option<u64>,
    #[serde(default, rename = "maxTokens", skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, rename = "modelCount")]
    pub model_count: usize,
    #[serde(default, rename = "loginMethods")]
    pub login_methods: Vec<String>,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
}

#[derive(Debug, Clone)]
pub enum SidecarLaunch {
    Binary(PathBuf),
    Ts { script: PathBuf, bun: PathBuf },
}

impl SidecarLaunch {
    pub fn discover() -> Result<Self> {
        if let Some(path) = std::env::var_os("DOCFOO_SIDECAR_BIN").filter(|value| !value.is_empty())
        {
            let path = PathBuf::from(path);
            if path.is_file() {
                return Ok(SidecarLaunch::Binary(path));
            }
            return Err(CliError::Message(format!(
                "DOCFOO_SIDECAR_BIN points at a missing file: {}",
                path.display()
            )));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let name = if cfg!(windows) {
                    "docfoo-agent.exe"
                } else {
                    "docfoo-agent"
                };
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Ok(SidecarLaunch::Binary(candidate));
                }
            }
        }
        if let Some(script) =
            std::env::var_os("DOCFOO_SIDECAR_TS").filter(|value| !value.is_empty())
        {
            let script = PathBuf::from(script);
            if !script.is_file() {
                return Err(CliError::Message(format!(
                    "DOCFOO_SIDECAR_TS points at a missing file: {}",
                    script.display()
                )));
            }
            let bun =
                find_on_path(if cfg!(windows) { "bun.exe" } else { "bun" }).ok_or_else(|| {
                    CliError::Message(
                        "DOCFOO_SIDECAR_TS is set but bun was not found on PATH".to_string(),
                    )
                })?;
            return Ok(SidecarLaunch::Ts { script, bun });
        }
        Err(CliError::Message(
            "docfoo-agent was not found. Extract the full download and keep docfoo-agent next to docfoo. For source builds, run sidecar/build.sh or sidecar/build.ps1"
                .to_string(),
        ))
    }

    fn command(&self) -> Command {
        match self {
            SidecarLaunch::Binary(path) => Command::new(path),
            SidecarLaunch::Ts { script, bun } => {
                let mut command = Command::new(bun);
                command.arg(script);
                command
            }
        }
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

pub type AuthEventHandler<'a> =
    dyn FnMut(&Value) -> std::result::Result<Option<Value>, SidecarError> + 'a;

pub struct SidecarClient {
    transport: Transport,
    pending: Arc<PendingMap>,
    alive: Arc<AtomicBool>,
}

enum Transport {
    Child {
        child: Mutex<Child>,
        stdin: Mutex<ChildStdin>,
    },
    /// Connection to a long-lived `docfoo-agent --socket` daemon.
    #[cfg(unix)]
    Socket(Mutex<std::os::unix::net::UnixStream>),
}

impl Transport {
    fn child(&self) -> Option<&Mutex<Child>> {
        match self {
            Transport::Child { child, .. } => Some(child),
            #[cfg(unix)]
            Transport::Socket(_) => None,
        }
    }
}

/// Read protocol frames until EOF, then fail every waiter.
fn start_reader<R: std::io::Read + Send + 'static>(
    reader: R,
    pending: Arc<PendingMap>,
    alive: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let reader = BufReader::new(reader);
        for line in reader.lines() {
            match line {
                Ok(line) if line.trim().is_empty() => continue,
                Ok(line) => match serde_json::from_str::<Value>(&line) {
                    Ok(value) => {
                        pending.route(&value);
                    }
                    Err(_) => { /* malformed frames are ignored */ }
                },
                Err(_) => break,
            }
        }
        alive.store(false, Ordering::SeqCst);
        pending.fail_all("the sidecar stopped before answering");
    });
}

/// Default socket for a per-workspace `docfoo-agent --socket` daemon.
#[cfg(unix)]
fn socket_path(agent_dir: &Path) -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("DOCFOO_SIDECAR_SOCKET").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(value));
    }
    Some(agent_dir.join("sidecar.sock"))
}

#[cfg(not(unix))]
fn socket_path(_agent_dir: &Path) -> Option<PathBuf> {
    None
}

impl SidecarClient {
    pub fn spawn(launch: &SidecarLaunch, agent_dir: &Path) -> Result<Self> {
        Self::spawn_with_env(launch, agent_dir, &[])
    }

    pub fn spawn_with_env(
        launch: &SidecarLaunch,
        agent_dir: &Path,
        extra_env: &[(&str, &str)],
    ) -> Result<Self> {
        let mut command = launch.command();
        command
            .env("DOCFOO_AGENT_DIR", agent_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (key, value) in extra_env {
            command.env(key, value);
        }
        let mut child = command.spawn().map_err(|error| {
            SidecarError::Spawn(format!("could not start the model sidecar: {error}"))
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| SidecarError::Spawn("sidecar stdin unavailable".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| SidecarError::Spawn("sidecar stdout unavailable".to_string()))?;

        let pending = Arc::new(PendingMap::default());
        let alive = Arc::new(AtomicBool::new(true));
        start_reader(stdout, Arc::clone(&pending), Arc::clone(&alive));

        Ok(Self {
            transport: Transport::Child {
                child: Mutex::new(child),
                stdin: Mutex::new(stdin),
            },
            pending,
            alive,
        })
    }

    /// Connect to a long-lived sidecar daemon over a Unix socket.
    #[cfg(unix)]
    pub fn connect_socket(path: &Path) -> Result<Self> {
        use std::os::unix::net::UnixStream;

        let stream = UnixStream::connect(path).map_err(|error| {
            SidecarError::Spawn(format!(
                "could not connect to the sidecar socket {}: {error}",
                path.display()
            ))
        })?;
        let reader = stream.try_clone().map_err(|error| {
            SidecarError::Spawn(format!("could not duplicate the sidecar socket: {error}"))
        })?;
        let pending = Arc::new(PendingMap::default());
        let alive = Arc::new(AtomicBool::new(true));
        start_reader(reader, Arc::clone(&pending), Arc::clone(&alive));
        Ok(Self {
            transport: Transport::Socket(Mutex::new(stream)),
            pending,
            alive,
        })
    }

    pub fn is_alive(&self) -> bool {
        if !self.alive.load(Ordering::SeqCst) {
            return false;
        }
        match &self.transport {
            Transport::Child { child, .. } => match child.lock() {
                Ok(mut child) => matches!(child.try_wait(), Ok(None)),
                Err(_) => false,
            },
            #[cfg(unix)]
            Transport::Socket(_) => true,
        }
    }

    fn send(&self, value: &Value) -> std::result::Result<(), SidecarError> {
        let mut line = serde_json::to_string(value)
            .map_err(|error| SidecarError::Transport(error.to_string()))?;
        line.push('\n');
        match &self.transport {
            Transport::Child { stdin, .. } => {
                let mut stdin = stdin.lock().map_err(|_| {
                    SidecarError::Transport("the sidecar pipe is poisoned".to_string())
                })?;
                stdin.write_all(line.as_bytes()).map_err(|error| {
                    SidecarError::Transport(format!("could not write to the sidecar: {error}"))
                })?;
                stdin.flush().map_err(|error| {
                    SidecarError::Transport(format!("could not flush the sidecar pipe: {error}"))
                })
            }
            #[cfg(unix)]
            Transport::Socket(stream) => {
                let mut stream = stream.lock().map_err(|_| {
                    SidecarError::Transport("the sidecar socket is poisoned".to_string())
                })?;
                stream.write_all(line.as_bytes()).map_err(|error| {
                    SidecarError::Transport(format!(
                        "could not write to the sidecar socket: {error}"
                    ))
                })?;
                stream.flush().map_err(|error| {
                    SidecarError::Transport(format!("could not flush the sidecar socket: {error}"))
                })
            }
        }
    }

    fn request(
        &self,
        payload: Value,
        cancel: Option<&AtomicBool>,
        on_delta: Option<&mut dyn FnMut(&str)>,
        timeout: Duration,
    ) -> std::result::Result<Value, SidecarError> {
        self.request_with_events(payload, cancel, on_delta, timeout, None)
    }

    fn request_with_events(
        &self,
        mut payload: Value,
        cancel: Option<&AtomicBool>,
        mut on_delta: Option<&mut dyn FnMut(&str)>,
        timeout: Duration,
        mut on_event: Option<&mut AuthEventHandler<'_>>,
    ) -> std::result::Result<Value, SidecarError> {
        if !self.is_alive() {
            return Err(SidecarError::Transport(
                "the sidecar is not running".to_string(),
            ));
        }
        let request_id = next_request_id();
        let (sender, receiver) = mpsc::channel();
        self.pending.register(&request_id, sender);
        payload["requestId"] = json!(request_id);
        if let Err(error) = self.send(&payload) {
            self.pending.remove(&request_id);
            return Err(error);
        }

        let deadline = Instant::now() + timeout;
        loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                self.pending.remove(&request_id);
                let _ = self.send(&json!({ "type": "cancel", "requestId": request_id }));
                return Err(SidecarError::Cancelled);
            }
            match receiver.recv_timeout(CANCEL_POLL) {
                Ok(value) => {
                    let frame_type = value
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if matches!(
                        frame_type,
                        "auth_event" | "auth_prompt" | "auth_prompt_cancel"
                    ) {
                        if let Err(error) = self.auth_event(&request_id, &value, &mut on_event) {
                            self.pending.remove(&request_id);
                            let _ = self.send(&json!({"type":"cancel", "requestId":request_id}));
                            return Err(error);
                        }
                        continue;
                    }
                    if frame_type == "stream_delta" {
                        if let Some(callback) = on_delta.as_mut() {
                            callback(
                                value
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default(),
                            );
                        }
                        continue;
                    }
                    if frame_type == "transport_error" {
                        return Err(SidecarError::Transport(
                            value
                                .get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("the sidecar stopped")
                                .to_string(),
                        ));
                    }
                    if frame_type == "pong" {
                        return Ok(value);
                    }
                    if value.get("success").and_then(Value::as_bool) == Some(true) {
                        return Ok(value);
                    }
                    return Err(SidecarError::Model(
                        value
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("the sidecar request failed")
                            .to_string(),
                    ));
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Err(error) = self.auth_event(&request_id, &Value::Null, &mut on_event) {
                        self.pending.remove(&request_id);
                        let _ = self.send(&json!({"type":"cancel", "requestId":request_id}));
                        return Err(error);
                    }
                    if Instant::now() >= deadline {
                        self.pending.remove(&request_id);
                        let _ = self.send(&json!({ "type": "cancel", "requestId": request_id }));
                        return Err(SidecarError::Transport(
                            "the sidecar did not answer in time".to_string(),
                        ));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.pending.remove(&request_id);
                    return Err(SidecarError::Transport(
                        "the sidecar stopped before answering".to_string(),
                    ));
                }
            }
        }
    }

    pub fn complete(
        &self,
        request: CompletionRequest,
        cancel: Option<&AtomicBool>,
        on_delta: Option<&mut dyn FnMut(&str)>,
        timeout: Duration,
    ) -> std::result::Result<String, SidecarError> {
        let value = self.request(request.to_payload(), cancel, on_delta, timeout)?;
        value
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                SidecarError::Transport(
                    "invalid completion response: missing text field".to_string(),
                )
            })
    }

    pub fn models(&self, refresh: bool) -> std::result::Result<Vec<ProviderInfo>, SidecarError> {
        let mut payload = json!({ "type": "models" });
        if refresh {
            payload["refresh"] = json!(true);
        }
        let value = self.request(payload, None, None, DEFAULT_TIMEOUT)?;
        providers_from(&value)
    }

    pub fn auth_status(
        &self,
        provider: Option<&str>,
    ) -> std::result::Result<Vec<ProviderInfo>, SidecarError> {
        let mut payload = json!({ "type": "auth_status" });
        if let Some(provider) = provider {
            payload["provider"] = json!(provider);
        }
        let value = self.request(payload, None, None, DEFAULT_TIMEOUT)?;
        providers_from(&value)
    }

    pub fn auth_set(&self, provider: &str, key: &str) -> std::result::Result<(), SidecarError> {
        self.request(
            json!({ "type": "auth_set", "provider": provider, "key": key }),
            None,
            None,
            DEFAULT_TIMEOUT,
        )?;
        Ok(())
    }

    fn auth_event(
        &self,
        request_id: &str,
        event: &Value,
        handler: &mut Option<&mut AuthEventHandler<'_>>,
    ) -> std::result::Result<(), SidecarError> {
        if let Some(handler) = handler {
            if let Some(mut reply) = handler(event)? {
                reply["type"] = json!("auth_input");
                reply["loginRequestId"] = json!(request_id);
                self.send(&reply)?;
            }
        }
        Ok(())
    }

    pub fn auth_login(
        &self,
        provider: &str,
        cancel: &AtomicBool,
        on_event: &mut AuthEventHandler<'_>,
    ) -> std::result::Result<(), SidecarError> {
        self.request_with_events(
            json!({"type":"auth_login", "provider":provider}),
            Some(cancel),
            None,
            Duration::from_secs(610),
            Some(on_event),
        )?;
        Ok(())
    }

    pub fn auth_logout(&self, provider: &str) -> std::result::Result<(), SidecarError> {
        self.request(
            json!({ "type": "auth_logout", "provider": provider }),
            None,
            None,
            DEFAULT_TIMEOUT,
        )?;
        Ok(())
    }

    pub fn ping(&self) -> std::result::Result<(), SidecarError> {
        self.request(
            json!({ "type": "ping" }),
            None,
            None,
            Duration::from_secs(10),
        )?;
        Ok(())
    }
}

impl Drop for SidecarClient {
    fn drop(&mut self) {
        // A socket connection belongs to a daemon: close it without killing.
        if let Some(child) = self.transport.child() {
            if let Ok(mut child) = child.lock() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

fn providers_from(value: &Value) -> std::result::Result<Vec<ProviderInfo>, SidecarError> {
    let providers = value.get("providers").cloned().unwrap_or_else(|| json!([]));
    serde_json::from_value(providers).map_err(|error| {
        SidecarError::Transport(format!(
            "could not parse the sidecar provider list: {error}"
        ))
    })
}

fn next_request_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    format!(
        "req-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed) + 1
    )
}

pub struct Sidecar {
    launch: SidecarLaunch,
    agent_dir: PathBuf,
    /// Socket for a persistent daemon; unused on Windows (spawn only).
    #[cfg_attr(not(unix), allow(dead_code))]
    socket: Option<PathBuf>,
    client: Option<Arc<SidecarClient>>,
    spawns: u32,
}

impl Sidecar {
    pub fn locate(workspace: &Workspace) -> Result<Self> {
        Ok(Self {
            launch: SidecarLaunch::discover()?,
            agent_dir: workspace.agent_dir.clone(),
            socket: socket_path(&workspace.agent_dir),
            client: None,
            spawns: 0,
        })
    }

    pub fn client(&mut self) -> Result<Arc<SidecarClient>> {
        let needs_client = self.client.as_ref().is_none_or(|client| !client.is_alive());
        if needs_client {
            #[cfg(unix)]
            if let Some(path) = self.socket.clone() {
                if let Ok(client) = SidecarClient::connect_socket(&path) {
                    // A manually selected socket must not silently use another profile's auth.
                    let identity = client.request(
                        json!({"type":"ping"}),
                        None,
                        None,
                        Duration::from_secs(10),
                    )?;
                    let actual = identity
                        .get("agentDir")
                        .and_then(Value::as_str)
                        .map(PathBuf::from);
                    let normalized = |path: &Path| {
                        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
                    };
                    if actual.is_none_or(|path| normalized(&path) != normalized(&self.agent_dir)) {
                        return Err(CliError::Message("sidecar socket belongs to a different auth profile (or an older sidecar); unset DOCFOO_SIDECAR_SOCKET or restart it with this profile's DOCFOO_AGENT_DIR".into()));
                    }
                    self.client = Some(Arc::new(client));
                    return Ok(Arc::clone(
                        self.client.as_ref().expect("sidecar client was set"),
                    ));
                }
            }
            if self.spawns >= MAX_SPAWNS {
                return Err(CliError::Message(
                    "docfoo-agent keeps stopping. Run `docfoo version --verbose` for details"
                        .to_string(),
                ));
            }
            if self.spawns > 0 {
                thread::sleep(Duration::from_secs(1 << (self.spawns - 1)));
            }
            self.client = Some(Arc::new(SidecarClient::spawn(
                &self.launch,
                &self.agent_dir,
            )?));
            self.spawns += 1;
        }
        Ok(Arc::clone(
            self.client.as_ref().expect("sidecar was spawned"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_delta_then_response_to_the_same_request() {
        let map = PendingMap::default();
        let (sender, receiver) = mpsc::channel();
        map.register("req-1", sender);

        assert!(map.route(&json!({"type":"stream_delta","requestId":"req-1","text":"a"})));
        assert!(map.route(
            &json!({"type":"complete_response","requestId":"req-1","success":true,"text":"ab"})
        ));

        assert_eq!(receiver.recv().unwrap()["text"], "a");
        assert_eq!(receiver.recv().unwrap()["text"], "ab");
        // The final frame removed the entry; a late delta is consumed but dropped.
        assert!(map.route(&json!({"type":"stream_delta","requestId":"req-1","text":"late"})));
    }

    #[test]
    fn unknown_frame_types_are_not_consumed() {
        let map = PendingMap::default();
        assert!(!map.route(&json!({"type":"ready"})));
        assert!(!map.route(&json!({"type":"something_else"})));
    }

    #[test]
    fn fatal_frame_fails_every_pending_request() {
        let map = PendingMap::default();
        let (sender, receiver) = mpsc::channel();
        map.register("req-1", sender);

        assert!(map.route(&json!({"type":"fatal","message":"boom"})));
        let frame = receiver.recv().unwrap();
        assert_eq!(frame["type"], "transport_error");
        assert_eq!(frame["error"], "boom");
    }

    #[test]
    fn completion_payload_carries_optional_fields() {
        let mut request =
            CompletionRequest::new("p/m", vec![json!({"role":"user","content":"hi"})]);
        request.max_tokens = Some(64);
        request.reasoning = Some("off".to_string());
        request.stream = true;
        request.response_format = Some(json!({"type":"json_object"}));
        let payload = request.to_payload();
        assert_eq!(payload["type"], "complete");
        assert_eq!(payload["maxTokens"], 64);
        assert_eq!(payload["reasoning"], "off");
        assert_eq!(payload["stream"], true);
        assert_eq!(payload["responseFormat"]["type"], "json_object");
    }
}
