//! Shared by the `close_on_request_timeout*` tests. Each test is its own
//! binary because `run_benchmark_full` sets the process-global
//! `CONFIG_CHANNEL` once.
//!
//! A request timeout closes the connection when the deadline passes, before
//! the task's 100 ms reconnect sleep, and not before the deadline. The server
//! answers `HELLO`, the precheck `PING`, and the first `answered` other
//! commands on each connection after `reply_delay`, and leaves the rest
//! unanswered. A client that left the close to the drop after the sleep would
//! take the timeout plus 100 ms; one that closed without waiting for the
//! deadline would take less than the timeout.
//!
//! The floor is measured from the server's last reply before the first
//! unanswered request, not from the server's read of that request. With
//! pipeline depth 1 the client sends a request only after reading the previous
//! reply, and the run uses `protocol = "resp3"`, so every connection starts
//! with a `HELLO 3` the client waits for. The last reply was therefore written
//! before the client stamped the unanswered request, and a client that closes
//! at that request's deadline closes at least the timeout after the reply. A
//! server thread that reads the request late shortens the time from the read
//! but not this one.
//!
//! With `answered` = 0, the floor does not detect an early close on a
//! connection opened before the run starts: its last reply is to the `HELLO` or
//! the precheck `PING`, and the wait for the start, about 300 ms, follows it.
//! Connections opened later have no such wait. With `answered` = 1 such a
//! close falls on the answered request, so the server records no sample for
//! that connection.
//!
//! The run lasts until the server has recorded [`SAMPLES`] closes, so a slow
//! host takes longer instead of recording fewer.

use cachecannon::{ColorMode, Config, OutputFormat, create_formatter, run_benchmark_full};
use std::io::{BufRead, BufReader, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const REQUEST_TIMEOUT: Duration = Duration::from_millis(100);
const RECONNECT_SLEEP: Duration = Duration::from_millis(100);
const CONNECTIONS: usize = 2;
/// Closes to record. Each connection records one about every 200 ms, or
/// 250 ms with a 50 ms reply delay, so 1 to 1.25 s.
const SAMPLES: usize = 10;
/// How long to wait for them, from before the run's startup. Startup fills a
/// 1 GiB value pool, which takes several seconds in a debug build.
const TIME_LIMIT: Duration = Duration::from_secs(60);

/// Read one CRLF-terminated line, without the CRLF. `None` at EOF.
fn read_line(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    if reader.read_until(b'\n', &mut line).ok()? == 0 {
        return None;
    }
    line.truncate(line.len().saturating_sub(2));
    Some(line)
}

/// Sleep for `delay` in steps of at most 1 ms. macOS may extend a sleep by more
/// than its length when it throttles the process: one 50 ms sleep took about
/// 190 ms under `taskpolicy -c utility`, and 1 ms steps took 53 ms. A reply
/// later than the request timeout times out the request it answers, and that
/// connection never sends the unanswered request being measured.
fn sleep_in_steps(delay: Duration) {
    let start = Instant::now();
    while let Some(left) = delay.checked_sub(start.elapsed())
        && !left.is_zero()
    {
        std::thread::sleep(left.min(Duration::from_millis(1)));
    }
}

/// One connection closed with a request unanswered.
#[derive(Debug, Clone, Copy)]
pub struct Close {
    /// From the server's last reply before the first unanswered request to
    /// EOF. The client stamped the request after this reply arrived, so a
    /// client that closes at the request's deadline makes this at least the
    /// timeout, however late the server reads the request.
    since_reply: Duration,
    /// From the server's read of the first unanswered request to EOF. The read
    /// is after the client's stamp, by the send, the loopback and the server
    /// thread's wake-up, so this is less than the time from the client's
    /// stamp, and a stalled read makes it smaller, never larger.
    since_read: Duration,
}

/// Answer `HELLO` with `+OK`, `PING` with `+PONG`, and the first `answered`
/// other commands after `reply_delay` (`GET` with a RESP3 null, anything else
/// with `+OK`). Returns the [`Close`] for the first unanswered command, or
/// `None` if every command was answered.
fn serve(stream: TcpStream, answered: usize, reply_delay: Duration) -> Option<Close> {
    use std::io::Write;
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    // Stamped before each reply is written, so never after the client read it.
    let mut last_reply = None;
    // The last reply and the read time of the first unanswered command.
    let mut first_unanswered: Option<(Instant, Instant)> = None;
    let mut others = 0;
    while let Some(header) = read_line(&mut reader) {
        let Ok(n) = std::str::from_utf8(header.get(1..)?)
            .unwrap_or("")
            .parse::<usize>()
        else {
            break;
        };
        let mut name = Vec::new();
        for i in 0..n {
            let len_line = read_line(&mut reader)?;
            let len: usize = std::str::from_utf8(&len_line[1..]).ok()?.parse().ok()?;
            let mut arg = vec![0u8; len + 2];
            reader.read_exact(&mut arg).ok()?;
            if i == 0 {
                arg.truncate(len);
                name = arg.to_ascii_uppercase();
            }
        }
        let reply: &[u8] = if name == b"HELLO" {
            b"+OK\r\n"
        } else if name == b"PING" {
            b"+PONG\r\n"
        } else if others < answered {
            others += 1;
            sleep_in_steps(reply_delay);
            if name == b"GET" { b"_\r\n" } else { b"+OK\r\n" }
        } else {
            b""
        };
        if !reply.is_empty() {
            last_reply = Some(Instant::now());
            if writer.write_all(reply).is_err() {
                break;
            }
        } else if first_unanswered.is_none() {
            let reply = last_reply.expect("the client sends HELLO 3 and waits for the reply first");
            first_unanswered = Some((reply, Instant::now()));
        }
    }
    let closed = Instant::now();
    first_unanswered.map(|(reply, read)| Close {
        since_reply: closed - reply,
        since_read: closed - read,
    })
}

/// Serve each connection on its own thread, and send what [`serve`] returns
/// for it to `closes`.
fn spawn(closes: Sender<Option<Close>>, answered: usize, reply_delay: Duration) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let closes = closes.clone();
            std::thread::spawn(move || {
                // Nothing receives once the samples are collected.
                let _ = closes.send(serve(stream, answered, reply_delay));
            });
        }
    });
    addr
}

/// The closes recorded by a run.
pub struct Closes {
    /// One per connection closed with a request unanswered, sorted by
    /// `since_reply`.
    closes: Vec<Close>,
    /// Connections that ended without sending an unanswered request.
    without_sample: usize,
}

/// Receive until [`SAMPLES`] closes are recorded or [`TIME_LIMIT`] passes.
fn collect(rx: &Receiver<Option<Close>>) -> Closes {
    let start = Instant::now();
    let mut closes = Vec::new();
    let mut without_sample = 0;
    while closes.len() < SAMPLES {
        match rx.recv_timeout(TIME_LIMIT.saturating_sub(start.elapsed())) {
            Ok(Some(close)) => closes.push(close),
            Ok(None) => without_sample += 1,
            Err(_) => break,
        }
    }
    closes.sort_by_key(|c| c.since_reply);
    Closes {
        closes,
        without_sample,
    }
}

/// Run against a server that answers `answered` commands per connection, each
/// after `reply_delay`, until [`SAMPLES`] connections have been closed with a
/// request unanswered or [`TIME_LIMIT`] passes. Depth 1: each request is fired
/// after the previous reply, so a delayed reply leaves the next request's
/// deadline after the running timer's.
pub fn closes(answered: usize, reply_delay: Duration) -> Closes {
    let (tx, rx) = channel();
    let addr = spawn(tx, answered, reply_delay);
    let toml = format!(
        r#"
        [general]
        duration = "{}s"
        warmup = "0s"
        threads = 1

        [target]
        endpoints = ["{addr}"]
        protocol = "resp3"

        [connection]
        connections = {CONNECTIONS}
        pipeline_depth = 1
        request_timeout = "{}ms"

        [workload.keyspace]
        count = 100

        [admin]
        format = "quiet"
        "#,
        // Longer than the collector waits, so that the collector ends the run.
        2 * TIME_LIMIT.as_secs(),
        REQUEST_TIMEOUT.as_millis()
    );
    let path = std::env::temp_dir().join(format!(
        "cachecannon-close-on-request-timeout-{}.toml",
        std::process::id()
    ));
    std::fs::write(&path, toml).unwrap();
    let config = Config::load(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    // Stop the run only after collecting: the shutdown closes the open
    // connections whatever their requests' age, and those closes must not be
    // recorded.
    let running = Arc::new(AtomicBool::new(true));
    let collector = std::thread::spawn({
        let running = Arc::clone(&running);
        move || {
            let closes = collect(&rx);
            running.store(false, Ordering::SeqCst);
            closes
        }
    });
    run_benchmark_full(
        config,
        None,
        create_formatter(OutputFormat::Quiet, ColorMode::Never),
        running,
    )
    .expect("the run should end when the collector stops it");
    collector.join().unwrap()
}

/// The connections closed at the deadline: none less than the timeout after the
/// server's last reply, and the median before the reconnect sleep would have
/// added 100 ms. See the module docs and [`Close`] for what each is measured
/// from.
pub fn assert_closed_at_the_deadline(closes: &Closes) {
    let Closes {
        closes,
        without_sample,
    } = closes;
    assert!(
        closes.len() == SAMPLES,
        "only {} of {SAMPLES} closes recorded in {TIME_LIMIT:?}, and {without_sample} connections \
         ended before an unanswered request: {closes:?}",
        closes.len()
    );
    // No allowance: the reply was stamped before it was written, the client
    // stamped the request after reading it, and the client closes no earlier
    // than the timeout after its stamp, all on one monotonic clock. A client
    // that closed at the deadline of the request the reply answered would
    // measure the timeout less `reply_delay`.
    assert!(
        closes[0].since_reply >= REQUEST_TIMEOUT,
        "a connection closed {:?} after the last reply before its first unanswered request, \
         before the {REQUEST_TIMEOUT:?} timeout: {closes:?}",
        closes[0].since_reply
    );
    // The median is used so that one stalled close on a busy host does not fail
    // the test. It is taken from the server's read, so it excludes the time the
    // client takes to read the reply and send the next request. Closed at the
    // deadline, it is the timeout plus scheduling; left to the drop after the
    // reconnect sleep, it is at least the timeout plus 100 ms, less however late
    // the server read the request. Such a close can pass this check if the
    // median read is more than 50 ms after the client's stamp.
    let mut since_read: Vec<Duration> = closes.iter().map(|c| c.since_read).collect();
    since_read.sort();
    let median = since_read[since_read.len() / 2];
    assert!(
        median < REQUEST_TIMEOUT + RECONNECT_SLEEP / 2,
        "median time from first unanswered request to FIN was {median:?}: {closes:?}"
    );
}
