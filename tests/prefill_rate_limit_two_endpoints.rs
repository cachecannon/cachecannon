//! `workload.prefill_rate_limit` across two endpoints whose prefill queues
//! differ in size, on one worker: when the smaller queue drains, the other
//! endpoint's connections take the whole rate. The order of pop and token
//! take is also covered by the disjoint-workers tests.
//!
//! The pacer discards tokens beyond its hold, so a host that stops this
//! process for longer lowers the rate. Gaps between SETs that overlap a stop
//! seen by the probe thread are left out, with the next `hold` SETs, in which
//! the connections send what the pacer held.
//!
//! Each try runs in a child process, because the runner starts once per
//! process. A try in which the host left less than 100 ms of a window to
//! measure is followed by another, up to `TRIES`, and each window's rate is
//! taken over every try. The test fails if a window still has less than
//! 100 ms measured after the last try.
//!
//! A pipeline of 4 lets the connections send what the pacer held soon after a
//! stop.

mod common;

use cachecannon::limiters::WorkerLimiter;
use std::process::Command;
use std::time::{Duration, Instant};

const KEYS: usize = 4000;
const RATE: usize = 2000;
const PIPELINE: usize = 4;
const TRIES: usize = 4;
const MIN_MEASURED: Duration = Duration::from_millis(100);
const NAME: &str = "a_drained_endpoint_does_not_slow_the_other";
const CHILD: &str = "CACHECANNON_TWO_ENDPOINTS_TRY";

#[test]
fn a_drained_endpoint_does_not_slow_the_other() {
    if std::env::var_os(CHILD).is_some() {
        one_try();
        return;
    }
    // SETs counted and time measured before and after the drain, over every
    // try so far.
    let mut windows = [(0usize, Duration::ZERO); 2];
    let mut shown = Vec::new();
    for _ in 0..TRIES {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([NAME, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "the try failed\n--- stdout\n{stdout}\n--- stderr\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let line = stdout
            .lines()
            .find_map(|l| l.strip_prefix("measured: "))
            .unwrap_or_else(|| panic!("the try printed no measurement\n{stdout}"));
        let fields: Vec<u128> = line
            .split(' ')
            .take(4)
            .map(|f| f.parse().unwrap())
            .collect();
        windows[0].0 += fields[0] as usize;
        windows[0].1 += Duration::from_nanos(fields[1] as u64);
        windows[1].0 += fields[2] as usize;
        windows[1].1 += Duration::from_nanos(fields[3] as u64);
        shown.push(line.to_string());
        if windows.iter().all(|(_, time)| *time >= MIN_MEASURED) {
            break;
        }
    }
    let rate = |(count, time): (usize, Duration)| count as f64 / time.as_secs_f64();
    let shown = format!(
        "{:.0}/s over {:?} before the drain, {:.0}/s over {:?} after, in {} tries:\n{}",
        rate(windows[0]),
        windows[0].1,
        rate(windows[1]),
        windows[1].1,
        shown.len(),
        shown.join("\n"),
    );
    println!("{shown}");
    for (count, time) in windows {
        assert!(
            time >= MIN_MEASURED,
            "the host stopped this process too often to measure: {shown}"
        );
        assert!(rate((count, time)) > 0.85 * RATE as f64, "{shown}");
    }
}

/// One prefill. Prints, after `measured: `, the SETs counted and the
/// nanoseconds measured before the drain, then the same after it, then a
/// description.
fn one_try() {
    let servers = common::uneven_set_recorders("resp", KEYS);
    let shape = common::Shape {
        endpoints: 2,
        threads: 1,
        connections: 8,
        pipeline: PIPELINE,
        ..Default::default()
    };
    // The batch defaults to the pipeline depth, and a claim is one batch.
    let hold = WorkerLimiter::paced(RATE as u64, PIPELINE as u64).max_tokens() as usize;
    // A stop shorter than the hold discards no tokens, and the SETs after it
    // make up its time. The probe's thread may be stopped for less time than
    // the generator's, so stops of half the hold are left out.
    let probe = common::StopProbe::start(Duration::from_secs_f64(hold as f64 / RATE as f64 / 2.0));
    let times = common::prefill_times_on("resp", &servers, shape, KEYS, RATE);
    let stops = probe.finish();

    let drained_at = servers
        .iter()
        .map(|(_, sets)| *sets.lock().unwrap().iter().max().unwrap())
        .min()
        .unwrap();
    let split = times.partition_point(|t| *t <= drained_at);
    // Both windows hold the SET at which the drain happened.
    let (before, after): (&[Instant], &[Instant]) = (&times[..split], &times[split - 1..]);
    let (count_before, time_before) = common::sets_between_stops(before, &stops, hold);
    let (count_after, time_after) = common::sets_between_stops(after, &stops, hold);
    let span = *times.last().unwrap() - *times.first().unwrap();
    let shown = format!(
        "{count_before} {} {count_after} {} ({} and {} SETs before and after the drain, \
         over {span:?}, {} stops)",
        time_before.as_nanos(),
        time_after.as_nanos(),
        before.len(),
        after.len() - 1,
        stops.len(),
    );
    println!("measured: {shown}");

    // `uneven_set_recorders` leaves the larger queue hundreds of keys longer
    // than the smaller, and the drain moves by fewer than that with the order
    // in which the connections send.
    assert!(after.len() > 100, "too few SETs after the drain: {shown}");
    // Stops of the host only lengthen the span, so a pacer that runs too fast
    // shows here. Between stops a burst after a stop can exceed the rate.
    assert!(span.as_secs_f64() > 1.6, "{shown}");
}
