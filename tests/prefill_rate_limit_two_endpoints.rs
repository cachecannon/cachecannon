//! `workload.prefill_rate_limit` across two endpoints whose prefill queues
//! differ in size, on one worker: when the smaller queue drains, the other
//! endpoint's connections take the whole rate. A connection that took its
//! token before finding its queue empty would make the drained endpoint's
//! connections spend tokens on nothing; with that order, the rate after the
//! drain measured 1,080 to 1,500 SETs per second against 2,000.
//!
//! Rates are measured between stops of the test host. On a host shared with
//! other work, the generator and the recording servers stopped for 6 to 100 ms
//! at a time, in phases of about a second, and a prefill paced to take 2 s
//! took up to 3.9 s. `PrefillPacer` sleeps a refused connection for
//! at most half its hold, 6 ms here, so a longer gap between SETs is a stop.
//! Each stop is left out, with the next `hold` SETs, in which the connections
//! send what the pacer held. A window with less than 100 ms left is reported
//! and not asserted. In 11 such windows the rate read 2,160 to 3,890 SETs per
//! second with the pacer as it is, and 1,520 to 2,180 with tokens wasted.
//!
//! A pipeline of 4 lets the connections send what the pacer held soon after a
//! stop. Eight connections at a pipeline of 1 sent about 1,900 SETs per second
//! unpaced on that host, in three runs of four.

mod common;

use cachecannon::limiters::WorkerLimiter;
use std::time::{Duration, Instant};

const KEYS: usize = 4000;
const RATE: usize = 2000;
const PIPELINE: usize = 4;

#[test]
fn a_drained_endpoint_does_not_slow_the_other() {
    let servers = common::uneven_set_recorders("resp", KEYS);
    let shape = common::Shape {
        endpoints: 2,
        threads: 1,
        connections: 8,
        pipeline: PIPELINE,
        ..Default::default()
    };
    let times = common::prefill_times_on("resp", &servers, shape, KEYS, RATE);
    // The batch defaults to the pipeline depth, and a claim is one batch.
    let hold = WorkerLimiter::paced(RATE as u64, PIPELINE as u64).max_tokens() as usize;
    // `PrefillPacer` sleeps a refused connection for at most half its hold.
    let longest_sleep = Duration::from_secs_f64(hold as f64 / RATE as f64 / 2.0);

    let drained_at = servers
        .iter()
        .map(|(_, sets)| *sets.lock().unwrap().iter().max().unwrap())
        .min()
        .unwrap();
    let split = times.partition_point(|t| *t <= drained_at);
    // Both windows hold the SET at which the drain happened.
    let (before, after): (&[Instant], &[Instant]) = (&times[..split], &times[split - 1..]);
    let (rate_before, measured_before) = common::rate_between_stops(before, longest_sleep, hold);
    let (rate_after, measured_after) = common::rate_between_stops(after, longest_sleep, hold);
    let span = *times.last().unwrap() - *times.first().unwrap();
    let shown = format!(
        "{rate_before:.0}/s over {measured_before:?} of {} SETs before the drain, \
         {rate_after:.0}/s over {measured_after:?} of {} after, all over {span:?}",
        before.len(),
        after.len() - 1,
    );
    println!("{shown}");

    assert!(after.len() > 200, "too few SETs after the drain: {shown}");
    // Stops of the host only lengthen the span, so a pacer that runs too fast
    // shows here. Between stops a burst after a stop can exceed the rate.
    assert!(span.as_secs_f64() > 1.6, "{shown}");
    for (window, rate, measured) in [
        ("before", rate_before, measured_before),
        ("after", rate_after, measured_after),
    ] {
        if measured < Duration::from_millis(100) {
            println!("the host stopped too often to measure the rate {window} the drain");
            continue;
        }
        assert!(rate > 0.85 * RATE as f64, "{shown}");
    }
}
