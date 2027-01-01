//! The wire of `hc` (herdr-core), protocol generation 1: JSON-RPC, one message to a line, on a local
//! socket. After `hello` with `framed` the connection carries frames, which a terminal needs.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
pub mod endpoint;
mod stream;
pub use stream::*;
type OwnedReadHalf = tokio::io::ReadHalf<endpoint::Socket>;
type OwnedWriteHalf = tokio::io::WriteHalf<endpoint::Socket>;
use tokio::sync::mpsc;

const GENERATION: u64 = 1;
const NEEDED: [&str; 5] = ["framed", "attach", "events", "status", "automatic_input"];

const PATIENCE: Duration = Duration::from_secs(5);
/// A quiet subscription still hears a heartbeat every 15 seconds.
const SILENCE: Duration = Duration::from_secs(45);
const MAX_LINE: u64 = 16 << 20;
const MAX_FRAME: u32 = 16 << 20;

const DATA: u8 = 0;
const CREDIT: u8 = 1;
const CLOSE: u8 = 2;
const RESIZE: u8 = 3;
const AUTOMATIC_INPUT: u8 = 6;

/// Lines above the screen that a terminal shows first, where its program leaves any.
const HISTORY: u32 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Nobody answers, or the connection is lost.
    Down,
    /// Somebody answers who speaks another protocol, or not enough of this one.
    Outdated,
    /// It answered no.
    Refused,
}

impl From<std::io::Error> for Fault {
    fn from(_: std::io::Error) -> Self {
        Self::Down
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Terminal {
    pub address: String,
    pub state: String,
    pub cwd: String,
    pub created_ms: u64,
    #[serde(default)]
    pub title: String,
    pub status: Option<Status>,
    pub status_ms: Option<u64>,
    pub foreground: Option<Foreground>,
}

/// The words of the program itself.
#[derive(Clone, Debug, Deserialize)]
pub struct Status {
    pub app: Option<String>,
    pub state: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Foreground {
    pub cwd: String,
}

#[derive(Debug, Deserialize)]
pub struct Event {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub terminal: String,
    #[serde(default)]
    pub data: Value,
}

struct Connection {
    core_id: String,
    version: Option<String>,
    features: Vec<String>,
    from: BufReader<OwnedReadHalf>,
    to: OwnedWriteHalf,
}

#[derive(Deserialize)]
struct Reply {
    result: Option<Value>,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcError {
    #[serde(rename = "code")]
    _code: i64,
}

impl Connection {
    async fn open(socket: &Path, framed: bool) -> Result<Self, Fault> {
        #[derive(Deserialize)]
        struct Core {
            id: String,
        }
        #[derive(Deserialize)]
        struct Hello {
            version: Option<String>,
            core: Core,
            generation: u64,
            #[serde(default)]
            framed: bool,
            features: Vec<String>,
        }
        let (from, to) = tokio::io::split(
            tokio::time::timeout(Duration::from_millis(300), endpoint::connect(socket))
                .await
                .map_err(|_| Fault::Down)??,
        );
        let mut connection = Self {
            core_id: String::new(),
            version: None,
            features: Vec::new(),
            from: BufReader::new(from),
            to,
        };
        let asked = request(
            "hello",
            &json!({"generation": GENERATION, "framed": framed}),
        );
        connection.to.write_all(&asked).await?;
        // A core of another generation refuses.
        let hello: Hello = answer(&connection.line().await?).map_err(|_| Fault::Outdated)?;
        let enough = framed
            || NEEDED
                .iter()
                .all(|need| hello.features.iter().any(|has| has == need));
        if hello.generation != GENERATION
            || hello.framed != framed
            || !enough
            || hello.core.id.is_empty()
        {
            return Err(Fault::Outdated);
        }
        connection.core_id = hello.core.id;
        connection.version = hello.version;
        connection.features = hello.features;
        Ok(connection)
    }

    async fn line(&mut self) -> Result<Vec<u8>, Fault> {
        let mut line = Vec::new();
        (&mut self.from)
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)
            .await?;
        line.ends_with(b"\n").then_some(line).ok_or(Fault::Down)
    }
}

fn request(method: &str, params: &Value) -> Vec<u8> {
    let mut line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
        .to_string()
        .into_bytes();
    line.push(b'\n');
    line
}

fn answer<T: DeserializeOwned>(line: &[u8]) -> Result<T, Fault> {
    let reply: Reply = serde_json::from_slice(line).map_err(|_| Fault::Outdated)?;
    let result = match (reply.result, reply.error) {
        (Some(value), None) => value,
        (None, Some(_)) => return Err(Fault::Refused),
        _ => return Err(Fault::Outdated),
    };
    serde_json::from_value(result).map_err(|_| Fault::Outdated)
}

async fn within<T>(work: impl Future<Output = Result<T, Fault>>) -> Result<T, Fault> {
    tokio::time::timeout(PATIENCE, work)
        .await
        .unwrap_or(Err(Fault::Down))
}

/// Observe the answering core and the named local terminal on the same connection.
/// The caller chooses a minimal metadata projection. No process is launched.
pub async fn inspect<T: DeserializeOwned>(
    socket: &Path,
    address: &str,
) -> Result<(String, T), Fault> {
    let c = within(Connection::open(socket, false)).await?;
    let core = c.core_id.clone();
    let terminal = CoreCall(c)
        .send("terminal.get", &json!({"terminal":address}))
        .await?;
    Ok((core, terminal))
}

/// Connect and check identity before marking a launch as possibly sent.
pub struct CoreCall(Connection);

impl CoreCall {
    pub async fn open(socket: &Path, core_id: &str) -> Result<Self, Fault> {
        let connection = within(Connection::open(socket, false)).await?;
        if connection.core_id != core_id {
            return Err(Fault::Refused);
        }
        Ok(Self(connection))
    }

    pub async fn send<T: DeserializeOwned>(
        mut self,
        method: &str,
        params: &Value,
    ) -> Result<T, Fault> {
        within(async {
            self.0.to.write_all(&request(method, params)).await?;
            answer(&self.0.line().await?)
        })
        .await
    }
}

pub async fn call_on<T: DeserializeOwned>(
    socket: &Path,
    core_id: &str,
    method: &str,
    params: &Value,
) -> Result<T, Fault> {
    CoreCall::open(socket, core_id)
        .await?
        .send(method, params)
        .await
}

/// What changes from now on.
pub struct Events(Connection);

impl Events {
    pub fn core_id(&self) -> &str {
        &self.0.core_id
    }

    pub async fn next(&mut self) -> Result<Event, Fault> {
        #[derive(Deserialize)]
        #[serde(tag = "method", content = "params", rename_all = "lowercase")]
        enum Notification {
            Event(Event),
            Heartbeat {},
        }
        loop {
            let line = tokio::time::timeout(SILENCE, self.0.line())
                .await
                .map_err(|_| Fault::Down)??;
            match serde_json::from_slice(&line).map_err(|_| Fault::Outdated)? {
                Notification::Event(event) => return Ok(event),
                Notification::Heartbeat {} => {}
            }
        }
    }
}

/// Every terminal now, and then the changes, with nothing lost between the two.
pub async fn subscribe(socket: &Path) -> Result<(Vec<Terminal>, Events), Fault> {
    #[derive(Deserialize)]
    struct Snapshot {
        terminals: Vec<Terminal>,
    }
    within(async {
        let mut connection = Connection::open(socket, false).await?;
        let asked = request("events.subscribe", &json!({}));
        connection.to.write_all(&asked).await?;
        let snapshot: Snapshot = answer(&connection.line().await?)?;
        Ok((snapshot.terminals, Events(connection)))
    })
    .await
}

fn frame(channel: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(payload.len()).expect("a frame is far below 4 GB");
    let mut frame = Vec::with_capacity(9 + payload.len());
    frame.extend(channel.to_le_bytes());
    frame.push(kind);
    frame.extend(length.to_le_bytes());
    frame.extend(payload);
    frame
}

async fn read_frame(from: &mut BufReader<OwnedReadHalf>) -> Result<(u32, u8, Vec<u8>), Fault> {
    let channel = from.read_u32_le().await?;
    let kind = from.read_u8().await?;
    let length = from.read_u32_le().await?;
    if length > MAX_FRAME {
        return Err(Fault::Outdated);
    }
    let mut payload = vec![0; length as usize];
    from.read_exact(&mut payload).await?;
    Ok((channel, kind, payload))
}
