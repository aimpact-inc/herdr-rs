use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use tokio::sync::{Notify, oneshot};

#[derive(Clone, Debug)]
pub struct Target {
    pub core: String,
    pub address: String,
    pub created_ms: u64,
}
#[derive(Clone, Debug)]
pub struct Viewer {
    pub cols: u16,
    pub rows: u16,
    pub foreground: Option<String>,
    pub background: Option<String>,
    pub again: bool,
}
#[derive(Deserialize)]
struct Opened {
    address: String,
    created_ms: u64,
    cols: u16,
    rows: u16,
    status: Option<Status>,
    status_ms: Option<u64>,
}
#[derive(Deserialize)]
struct Attached {
    channel: u32,
    terminal: Opened,
    #[serde(default)]
    automatic_input: bool,
    #[serde(default)]
    resize_notifications: bool,
}

pub struct Client(Connection, Target);
impl Client {
    /// One connection per viewer. The host selects the endpoint and version floor.
    pub async fn connect_existing(
        path: &Path,
        target: Target,
        minimum: Option<&str>,
    ) -> Result<Self, Fault> {
        let c = within(Connection::open(path, true)).await?;
        if c.core_id != target.core {
            return Err(Fault::Refused);
        }
        if let Some(floor) = minimum {
            let parse = |s: &str| semver::Version::parse(s).map_err(|_| Fault::Outdated);
            if parse(c.version.as_deref().ok_or(Fault::Outdated)?)? < parse(floor)? {
                return Err(Fault::Outdated);
            }
        }
        Ok(Self(c, target))
    }

    pub async fn observe(self, cols: u16, rows: u16) -> Result<ObserverStream, Fault> {
        let (stream, _) = self
            .open(
                Viewer {
                    cols,
                    rows,
                    foreground: None,
                    background: None,
                    again: false,
                },
                true,
            )
            .await?;
        Ok(ObserverStream(stream))
    }
    pub async fn interactive(self, viewer: Viewer) -> Result<InteractiveStream, Fault> {
        let (stream, input) = self.open(viewer, false).await?;
        Ok(InteractiveStream {
            runtime: tokio::runtime::Handle::current(),
            result_at_attach: stream.result,
            input,
            stream,
        })
    }

    async fn open(self, v: Viewer, observe: bool) -> Result<(Stream, InputSender), Fault> {
        let Self(mut c, target) = self;
        let capability = if observe {
            "resize_notifications"
        } else {
            "automatic_input"
        };
        if !["framed", "attach", capability]
            .iter()
            .all(|&k| c.features.iter().any(|f| f == k))
        {
            return Err(Fault::Outdated);
        }
        let matches = |t: &Opened| t.address == target.address && t.created_ms == target.created_ms;
        let a: Attached = within(async {
            // A normal attach can change PTY size. Reject a recycled address before it.
            let current: Opened = c
                .framed_call("terminal.get", json!({"terminal":target.address}))
                .await?;
            if !matches(&current) {
                return Err(Fault::Refused);
            }
            c.framed_call(
                "terminal.attach",
                json!({
                    "terminal":target.address, "cols":v.cols, "rows":v.rows,
                    "history":HISTORY,"observe":observe,"resize_notifications":observe,
                    "resumed":v.again,"display":{"fg":v.foreground,"bg":v.background}
                }),
            )
            .await
        })
        .await?;
        if !matches(&a.terminal) {
            return Err(Fault::Refused);
        }
        if a.channel == 0
            || (observe && !a.resize_notifications)
            || (!observe && !a.automatic_input)
        {
            return Err(Fault::Outdated);
        }
        Ok(start(c, a, observe))
    }
}
impl Connection {
    async fn framed_call<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<T, Fault> {
        self.to
            .write_all(&frame(0, DATA, &request(method, &params)))
            .await?;
        let (0, DATA, body) = read_frame(&mut self.from).await? else {
            return Err(Fault::Outdated);
        };
        answer(&body)
    }
}

#[derive(Default)]
struct Credit {
    pending: AtomicU32,
    ready: Notify,
}
/// One use only. Dropping a batch cannot grant credit for unconsumed output.
pub struct Batch(Vec<u8>, Arc<Credit>);
impl Batch {
    pub fn consume(self, write: impl FnOnce(&[u8])) -> usize {
        write(&self.0);
        let n = self.0.len();
        // Unreturned bytes are bounded by the core's 256 KiB window per stream.
        if n != 0 && self.1.pending.fetch_add(n as u32, Ordering::Release) == 0 {
            self.1.ready.notify_one();
        }
        n
    }
}
pub enum Output {
    Grid(u16, u16),
    Bytes(Batch),
}
#[derive(Debug)]
pub enum Input {
    Typed(Vec<u8>),
    Automatic(Vec<u8>),
    Size(u16, u16),
    Focus(bool),
    Facts(serde_json::Map<String, Value>),
}
#[derive(Clone)]
pub struct InputSender(mpsc::Sender<Input>, Arc<AtomicBool>);
impl InputSender {
    pub fn send(&self, input: Input) -> Result<(), mpsc::error::TrySendError<Input>> {
        if !self.1.load(Ordering::Acquire) {
            return Err(mpsc::error::TrySendError::Closed(input));
        }
        self.0.try_send(input)
    }
    /// Only reassert size on an explicit activation of the interactive view.
    pub fn claim_size(&self, cols: u16, rows: u16) -> Result<(), mpsc::error::TrySendError<Input>> {
        self.send(Input::Size(cols, rows))
    }
}
struct Stream {
    result: Option<u64>,
    output: mpsc::Receiver<Output>,
    _close: oneshot::Sender<()>,
    enabled: Arc<AtomicBool>,
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.enabled.store(false, Ordering::Release);
    }
}
pub struct ObserverStream(Stream);
impl ObserverStream {
    pub async fn recv(&mut self) -> Option<Output> {
        self.0.output.recv().await
    }
}
pub struct InteractiveStream {
    runtime: tokio::runtime::Handle,
    pub result_at_attach: Option<u64>,
    pub input: InputSender,
    stream: Stream,
}
impl InteractiveStream {
    pub async fn recv(&mut self) -> Option<Output> {
        self.stream.output.recv().await
    }
    /// Retain this viewer during a short handoff. Obtain a new paint before displaying again.
    pub fn park(self, limit: Duration) -> Hold {
        self.input.1.store(false, Ordering::Release);
        let mut stream = self.stream;
        let task = self.runtime.spawn(async move {
            let _ = tokio::time::timeout(limit, async {
                while let Some(output) = stream.output.recv().await {
                    if let Output::Bytes(batch) = output {
                        batch.consume(|_| {});
                    }
                }
            })
            .await;
        });
        Hold(task)
    }
}
pub struct Hold(tokio::task::JoinHandle<()>);
impl Drop for Hold {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn start(c: Connection, a: Attached, observe: bool) -> (Stream, InputSender) {
    let Connection {
        mut from, mut to, ..
    } = c;
    let channel = a.channel;
    let (input, mut inputs) = mpsc::channel(256);
    let (outputs, output) = mpsc::channel(32);
    let (close, mut closed) = oneshot::channel();
    let enabled = Arc::new(AtomicBool::new(!observe));
    let sender = InputSender(input, enabled.clone());
    let credit = Arc::new(Credit::default());
    let grants = credit.clone();
    let reader = async move {
        if observe
            && outputs
                .send(Output::Grid(a.terminal.cols, a.terminal.rows))
                .await
                .is_err()
        {
            return;
        }
        while let Ok((id, kind, payload)) = read_frame(&mut from).await {
            if id != channel {
                continue;
            }
            let msg = match (kind, payload.as_slice()) {
                (DATA, _) => Output::Bytes(Batch(payload, credit.clone())),
                (RESIZE, [a, b, c, d]) if observe => {
                    Output::Grid(u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d]))
                }
                _ => break,
            };
            if outputs.send(msg).await.is_err() {
                break;
            }
        }
    };
    let result = a
        .terminal
        .status
        .filter(|s| s.state == "done")
        .and(a.terminal.status_ms);
    tokio::spawn(async move {
        let writer = async {
            loop {
                let bytes = tokio::select! {
                    _=grants.ready.notified()=>{
                        let n=grants.pending.swap(0,Ordering::AcqRel);
                        if n==0{continue}
                        frame(channel,CREDIT,&n.to_le_bytes())
                    }
                    Some(next)=inputs.recv()=>match next {
                        _ if !enabled.load(Ordering::Acquire)=>continue,
                        Input::Typed(b)=>frame(channel,DATA,&b),
                        Input::Automatic(b)=>frame(channel,AUTOMATIC_INPUT,&b),
                        Input::Size(c,r)=>frame(channel,RESIZE,&[c.to_le_bytes(),r.to_le_bytes()].concat()),
                        Input::Focus(on)=>frame(channel,4,&[u8::from(on)]),
                        Input::Facts(f)=>frame(channel,5,&Value::Object(f).to_string().into_bytes()),
                    },
                    _=&mut closed=>break,
                };
                if to.write_all(&bytes).await.is_err() {
                    return;
                }
            }
            let _ = to.write_all(&frame(channel, CLOSE, &[])).await;
        };
        tokio::select! {_=reader=>{},_=writer=>{}}
    });
    (
        Stream {
            result,
            output,
            _close: close,
            enabled: sender.1.clone(),
        },
        sender,
    )
}
