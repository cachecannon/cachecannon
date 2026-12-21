//! `workload.prefill_rate_limit` across two endpoints whose prefill queues
//! differ in size, on one worker: when the smaller queue drains, the other
//! endpoint's connections take the whole rate. The order of pop and token
//! take is also covered by the disjoint-workers tests.
//!
//! The pacer discards tokens beyond its hold, so a host that stops this
//! process for longer lowers the rate. A probe thread records the stops.
//! `common::sets_between_stops` takes the time a stop covers out of each gap
//! between SETs, and does not count the SET that ends a stopped gap or those
//! of the next `hold` gaps, in which the connections send what the pacer
//! held. Among those gaps, one longer than a stop the probe can miss keeps
//! its time, so a pacer that pauses across a stop or in the burst after one
//! still lowers the rate.
//!
//! Each try runs in a child process (`common::kv::isolated`), because the
//! runner starts once per process. A try in which the host left less than
//! 100 ms of a window to measure is followed by another, up to `TRIES`, and
//! each window's rate is taken over every try. The test fails if a window
//! still has less than 100 ms measured after the last try.
//!
//! A pipeline of 4 lets the connections send what the pacer held soon after a
//! stop.

mod common;

use cachecannon::limiters::WorkerLimiter;
use std::time::{Duration, Instant};

const KEYS: usize = 4000;
const RATE: usize = 2000;
const PIPELINE: usize = 4;
const TRIES: usize = 4;
const MIN_MEASURED: Duration = Duration::from_millis(100);
/// Allows for the generator being stopped for longer than the probe saw.
const SLACK: Duration = Duration::from_millis(2);
const NAME: &str = "a_drained_endpoint_does_not_slow_the_other";

#[test]
fn a_drained_endpoint_does_not_slow_the_other() {
    // SETs counted and time measured before and after the drain, over every
    // try so far.
    let mut windows = [(0usize, Duration::ZERO); 2];
    let mut shown = Vec::new();
    for _ in 0..TRIES {
        let Some(stdout) = common::kv::isolated(NAME, one_try) else {
            return;
        };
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
    // Refused connections sleep for up to half the hold, so half of it may
    // already be full when a stop begins. A stop shorter than the other half
    // discards no tokens.
    let unseen = Duration::from_secs_f64(hold as f64 / RATE as f64 / 2.0);
    let probe = common::StopProbe::start(unseen);
    let times = common::prefill_times_on("resp", &servers, shape, KEYS, RATE);
    let stops = probe.finish();

    let drained_at = servers
        .iter()
        .map(|(_, sets)| *sets.lock().unwrap().iter().max().unwrap())
        .min()
        .unwrap();
    let split = times.partition_point(|t| *t <= drained_at);
    // The gaps are measured over the whole prefill, so that a stop just
    // before the drain also leaves out the burst after it. The gaps that end
    // at or before the SET at which the drain happened are before the drain.
    let gaps = common::sets_between_stops(&times, &stops, hold, unseen, SLACK);
    let total = |gaps: &[(usize, Duration)]| {
        gaps.iter()
            .fold((0, Duration::ZERO), |(c, t), (gc, gt)| (c + gc, t + *gt))
    };
    let (count_before, time_before) = total(&gaps[..split - 1]);
    let (count_after, time_after) = total(&gaps[split - 1..]);
    let span = *times.last().unwrap() - *times.first().unwrap();
    let shown = format!(
        "{count_before} {} {count_after} {} ({} and {} SETs before and after the drain, \
         over {span:?}, {} stops)",
        time_before.as_nanos(),
        time_after.as_nanos(),
        split,
        times.len() - split,
        stops.len(),
    );
    // libtest leaves its `test NAME ... ` line unterminated while the test
    // runs.
    println!("\nmeasured: {shown}");

    // `uneven_set_recorders` leaves the larger queue hundreds of keys longer
    // than the smaller, and the drain moves by fewer than that with the order
    // in which the connections send.
    assert!(
        times.len() - split + 1 > 100,
        "too few SETs after the drain: {shown}"
    );
    // A stop of the host can shorten the span by at most the pacer's hold,
    // about 10 ms, and a longer stop lengthens it. So a span this short means
    // the pacer ran too fast.
    assert!(span.as_secs_f64() > 1.6, "{shown}");
}

#[test]
fn sets_between_stops_leaves_out_what_stops_explain() {
    let base = Instant::now();
    let at = |ms: u64| base + Duration::from_millis(ms);
    let ms = Duration::from_millis;
    let unseen = ms(6);
    let measure = |times: &[u64], stops: &[(u64, u64)], burst: usize| {
        let times: Vec<Instant> = times.iter().map(|t| at(*t)).collect();
        let stops: Vec<(Instant, Instant)> = stops.iter().map(|(a, b)| (at(*a), at(*b))).collect();
        common::sets_between_stops(&times, &stops, burst, unseen, ms(2))
    };

    // A gap with no stop counts its SET and its time.
    assert_eq!(measure(&[0, 10], &[], 3), [(1, ms(10))]);
    // A stop covering all of a gap leaves out all of it.
    assert_eq!(measure(&[0, 10], &[(0, 10)], 0), [(0, ms(0))]);
    // A stop covering part of a gap leaves out its time and the slack.
    assert_eq!(measure(&[0, 30], &[(10, 20)], 0), [(0, ms(18))]);
    // A stop ending where a gap begins does not overlap it.
    assert_eq!(measure(&[10, 20], &[(0, 10)], 0), [(1, ms(10))]);
    // One stop over several gaps.
    assert_eq!(
        measure(&[0, 10, 20, 30], &[(5, 25)], 0),
        [(0, ms(3)), (0, ms(0)), (0, ms(3))]
    );
    // Two stops in one gap.
    assert_eq!(measure(&[0, 40], &[(5, 10), (20, 30)], 0), [(0, ms(23))]);
    // The burst after a stop counts no SET. A burst gap no longer than
    // `unseen` and the slack counts no time either, and a longer one counts
    // its time less the slack. After the burst, gaps count again.
    assert_eq!(
        measure(&[0, 20, 28, 37, 38], &[(5, 15)], 2),
        [(0, ms(8)), (0, ms(0)), (0, ms(7)), (1, ms(1))]
    );
}
