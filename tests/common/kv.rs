//! For `tests/kv_replay.rs`: an in-process RESP server that stores what it is
//! sent, a trace writer, one closed-loop replay against the server, and
//! [`isolated`], which runs a test in its own process.
//!
//! With [`Hooks::rdma_address`] set the server also answers the large-object
//! module's `BLOB.RDMA_*` control commands, without moving any bytes over a
//! fabric; see [`Hooks::rdma_address`].

use cachecannon::{ColorMode, Config, OutputFormat, create_formatter, run_benchmark_full};
use kvtrace::{ObjectKind, Request, RequestWriter};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Wall time within which a replay that should end before `duration` (60 s
/// in [`replay_file`]) must finish. It covers startup, which fills a 1 GiB
/// value pool and takes about 3.4 s alone, plus the replay; one run of a
/// whole timed test took 11.8 s in a loaded suite on macOS. A run that
/// reaches `duration` exceeds it.
pub const RUN_BOUND: Duration = Duration::from_secs(30);

/// Tokens per chunk in every test trace.
pub const CHUNK_TOKENS: u32 = 16;

/// Key of chunk `chunk`'s object on `rank`, as the replay writes it with the
/// default prefix and hex format.
pub fn key(chunk: u64, rank: u64) -> Vec<u8> {
    let id = kvtrace::obj_id(chunk, ObjectKind::Kv, rank).unwrap();
    format!("kv:{id:016x}").into_bytes()
}

/// One command the server received: its name (upper case), key, the
/// arguments after the key (for a SET, those after the value, such as
/// `EX <ttl>`), the connection it came on (numbered from 0 in accept order),
/// and when it was read.
#[derive(Debug, Clone)]
pub struct Op {
    pub cmd: String,
    pub key: Vec<u8>,
    pub args: Vec<String>,
    pub conn: usize,
    pub at: Instant,
}

/// Upper bound on how long [`WaitBeforeExists`] holds an `EXISTS` reply so a
/// missing store fails the test instead of hanging the server thread forever.
const WAIT_BEFORE_EXISTS_BOUND: Duration = Duration::from_secs(5);

/// Hold an `EXISTS` of `key` until the server has stored and replied to at
/// least `sets` SETs (`SET`, `BLOB.TCP_SET`, or `BLOB.RDMA_SET`) and any
/// `close_after_sets` triggered at or before that SET has shut down its
/// connection.
///
/// Only triggers once `key` has already been seen by `EXISTS` at least `skip`
/// times: [`Self::on_repeat`] (`skip = 1`) lets a cold first lookup proceed
/// and holds the repeat lookup, while [`Self::on_first`] (`skip = 0`) holds
/// the first lookup of a distinct later key.
pub struct WaitBeforeExists {
    pub key: Vec<u8>,
    pub skip: usize,
    pub sets: usize,
}

impl WaitBeforeExists {
    /// Hold the first `EXISTS` of `key` until `sets` SETs have been replied to.
    pub fn on_first(key: Vec<u8>, sets: usize) -> Self {
        Self { key, skip: 0, sets }
    }

    /// Hold the second (and any subsequent) `EXISTS` of `key` until `sets`
    /// SETs have been replied to.
    pub fn on_repeat(key: Vec<u8>, sets: usize) -> Self {
        Self { key, skip: 1, sets }
    }
}

/// Server-side changes made at a set point, standing in for an eviction.
#[derive(Default)]
pub struct Hooks {
    /// Once this many SETs have been stored, delete these keys.
    pub delete_after_sets: Option<(usize, Vec<Vec<u8>>)>,
    /// The first time an EXISTS for this key answers 1, delete the key, so
    /// the GET that follows misses.
    pub evict_after_exists: Option<Vec<u8>>,
    /// Hold the reply to the first SET of this key this long. Other
    /// connections are served meanwhile.
    pub delay_set: Option<(Vec<u8>, Duration)>,
    /// Hold the reply to the first GET of this key this long. Other
    /// connections are served meanwhile.
    pub delay_get: Option<(Vec<u8>, Duration)>,
    /// Shut down the connection that sends the first GET of this key,
    /// without replying.
    pub close_on_get: Option<Vec<u8>>,
    /// After replying to this many SETs in total, wait this long and close
    /// the connection, as a server closes an idle connection.
    pub close_after_sets: Option<(usize, Duration)>,
    /// With `close_after_sets`: stop accepting connections when it closes,
    /// so every reconnect is refused while the other connections stay open.
    pub refuse_after_close: bool,
    /// After replying to this many SETs in total, wait this long and shut
    /// down every connection open then, as an idle timeout closing all idle
    /// connections at once.
    pub close_all_after_sets: Option<(usize, Duration)>,
    /// With `close_all_after_sets`: stop accepting connections when they are
    /// shut, so every reconnect is refused.
    pub refuse_after_close_all: bool,
    /// With `close_all_after_sets`: from then on accept connections and shut
    /// each down at once.
    pub drop_new_after_close_all: bool,
    /// Require the large-object module's TCP commands (`BLOB.TCP_GET` and
    /// `BLOB.TCP_SET`): store keys as module values, answer plain `GET` and
    /// `SET` with `WRONGTYPE`, and reject wrong argument counts on
    /// `BLOB.TCP_*`.
    pub largeobj: bool,
    /// Answer `BLOB.RDMA_HELLO` with this fabric address (hex), and
    /// `BLOB.RDMA_GET` and `BLOB.RDMA_SET` as the large-object module does,
    /// with no RMA: a SET stores zeros of the length it names and a GET
    /// reports the stored length without writing the client's buffer. This
    /// covers the replay's control channel and accounting under
    /// `protocol = "dma"`, not the transfers.
    pub rdma_address: Option<String>,
    /// With `close_after_sets` and `rdma_address`: clear `rdma_address` when
    /// the connection closes so subsequent `BLOB.RDMA_HELLO` handshakes fail.
    pub fail_rdma_hello_after_close: bool,
    /// With `rdma_address`: answer the first `BLOB.RDMA_GET` of this key with a
    /// RESP error reply (`-ERR ...`).
    pub error_on_rdma_get: Option<Vec<u8>>,
    /// With `rdma_address`: answer the first `BLOB.RDMA_GET` of this key with a
    /// receipt reporting one byte more than the advertised capacity.
    pub oversized_rdma_get: Option<Vec<u8>>,
    /// Barriers holding an `EXISTS` until earlier async stores (and any
    /// `close_after_sets` they trigger) have completed on the server.
    pub wait_before_exists: Vec<WaitBeforeExists>,
    /// Answer every `EXPIRE` with 0, as for a key that expired or was
    /// evicted, without changing the store.
    pub expire_answers_zero: bool,
    /// Shut down the connection that sends the first EXPIRE of this key,
    /// without replying.
    pub close_on_expire: Option<Vec<u8>>,
    /// Hold the reply to the first EXPIRE of this key this long.
    pub delay_expire: Option<(Vec<u8>, Duration)>,
    /// Answer the first EXPIRE of this key with an error.
    pub error_on_expire: Option<Vec<u8>>,
    /// Hold the reply to the first DEL of this key this long.
    pub delay_del: Option<(Vec<u8>, Duration)>,
    /// Answer the first DEL of this key with an error, leaving the key.
    pub error_on_del: Option<Vec<u8>>,
    /// Shut down the connection that sends the first DEL of this key,
    /// without replying.
    pub close_on_del: Option<Vec<u8>>,
    /// Shut down the connection that sends the first SET of this key,
    /// without replying or storing it.
    pub close_on_set: Option<Vec<u8>>,
}

#[derive(Default)]
struct State {
    store: HashMap<Vec<u8>, Vec<u8>>,
    log: Vec<Op>,
    sets: usize,
    /// SETs whose reply has already been written to the socket.
    sets_replied: usize,
    /// Number of `EXISTS` commands received per key so far, for `wait_before_exists`.
    exists_seen: HashMap<Vec<u8>, usize>,
    /// `close_after_sets` hooks currently sleeping before closing their socket.
    pending_closes: usize,
    hooks: Hooks,
    /// Every connection accepted, for `close_all_after_sets`.
    streams: Vec<TcpStream>,
    /// Set by `refuse_after_close_all`: the listener closes.
    refusing: bool,
    /// Set by `drop_new_after_close_all`.
    dropping_new: bool,
    /// Connections accepted so far.
    accepted: usize,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

/// A RESP2 server holding every SET in memory. Answers PING, EXISTS (one
/// key), GET, SET, EXPIRE and DEL. It records the arguments of SET and
/// EXPIRE but keeps no expiry: `SET ... EX` stores the value for good, and
/// `EXPIRE` answers 1 for a stored key and 0 otherwise.
#[derive(Clone, Default)]
pub struct Server {
    shared: Arc<Shared>,
}

impl Server {
    pub fn with_hooks(hooks: Hooks) -> Self {
        let s = Self::default();
        s.shared.state.lock().unwrap().hooks = hooks;
        s
    }

    /// Every command received so far, in order.
    pub fn log(&self) -> Vec<Op> {
        self.shared.state.lock().unwrap().log.clone()
    }

    /// Keys of the SETs received, in order.
    pub fn sets(&self) -> Vec<Vec<u8>> {
        self.ops("SET")
    }

    /// Keys of the `cmd` commands received, in order.
    pub fn ops(&self, cmd: &str) -> Vec<Vec<u8>> {
        self.log()
            .into_iter()
            .filter(|o| o.cmd == cmd)
            .map(|o| o.key)
            .collect()
    }

    /// Length of the value stored at `key`.
    pub fn value_len(&self, key: &[u8]) -> Option<usize> {
        self.shared
            .state
            .lock()
            .unwrap()
            .store
            .get(key)
            .map(Vec::len)
    }

    pub fn spawn(&self) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let shared = Arc::clone(&self.shared);
        // Non-blocking, so the listener can be closed to refuse reconnects.
        listener.set_nonblocking(true).unwrap();
        std::thread::spawn(move || {
            loop {
                if shared.state.lock().unwrap().refusing {
                    return;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        if shared.state.lock().unwrap().dropping_new {
                            let _ = stream.shutdown(std::net::Shutdown::Both);
                            continue;
                        }
                        let conn = {
                            let mut st = shared.state.lock().unwrap();
                            if st.hooks.close_all_after_sets.is_some() {
                                st.streams.push(stream.try_clone().unwrap());
                            }
                            st.accepted += 1;
                            st.accepted - 1
                        };
                        let shared = Arc::clone(&shared);
                        std::thread::spawn(move || serve(stream, conn, shared));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(1)),
                }
            }
        });
        addr
    }
}

/// Decrements `State::pending_closes` and wakes any waiting `EXISTS` when a
/// `close_after_sets` handler finishes (or exits early on write failure).
struct PendingClose<'a>(&'a Shared);

impl Drop for PendingClose<'_> {
    fn drop(&mut self) {
        let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pending_closes -= 1;
        self.0.changed.notify_all();
    }
}

/// Read one CRLF-terminated line, without the CRLF. `None` at EOF.
fn read_line(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    if reader.read_until(b'\n', &mut line).ok()? == 0 {
        return None;
    }
    line.truncate(line.len().saturating_sub(2));
    Some(line)
}

fn serve(stream: TcpStream, conn: usize, shared: Arc<Shared>) {
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let mut rdma_hello_done = false;
    while let Some(header) = read_line(&mut reader) {
        let n: usize = std::str::from_utf8(&header[1..]).unwrap().parse().unwrap();
        let mut args = Vec::with_capacity(n);
        for _ in 0..n {
            let len_line = read_line(&mut reader).unwrap();
            let len: usize = std::str::from_utf8(&len_line[1..])
                .unwrap()
                .parse()
                .unwrap();
            let mut arg = vec![0u8; len + 2];
            reader.read_exact(&mut arg).unwrap();
            arg.truncate(len);
            args.push(arg);
        }
        let cmd = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
        let key = args.get(1).cloned().unwrap_or_default();
        let mut delay = None;
        let mut close = None;
        let mut is_set = false;
        let mut pending_close = None;
        let reply: Vec<u8> = {
            let mut st = shared.state.lock().unwrap();
            if cmd == "EXISTS" {
                let prior = *st.exists_seen.get(&key).unwrap_or(&0);
                *st.exists_seen.entry(key.clone()).or_insert(0) += 1;
                let need_sets = st
                    .hooks
                    .wait_before_exists
                    .iter()
                    .filter(|w| w.key == key && prior >= w.skip)
                    .map(|w| w.sets)
                    .max();
                if let Some(need) = need_sets {
                    let deadline = Instant::now() + WAIT_BEFORE_EXISTS_BOUND;
                    while st.sets_replied < need || st.pending_closes > 0 {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        let (guard, timeout) = shared.changed.wait_timeout(st, remaining).unwrap();
                        st = guard;
                        if timeout.timed_out() {
                            break;
                        }
                    }
                }
            }
            // SET's value is not kept in the log; the store has it.
            let first_arg = if cmd == "SET" { 3 } else { 2 };
            st.log.push(Op {
                cmd: cmd.clone(),
                key: key.clone(),
                args: args
                    .iter()
                    .skip(first_arg)
                    .map(|a| String::from_utf8_lossy(a).into_owned())
                    .collect(),
                conn,
                at: Instant::now(),
            });
            match (cmd.as_str(), st.hooks.largeobj) {
                ("PING", _) => b"+PONG\r\n".to_vec(),
                ("HELLO", _) => b"+OK\r\n".to_vec(),
                ("EXISTS", _) => {
                    let found = st.store.contains_key(&key);
                    if found && st.hooks.evict_after_exists.as_ref() == Some(&key) {
                        st.hooks.evict_after_exists = None;
                        st.store.remove(&key);
                    }
                    format!(":{}\r\n", u8::from(found)).into_bytes()
                }
                ("BLOB.TCP_GET", true) if args.len() != 2 => {
                    b"-ERR wrong number of arguments for 'blob.tcp_get' command\r\n".to_vec()
                }
                ("BLOB.TCP_SET", true) if args.len() != 3 => {
                    b"-ERR wrong number of arguments for 'blob.tcp_set' command\r\n".to_vec()
                }
                ("GET" | "SET", true) => {
                    b"-WRONGTYPE Operation against a key holding the wrong kind of value\r\n"
                        .to_vec()
                }
                ("BLOB.TCP_GET" | "BLOB.TCP_SET", false) => b"-ERR unknown command\r\n".to_vec(),
                ("GET", false) | ("BLOB.TCP_GET", true) => {
                    if st.hooks.delay_get.as_ref().is_some_and(|(k, _)| *k == key) {
                        delay = st.hooks.delay_get.take().map(|(_, d)| d);
                    }
                    if st.hooks.close_on_get.as_ref() == Some(&key) {
                        st.hooks.close_on_get = None;
                        drop(st);
                        let _ = writer.shutdown(std::net::Shutdown::Both);
                        return;
                    }
                    match st.store.get(&key) {
                        Some(v) => {
                            let mut r = format!("${}\r\n", v.len()).into_bytes();
                            r.extend_from_slice(v);
                            r.extend_from_slice(b"\r\n");
                            r
                        }
                        None => b"$-1\r\n".to_vec(),
                    }
                }
                ("BLOB.RDMA_HELLO", _) => match st.hooks.rdma_address {
                    Some(_) if args.len() != 2 => {
                        b"-ERR wrong number of arguments for 'blob.rdma_hello' command\r\n".to_vec()
                    }
                    Some(_) if rdma_hello_done => {
                        b"-ERR BLOB.RDMA_HELLO already sent on this connection\r\n".to_vec()
                    }
                    Some(ref address) => {
                        rdma_hello_done = true;
                        format!("*1\r\n${}\r\n{address}\r\n", address.len()).into_bytes()
                    }
                    None => b"-ERR unknown command\r\n".to_vec(),
                },
                // `BLOB.RDMA_GET <key> <rkey> <address> <capacity>`: the byte
                // count and a CRC-32c the client does not check without
                // `dma.checksum`.
                ("BLOB.RDMA_GET", _) if st.hooks.rdma_address.is_none() => {
                    b"-ERR unknown command\r\n".to_vec()
                }
                ("BLOB.RDMA_GET", _) if args.len() != 5 => {
                    b"-ERR wrong number of arguments for 'blob.rdma_get' command\r\n".to_vec()
                }
                ("BLOB.RDMA_GET", _) if !rdma_hello_done => {
                    b"-ERR BLOB.RDMA_GET before BLOB.RDMA_HELLO\r\n".to_vec()
                }
                ("BLOB.RDMA_GET", _) => {
                    if let Some(capacity) = std::str::from_utf8(&args[4])
                        .ok()
                        .and_then(|s| s.parse::<usize>().ok())
                    {
                        if st.hooks.delay_get.as_ref().is_some_and(|(k, _)| *k == key) {
                            delay = st.hooks.delay_get.take().map(|(_, d)| d);
                        }
                        if st.hooks.close_on_get.as_ref() == Some(&key) {
                            st.hooks.close_on_get = None;
                            drop(st);
                            let _ = writer.shutdown(std::net::Shutdown::Both);
                            return;
                        }
                        if st.hooks.error_on_rdma_get.as_ref() == Some(&key) {
                            st.hooks.error_on_rdma_get = None;
                            b"-ERR injected rdma get error\r\n".to_vec()
                        } else if st.hooks.oversized_rdma_get.as_ref() == Some(&key) {
                            st.hooks.oversized_rdma_get = None;
                            format!("*2\r\n:{}\r\n:0\r\n", capacity + 1).into_bytes()
                        } else {
                            match st.store.get(&key) {
                                Some(v) if v.len() > capacity => {
                                    b"-ERR value exceeds advertised buffer capacity\r\n".to_vec()
                                }
                                Some(v) => format!("*2\r\n:{}\r\n:0\r\n", v.len()).into_bytes(),
                                None => b"$-1\r\n".to_vec(),
                            }
                        }
                    } else {
                        b"-ERR invalid capacity for 'blob.rdma_get'\r\n".to_vec()
                    }
                }
                // `BLOB.RDMA_SET <key> <length> <rkey> <address> <length>`.
                ("BLOB.RDMA_SET", _) if st.hooks.rdma_address.is_none() => {
                    b"-ERR unknown command\r\n".to_vec()
                }
                ("BLOB.RDMA_SET", _) if args.len() != 6 => {
                    b"-ERR wrong number of arguments for 'blob.rdma_set' command\r\n".to_vec()
                }
                ("BLOB.RDMA_SET", _) if !rdma_hello_done => {
                    b"-ERR BLOB.RDMA_SET before BLOB.RDMA_HELLO\r\n".to_vec()
                }
                ("BLOB.RDMA_SET", _)
                    if std::str::from_utf8(&args[2])
                        .ok()
                        .and_then(|s| s.parse::<usize>().ok())
                        .zip(
                            std::str::from_utf8(&args[5])
                                .ok()
                                .and_then(|s| s.parse::<usize>().ok()),
                        )
                        .is_none_or(|(a, b)| a != b) =>
                {
                    b"-ERR BLOB.RDMA_SET lengths differ\r\n".to_vec()
                }
                ("SET", false) if st.hooks.close_on_set.as_ref() == Some(&key) => {
                    st.hooks.close_on_set = None;
                    drop(st);
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                    return;
                }
                ("SET", false) | ("BLOB.TCP_SET", true) | ("BLOB.RDMA_SET", _) => {
                    if st.hooks.delay_set.as_ref().is_some_and(|(k, _)| *k == key) {
                        delay = st.hooks.delay_set.take().map(|(_, d)| d);
                    }
                    let value = if cmd == "BLOB.RDMA_SET" {
                        let len: usize = std::str::from_utf8(&args[2]).unwrap().parse().unwrap();
                        vec![0u8; len]
                    } else {
                        args[2].clone()
                    };
                    st.store.insert(key, value);
                    st.sets += 1;
                    is_set = true;
                    if st.hooks.close_after_sets.is_some_and(|(n, _)| n == st.sets) {
                        close = st.hooks.close_after_sets.take().map(|(_, d)| d);
                        st.pending_closes += 1;
                        pending_close = Some(PendingClose(&shared));
                    }
                    if st
                        .hooks
                        .close_all_after_sets
                        .is_some_and(|(n, _)| n == st.sets)
                    {
                        let (_, after) = st.hooks.close_all_after_sets.take().unwrap();
                        let refuse = st.hooks.refuse_after_close_all;
                        let drop_new = st.hooks.drop_new_after_close_all;
                        let all: Vec<TcpStream> =
                            st.streams.iter().map(|s| s.try_clone().unwrap()).collect();
                        let shared = Arc::clone(&shared);
                        std::thread::spawn(move || {
                            std::thread::sleep(after);
                            if refuse {
                                shared.state.lock().unwrap().refusing = true;
                            }
                            if drop_new {
                                shared.state.lock().unwrap().dropping_new = true;
                            }
                            for s in all {
                                let _ = s.shutdown(std::net::Shutdown::Both);
                            }
                        });
                    }
                    if let Some((after, _)) = st.hooks.delete_after_sets
                        && st.sets == after
                    {
                        let (_, keys) = st.hooks.delete_after_sets.take().unwrap();
                        for k in keys {
                            st.store.remove(&k);
                        }
                    }
                    b"+OK\r\n".to_vec()
                }
                ("EXPIRE", _) if st.hooks.close_on_expire.as_ref() == Some(&key) => {
                    st.hooks.close_on_expire = None;
                    drop(st);
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                    return;
                }
                ("EXPIRE", _) if st.hooks.error_on_expire.as_ref() == Some(&key) => {
                    st.hooks.error_on_expire = None;
                    b"-ERR injected\r\n".to_vec()
                }
                ("EXPIRE", _) => {
                    if st
                        .hooks
                        .delay_expire
                        .as_ref()
                        .is_some_and(|(k, _)| *k == key)
                    {
                        delay = st.hooks.delay_expire.take().map(|(_, d)| d);
                    }
                    let found = st.store.contains_key(&key) && !st.hooks.expire_answers_zero;
                    format!(":{}\r\n", u8::from(found)).into_bytes()
                }
                ("DEL", _) if st.hooks.close_on_del.as_ref() == Some(&key) => {
                    st.hooks.close_on_del = None;
                    drop(st);
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                    return;
                }
                ("DEL", _) if st.hooks.error_on_del.as_ref() == Some(&key) => {
                    st.hooks.error_on_del = None;
                    b"-ERR injected\r\n".to_vec()
                }
                ("DEL", _) => {
                    if st.hooks.delay_del.as_ref().is_some_and(|(k, _)| *k == key) {
                        delay = st.hooks.delay_del.take().map(|(_, d)| d);
                    }
                    format!(":{}\r\n", u8::from(st.store.remove(&key).is_some())).into_bytes()
                }
                _ => b"+OK\r\n".to_vec(),
            }
        };
        if let Some(d) = delay {
            std::thread::sleep(d);
        }
        if writer.write_all(&reply).is_err() {
            return;
        }
        if is_set {
            let mut st = shared.state.lock().unwrap();
            st.sets_replied += 1;
            if close.is_none() {
                shared.changed.notify_all();
            }
        }
        if let Some(after) = close {
            std::thread::sleep(after);
            {
                let mut st = shared.state.lock().unwrap();
                if st.hooks.refuse_after_close {
                    st.refusing = true;
                }
                if st.hooks.fail_rdma_hello_after_close {
                    st.hooks.rdma_address = None;
                }
            }
            // Shut down rather than only drop: another handle to the socket
            // (kept for `close_all_after_sets`) would keep it open.
            let _ = writer.shutdown(std::net::Shutdown::Both);
            // Let the client's event loop observe the FIN before a waiting
            // EXISTS unblocks and queues a task onto this connection.
            std::thread::sleep(Duration::from_millis(20));
            drop(pending_close);
            return;
        }
    }
}

/// A trace request: `chunks` full chunks of [`CHUNK_TOKENS`], arriving at
/// `timestamp_ms`, with `input_tokens` prompt tokens.
pub fn request(req_id: u64, timestamp_ms: i64, chunks: &[u64], input_tokens: u32) -> Request {
    Request::new(
        timestamp_ms * 1_000_000,
        req_id,
        input_tokens,
        1,
        chunks.to_vec(),
    )
}

/// Filter `requests` through local tiers of `tiers`' capacities, one engine
/// instance, as `cachesim kv tiers` does (it runs kvtrace's
/// `filter_to_parquet`), at the 4 bytes of KV per token [`replay`] defaults
/// to, and return the version 2 file.
pub fn write_filtered_trace(requests: &[Request], tiers: kvtrace::TierConfig) -> PathBuf {
    write_filtered_trace_with(requests, tiers, 4)
}

/// [`write_filtered_trace`] with the filter's geometry at
/// `kv_bytes_per_token`.
pub fn write_filtered_trace_with(
    requests: &[Request],
    tiers: kvtrace::TierConfig,
    kv_bytes_per_token: u64,
) -> PathBuf {
    let input = write_trace(requests);
    let output = temp_path("filtered.parquet");
    let geometry = kvtrace::Geometry::new(kvtrace::ModelSizes::explicit(kv_bytes_per_token, 0));
    kvtrace::filter_to_parquet(
        &input,
        &output,
        &kvtrace::FilterOptions::new(tiers),
        &geometry,
        1024,
    )
    .unwrap();
    std::fs::remove_file(&input).unwrap();
    output
}

/// The requests of the request trace at `path`, as kvtrace reads them.
pub fn read_trace(path: &PathBuf) -> Vec<Request> {
    kvtrace::RequestReader::open(path)
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// A file under the temp directory unique to this process.
pub fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("cachecannon-kv-{}-{name}", std::process::id()))
}

/// Write `requests` as a kvtrace request trace with [`CHUNK_TOKENS`].
pub fn write_trace(requests: &[Request]) -> PathBuf {
    let path = temp_path("trace.parquet");
    let mut w = RequestWriter::create(&path, CHUNK_TOKENS, 1024).unwrap();
    for r in requests {
        w.write(r).unwrap();
    }
    w.finish().unwrap();
    path
}

/// Write `requests` in the given order, which need not be timestamp order,
/// as a request trace kvtrace's writer would refuse: the same schema and
/// metadata, through arrow directly.
pub fn write_unordered_trace(requests: &[Request]) -> PathBuf {
    use arrow::array::{
        ArrayRef, ListBuilder, TimestampNanosecondArray, UInt32Array, UInt64Array, UInt64Builder,
    };
    use arrow::record_batch::RecordBatch;
    use kvtrace::format::{
        FORMAT_REQUESTS, FORMAT_VERSION, KEY_CHUNK_TOKENS, KEY_FORMAT, KEY_VERSION, request_schema,
    };
    use parquet::arrow::ArrowWriter;
    use parquet::file::metadata::KeyValue;

    let path = temp_path("unordered.parquet");
    let schema = Arc::new(request_schema());
    let mut chunks = ListBuilder::new(UInt64Builder::new()).with_field(Arc::new(
        arrow::datatypes::Field::new("item", arrow::datatypes::DataType::UInt64, false),
    ));
    for r in requests {
        chunks.values().append_slice(&r.chunks);
        chunks.append(true);
    }
    let arrays: Vec<ArrayRef> = vec![
        Arc::new(
            TimestampNanosecondArray::from_iter_values(requests.iter().map(|r| r.timestamp))
                .with_timezone("UTC"),
        ),
        Arc::new(UInt64Array::from_iter_values(
            requests.iter().map(|r| r.req_id),
        )),
        Arc::new(UInt32Array::from_iter_values(
            requests.iter().map(|r| r.input_tokens),
        )),
        Arc::new(UInt32Array::from_iter_values(
            requests.iter().map(|r| r.output_tokens),
        )),
        Arc::new(chunks.finish()),
        Arc::new(UInt64Array::from(
            requests.iter().map(|r| r.session_id).collect::<Vec<_>>(),
        )),
    ];
    let mut w =
        ArrowWriter::try_new(std::fs::File::create(&path).unwrap(), schema.clone(), None).unwrap();
    for (k, v) in [
        (KEY_FORMAT, FORMAT_REQUESTS.to_string()),
        (KEY_VERSION, FORMAT_VERSION.to_string()),
        (KEY_CHUNK_TOKENS, CHUNK_TOKENS.to_string()),
    ] {
        w.append_key_value_metadata(KeyValue::new(k.to_string(), v));
    }
    w.write(&RecordBatch::try_new(schema, arrays).unwrap())
        .unwrap();
    w.close().unwrap();
    path
}

/// One row of the `requests_out` CSV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub req_id: u64,
    pub lag_ns: Option<u64>,
    pub input_tokens: u64,
    pub chunks: u64,
    pub lookup_hit_chunks: u64,
    pub hit_chunks: u64,
    pub cached_tokens: u64,
    pub new_tokens: u64,
    pub gets: u64,
    pub get_nil: u64,
    pub sets: u64,
    pub lookup_ns: u64,
    pub load_ns: u64,
    pub store_ns: u64,
    /// With `store_connections`: the request's store from queued to its
    /// first SET sent. Empty otherwise.
    pub store_queue_ns: Option<u64>,
    pub ready_ns: u64,
    pub store_dropped: bool,
    /// Version 2: prompt chunks the local tiers served. 0 for version 1.
    pub local_chunks: u64,
    /// Version 2: chunks at the start of `chunks` the GPU holds. 0 for
    /// version 1.
    pub gpu_skip_chunks: u64,
    /// EXISTS the request sent, in both rounds.
    pub exists: u64,
}

fn read_rows(path: &PathBuf) -> Vec<Row> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some(cachecannon::kvreplay::REQUESTS_OUT_HEADER)
    );
    lines
        .map(|line| {
            let f: Vec<&str> = line.split(',').collect();
            assert_eq!(f.len(), 22, "{line}");
            let n = |i: usize| f[i].parse::<u64>().unwrap();
            Row {
                req_id: n(0),
                lag_ns: (!f[2].is_empty()).then(|| n(2)),
                input_tokens: n(3),
                chunks: n(4),
                lookup_hit_chunks: n(5),
                hit_chunks: n(6),
                cached_tokens: n(7),
                new_tokens: n(8),
                gets: n(9),
                get_nil: n(10),
                sets: n(11),
                lookup_ns: n(12),
                load_ns: n(13),
                store_ns: n(14),
                store_queue_ns: (!f[16].is_empty()).then(|| n(16)),
                ready_ns: n(17),
                store_dropped: match f[18] {
                    "0" => false,
                    "1" => true,
                    other => panic!("store_dropped {other}: {line}"),
                },
                local_chunks: n(19),
                gpu_skip_chunks: n(20),
                exists: n(21),
            }
        })
        .collect()
}

/// Replay `requests` against `server` with one connection, closed loop
/// unless `kv_toml` sets `speedup`, 4 bytes of KV per token unless it sets
/// the geometry. `kv_toml` is appended to `[workload.kv_replay]`. Returns
/// the per-request rows in completion order.
pub fn replay(server: &Server, requests: &[Request], kv_toml: &str) -> Vec<Row> {
    replay_on(server, requests, kv_toml, 1)
}

/// [`replay`] on `connections` connections.
pub fn replay_on(
    server: &Server,
    requests: &[Request],
    kv_toml: &str,
    connections: usize,
) -> Vec<Row> {
    replay_with(server, requests, kv_toml, connections, "resp")
}

/// [`replay_on`] with `protocol` (`resp`, `resp3`, or `dma` over libfabric's
/// `tcp` provider against a server with [`Hooks::rdma_address`]).
pub fn replay_with(
    server: &Server,
    requests: &[Request],
    kv_toml: &str,
    connections: usize,
    protocol: &str,
) -> Vec<Row> {
    let trace = write_trace(requests);
    let (result, rows) = replay_file(server, trace, kv_toml, connections, protocol);
    result.unwrap();
    rows
}

/// Replay the trace file `trace` (removed afterwards) as [`replay_with`]
/// does, and return the run's result with the rows written before it ended.
pub fn replay_file(
    server: &Server,
    trace: PathBuf,
    kv_toml: &str,
    connections: usize,
    protocol: &str,
) -> (Result<(), String>, Vec<Row>) {
    let addr = server.spawn();
    let out = temp_path("requests.csv");
    let geometry = if kv_toml.contains("model_config") || kv_toml.contains("kv_bytes_per_token") {
        ""
    } else {
        "kv_bytes_per_token = 4"
    };
    let speedup = if kv_toml.contains("speedup") {
        ""
    } else {
        "speedup = 0"
    };
    // A line `general.<key> = <value>` or `connection.<key> = <value>` in
    // `kv_toml` sets that `[general]` / `[connection]` key in place of its
    // default. `duration` is an upper bound the tests assert runs end well
    // before (`RUN_BOUND`): a run that reaches it is the failure they look for.
    let overrides: Vec<&str> = kv_toml
        .lines()
        .filter_map(|l| l.trim().strip_prefix("general."))
        .collect();
    let conn_overrides: Vec<&str> = kv_toml
        .lines()
        .filter_map(|l| l.trim().strip_prefix("connection."))
        .collect();
    let general_toml = [
        ("duration", "duration = \"60s\""),
        ("warmup", "warmup = \"0s\""),
    ]
    .into_iter()
    .filter(|(key, _)| {
        !overrides
            .iter()
            .any(|o| o.split('=').next().map(str::trim) == Some(*key))
    })
    .map(|(_, line)| line)
    .chain(overrides.iter().copied())
    .collect::<Vec<_>>()
    .join("\n");
    let kv_toml: String = kv_toml
        .lines()
        .filter(|l| {
            let trimmed = l.trim();
            !trimmed.starts_with("general.") && !trimmed.starts_with("connection.")
        })
        .collect::<Vec<_>>()
        .join("\n");
    // `protocol = "dma"` runs one transfer per connection, over libfabric's
    // software provider.
    let (pipeline_depth, dma_toml) = if protocol == "dma" {
        (
            1,
            if kv_toml.contains("[dma]") {
                ""
            } else {
                "[dma]\nprovider = \"tcp\""
            },
        )
    } else {
        (4, "")
    };
    let conn_extra = conn_overrides.join("\n");
    let toml = format!(
        r#"
        [general]
        {general_toml}
        threads = 1

        [target]
        endpoints = ["{addr}"]
        protocol = "{protocol}"

        [connection]
        connections = {connections}
        pipeline_depth = {pipeline_depth}
        {conn_extra}

        [workload.kv_replay]
        trace = "{trace}"
        requests_out = "{out}"
        {geometry}
        {speedup}
        {kv_toml}

        [admin]
        format = "quiet"

        {dma_toml}
        "#,
        trace = trace.display(),
        out = out.display(),
    );
    let config = load_config(&toml);
    let result = run_benchmark_full(
        config,
        None,
        create_formatter(OutputFormat::Quiet, ColorMode::Never),
        Arc::new(AtomicBool::new(true)),
    )
    .map_err(|e| e.to_string());
    let rows = read_rows(&out);
    let _ = std::fs::remove_file(&trace);
    let _ = std::fs::remove_file(&out);
    (result, rows)
}

/// Parse `toml` as a config file.
pub fn load_config(toml: &str) -> Config {
    let path = temp_path("config.toml");
    std::fs::write(&path, toml).unwrap();
    let config = Config::load(&path);
    std::fs::remove_file(&path).unwrap();
    config.unwrap()
}

/// Run `body` in a child process of this test binary, one child at a time.
///
/// `run_benchmark_full` can run once per process (the worker config channel
/// is a `OnceLock`), and the metrics the tests read are process-global, so
/// every replay needs a fresh process. The child is this binary run with
/// `name` as an exact filter and `CACHECANNON_KV_TEST=name`, which makes the
/// same test run `body` instead of spawning. `name` must be the running
/// test's own name, which is checked in the parent and in the child. Children
/// run one at a time
/// because each allocates the 1 GiB value pool and the open-loop test
/// measures timing.
///
/// Returns `None` in the child, after `body` has run, and the child's standard
/// output in the parent.
pub fn isolated(name: &str, body: impl FnOnce()) -> Option<String> {
    isolated_arm(name, None, |_| body())
}

/// [`isolated`] once per arm, each in its own child process with the arm's
/// name passed to `body`, for a test that compares replays (each needs its
/// own process). Returns `None` in a child, after `body` has run, and each
/// child's standard output, in `arms` order, in the parent.
pub fn isolated_arms(name: &str, arms: &[&str], body: impl Fn(&str)) -> Option<Vec<String>> {
    if let Ok(arm) = std::env::var(ARM_VAR) {
        isolated_arm(name, Some(&arm), &body);
        return None;
    }
    Some(
        arms.iter()
            .map(|arm| isolated_arm(name, Some(arm), &body).expect("in the parent"))
            .collect(),
    )
}

/// Environment variable naming the arm of [`isolated_arms`] a child runs.
const ARM_VAR: &str = "CACHECANNON_KV_ARM";

fn isolated_arm(name: &str, arm: Option<&str>, body: impl FnOnce(&str)) -> Option<String> {
    const VAR: &str = "CACHECANNON_KV_TEST";
    // libtest runs each test on a thread named after it. A `name` that is
    // another test's exact name would otherwise run that test's body in the
    // child, and pass.
    let running = std::thread::current().name().map(str::to_owned);
    assert_eq!(
        running.as_deref(),
        Some(name),
        "isolated() was given a name that is not the running test's"
    );
    if std::env::var(VAR).as_deref() == Ok(name) {
        body(arm.unwrap_or_default());
        return None;
    }
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(VAR, name);
    if let Some(arm) = arm {
        child.env(ARM_VAR, arm);
    }
    let out = child.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "{name} failed in its child process\n--- stdout\n{stdout}\n--- stderr\n{stderr}"
    );
    // A filter that matched nothing would also succeed.
    assert!(
        stdout.contains("test result: ok. 1 passed"),
        "{name}: the child process did not run exactly one test\n{stdout}"
    );
    Some(stdout.into_owned())
}
