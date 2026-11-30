use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use lumen_core::Rgb;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpStream, ToSocketAddrs};
use tokio::sync::{broadcast, oneshot, Mutex as AsyncMutex};
use tokio::time::timeout;

use crate::controller::{parse_controller, Controller, Mode};
use crate::error::{protocol_err, Error, Result};
use crate::proto::{self, packet_id, Reader, HEADER_LEN, MAX_PROTOCOL};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The server's device list changed (device added, removed or rescanned).
    DeviceListUpdated,
    /// The connection ended.
    Disconnected,
}

#[derive(Clone, Debug)]
pub struct ConnectOptions {
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    /// How long to wait for the protocol-version reply before assuming a server that
    /// predates versioning (protocol 0).
    pub version_timeout: Duration,
    pub write_timeout: Duration,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(3),
            request_timeout: Duration::from_secs(5),
            version_timeout: Duration::from_millis(1500),
            write_timeout: Duration::from_secs(2),
        }
    }
}

/// Replies are matched to requests by `(packet id, device id)`, oldest request first.
type Pending = HashMap<(u32, u32), VecDeque<oneshot::Sender<Vec<u8>>>>;

struct Shared {
    writer: AsyncMutex<OwnedWriteHalf>,
    pending: StdMutex<Pending>,
    events: broadcast::Sender<Event>,
    closed: AtomicBool,
    opts: ConnectOptions,
}

impl Shared {
    fn dispatch(&self, dev: u32, pkt: u32, payload: Vec<u8>) {
        if pkt == packet_id::DEVICE_LIST_UPDATED {
            let _ = self.events.send(Event::DeviceListUpdated);
            return;
        }
        let mut pending = self.pending.lock().expect("pending map poisoned");
        let Some(queue) = pending.get_mut(&(pkt, dev)) else {
            tracing::trace!(pkt, dev, "ignoring unsolicited packet");
            return;
        };
        let mut payload = Some(payload);
        while let Some(tx) = queue.pop_front() {
            // A closed receiver means that request already timed out; try the next one.
            match tx.send(payload.take().expect("payload present")) {
                Ok(()) => break,
                Err(back) => payload = Some(back),
            }
        }
        if queue.is_empty() {
            pending.remove(&(pkt, dev));
        }
    }

    async fn write(&self, buf: &[u8]) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::Disconnected);
        }
        let mut w = self.writer.lock().await;
        let res = match timeout(self.opts.write_timeout, w.write_all(buf)).await {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(e)) => Err(Error::Io(e)),
            Err(_) => Err(Error::Timeout),
        };
        // A failed or partial write leaves the stream in an unknown state: drop the connection.
        self.closed.store(true, Ordering::Release);
        let _ = w.shutdown().await;
        res
    }

    async fn request(&self, dev: u32, pkt: u32, payload: &[u8], wait: Duration) -> Result<Vec<u8>> {
        let (tx, rx) = oneshot::channel();
        // Register before writing so a fast reply cannot be missed.
        self.pending.lock().expect("pending map poisoned").entry((pkt, dev)).or_default().push_back(tx);
        self.write(&proto::encode_packet(dev, pkt, payload)).await?;
        match timeout(wait, rx).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) => Err(Error::Disconnected),
            Err(_) => {
                if let Some(q) = self.pending.lock().expect("pending map poisoned").get_mut(&(pkt, dev)) {
                    q.retain(|s| !s.is_closed());
                }
                Err(Error::Timeout)
            }
        }
    }
}

async fn read_loop(mut rd: OwnedReadHalf, shared: Arc<Shared>) {
    let result: Result<()> = async {
        loop {
            let mut raw = [0u8; HEADER_LEN];
            rd.read_exact(&mut raw).await?;
            let header = proto::decode_header(&raw)?;
            let mut payload = vec![0u8; header.size as usize];
            rd.read_exact(&mut payload).await?;
            shared.dispatch(header.dev_id, header.pkt_id, payload);
        }
    }
    .await;
    if let Err(e) = result {
        tracing::debug!("openrgb reader stopped: {e}");
    }
    shared.closed.store(true, Ordering::Release);
    // Dropping the senders wakes every waiting request with `Disconnected`.
    shared.pending.lock().expect("pending map poisoned").clear();
    let _ = shared.events.send(Event::Disconnected);
}

/// Owns the connection. Dropping the last `Client` clone closes it: the reader task
/// would otherwise keep the socket (and its `Shared`) alive forever.
struct Inner {
    shared: Arc<Shared>,
    reader: tokio::task::AbortHandle,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
        self.reader.abort();
    }
}

/// Connection to one OpenRGB SDK server. Cheap to clone; clones share the connection,
/// which is closed when the last clone is dropped (or by `close`).
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
    protocol: u32,
    /// What the server answered to the version request, before it is capped at our own
    /// maximum (0 when it did not answer at all).
    server_protocol: u32,
}

impl Client {
    pub async fn connect(addr: impl ToSocketAddrs, client_name: &str) -> Result<Self> {
        Self::connect_with(addr, client_name, ConnectOptions::default()).await
    }

    pub async fn connect_with(addr: impl ToSocketAddrs, client_name: &str, opts: ConnectOptions) -> Result<Self> {
        let stream = timeout(opts.connect_timeout, TcpStream::connect(addr)).await.map_err(|_| Error::Timeout)??;
        stream.set_nodelay(true)?;
        let (rd, wr) = stream.into_split();
        let (events, _) = broadcast::channel(16);
        let shared = Arc::new(Shared {
            writer: AsyncMutex::new(wr),
            pending: StdMutex::new(HashMap::new()),
            events,
            closed: AtomicBool::new(false),
            opts,
        });
        let reader = tokio::spawn(read_loop(rd, shared.clone())).abort_handle();
        // From here on every early return drops `inner`, which stops the reader task.
        let inner = Arc::new(Inner { shared, reader });
        let shared = &inner.shared;

        // Tell the server the highest version we speak; it answers with its own maximum
        // and both sides use the lower of the two. Servers that predate versioning never
        // answer, which we treat as protocol 0.
        let reply = shared.request(0, packet_id::REQUEST_PROTOCOL_VERSION, &MAX_PROTOCOL.to_le_bytes(), shared.opts.version_timeout).await;
        let (server_protocol, protocol) = match reply {
            Ok(p) => {
                let theirs = Reader::new(&p).u32()?;
                (theirs, theirs.min(MAX_PROTOCOL))
            }
            Err(Error::Timeout) => (0, 0),
            Err(e) => return Err(e),
        };

        let mut name = client_name.as_bytes().to_vec();
        name.push(0);
        shared.write(&proto::encode_packet(0, packet_id::SET_CLIENT_NAME, &name)).await?;

        tracing::debug!(protocol, "connected to OpenRGB server");
        Ok(Self { inner, protocol, server_protocol })
    }

    /// Protocol version negotiated with the server (0..=5).
    pub fn protocol_version(&self) -> u32 {
        self.protocol
    }

    /// The highest protocol version the server said it speaks, uncapped (0 if it never
    /// answered, which is what a server that predates versioning does).
    pub fn server_protocol_version(&self) -> u32 {
        self.server_protocol
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.shared.events.subscribe()
    }

    pub fn is_closed(&self) -> bool {
        self.inner.shared.closed.load(Ordering::Acquire)
    }

    pub async fn controller_count(&self) -> Result<u32> {
        let shared = &self.inner.shared;
        let reply = shared.request(0, packet_id::REQUEST_CONTROLLER_COUNT, &[], shared.opts.request_timeout).await?;
        Reader::new(&reply).u32()
    }

    /// The unparsed description of one device, exactly as the server sent it. Useful to see
    /// what a device really reports when parsing it fails.
    pub async fn controller_raw(&self, index: u32) -> Result<Vec<u8>> {
        // Servers speaking protocol >= 1 read the client's version from this request.
        let version = self.protocol.to_le_bytes();
        let payload: &[u8] = if self.protocol == 0 { &[] } else { &version };
        let shared = &self.inner.shared;
        shared.request(index, packet_id::REQUEST_CONTROLLER_DATA, payload, shared.opts.request_timeout).await
    }

    pub async fn controller(&self, index: u32) -> Result<Controller> {
        let reply = self.controller_raw(index).await?;
        parse_controller(index, &reply, self.protocol)
    }

    pub async fn controllers(&self) -> Result<Vec<Controller>> {
        let n = self.controller_count().await?;
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n {
            out.push(self.controller(i).await?);
        }
        Ok(out)
    }

    /// Asks the server to switch the device to its Direct/Custom/Static per-LED mode.
    pub async fn set_custom_mode(&self, index: u32) -> Result<()> {
        self.inner.shared.write(&proto::encode_packet(index, packet_id::RGBCONTROLLER_SETCUSTOMMODE, &[])).await
    }

    /// Makes `mode` (the device's mode number `mode_index`) the active mode, with the settings it
    /// carries. Used to put a device back the way it was.
    pub async fn update_mode(&self, index: u32, mode_index: u32, mode: &Mode) -> Result<()> {
        let Ok(mode_index) = i32::try_from(mode_index) else {
            return protocol_err("mode index out of range");
        };
        self.inner.shared.write(&proto::encode_update_mode(index, mode_index, mode, self.protocol)).await
    }

    /// Sets every LED of a device. `colors` must have one entry per LED.
    pub async fn update_leds(&self, index: u32, colors: &[Rgb]) -> Result<()> {
        self.inner.shared.write(&proto::encode_update_leds(index, colors)?).await
    }

    pub async fn update_zone_leds(&self, index: u32, zone: u32, colors: &[Rgb]) -> Result<()> {
        self.inner.shared.write(&proto::encode_update_zone_leds(index, zone, colors)?).await
    }

    pub async fn update_single_led(&self, index: u32, led: u32, color: Rgb) -> Result<()> {
        let Ok(led) = i32::try_from(led) else {
            return protocol_err("LED index out of range");
        };
        self.inner.shared.write(&proto::encode_update_single_led(index, led, color)).await
    }

    /// Sends the colours of several devices in one write. Each entry is
    /// `(device index, one colour per LED)`.
    pub async fn update_leds_batch(&self, frames: &[(u32, &[Rgb])]) -> Result<()> {
        let mut buf = Vec::new();
        for (index, colors) in frames {
            buf.extend_from_slice(&proto::encode_update_leds(*index, colors)?);
        }
        if buf.is_empty() {
            return Ok(());
        }
        self.inner.shared.write(&buf).await
    }

    /// Returns once the server has processed everything sent before this call.
    ///
    /// The server handles one connection's packets strictly in order and answers this
    /// cheap request last, so awaiting it paces a sender to the server's real speed.
    /// Without it, a slow device lets stale frames pile up in socket buffers and the
    /// lights lag seconds behind the effect.
    pub async fn sync(&self) -> Result<()> {
        self.controller_count().await.map(|_| ())
    }

    /// Closes the connection; waiting requests fail with `Disconnected`.
    pub async fn close(&self) {
        self.inner.shared.closed.store(true, Ordering::Release);
        let mut w = self.inner.shared.writer.lock().await;
        let _ = w.shutdown().await;
    }
}
