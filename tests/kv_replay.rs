//! KV-cache replay (`[workload.kv_replay]`) against an in-process RESP
//! store, one trace per test (`common::kv`).
//!
//! The runner can be started once per process and its metrics are
//! process-global, so every test runs its body in a child process of this
//! binary (`common::kv::isolated`): one test binary instead of one per test,
//! because each is a separate fat-LTO link in the release test job.

mod common;

use cachecannon::metrics;
use cachecannon::{ColorMode, OutputFormat, create_formatter, run_benchmark_full};
use common::kv::{
    CHUNK_TOKENS, Hooks, RUN_BOUND, Server, WaitBeforeExists, key, load_config, replay,
    replay_file, replay_on, replay_with, request, temp_path, write_trace, write_unordered_trace,
};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// A Hugging Face config with the given `layer_types`.
fn model_config(layer_types: &str) -> String {
    format!(
        r#"{{
            "num_hidden_layers": 4,
            "layer_types": {layer_types},
            "hidden_size": 512,
            "num_attention_heads": 8,
            "num_key_value_heads": 2,
            "head_dim": 64,
            "linear_num_value_heads": 4,
            "linear_num_key_heads": 2,
            "linear_key_head_dim": 32,
            "linear_value_head_dim": 32,
            "torch_dtype": "bfloat16"
        }}"#
    )
}

/// KV replay against an empty server: nothing is cached until a prompt
/// repeats, and a repeat that hits every chunk of a prompt made of whole
/// chunks reports all tokens but the last as cached.
#[test]
fn kv_replay_cold_cache_then_full_prompt_repeat() {
    common::kv::isolated("kv_replay_cold_cache_then_full_prompt_repeat", || {
        let ct = CHUNK_TOKENS;
        let server = Server::default();
        let rows = replay(
            &server,
            &[
                request(1, 0, &[10, 11, 12, 13], 4 * ct),
                request(2, 1, &[20, 21, 22], 3 * ct + 5),
                request(3, 2, &[10, 11, 12, 13], 4 * ct),
            ],
            "",
        );
        assert_eq!(rows.len(), 3, "{rows:?}");

        // Closed loop has no schedule to lag.
        assert!(rows.iter().all(|r| r.lag_ns.is_none()), "{rows:?}");
        for r in &rows[..2] {
            assert_eq!(r.cached_tokens, 0, "{r:?}");
            assert_eq!(r.new_tokens, r.input_tokens, "{r:?}");
            assert_eq!(
                (r.lookup_hit_chunks, r.gets, r.sets),
                (0, 0, r.chunks),
                "{r:?}"
            );
        }
        let r = &rows[2];
        assert_eq!(r.req_id, 3);
        assert_eq!((r.hit_chunks, r.gets, r.sets), (4, 4, 0), "{r:?}");
        assert_eq!(r.cached_tokens, u64::from(4 * ct - 1), "{r:?}");
        assert_eq!(r.new_tokens, 1, "{r:?}");

        assert_eq!(metrics::KV_REQUESTS.value(), 3);
        assert_eq!(metrics::KV_CACHED_TOKENS.value(), u64::from(4 * ct - 1));
        assert_eq!(metrics::KV_FULL_HITS.value(), 1);
        assert_eq!(metrics::KV_CHUNK0_MISSES.value(), 2);
        assert_eq!(metrics::KV_EXISTS_COUNT.value(), 4 + 3 + 4);

        // Every chunk of both distinct prompts was written once, at 4 bytes per
        // token.
        let want: Vec<Vec<u8>> = [10, 11, 12, 13, 20, 21, 22].map(|c| key(c, 0)).to_vec();
        assert_eq!(server.sets(), want);
        assert_eq!(server.value_len(&key(10, 0)), Some(4 * ct as usize));
    });
}

/// KV replay of two prompts that share their first two chunks: the second
/// finds those two cached and writes only the chunks after them.
#[test]
fn kv_replay_shared_prefix_hits_and_writes_from_the_divergence() {
    common::kv::isolated(
        "kv_replay_shared_prefix_hits_and_writes_from_the_divergence",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::default();
            let rows = replay(
                &server,
                &[
                    request(1, 0, &[1, 2, 3, 4], 4 * ct + 3),
                    request(2, 1, &[1, 2, 7, 8], 4 * ct + 3),
                ],
                "",
            );
            let b = &rows[1];
            assert_eq!(b.req_id, 2);
            assert_eq!((b.lookup_hit_chunks, b.hit_chunks), (2, 2), "{b:?}");
            assert_eq!(b.cached_tokens, u64::from(2 * ct), "{b:?}");
            assert_eq!(b.new_tokens, u64::from(2 * ct + 3), "{b:?}");
            assert_eq!((b.gets, b.sets), (2, 2), "{b:?}");

            // B read chunks 1 and 2 and wrote only 7 and 8.
            assert_eq!(server.ops("GET"), vec![key(1, 0), key(2, 0)]);
            assert_eq!(server.sets()[4..], [key(7, 0), key(8, 0)]);
        },
    );
}

/// KV replay with an object deleted from the middle of a cached prefix, under
/// the default write rule: the prefix stops at the gap, and every chunk from
/// the gap on is written again although the chunks after it are present.
#[test]
fn kv_replay_gap_ends_the_prefix_and_set_from_miss_rewrites_after_it() {
    common::kv::isolated(
        "kv_replay_gap_ends_the_prefix_and_set_from_miss_rewrites_after_it",
        || {
            let ct = CHUNK_TOKENS;
            // After the first request's 4 SETs, delete its second chunk.
            let server = Server::with_hooks(Hooks {
                delete_after_sets: Some((4, vec![key(2, 0)])),
                ..Default::default()
            });
            let a = request(1, 0, &[1, 2, 3, 4], 4 * ct + 3);
            let again = request(2, 1, &[1, 2, 3, 4], 4 * ct + 3);
            let rows = replay(&server, &[a, again], "");
            let r = &rows[1];
            assert_eq!((r.lookup_hit_chunks, r.hit_chunks), (1, 1), "{r:?}");
            assert_eq!(r.cached_tokens, u64::from(ct), "{r:?}");
            assert_eq!((r.gets, r.sets), (1, 3), "{r:?}");
            assert_eq!(server.sets()[4..], [key(2, 0), key(3, 0), key(4, 0)]);
        },
    );
}

/// KV replay with an object deleted from the middle of a cached prefix, under
/// insert-if-absent: the prefix stops at the gap, and only the missing object
/// is written.
#[test]
fn kv_replay_gap_ends_the_prefix_and_insert_if_absent_fills_only_the_gap() {
    common::kv::isolated(
        "kv_replay_gap_ends_the_prefix_and_insert_if_absent_fills_only_the_gap",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                delete_after_sets: Some((4, vec![key(2, 0)])),
                ..Default::default()
            });
            let a = request(1, 0, &[1, 2, 3, 4], 4 * ct + 3);
            let again = request(2, 1, &[1, 2, 3, 4], 4 * ct + 3);
            let rows = replay(&server, &[a, again], r#"write_rule = "insert-if-absent""#);
            let r = &rows[1];
            assert_eq!((r.lookup_hit_chunks, r.hit_chunks), (1, 1), "{r:?}");
            assert_eq!(r.cached_tokens, u64::from(ct), "{r:?}");
            assert_eq!((r.gets, r.sets), (1, 1), "{r:?}");
            assert_eq!(server.sets()[4..], [key(2, 0)]);
        },
    );
}

/// KV replay of an MLA model: one object per chunk at the full latent size,
/// keyed as rank 0.
#[test]
fn kv_replay_mla_reads_and_writes_rank_0_only() {
    common::kv::isolated("kv_replay_mla_reads_and_writes_rank_0_only", || {
        let ct = CHUNK_TOKENS;
        let server = Server::default();
        let a = request(1, 0, &[1, 2, 3], 3 * ct + 3);
        let again = request(2, 1, &[1, 2, 3], 3 * ct + 3);
        let rows = replay(&server, &[a, again], "kv_bytes_per_token = 4\nmla = true");
        assert_eq!(rows[1].cached_tokens, u64::from(3 * ct), "{rows:?}");

        let log = server.log();
        let kv_ops: Vec<_> = log.iter().filter(|o| o.cmd != "PING").collect();
        assert_eq!(kv_ops.len(), 3 + 3 + 3 + 3, "{kv_ops:?}");
        for op in kv_ops {
            let id = u64::from_str_radix(std::str::from_utf8(&op.key[3..]).unwrap(), 16).unwrap();
            assert_eq!(kvtrace::obj_id_fields(id).2, 0, "{op:?} is not rank 0");
        }
        assert_eq!(server.sets(), vec![key(1, 0), key(2, 0), key(3, 0)]);
        // The object holds the whole latent: 4 bytes per token.
        assert_eq!(server.value_len(&key(1, 0)), Some(4 * ct as usize));
    });
}

/// KV replay rejects a hybrid model (linear-attention layers with a
/// recurrent state) before the run starts.
#[test]
fn kv_replay_rejects_a_hybrid_model() {
    common::kv::isolated("kv_replay_rejects_a_hybrid_model", || {
        // Control: the same config with every layer full attention is accepted.
        let dense = temp_path("dense.json");
        std::fs::write(
            &dense,
            model_config(
                r#"["full_attention", "full_attention", "full_attention", "full_attention"]"#,
            ),
        )
        .unwrap();
        let cfg = cachecannon::config::KvReplay {
            trace: "unused".into(),
            speedup: 0.0,
            model_config: Some(dense.clone()),
            kv_dtype: None,
            kv_bytes_per_token: None,
            mla: false,
            tp: 1,
            write_rule: Default::default(),
            key_prefix: "kv:".into(),
            key_format: Default::default(),
            requests_out: None,
            client: Default::default(),
            store_connections: 0,
            load_connections: 0,
            store_queue: None,
            idle_ttl: None,
            del_dead: Default::default(),
            release: Default::default(),
            max_sessions: None,
            decode_tokens_per_sec: None,
        };
        cachecannon::kvreplay::geometry(&cfg).unwrap();
        std::fs::remove_file(&dense).unwrap();

        let hybrid = temp_path("hybrid.json");
        std::fs::write(
            &hybrid,
            model_config(
                r#"["linear_attention", "full_attention", "linear_attention", "full_attention"]"#,
            ),
        )
        .unwrap();
        let config = load_config(&format!(
            r#"
            [target]
            endpoints = ["127.0.0.1:1"]

            [workload.kv_replay]
            trace = "{}"
            model_config = "{}"

            [admin]
            format = "quiet"
            "#,
            temp_path("no-trace.parquet").display(),
            hybrid.display(),
        ));
        let err = run_benchmark_full(
            config,
            None,
            create_formatter(OutputFormat::Quiet, ColorMode::Never),
            Arc::new(AtomicBool::new(true)),
        )
        .unwrap_err()
        .to_string();
        std::fs::remove_file(&hybrid).unwrap();
        assert!(err.contains("Hybrid models are not supported"), "{err}");
    });
}

/// KV replay when an object is evicted between its EXISTS and its GET: the
/// nil GET is counted, and the cached prefix ends at its chunk. The store
/// still starts where the lookup's prefix ended, as LMCache's does, so the
/// evicted object is not written again.
#[test]
fn kv_replay_get_nil_ends_the_cached_prefix() {
    common::kv::isolated("kv_replay_get_nil_ends_the_cached_prefix", || {
        let ct = CHUNK_TOKENS;
        // The first request finds nothing, so the hook fires on the repeat's
        // EXISTS of the second chunk.
        let server = Server::with_hooks(Hooks {
            evict_after_exists: Some(key(2, 0)),
            ..Default::default()
        });
        let a = request(1, 0, &[1, 2, 3], 3 * ct + 3);
        let again = request(2, 1, &[1, 2, 3], 3 * ct + 3);
        let rows = replay(&server, &[a, again], "");
        let r = &rows[1];
        assert_eq!((r.lookup_hit_chunks, r.hit_chunks), (3, 1), "{r:?}");
        assert_eq!((r.gets, r.get_nil, r.sets), (3, 1, 0), "{r:?}");
        assert_eq!(r.cached_tokens, u64::from(ct), "{r:?}");
        assert_eq!(metrics::KV_GET_NIL.value(), 1);
        assert_eq!(server.value_len(&key(2, 0)), None);
    });
}

/// KV replay in open loop: each trace request starts at its timestamp
/// divided by `speedup`, whether or not the previous one has finished, and
/// its schedule lag is recorded.
#[test]
fn kv_replay_open_loop_follows_the_trace_clock() {
    common::kv::isolated("kv_replay_open_loop_follows_the_trace_clock", || {
        let ct = CHUNK_TOKENS;
        // The first request's SET is answered after 800 ms, so it is still in
        // flight when the second request is due.
        let server = Server::with_hooks(Hooks {
            delay_set: Some((key(1, 0), Duration::from_millis(800))),
            ..Default::default()
        });
        // Trace times 0, 1800 and 3600 ms at speedup 3: due at 0, 600 and
        // 1200 ms. The 5 s request timeout leaves room for the 800 ms SET.
        let rows = replay_on(
            &server,
            &[
                request(1, 0, &[1], ct),
                request(2, 1800, &[2], ct),
                request(3, 3600, &[3], ct),
            ],
            "connection.request_timeout = \"5s\"\nspeedup = 3",
            2,
        );
        assert_eq!(rows.len(), 3, "{rows:?}");
        for r in &rows {
            let lag = r.lag_ns.expect("open loop records a schedule lag");
            assert!(
                lag < 50_000_000,
                "request {} started {lag} ns late",
                r.req_id
            );
        }

        // The lag is how late a request started after its due time; the check
        // above accepts less than 50 ms. The server reads a lookup some time
        // after the request starts, and the slack below allows for the
        // difference in that time between two requests. With d the later
        // request's lag minus the earlier one's, a gap is accepted from
        // 510 ms + d to 680 ms + d.
        //
        // The gap check rejects:
        // - requests sent back to back: a gap near 0;
        // - `speedup` applied as 4, 2 or 1: gaps near 450, 900 or 1800 ms + d;
        // - a request that waits for the first SET after its lag is computed:
        //   a gap of 800 ms or more, above the largest upper bound, 730 ms.
        // The lag check rejects a request that waits for that SET before it
        // starts: it is 200 ms late or more, and d hides the wait from the gap
        // check.
        let log = server.log();
        let lookup_at = |chunk: u64| {
            log.iter()
                .find(|o| o.cmd == "EXISTS" && o.key == key(chunk, 0))
                .unwrap()
                .at
        };
        let lag_of = |id: u64| {
            let r = rows.iter().find(|r| r.req_id == id).unwrap();
            Duration::from_nanos(r.lag_ns.unwrap())
        };
        let (slack_lo, slack_hi) = (Duration::from_millis(90), Duration::from_millis(80));
        for (a, b) in [(1, 2), (2, 3)] {
            let gap = lookup_at(b).duration_since(lookup_at(a));
            let expected = (Duration::from_millis(600) + lag_of(b)).saturating_sub(lag_of(a));
            let lo = expected.saturating_sub(slack_lo);
            let hi = expected + slack_hi;
            assert!(
                gap >= lo && gap <= hi,
                "lookups of requests {a} and {b} were {gap:?} apart, expected \
                 {lo:?} to {hi:?} (600 ms plus lag difference, lags {:?} and {:?})",
                lag_of(a),
                lag_of(b)
            );
        }
        assert_eq!(cachecannon::metrics::KV_REQUESTS.value(), 3);
    });
}

/// KV replay of a trace row whose `input_tokens` is 0 although it has full
/// chunks (kvtrace keeps the source's prompt length, which can disagree with
/// the chunks): the repeat finds both chunks, counts 0 cached and 0 new
/// tokens, and the run finishes.
#[test]
fn kv_replay_zero_input_tokens_with_chunks() {
    common::kv::isolated("kv_replay_zero_input_tokens_with_chunks", || {
        let server = Server::default();
        let rows = replay(
            &server,
            &[request(1, 0, &[1, 2], 0), request(2, 1, &[1, 2], 0)],
            "",
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        let r = &rows[1];
        assert_eq!((r.hit_chunks, r.gets), (2, 2), "{r:?}");
        assert_eq!((r.cached_tokens, r.new_tokens), (0, 0), "{r:?}");
        assert_eq!(metrics::KV_NEW_TOKENS.value(), 0);
        assert_eq!(metrics::KV_FULL_HITS.value(), 0);
    });
}

/// KV replay when the first chunk's object is evicted between its EXISTS and
/// its GET: the request has a load but no cached tokens, so it adds no sample
/// to the load time per 1,000 cached tokens.
#[test]
fn kv_replay_get_nil_at_the_first_chunk_has_no_per_token_load_time() {
    common::kv::isolated(
        "kv_replay_get_nil_at_the_first_chunk_has_no_per_token_load_time",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                evict_after_exists: Some(key(1, 0)),
                ..Default::default()
            });
            let a = request(1, 0, &[1, 2], 2 * ct + 3);
            let again = request(2, 1, &[1, 2], 2 * ct + 3);
            let rows = replay(&server, &[a, again], "");
            let r = &rows[1];
            assert_eq!((r.lookup_hit_chunks, r.hit_chunks), (2, 0), "{r:?}");
            assert_eq!((r.gets, r.get_nil, r.cached_tokens), (2, 1, 0), "{r:?}");
            assert_eq!(metrics::KV_LOADS.value(), 1);
            assert_eq!(metrics::KV_LOADS_WITH_CACHED.value(), 0);
            assert!(
                metrics::KV_LOAD_TIME_PER_1K_TOKENS
                    .load()
                    .is_none_or(|h| h.into_iter().all(|b| b.count() == 0)),
                "a per-token load time was recorded"
            );
        },
    );
}

/// KV replay when the server closes a connection while it waits for its next
/// request (as a server with an idle timeout does): the request handed to it
/// finds it closed before anything was sent, goes back to the dispatcher, and
/// runs after the reconnect. It is not counted as failed, and nothing is
/// counted as a send-pool failure.
#[test]
fn kv_replay_closed_idle_connection_reconnects_without_losing_a_request() {
    common::kv::isolated(
        "kv_replay_closed_idle_connection_reconnects_without_losing_a_request",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_after_sets: Some((2, Duration::from_millis(100))),
                ..Default::default()
            });
            let rows = replay(
                &server,
                // The server closes 100 ms after request 1's last SET
                // reply; request 2 is due at 300 ms, so the connection is
                // idle, waiting for it, when it closes.
                &[
                    request(1, 0, &[1, 2], 2 * ct + 3),
                    request(2, 300, &[3, 4], 2 * ct + 3),
                ],
                "speedup = 1",
            );
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1, 2],
                "{rows:?}"
            );
            assert_eq!(rows[1].sets, 2, "{rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
            assert_eq!(metrics::REQUESTS_SEND_FAILED.value(), 0);
            assert_eq!(server.sets(), [key(1, 0), key(2, 0), key(3, 0), key(4, 0)]);
        },
    );
}

/// KV replay when the server closes every idle connection at once, as an idle
/// timeout does: the request handed to the first closed connection goes back
/// without using up its retry, may land on the next closed one, and runs once
/// a connection has reconnected. No request is lost.
#[test]
fn kv_replay_closing_every_idle_connection_loses_no_request() {
    common::kv::isolated(
        "kv_replay_closing_every_idle_connection_loses_no_request",
        || {
            let ct = CHUNK_TOKENS;
            // All three connections are shut 100 ms after request 1's SET;
            // request 2 is due at 300 ms.
            let server = Server::with_hooks(Hooks {
                close_all_after_sets: Some((1, Duration::from_millis(100))),
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &[request(1, 0, &[1], ct + 3), request(2, 300, &[2], ct + 3)],
                "speedup = 1",
                3,
            );
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1, 2],
                "{rows:?}"
            );
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
        },
    );
}

/// KV replay: a request handed back while the dispatcher waits for a later
/// request's due time runs at once, before that later request.
#[test]
fn kv_replay_handed_back_request_runs_before_later_ones() {
    common::kv::isolated(
        "kv_replay_handed_back_request_runs_before_later_ones",
        || {
            let ct = CHUNK_TOKENS;
            // The connection that ran request 1 is closed 100 ms after its
            // second SET. Requests 2 and 3 are due at 300 and 600 ms, request 4
            // at 3,000 ms; request 3 reaches the closed connection.
            let server = Server::with_hooks(Hooks {
                close_after_sets: Some((2, Duration::from_millis(100))),
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &[
                    request(1, 0, &[1, 2], 2 * ct + 3),
                    request(2, 300, &[3], ct + 3),
                    request(3, 600, &[4], ct + 3),
                    request(4, 3000, &[5], ct + 3),
                ],
                "speedup = 1",
                2,
            );
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1, 2, 3, 4],
                "{rows:?}"
            );
            for r in &rows {
                let lag = r.lag_ns.unwrap();
                assert!(
                    lag < 100_000_000,
                    "request {} started {lag} ns late",
                    r.req_id
                );
            }
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
        },
    );
}

/// KV replay when no connection can reconnect: a request handed back while
/// none of the worker's connections is connected is counted as failed once a
/// reconnect attempt fails, and the run ends instead of waiting for
/// `duration`.
#[test]
fn kv_replay_handed_back_request_fails_when_nothing_reconnects() {
    common::kv::isolated(
        "kv_replay_handed_back_request_fails_when_nothing_reconnects",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_all_after_sets: Some((1, Duration::from_millis(100))),
                refuse_after_close_all: true,
                ..Default::default()
            });
            let started = std::time::Instant::now();
            let rows = replay_on(
                &server,
                &[request(1, 0, &[1], ct + 3), request(2, 300, &[2], ct + 3)],
                "speedup = 1",
                1,
            );
            let took = started.elapsed();
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1],
                "{rows:?}"
            );
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert!(took < RUN_BOUND, "the run took {took:?}");
        },
    );
}

/// KV replay when every reconnect is accepted and closed at once: each
/// reconnect counts as a failed one, so a handed-back request is counted as
/// failed and the run ends instead of waiting for `duration`.
#[test]
fn kv_replay_handed_back_request_fails_when_reconnects_close_at_once() {
    common::kv::isolated(
        "kv_replay_handed_back_request_fails_when_reconnects_close_at_once",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_all_after_sets: Some((1, Duration::from_millis(100))),
                drop_new_after_close_all: true,
                ..Default::default()
            });
            let started = std::time::Instant::now();
            let rows = replay_on(
                &server,
                &[request(1, 0, &[1], ct + 3), request(2, 300, &[2], ct + 3)],
                "speedup = 1",
                1,
            );
            let took = started.elapsed();
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1],
                "{rows:?}"
            );
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert!(took < RUN_BOUND, "the run took {took:?}");
        },
    );
}

/// KV replay when every connection closes while a claimed request waits for
/// its start time and nothing reconnects: once due, the held request is
/// failed like a handed-back one, and the run ends instead of waiting for
/// `duration`. Request 2 takes the one idle connection's hand-back; request 3
/// is the held one.
#[test]
fn kv_replay_held_request_fails_when_nothing_reconnects() {
    common::kv::isolated(
        "kv_replay_held_request_fails_when_nothing_reconnects",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_all_after_sets: Some((1, Duration::from_millis(100))),
                refuse_after_close_all: true,
                ..Default::default()
            });
            let started = std::time::Instant::now();
            let rows = replay_on(
                &server,
                &[
                    request(1, 0, &[1], ct + 3),
                    request(2, 300, &[2], ct + 3),
                    request(3, 310, &[3], ct + 3),
                ],
                "speedup = 1",
                2,
            );
            let took = started.elapsed();
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1],
                "{rows:?}"
            );
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 2);
            assert!(took < RUN_BOUND, "the run took {took:?}");
        },
    );
}

/// KV replay over RESP3 when every reconnect is accepted and closed at once:
/// the failed `HELLO 3` counts as a failed reconnect, so the handed-back
/// request fails and the run ends instead of waiting for `duration`.
#[test]
fn kv_replay_resp3_handed_back_request_fails_when_reconnects_close_at_once() {
    common::kv::isolated(
        "kv_replay_resp3_handed_back_request_fails_when_reconnects_close_at_once",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_all_after_sets: Some((1, Duration::from_millis(100))),
                drop_new_after_close_all: true,
                ..Default::default()
            });
            let started = std::time::Instant::now();
            let rows = replay_with(
                &server,
                &[request(1, 0, &[1], ct + 3), request(2, 300, &[2], ct + 3)],
                "speedup = 1",
                1,
                "resp3",
            );
            let took = started.elapsed();
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1],
                "{rows:?}"
            );
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert!(took < RUN_BOUND, "the run took {took:?}");
        },
    );
}

/// KV replay of a trace longer than the reader thread's read-ahead (16,384
/// requests): every request is replayed exactly once, and the run ends when
/// the last one finishes rather than at `duration`.
#[test]
fn kv_replay_streams_a_trace_longer_than_the_read_ahead() {
    common::kv::isolated(
        "kv_replay_streams_a_trace_longer_than_the_read_ahead",
        || {
            const N: u64 = 20_000;
            let server = Server::default();
            // One chunk each, ids repeating every 100 requests so later ones hit.
            let requests: Vec<_> = (0..N)
                .map(|i| request(i, 0, &[i % 100], CHUNK_TOKENS))
                .collect();
            let started = std::time::Instant::now();
            let (result, rows) = replay_file(&server, write_trace(&requests), "", 8, "resp");
            result.unwrap();
            assert!(
                started.elapsed() < RUN_BOUND,
                "ran to duration: {:?}",
                started.elapsed()
            );
            let mut ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            ids.sort_unstable();
            assert_eq!(ids, (0..N).collect::<Vec<_>>());
            assert_eq!(metrics::KV_REQUESTS.value(), N);
        },
    );
}

/// KV replay of a file with a row out of timestamp order among its first
/// requests: the reader finds it before the replay starts, so no trace
/// request runs, and the run fails naming the row.
#[test]
fn kv_replay_read_error_before_the_start_runs_nothing() {
    common::kv::isolated("kv_replay_read_error_before_the_start_runs_nothing", || {
        let ct = CHUNK_TOKENS;
        let server = Server::default();
        let trace = write_unordered_trace(&[
            request(1, 0, &[1], ct),
            request(2, 2, &[2], ct),
            request(3, 1, &[3], ct),
            request(4, 3, &[4], ct),
        ]);
        let (result, rows) = replay_file(&server, trace, "", 1, "resp");
        let err = result.unwrap_err();
        assert!(
            err.contains("row 2 (req_id 3)") && err.contains("before the previous row's"),
            "{err}"
        );
        assert!(rows.is_empty(), "{rows:?}");
        assert!(server.sets().is_empty());
        assert_eq!(metrics::KV_REQUESTS.value(), 0);
    });
}

/// KV replay of a file whose out-of-order row is past what the reader can
/// read before the replay starts (`READ_AHEAD`, 16,384): the rows before it
/// are replayed, the run ends when they finish rather than at `duration`,
/// and then fails naming the row.
#[test]
fn kv_replay_read_error_after_the_start_fails_the_run_after_the_rows_before_it() {
    common::kv::isolated(
        "kv_replay_read_error_after_the_start_fails_the_run_after_the_rows_before_it",
        || {
            const N: u64 = 20_000;
            let ct = CHUNK_TOKENS;
            let server = Server::default();
            let mut requests: Vec<_> = (0..N).map(|i| request(i, 1, &[i % 100], ct)).collect();
            requests.push(request(N, 0, &[1], ct));
            let trace = write_unordered_trace(&requests);
            let started = std::time::Instant::now();
            let (result, rows) = replay_file(&server, trace, "", 8, "resp");
            let took = started.elapsed();
            assert!(took < RUN_BOUND, "ran to duration: {took:?}");
            let err = result.unwrap_err();
            assert!(
                err.contains(&format!("row {N} (req_id {N})"))
                    && err.contains("before the previous row's"),
                "{err}"
            );
            let mut ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            ids.sort_unstable();
            assert_eq!(ids, (0..N).collect::<Vec<_>>());
        },
    );
}

/// KV replay whose trace finishes during warmup: nothing is recorded, and the
/// run fails rather than reporting the warmup traffic as its result.
#[test]
fn kv_replay_trace_finished_during_warmup_fails_the_run() {
    common::kv::isolated(
        "kv_replay_trace_finished_during_warmup_fails_the_run",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::default();
            let trace = write_trace(&[request(1, 0, &[1], ct), request(2, 0, &[1], ct)]);
            let (result, rows) = replay_file(&server, trace, "general.warmup = \"3s\"", 1, "resp");
            let err = result.unwrap_err();
            assert!(err.contains("finished before recording started"), "{err}");
            assert_eq!(rows.len(), 2, "{rows:?}");
        },
    );
}

/// Where the server read `cmd` for `chunk`'s rank-0 object first.
fn first_at(server: &Server, cmd: &str, chunk: u64) -> std::time::Instant {
    server
        .log()
        .into_iter()
        .find(|o| o.cmd == cmd && o.key == key(chunk, 0))
        .unwrap_or_else(|| panic!("no {cmd} of chunk {chunk}"))
        .at
}

/// KV replay with `store_connections`: a request's SETs go to a store
/// connection, so the next request's lookup does not wait for them, and a
/// store queued behind a slow one records the wait as queue time.
#[test]
fn kv_replay_store_connections_take_stores_off_the_lookup_path() {
    common::kv::isolated(
        "kv_replay_store_connections_take_stores_off_the_lookup_path",
        || {
            let ct = CHUNK_TOKENS;
            let hold = Duration::from_millis(500);
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), hold)),
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &[request(1, 0, &[1], ct), request(2, 0, &[2], ct)],
                "store_connections = 1",
                2,
            );
            assert_eq!(rows.len(), 2, "{rows:?}");
            // The run ends only once every queued store has finished.
            assert_eq!(server.sets(), vec![key(1, 0), key(2, 0)]);

            // Request 2's lookup reached the server while request 1's SET was
            // held.
            let gap = first_at(&server, "EXISTS", 2).duration_since(first_at(&server, "SET", 1));
            assert!(gap < hold / 2, "lookup 2 came {gap:?} after SET 1");

            let row = |id: u64| rows.iter().find(|r| r.req_id == id).unwrap();
            let (r1, r2) = (row(1), row(2));
            assert_eq!((r1.sets, r2.sets), (1, 1));
            assert!(!r1.store_dropped && !r2.store_dropped);
            // Store time runs from queued to the last SET reply, so request
            // 1's includes the hold, and request 2's includes waiting for
            // the writer behind it.
            assert!(r1.store_ns >= hold.as_nanos() as u64, "{r1:?}");
            let q2 = r2
                .store_queue_ns
                .expect("queue time with store_connections");
            assert!(q2 >= (hold / 2).as_nanos() as u64, "{r2:?}");
            assert!(r2.store_ns >= q2, "{r2:?}");
            // Ready is the end of the load, before any store.
            for r in [r1, r2] {
                assert!(r.ready_ns >= r.lookup_ns + r.load_ns, "{r:?}");
                assert!(r.ready_ns < (hold / 2).as_nanos() as u64, "{r:?}");
            }
            assert_eq!(metrics::KV_REQUESTS.value(), 2);
            assert_eq!(metrics::KV_STORES.value(), 2);
        },
    );
}

/// The control for `kv_replay_store_connections_take_stores_off_the_lookup_path`:
/// on one connection without `store_connections`, the next request's lookup
/// waits for the held SET's reply, and no queue time is recorded.
#[test]
fn kv_replay_without_store_connections_a_lookup_waits_for_the_store() {
    common::kv::isolated(
        "kv_replay_without_store_connections_a_lookup_waits_for_the_store",
        || {
            let ct = CHUNK_TOKENS;
            let hold = Duration::from_millis(500);
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), hold)),
                ..Default::default()
            });
            let rows = replay(
                &server,
                &[request(1, 0, &[1], ct), request(2, 0, &[2], ct)],
                "",
            );
            assert_eq!(rows.len(), 2, "{rows:?}");
            let gap = first_at(&server, "EXISTS", 2).duration_since(first_at(&server, "SET", 1));
            assert!(gap >= hold, "lookup 2 came {gap:?} after SET 1");
            for r in &rows {
                assert_eq!(r.store_queue_ns, None, "{r:?}");
                assert!(!r.store_dropped, "{r:?}");
                assert!(r.ready_ns >= r.lookup_ns + r.load_ns, "{r:?}");
            }
        },
    );
}

/// KV replay with `store_queue`: a store that finds the worker's queue full
/// is dropped whole, its request still completes, and nothing of it is sent.
#[test]
fn kv_replay_a_full_store_queue_drops_the_whole_store() {
    common::kv::isolated("kv_replay_a_full_store_queue_drops_the_whole_store", || {
        let ct = CHUNK_TOKENS;
        let server = Server::with_hooks(Hooks {
            delay_set: Some((key(1, 0), Duration::from_millis(600))),
            ..Default::default()
        });
        // Due at 0, 100 and 200 ms. Request 1's store holds the writer;
        // request 2's waits in the queue, which then is full for request 3's.
        let rows = replay_on(
            &server,
            &[
                request(1, 0, &[1], ct),
                request(2, 100, &[2], ct),
                request(3, 200, &[3, 4], 2 * ct),
            ],
            "speedup = 1\nstore_connections = 1\nstore_queue = 1",
            2,
        );
        assert_eq!(rows.len(), 3, "{rows:?}");
        let row = |id: u64| rows.iter().find(|r| r.req_id == id).unwrap();
        assert!(!row(1).store_dropped && !row(2).store_dropped, "{rows:?}");
        let r3 = row(3);
        assert!(r3.store_dropped, "{r3:?}");
        assert_eq!((r3.sets, r3.store_ns, r3.store_queue_ns), (0, 0, None));
        assert_eq!(server.sets(), vec![key(1, 0), key(2, 0)]);
        assert_eq!(metrics::KV_STORES_DROPPED.value(), 1);
        assert_eq!(metrics::KV_REQUESTS.value(), 3);
        assert_eq!(metrics::KV_STORES.value(), 2);
    });
}

/// KV replay with `store_connections` when the server closes the idle store
/// connection: the next store reaches it closed with nothing sent, goes back
/// on the queue, and runs once the store connection has reconnected.
#[test]
fn kv_replay_store_on_a_closed_store_connection_runs_after_it_reconnects() {
    common::kv::isolated(
        "kv_replay_store_on_a_closed_store_connection_runs_after_it_reconnects",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_after_sets: Some((1, Duration::from_millis(50))),
                wait_before_exists: vec![WaitBeforeExists::on_first(key(2, 0), 1)],
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &[request(1, 0, &[1], ct), request(2, 300, &[2], ct)],
                "speedup = 1\nstore_connections = 1",
                2,
            );
            let mut ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            ids.sort();
            assert_eq!(ids, [1, 2], "{rows:?}");
            assert_eq!(server.sets(), vec![key(1, 0), key(2, 0)]);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
        },
    );
}

/// KV replay with `store_connections` when the store connection closes and
/// cannot reconnect while the lookup connection stays open: the queued store
/// is failed once a reconnect has failed, and the run ends instead of waiting
/// for `duration`.
#[test]
fn kv_replay_store_fails_when_no_store_connection_reconnects() {
    common::kv::isolated(
        "kv_replay_store_fails_when_no_store_connection_reconnects",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_after_sets: Some((1, Duration::from_millis(50))),
                refuse_after_close: true,
                wait_before_exists: vec![WaitBeforeExists::on_first(key(2, 0), 1)],
                ..Default::default()
            });
            let started = std::time::Instant::now();
            let rows = replay_on(
                &server,
                &[request(1, 0, &[1], ct), request(2, 300, &[2], ct)],
                "speedup = 1\nstore_connections = 1",
                2,
            );
            let took = started.elapsed();
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1],
                "{rows:?}"
            );
            // Request 2's lookup ran on the connection that stayed open.
            assert!(server.ops("EXISTS").contains(&key(2, 0)));
            assert_eq!(server.sets(), vec![key(1, 0)]);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert!(took < RUN_BOUND, "the run took {took:?}");
        },
    );
}

/// The first `cmd` of chunk `chunk` (rank 0) the server received.
fn first_op(server: &Server, cmd: &str, chunk: u64) -> common::kv::Op {
    server
        .log()
        .into_iter()
        .find(|o| o.cmd == cmd && o.key == key(chunk, 0))
        .unwrap_or_else(|| panic!("no {cmd} of chunk {chunk}"))
}

/// Request 1 stores chunks 1 to 4; request 2, 300 ms later, loads them.
fn store_then_load() -> Vec<kvtrace::Request> {
    let ct = CHUNK_TOKENS;
    vec![
        request(1, 0, &[1, 2, 3, 4], 4 * ct),
        request(2, 300, &[1, 2, 3, 4], 4 * ct),
    ]
}

/// KV replay with `client = "vllm"`: a load's GETs are tasks that any idle
/// load- or store-priority connection takes, one at a time each. With chunk
/// 1's GET held on one connection, the store-priority connection, finding no
/// store queued, sends the other three GETs before the held one is answered.
#[test]
fn kv_replay_vllm_client_spreads_a_load_over_the_priority_connections() {
    common::kv::isolated(
        "kv_replay_vllm_client_spreads_a_load_over_the_priority_connections",
        || {
            let hold = Duration::from_millis(500);
            let server = Server::with_hooks(Hooks {
                delay_get: Some((key(1, 0), hold)),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 4)],
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &store_then_load(),
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1\nstore_connections = 1",
                3,
            );
            assert_eq!(rows.len(), 2, "{rows:?}");
            let held = first_op(&server, "GET", 1);
            for chunk in [2, 3, 4] {
                let get = first_op(&server, "GET", chunk);
                assert_ne!(
                    get.conn, held.conn,
                    "GET {chunk} queued behind the held GET"
                );
                let after = get.at.saturating_duration_since(held.at);
                assert!(after < hold / 2, "GET {chunk} came {after:?} after GET 1");
            }
            assert_eq!(server.ops("GET").len(), 4);
            let r2 = rows.iter().find(|r| r.req_id == 2).unwrap();
            assert_eq!((r2.hit_chunks, r2.gets, r2.sets), (4, 4, 0), "{r2:?}");
            // The load ends with its last GET reply, the held one.
            assert!(r2.load_ns >= hold.as_nanos() as u64, "{r2:?}");
            assert!(r2.ready_ns >= r2.lookup_ns + r2.load_ns, "{r2:?}");
            let r1 = rows.iter().find(|r| r.req_id == 1).unwrap();
            assert_eq!(r1.sets, 4, "{r1:?}");
            assert!(r1.store_queue_ns.is_some(), "{r1:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
        },
    );
}

/// The control for `kv_replay_vllm_client_spreads_a_load_over_the_priority_connections`:
/// without `client = "vllm"` the load is pipelined on the connection that
/// looked up, so the GETs after the held one are read only once it is
/// answered.
#[test]
fn kv_replay_lmcache_client_pipelines_a_load_on_one_connection() {
    common::kv::isolated(
        "kv_replay_lmcache_client_pipelines_a_load_on_one_connection",
        || {
            let hold = Duration::from_millis(500);
            let server = Server::with_hooks(Hooks {
                delay_get: Some((key(1, 0), hold)),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 4)],
                ..Default::default()
            });
            let rows = replay_on(&server, &store_then_load(), "speedup = 1", 3);
            assert_eq!(rows.len(), 2, "{rows:?}");
            let held = first_op(&server, "GET", 1);
            for chunk in [2, 3, 4] {
                let get = first_op(&server, "GET", chunk);
                assert_eq!(get.conn, held.conn, "GET {chunk}");
                let after = get.at.saturating_duration_since(held.at);
                assert!(after >= hold, "GET {chunk} came {after:?} after GET 1");
            }
        },
    );
}

/// KV replay with `client = "vllm"`: a lookup connection waits for its
/// request's load but not for its store, so the next request's lookup
/// reaches the server while the first request's SET is held, and the store
/// records its queue time.
#[test]
fn kv_replay_vllm_client_lookup_does_not_wait_for_the_store() {
    common::kv::isolated(
        "kv_replay_vllm_client_lookup_does_not_wait_for_the_store",
        || {
            let ct = CHUNK_TOKENS;
            let hold = Duration::from_millis(500);
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), hold)),
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &[request(1, 0, &[1], ct), request(2, 0, &[2], ct)],
                "client = \"vllm\"\nload_connections = 1",
                2,
            );
            assert_eq!(rows.len(), 2, "{rows:?}");
            assert_eq!(server.sets(), vec![key(1, 0), key(2, 0)]);
            let gap = first_at(&server, "EXISTS", 2).duration_since(first_at(&server, "SET", 1));
            assert!(gap < hold / 2, "lookup 2 came {gap:?} after SET 1");
            let row = |id: u64| rows.iter().find(|r| r.req_id == id).unwrap();
            let (r1, r2) = (row(1), row(2));
            assert_eq!((r1.sets, r2.sets), (1, 1));
            assert!(r1.store_ns >= hold.as_nanos() as u64, "{r1:?}");
            // Request 2's SET waits for the one load-priority connection.
            let q2 = r2.store_queue_ns.expect("queue time with client = vllm");
            assert!(q2 >= (hold / 2).as_nanos() as u64, "{r2:?}");
            assert!(r2.store_ns >= q2, "{r2:?}");
            assert_eq!(metrics::KV_STORES.value(), 2);
        },
    );
}

/// KV replay with `client = "vllm"` and `store_queue`: a store that finds
/// the worker's queue full is dropped whole.
#[test]
fn kv_replay_vllm_client_full_store_queue_drops_the_whole_store() {
    common::kv::isolated(
        "kv_replay_vllm_client_full_store_queue_drops_the_whole_store",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), Duration::from_millis(600))),
                ..Default::default()
            });
            // Request 1's SET holds the one load-priority connection; request 2's store
            // waits in the queue, which then is full for request 3's.
            let rows = replay_on(
                &server,
                &[
                    request(1, 0, &[1], ct),
                    request(2, 100, &[2], ct),
                    request(3, 200, &[3, 4], 2 * ct),
                ],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1\nstore_queue = 1",
                2,
            );
            assert_eq!(rows.len(), 3, "{rows:?}");
            let row = |id: u64| rows.iter().find(|r| r.req_id == id).unwrap();
            assert!(!row(1).store_dropped && !row(2).store_dropped, "{rows:?}");
            let r3 = row(3);
            assert!(r3.store_dropped, "{r3:?}");
            assert_eq!((r3.sets, r3.store_ns, r3.store_queue_ns), (0, 0, None));
            assert_eq!(server.sets(), vec![key(1, 0), key(2, 0)]);
            assert_eq!(metrics::KV_STORES_DROPPED.value(), 1);
        },
    );
}

/// KV replay with `client = "vllm"` when the server closes the idle
/// load-priority connection: the next task reaches it closed with nothing sent, goes back
/// on its queue, and runs once the connection has reconnected.
#[test]
fn kv_replay_vllm_client_task_on_a_closed_connection_runs_after_it_reconnects() {
    common::kv::isolated(
        "kv_replay_vllm_client_task_on_a_closed_connection_runs_after_it_reconnects",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_after_sets: Some((1, Duration::from_millis(50))),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 1)],
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &[request(1, 0, &[1], ct), request(2, 300, &[1, 2], 2 * ct)],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
            );
            let mut ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            ids.sort();
            assert_eq!(ids, [1, 2], "{rows:?}");
            let r2 = rows.iter().find(|r| r.req_id == 2).unwrap();
            assert_eq!((r2.hit_chunks, r2.gets, r2.sets), (1, 1, 1), "{r2:?}");
            assert_eq!(server.sets(), vec![key(1, 0), key(2, 0)]);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
        },
    );
}

/// KV replay with `client = "vllm"` when the one load-priority connection closes and
/// cannot reconnect while the lookup connection stays open: a queued load
/// and a queued store are each failed once a reconnect has failed, and the
/// run ends instead of waiting for `duration`.
#[test]
fn kv_replay_vllm_client_tasks_fail_when_no_priority_connection_reconnects() {
    common::kv::isolated(
        "kv_replay_vllm_client_tasks_fail_when_no_priority_connection_reconnects",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_after_sets: Some((1, Duration::from_millis(50))),
                refuse_after_close: true,
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 1)],
                ..Default::default()
            });
            let started = std::time::Instant::now();
            // Request 2 hits chunk 1 and must load it; request 3 misses and
            // must store.
            let rows = replay_on(
                &server,
                &[
                    request(1, 0, &[1], ct),
                    request(2, 300, &[1], ct),
                    request(3, 600, &[3], ct),
                ],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
            );
            let took = started.elapsed();
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1],
                "{rows:?}"
            );
            let exists = server.ops("EXISTS");
            assert!(exists.contains(&key(3, 0)), "{exists:?}");
            assert!(server.ops("GET").is_empty());
            assert_eq!(server.sets(), vec![key(1, 0)]);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 2);
            assert!(took < RUN_BOUND, "the run took {took:?}");
        },
    );
}

/// KV replay with `client = "vllm"`: a GET that returns nil ends the cached
/// prefix at its chunk, as with the default client.
#[test]
fn kv_replay_vllm_client_get_nil_ends_the_cached_prefix() {
    common::kv::isolated(
        "kv_replay_vllm_client_get_nil_ends_the_cached_prefix",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                evict_after_exists: Some(key(2, 0)),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 3)],
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &[
                    request(1, 0, &[1, 2, 3], 3 * ct + 3),
                    request(2, 300, &[1, 2, 3], 3 * ct + 3),
                ],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1\nstore_connections = 1",
                3,
            );
            let r = rows.iter().find(|r| r.req_id == 2).unwrap();
            assert_eq!((r.lookup_hit_chunks, r.hit_chunks), (3, 1), "{r:?}");
            assert_eq!((r.gets, r.get_nil, r.sets), (3, 1, 0), "{r:?}");
            assert_eq!(r.cached_tokens, u64::from(ct), "{r:?}");
            assert_eq!(metrics::KV_GET_NIL.value(), 1);
        },
    );
}

/// KV replay with `client = "vllm"`: a GET whose connection closes after it
/// was sent fails its request, the lookup connection waiting for the load
/// moves on, and a later request runs once the connection has reconnected.
#[test]
fn kv_replay_vllm_client_get_on_a_failed_connection_fails_its_request() {
    common::kv::isolated(
        "kv_replay_vllm_client_get_on_a_failed_connection_fails_its_request",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::with_hooks(Hooks {
                close_on_get: Some(key(1, 0)),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 1)],
                ..Default::default()
            });
            let started = std::time::Instant::now();
            let rows = replay_on(
                &server,
                &[
                    request(1, 0, &[1], ct),
                    request(2, 300, &[1], ct),
                    request(3, 600, &[3], ct),
                ],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
            );
            let took = started.elapsed();
            let mut ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            ids.sort();
            assert_eq!(ids, [1, 3], "{rows:?}");
            assert_eq!(server.ops("GET"), vec![key(1, 0)]);
            assert_eq!(server.sets(), vec![key(1, 0), key(3, 0)]);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert!(took < RUN_BOUND, "the run took {took:?}");
        },
    );
}

/// Assert every command `server` saw belongs to the large-object TCP subset
/// (`PING`, `HELLO`, `EXISTS`, `BLOB.TCP_GET`, `BLOB.TCP_SET`), with zero
/// plain `GET` or `SET` and zero request errors.
fn assert_only_largeobj_commands(server: &Server) {
    let log = server.log();
    for op in &log {
        assert!(
            matches!(
                op.cmd.as_str(),
                "PING" | "HELLO" | "EXISTS" | "BLOB.TCP_GET" | "BLOB.TCP_SET"
            ),
            "unexpected command under [resp] module = \"largeobj\": {op:?}"
        );
    }
    assert!(server.ops("GET").is_empty(), "plain GET sent: {log:?}");
    assert!(server.ops("SET").is_empty(), "plain SET sent: {log:?}");
    assert_eq!(metrics::REQUEST_ERRORS.value(), 0);
    assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
}

/// KV replay with `[resp] module = "largeobj"` and `client = "lmcache"`
/// (inline loads and stores, copied `fire_set` below `ZC_VALUE_THRESHOLD`):
/// every GET and SET uses `BLOB.TCP_GET` and `BLOB.TCP_SET`, while lookups
/// send `EXISTS`.
#[test]
fn kv_replay_largeobj_lmcache_inline() {
    common::kv::isolated("kv_replay_largeobj_lmcache_inline", || {
        let ct = CHUNK_TOKENS;
        let server = Server::with_hooks(Hooks {
            largeobj: true,
            ..Default::default()
        });
        let rows = replay(
            &server,
            &[
                request(1, 0, &[1, 2], 2 * ct + 3),
                request(2, 1, &[1, 2, 3], 3 * ct + 3),
            ],
            "[resp]\nmodule = \"largeobj\"",
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_only_largeobj_commands(&server);

        let r2 = &rows[1];
        assert_eq!(r2.req_id, 2);
        assert_eq!((r2.lookup_hit_chunks, r2.hit_chunks), (2, 2), "{r2:?}");
        assert_eq!((r2.gets, r2.get_nil, r2.sets), (2, 0, 1), "{r2:?}");
        assert_eq!(r2.cached_tokens, u64::from(2 * ct), "{r2:?}");
        assert_eq!(r2.new_tokens, u64::from(ct + 3), "{r2:?}");

        assert_eq!(server.ops("BLOB.TCP_GET"), vec![key(1, 0), key(2, 0)]);
        assert_eq!(
            server.ops("BLOB.TCP_SET"),
            vec![key(1, 0), key(2, 0), key(3, 0)]
        );
        assert_eq!(server.value_len(&key(1, 0)), Some(4 * ct as usize));
    });
}

/// KV replay with `[resp] module = "largeobj"`, `client = "lmcache"`,
/// `store_connections = 1`, `protocol = "resp3"`, and 8192 B objects, above
/// `ZC_VALUE_THRESHOLD` (zero-copy `fire_set_with_guard`): queued
/// stores on the store connection use `BLOB.TCP_SET` and loads on the lookup
/// connection use `BLOB.TCP_GET`.
#[test]
fn kv_replay_largeobj_lmcache_store_connections() {
    common::kv::isolated("kv_replay_largeobj_lmcache_store_connections", || {
        let ct = CHUNK_TOKENS;
        let server = Server::with_hooks(Hooks {
            largeobj: true,
            wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 2)],
            ..Default::default()
        });
        let rows = replay_with(
            &server,
            &[
                request(1, 0, &[1, 2], 2 * ct + 3),
                request(2, 300, &[1, 2, 3], 3 * ct + 3),
            ],
            "speedup = 1\nkv_bytes_per_token = 512\nstore_connections = 1\n\
             [resp]\nmodule = \"largeobj\"",
            2,
            "resp3",
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_only_largeobj_commands(&server);

        let r2 = rows.iter().find(|r| r.req_id == 2).unwrap();
        assert_eq!((r2.lookup_hit_chunks, r2.hit_chunks), (2, 2), "{r2:?}");
        assert_eq!((r2.gets, r2.get_nil, r2.sets), (2, 0, 1), "{r2:?}");
        assert_eq!(r2.cached_tokens, u64::from(2 * ct), "{r2:?}");
        assert_eq!(server.ops("BLOB.TCP_GET"), vec![key(1, 0), key(2, 0)]);
        assert_eq!(
            server.ops("BLOB.TCP_SET"),
            vec![key(1, 0), key(2, 0), key(3, 0)]
        );
        assert_eq!(server.value_len(&key(1, 0)), Some(512 * ct as usize));
        assert!(!server.ops("HELLO").is_empty(), "expected HELLO 3");

        // Every queued store ran on the store connection, separate from the
        // lookup/load connection.
        let log = server.log();
        let lookup_conn = log.iter().find(|o| o.cmd == "EXISTS").unwrap().conn;
        for op in log.iter().filter(|o| o.cmd == "BLOB.TCP_SET") {
            assert_ne!(
                op.conn, lookup_conn,
                "queued store ran on the lookup connection: {op:?}"
            );
        }
    });
}

/// KV replay with `[resp] module = "largeobj"` and `client = "vllm"`
/// (`load_connections = 1`, `store_connections = 1`): lookup connections send
/// `EXISTS`, and load/store priority connections send `BLOB.TCP_GET` and
/// `BLOB.TCP_SET`.
#[test]
fn kv_replay_largeobj_vllm_client() {
    common::kv::isolated("kv_replay_largeobj_vllm_client", || {
        let ct = CHUNK_TOKENS;
        let server = Server::with_hooks(Hooks {
            largeobj: true,
            wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 2)],
            ..Default::default()
        });
        let rows = replay_on(
            &server,
            &[
                request(1, 0, &[1, 2], 2 * ct + 3),
                request(2, 300, &[1, 2, 3], 3 * ct + 3),
            ],
            "speedup = 1\nclient = \"vllm\"\nload_connections = 1\nstore_connections = 1\n\
             [resp]\nmodule = \"largeobj\"",
            3,
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_only_largeobj_commands(&server);

        let r2 = rows.iter().find(|r| r.req_id == 2).unwrap();
        assert_eq!((r2.lookup_hit_chunks, r2.hit_chunks), (2, 2), "{r2:?}");
        assert_eq!((r2.gets, r2.get_nil, r2.sets), (2, 0, 1), "{r2:?}");
        assert_eq!(r2.cached_tokens, u64::from(2 * ct), "{r2:?}");

        let mut gets = server.ops("BLOB.TCP_GET");
        gets.sort();
        assert_eq!(gets, vec![key(1, 0), key(2, 0)]);
        let mut sets = server.ops("BLOB.TCP_SET");
        sets.sort();
        assert_eq!(sets, vec![key(1, 0), key(2, 0), key(3, 0)]);
        assert_eq!(server.value_len(&key(1, 0)), Some(4 * ct as usize));

        let log = server.log();
        let lookup_conn = log.iter().find(|o| o.cmd == "EXISTS").unwrap().conn;
        for op in log
            .iter()
            .filter(|o| matches!(o.cmd.as_str(), "BLOB.TCP_GET" | "BLOB.TCP_SET"))
        {
            assert_ne!(
                op.conn, lookup_conn,
                "vllm task ran on the lookup connection: {op:?}"
            );
        }
    });
}

/// A large-object server's fabric address over libfabric's `tcp` provider,
/// with the fabric that owns it, which must outlive the run.
#[cfg(feature = "dma")]
fn rdma_address() -> (cachecannon::dma::DmaFabric, String) {
    use cachecannon::dma::{DmaFabric, FabricConfig, Provider, encode_hex};
    let fabric = DmaFabric::open(&FabricConfig::new(Provider::Tcp)).unwrap();
    let address = encode_hex(fabric.local_address());
    (fabric, address)
}

/// KV replay over `protocol = "dma"` with `client = "vllm"`: lookup
/// connections send `EXISTS` on the control channel (without registering a
/// receive buffer), load- and store-priority connections send `BLOB.RDMA_GET`
/// and `BLOB.RDMA_SET` one at a time, and the outcome matches the RESP path's
/// for the same trace (cold cache, prefix hit with `kv_get_nil`, and
/// full-prompt hit). The test server moves no bytes over the fabric
/// (`Hooks::rdma_address`), so this covers the control channel, role split,
/// and accounting, not the transfers.
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_vllm_matches_the_resp_outcome() {
    common::kv::isolated("kv_replay_over_dma_vllm_matches_the_resp_outcome", || {
        let ct = CHUNK_TOKENS;
        let (_fabric, address) = rdma_address();
        // The repeat's EXISTS of chunk 2 answers 1, then its GET finds nothing.
        let server = Server::with_hooks(Hooks {
            evict_after_exists: Some(key(2, 0)),
            rdma_address: Some(address),
            wait_before_exists: vec![
                WaitBeforeExists::on_repeat(key(1, 0), 3),
                WaitBeforeExists::on_repeat(key(4, 0), 5),
            ],
            ..Default::default()
        });
        let rows = replay_with(
            &server,
            &[
                request(1, 0, &[1, 2, 3], 3 * ct + 3),
                request(2, 300, &[1, 2, 3], 3 * ct + 3),
                request(3, 600, &[4, 5], 2 * ct),
                request(4, 900, &[4, 5], 2 * ct),
            ],
            "speedup = 1\nclient = \"vllm\"\nload_connections = 1\nstore_connections = 1",
            3,
            "dma",
        );
        assert_eq!(rows.len(), 4, "{rows:?}");
        let row = |id: u64| rows.iter().find(|r| r.req_id == id).unwrap();
        let r1 = row(1);
        assert_eq!(
            (r1.lookup_hit_chunks, r1.gets, r1.sets),
            (0, 0, 3),
            "{r1:?}"
        );
        let r2 = row(2);
        assert_eq!((r2.lookup_hit_chunks, r2.hit_chunks), (3, 1), "{r2:?}");
        assert_eq!((r2.gets, r2.get_nil, r2.sets), (3, 1, 0), "{r2:?}");
        assert_eq!(r2.cached_tokens, u64::from(ct), "{r2:?}");
        // A full-prompt hit leaves the last token to compute.
        let r4 = row(4);
        assert_eq!((r4.hit_chunks, r4.gets, r4.sets), (2, 2, 0), "{r4:?}");
        assert_eq!(r4.cached_tokens, u64::from(2 * ct - 1), "{r4:?}");

        assert_eq!(metrics::KV_REQUESTS.value(), 4);
        assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
        assert_eq!(metrics::KV_GET_NIL.value(), 1);
        assert_eq!(metrics::KV_FULL_HITS.value(), 1);
        assert_eq!(metrics::KV_EXISTS_COUNT.value(), 3 + 3 + 2 + 2);
        // Two hits and a nil from request 2, two hits from request 4.
        assert_eq!(metrics::CACHE_HITS.value(), 4);
        assert_eq!(metrics::CACHE_MISSES.value(), 1);

        // Payload bytes moved over the fabric are counted in bytes_rx / bytes_tx
        // alongside the EXISTS lookup framing.
        let obj_bytes = 4 * u64::from(ct);
        assert_eq!(metrics::BYTES_RX.value(), 4 * obj_bytes + 4 * 10);
        // Each EXISTS command is 42 bytes on the wire:
        // `*2\r\n$6\r\nEXISTS\r\n$19\r\n<19-byte key>\r\n` (4 + 12 + 5 + 21).
        assert_eq!(metrics::BYTES_TX.value(), 5 * obj_bytes + 10 * 42);
        assert_eq!(metrics::REQUEST_ERRORS.value(), 0);
        assert_eq!(
            metrics::REQUESTS_SENT.value(),
            metrics::RESPONSES_RECEIVED.value()
        );
        assert!(
            metrics::GET_LATENCY
                .load()
                .is_some_and(|h| h.into_iter().any(|b| b.count() > 0)),
            "GET_LATENCY histogram is empty"
        );
        assert!(
            metrics::SET_LATENCY
                .load()
                .is_some_and(|h| h.into_iter().any(|b| b.count() > 0)),
            "SET_LATENCY histogram is empty"
        );
        assert!(
            metrics::RESPONSE_LATENCY
                .load()
                .is_some_and(|h| h.into_iter().any(|b| b.count() > 0)),
            "RESPONSE_LATENCY histogram is empty"
        );
        assert!(
            metrics::PERCEIVED_LATENCY
                .load()
                .is_some_and(|h| h.into_iter().any(|b| b.count() > 0)),
            "PERCEIVED_LATENCY histogram is empty"
        );

        // Every GET and SET went out as the module's RDMA command, none ran on
        // the lookup connection, and each SET named the object's size (4 B/tok).
        assert!(server.ops("GET").is_empty() && server.ops("SET").is_empty());
        assert_eq!(server.ops("BLOB.RDMA_GET").len(), 5);
        let mut sets = server.ops("BLOB.RDMA_SET");
        sets.sort();
        let mut want_sets: Vec<Vec<u8>> = [1, 2, 3, 4, 5].map(|c| key(c, 0)).to_vec();
        want_sets.sort();
        assert_eq!(sets, want_sets);
        assert_eq!(server.value_len(&key(4, 0)), Some(4 * ct as usize));

        let log = server.log();
        let lookup_conn = log.iter().find(|o| o.cmd == "EXISTS").unwrap().conn;
        for op in log
            .iter()
            .filter(|o| matches!(o.cmd.as_str(), "BLOB.RDMA_GET" | "BLOB.RDMA_SET"))
        {
            assert_ne!(
                op.conn, lookup_conn,
                "DMA task ran on the lookup connection: {op:?}"
            );
        }
    });
}

/// KV replay over `protocol = "dma"` with `client = "vllm"` when the one
/// load-priority connection closes and its reconnect fails `BLOB.RDMA_HELLO`
/// while the lookup connection stays open: queued loads and stores fail once
/// a handshake fails, and the run ends well before `duration`.
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_tasks_fail_when_handshake_fails_on_reconnect() {
    common::kv::isolated(
        "kv_replay_over_dma_tasks_fail_when_handshake_fails_on_reconnect",
        || {
            let ct = CHUNK_TOKENS;
            let (_fabric, address) = rdma_address();
            let server = Server::with_hooks(Hooks {
                close_after_sets: Some((1, Duration::from_millis(50))),
                rdma_address: Some(address),
                fail_rdma_hello_after_close: true,
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 1)],
                ..Default::default()
            });
            // Request 2 hits chunk 1 and must load it; request 3 misses and
            // must store.
            let rows = replay_with(
                &server,
                &[
                    request(1, 0, &[1], ct),
                    request(2, 300, &[1], ct),
                    request(3, 600, &[3], ct),
                ],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
                "dma",
            );
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1],
                "{rows:?}"
            );
            let exists = server.ops("EXISTS");
            assert!(exists.contains(&key(3, 0)), "{exists:?}");
            assert!(server.ops("BLOB.RDMA_GET").is_empty());
            assert_eq!(server.ops("BLOB.RDMA_SET"), vec![key(1, 0)]);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 2);
        },
    );
}

/// KV replay over `protocol = "dma"` with `client = "vllm"` when the one
/// load-priority connection closes and its TCP reconnect is refused while the
/// lookup connection stays open: queued loads and stores fail once the connect
/// fails (`note_connect_failed()`).
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_tasks_fail_when_reconnect_is_refused() {
    common::kv::isolated(
        "kv_replay_over_dma_tasks_fail_when_reconnect_is_refused",
        || {
            let ct = CHUNK_TOKENS;
            let (_fabric, address) = rdma_address();
            let server = Server::with_hooks(Hooks {
                close_after_sets: Some((1, Duration::from_millis(50))),
                refuse_after_close: true,
                rdma_address: Some(address),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 1)],
                ..Default::default()
            });
            let rows = replay_with(
                &server,
                &[
                    request(1, 0, &[1], ct),
                    request(2, 300, &[1], ct),
                    request(3, 600, &[3], ct),
                ],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
                "dma",
            );
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1],
                "{rows:?}"
            );
            let exists = server.ops("EXISTS");
            assert!(exists.contains(&key(3, 0)), "{exists:?}");
            assert!(server.ops("BLOB.RDMA_GET").is_empty());
            assert_eq!(server.ops("BLOB.RDMA_SET"), vec![key(1, 0)]);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 2);
        },
    );
}

/// If a receive-buffer registration fails after the first (as when
/// `RLIMIT_MEMLOCK` is exhausted), the run stops promptly with an error
/// naming the buffer size and remedy instead of stalling with no lookup
/// connection until `duration`.
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_fails_run_when_receive_buffer_registration_fails() {
    common::kv::isolated(
        "kv_replay_over_dma_fails_run_when_receive_buffer_registration_fails",
        || {
            let ct = CHUNK_TOKENS;
            let (_fabric, address) = rdma_address();
            let server = Server::with_hooks(Hooks {
                rdma_address: Some(address),
                ..Default::default()
            });
            cachecannon::dma::set_receive_buffer_registration_limit(1);
            let trace = write_trace(&[request(1, 0, &[1], ct)]);
            let started = std::time::Instant::now();
            let (result, rows) = replay_file(
                &server,
                trace,
                "general.duration = \"300s\"\nclient = \"vllm\"\nload_connections = 1\nstore_connections = 1",
                3,
                "dma",
            );
            let took = started.elapsed();
            let err = result.unwrap_err();
            let obj_bytes = 4 * usize::try_from(ct).unwrap();
            assert!(
                err.contains(&format!(
                    "kv_replay: registering a {obj_bytes}-byte receive buffer failed:"
                )),
                "{err}"
            );
            assert!(
                err.contains("lower load_connections + store_connections or raise RLIMIT_MEMLOCK"),
                "{err}"
            );
            assert!(rows.is_empty(), "{rows:?}");
            // Half of `duration`: a run that does not stop on the error ends
            // with the same error, but only at `duration`.
            assert!(took < Duration::from_secs(150), "the run took {took:?}");
        },
    );
}

/// The same failure on a reconnect while the replay runs: the load-priority
/// connection registers at startup, the server closes it, and the registration
/// on its reconnect fails. The run stops with the error and keeps the row of
/// the request that finished.
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_fails_run_when_registration_fails_on_reconnect() {
    common::kv::isolated(
        "kv_replay_over_dma_fails_run_when_registration_fails_on_reconnect",
        || {
            let ct = CHUNK_TOKENS;
            let (_fabric, address) = rdma_address();
            let server = Server::with_hooks(Hooks {
                close_after_sets: Some((1, Duration::from_millis(50))),
                rdma_address: Some(address),
                wait_before_exists: vec![WaitBeforeExists::on_first(key(2, 0), 1)],
                ..Default::default()
            });
            cachecannon::dma::set_receive_buffer_registration_limit(1);
            // The closed connection is noticed when request 2's SET is queued.
            // Request 3 is due after the bound below, so the trace does not
            // finish first.
            let trace = write_trace(&[
                request(1, 0, &[1], ct),
                request(2, 2000, &[2], ct),
                request(3, 200_000, &[3], ct),
            ]);
            let started = std::time::Instant::now();
            let (result, rows) = replay_file(
                &server,
                trace,
                "general.duration = \"300s\"\nspeedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
                "dma",
            );
            let took = started.elapsed();
            let err = result.unwrap_err();
            assert!(err.contains("receive buffer failed:"), "{err}");
            assert_eq!(
                rows.iter().map(|r| r.req_id).collect::<Vec<_>>(),
                [1],
                "{rows:?}"
            );
            assert_eq!(server.ops("BLOB.RDMA_SET"), vec![key(1, 0)]);
            assert!(took < Duration::from_secs(150), "the run took {took:?}");
        },
    );
}

/// KV replay over `protocol = "dma"`: a server close during `BLOB.RDMA_GET`
/// records `disconnects_eof = 1`, fails the request, and reconnects for later
/// requests.
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_disconnect_on_get_close_counts_eof() {
    common::kv::isolated(
        "kv_replay_over_dma_disconnect_on_get_close_counts_eof",
        || {
            let ct = CHUNK_TOKENS;
            let (_fabric, address) = rdma_address();
            let server = Server::with_hooks(Hooks {
                close_on_get: Some(key(1, 0)),
                rdma_address: Some(address),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 1)],
                ..Default::default()
            });
            let rows = replay_with(
                &server,
                &[
                    request(1, 0, &[1], ct),
                    request(2, 300, &[1], ct),
                    request(3, 600, &[3], ct),
                ],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
                "dma",
            );
            let mut ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            ids.sort();
            assert_eq!(ids, [1, 3], "{rows:?}");
            assert_eq!(server.ops("BLOB.RDMA_GET"), vec![key(1, 0)]);
            assert_eq!(server.ops("BLOB.RDMA_SET"), vec![key(1, 0), key(3, 0)]);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert_eq!(metrics::DISCONNECTS_EOF.value(), 1);
            assert_eq!(metrics::DISCONNECTS_TIMEOUT.value(), 0);
        },
    );
}

/// KV replay over `protocol = "dma"`: a `BLOB.RDMA_GET` that exceeds
/// `request_timeout` records `disconnects_timeout = 1`, fails the request, and
/// reconnects for later requests.
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_disconnect_on_get_timeout_counts_timeout() {
    common::kv::isolated(
        "kv_replay_over_dma_disconnect_on_get_timeout_counts_timeout",
        || {
            let ct = CHUNK_TOKENS;
            let (_fabric, address) = rdma_address();
            let server = Server::with_hooks(Hooks {
                delay_get: Some((key(1, 0), Duration::from_secs(3))),
                rdma_address: Some(address),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 1)],
                ..Default::default()
            });
            let rows = replay_with(
                &server,
                &[
                    request(1, 0, &[1], ct),
                    request(2, 300, &[1], ct),
                    request(3, 2500, &[3], ct),
                ],
                "connection.request_timeout = \"1s\"\nspeedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
                "dma",
            );
            let mut ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            ids.sort();
            assert_eq!(ids, [1, 3], "{rows:?}");
            assert_eq!(server.ops("BLOB.RDMA_GET"), vec![key(1, 0)]);
            assert_eq!(server.ops("BLOB.RDMA_SET"), vec![key(1, 0), key(3, 0)]);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert_eq!(metrics::DISCONNECTS_TIMEOUT.value(), 1);
            assert_eq!(metrics::DISCONNECTS_EOF.value(), 0);
        },
    );
}

/// KV replay over `protocol = "dma"`: an error reply to `BLOB.RDMA_GET` counts
/// in `request_errors`, cuts the cached prefix at that chunk (not counted as
/// `kv_get_nil`), does not fail the request, and keeps the same connection in
/// use for later transfers.
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_get_error_reply_cuts_prefix_and_keeps_connection() {
    common::kv::isolated(
        "kv_replay_over_dma_get_error_reply_cuts_prefix_and_keeps_connection",
        || {
            let ct = CHUNK_TOKENS;
            let (_fabric, address) = rdma_address();
            let server = Server::with_hooks(Hooks {
                error_on_rdma_get: Some(key(2, 0)),
                rdma_address: Some(address),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 3)],
                ..Default::default()
            });
            let rows = replay_with(
                &server,
                &[
                    request(1, 0, &[1, 2, 3], 3 * ct + 3),
                    request(2, 300, &[1, 2, 3], 3 * ct + 3),
                    request(3, 600, &[1, 2, 3], 3 * ct + 3),
                ],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
                "dma",
            );
            assert_eq!(rows.len(), 3, "{rows:?}");
            let row = |id: u64| rows.iter().find(|r| r.req_id == id).unwrap();
            let r2 = row(2);
            assert_eq!((r2.lookup_hit_chunks, r2.hit_chunks), (3, 1), "{r2:?}");
            assert_eq!((r2.gets, r2.get_nil, r2.sets), (3, 0, 0), "{r2:?}");
            assert_eq!(r2.cached_tokens, u64::from(ct), "{r2:?}");
            let r3 = row(3);
            assert_eq!((r3.lookup_hit_chunks, r3.hit_chunks), (3, 3), "{r3:?}");

            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
            assert_eq!(metrics::KV_GET_NIL.value(), 0);
            assert_eq!(metrics::REQUEST_ERRORS.value(), 1);
            assert_eq!(
                metrics::REQUESTS_SENT.value(),
                metrics::RESPONSES_RECEIVED.value()
            );

            // Every RDMA transfer across requests 1, 2 and 3 stayed on the
            // same load-priority connection without reconnecting.
            let log = server.log();
            let transfer_conns: Vec<usize> = log
                .iter()
                .filter(|o| matches!(o.cmd.as_str(), "BLOB.RDMA_GET" | "BLOB.RDMA_SET"))
                .map(|o| o.conn)
                .collect();
            assert_eq!(transfer_conns.len(), 3 + 3 + 3);
            assert!(
                transfer_conns.iter().all(|&c| c == transfer_conns[0]),
                "load connection reconnected after error reply: {transfer_conns:?}"
            );
            assert_eq!(server.ops("BLOB.RDMA_HELLO").len(), 2);
        },
    );
}

/// KV replay over `protocol = "dma"`: a `BLOB.RDMA_GET` receipt reporting more
/// bytes than the advertised receive-buffer capacity fails the request, drops
/// the connection, and reconnects for later requests.
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_oversized_get_receipt_fails_request_and_reconnects() {
    common::kv::isolated(
        "kv_replay_over_dma_oversized_get_receipt_fails_request_and_reconnects",
        || {
            let ct = CHUNK_TOKENS;
            let (_fabric, address) = rdma_address();
            let server = Server::with_hooks(Hooks {
                oversized_rdma_get: Some(key(1, 0)),
                rdma_address: Some(address),
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 1)],
                ..Default::default()
            });
            let rows = replay_with(
                &server,
                &[
                    request(1, 0, &[1], ct),
                    request(2, 300, &[1], ct),
                    request(3, 600, &[1], ct),
                ],
                "speedup = 1\nclient = \"vllm\"\nload_connections = 1",
                2,
                "dma",
            );
            let mut ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            ids.sort();
            assert_eq!(ids, [1, 3], "{rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert_eq!(metrics::DISCONNECTS_RECV_ERROR.value(), 1);

            let log = server.log();
            let get_conns: Vec<usize> = log
                .iter()
                .filter(|o| o.cmd == "BLOB.RDMA_GET")
                .map(|o| o.conn)
                .collect();
            assert_eq!(get_conns.len(), 2, "{get_conns:?}");
            assert_ne!(
                get_conns[0], get_conns[1],
                "expected reconnect after oversized receipt: {get_conns:?}"
            );
            assert!(
                server.ops("BLOB.RDMA_HELLO").len() >= 3,
                "expected a new BLOB.RDMA_HELLO after reconnect"
            );
        },
    );
}

/// The in-process fake RDMA server rejects `BLOB.RDMA_GET`/`BLOB.RDMA_SET`
/// before `BLOB.RDMA_HELLO`, a second `BLOB.RDMA_HELLO` on the same
/// connection, a `BLOB.RDMA_SET` whose two lengths differ, and a
/// `BLOB.RDMA_GET` whose stored object exceeds the advertised capacity.
#[test]
fn fake_rdma_server_rejects_protocol_violations() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;

    let server = Server::with_hooks(Hooks {
        rdma_address: Some("deadbeef".into()),
        ..Default::default()
    });
    let addr = server.spawn();
    let mut stream = TcpStream::connect(addr).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());

    let mut send = |args: &[&str], lines: usize| -> Vec<String> {
        write!(stream, "*{}\r\n", args.len()).unwrap();
        for arg in args {
            write!(stream, "${}\r\n{arg}\r\n", arg.len()).unwrap();
        }
        stream.flush().unwrap();
        (0..lines)
            .map(|_| {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                line
            })
            .collect()
    };

    // GET and SET before HELLO are rejected.
    let r = send(&["BLOB.RDMA_GET", "k", "1", "2", "16"], 1);
    assert!(
        r[0].starts_with("-ERR"),
        "expected error before hello: {r:?}"
    );
    let r = send(&["BLOB.RDMA_SET", "k", "10", "1", "2", "10"], 1);
    assert!(
        r[0].starts_with("-ERR"),
        "expected error before hello: {r:?}"
    );

    // First HELLO succeeds (array of 1 bulk string).
    let r = send(&["BLOB.RDMA_HELLO", "aabb"], 3);
    assert_eq!(r, ["*1\r\n", "$8\r\n", "deadbeef\r\n"]);

    // Second HELLO on the same connection is rejected.
    let r = send(&["BLOB.RDMA_HELLO", "aabb"], 1);
    assert!(
        r[0].starts_with("-ERR"),
        "expected error on second hello: {r:?}"
    );

    // SET with differing lengths is rejected; matching lengths succeed.
    let r = send(&["BLOB.RDMA_SET", "k", "10", "1", "2", "20"], 1);
    assert!(
        r[0].starts_with("-ERR"),
        "expected error on length mismatch: {r:?}"
    );
    let r = send(&["BLOB.RDMA_SET", "k", "10", "1", "2", "10"], 1);
    assert_eq!(r, ["+OK\r\n"]);

    // GET with capacity smaller than stored object (10) is rejected; >= 10 succeeds.
    let r = send(&["BLOB.RDMA_GET", "k", "1", "2", "5"], 1);
    assert!(
        r[0].starts_with("-ERR"),
        "expected error when object exceeds capacity: {r:?}"
    );
    let r = send(&["BLOB.RDMA_GET", "k", "1", "2", "10"], 3);
    assert_eq!(r, ["*2\r\n", ":10\r\n", ":0\r\n"]);
}

/// A `[dma] buffer_capacity` below the trace's largest object is rejected by
/// the runner before workers start.
#[cfg(feature = "dma")]
#[test]
fn kv_replay_over_dma_rejects_undersized_buffer_capacity() {
    common::kv::isolated(
        "kv_replay_over_dma_rejects_undersized_buffer_capacity",
        || {
            let ct = CHUNK_TOKENS;
            let (_fabric, address) = rdma_address();
            let server = Server::with_hooks(Hooks {
                rdma_address: Some(address),
                ..Default::default()
            });
            let trace = write_trace(&[request(1, 0, &[1], ct)]);
            let (result, rows) = replay_file(
                &server,
                trace,
                "client = \"vllm\"\nload_connections = 1\n\
                 [dma]\nprovider = \"tcp\"\nbuffer_capacity = 1",
                2,
                "dma",
            );
            let err = result.unwrap_err();
            assert!(err.contains("dma.buffer_capacity (1)"), "{err}");
            assert!(rows.is_empty(), "{rows:?}");
            assert!(server.log().is_empty(), "{:?}", server.log());
        },
    );
}

/// A key of the plain `[workload.commands]` keyspace: right-aligned lowercase
/// hex of its id, padded to the 16-byte default key length.
#[cfg(feature = "dma")]
fn dma_key(id: u64) -> Vec<u8> {
    format!("{id:016x}").into_bytes()
}

/// Run a plain `protocol = "dma"` workload — `[workload.commands]` over the
/// large-object module's `BLOB.RDMA_*` commands, with no
/// `[workload.kv_replay]` — against `server` for `duration` on
/// `connections` connections, four keys, 64-byte values. `conn_toml` is
/// appended to `[connection]`. The assertions read the run's process-global
/// metrics.
#[cfg(feature = "dma")]
fn run_dma_workload(server: &Server, duration: &str, connections: usize, conn_toml: &str) {
    let addr = server.spawn();
    let config = common::kv::load_config(&format!(
        r#"
        [general]
        duration = "{duration}"
        warmup = "0s"
        threads = 1

        [target]
        endpoints = ["{addr}"]
        protocol = "dma"

        [connection]
        connections = {connections}
        pipeline_depth = 1
        {conn_toml}

        [workload]
        prefill = false

        [workload.keyspace]
        count = 4

        [workload.values]
        length = 64

        [workload.commands]
        get = 50
        set = 50

        [admin]
        format = "quiet"

        [dma]
        module = "largeobj"
        provider = "tcp"
        "#
    ));
    run_benchmark_full(
        config,
        None,
        create_formatter(OutputFormat::Quiet, ColorMode::Never),
        Arc::new(AtomicBool::new(true)),
    )
    .unwrap();
}

/// The plain `protocol = "dma"` workload counts a server close as a disconnect
/// instead of dropping it: `dma_connection_task` records the reason and backs
/// off before reconnecting, as the RESP path and `[workload.kv_replay]` over
/// DMA do.
#[cfg(feature = "dma")]
#[test]
fn dma_workload_server_close_counts_a_disconnect() {
    common::kv::isolated("dma_workload_server_close_counts_a_disconnect", || {
        let (_fabric, address) = rdma_address();
        let server = Server::with_hooks(Hooks {
            rdma_address: Some(address),
            // Shut the connection down once, after its first SET, as a server
            // closing an idle connection does.
            close_after_sets: Some((1, Duration::ZERO)),
            ..Default::default()
        });
        run_dma_workload(&server, "2s", 1, "");

        assert_eq!(metrics::DISCONNECTS_EOF.value(), 1);
        assert_eq!(metrics::DISCONNECTS_RECV_ERROR.value(), 0);
        assert_eq!(metrics::DISCONNECTS_TIMEOUT.value(), 0);
        assert_eq!(metrics::CONNECTIONS_FAILED.value(), 0);
        // It reconnected and kept working afterwards.
        assert!(
            server.ops("BLOB.RDMA_HELLO").len() >= 2,
            "no reconnect after the close: {:?}",
            server.log()
        );
    });
}

/// A server close while a request is in flight counts as `disconnects_eof` too:
/// the failed transfer's `ConnectionClosed` is told apart from other failures.
#[cfg(feature = "dma")]
#[test]
fn dma_workload_close_in_flight_counts_eof() {
    common::kv::isolated("dma_workload_close_in_flight_counts_eof", || {
        let (_fabric, address) = rdma_address();
        let server = Server::with_hooks(Hooks {
            rdma_address: Some(address),
            // Close without replying to the first GET of this key.
            close_on_get: Some(dma_key(0)),
            ..Default::default()
        });
        run_dma_workload(&server, "2s", 1, "");

        assert_eq!(metrics::DISCONNECTS_EOF.value(), 1);
        assert_eq!(metrics::DISCONNECTS_RECV_ERROR.value(), 0);
        assert_eq!(metrics::DISCONNECTS_TIMEOUT.value(), 0);
        assert!(
            server.ops("BLOB.RDMA_HELLO").len() >= 2,
            "no reconnect after the close: {:?}",
            server.log()
        );
    });
}

/// The plain `protocol = "dma"` workload counts a request that outlives
/// `connection.request_timeout` as `disconnects_timeout`, as the RESP path and
/// `[workload.kv_replay]` over DMA do, and reconnects.
#[cfg(feature = "dma")]
#[test]
fn dma_workload_request_timeout_counts_a_timeout() {
    common::kv::isolated("dma_workload_request_timeout_counts_a_timeout", || {
        let (_fabric, address) = rdma_address();
        let server = Server::with_hooks(Hooks {
            rdma_address: Some(address),
            // Hold the reply to the first GET of this key well past the
            // 250 ms `request_timeout` the run is configured with.
            delay_get: Some((dma_key(0), Duration::from_secs(5))),
            ..Default::default()
        });
        run_dma_workload(&server, "2s", 1, "request_timeout = \"250ms\"");

        assert_eq!(metrics::DISCONNECTS_TIMEOUT.value(), 1);
        assert_eq!(metrics::DISCONNECTS_RECV_ERROR.value(), 0);
        assert_eq!(metrics::DISCONNECTS_EOF.value(), 0);
        // It reconnected and kept working afterwards.
        assert!(
            server.ops("BLOB.RDMA_HELLO").len() >= 2,
            "no reconnect after the timeout: {:?}",
            server.log()
        );
    });
}

// ── idle_ttl ──────────────────────────────────────────────────────────────

/// Request 1 stores chunks 1 to 4; request 2 hits chunks 1 and 2 and stores
/// chunk 7; request 3 misses and stores chunk 9. 300 ms apart in trace time.
fn idle_ttl_trace() -> Vec<kvtrace::Request> {
    let ct = CHUNK_TOKENS;
    vec![
        request(1, 0, &[1, 2, 3, 4], 4 * ct),
        request(2, 300, &[1, 2, 7], 3 * ct),
        request(3, 600, &[9], ct),
    ]
}

/// Replay [`idle_ttl_trace`] on `connections` connections with `kv_toml`,
/// against a server that holds request 2's EXISTS until request 1's four
/// SETs are answered (they may be queued on another connection).
fn replay_idle_ttl_trace(
    hooks: Hooks,
    kv_toml: &str,
    connections: usize,
) -> (Server, Vec<common::kv::Row>) {
    let server = Server::with_hooks(Hooks {
        wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 4)],
        ..hooks
    });
    let rows = replay_on(&server, &idle_ttl_trace(), kv_toml, connections);
    assert_eq!(rows.len(), 3, "{rows:?}");
    let r2 = rows.iter().find(|r| r.req_id == 2).unwrap();
    assert_eq!((r2.hit_chunks, r2.gets, r2.sets), (2, 2, 1), "{r2:?}");
    assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
    assert_eq!(metrics::REQUEST_ERRORS.value(), 0);
    (server, rows)
}

/// With `idle_ttl = "600s"` at `speedup = 2`: every SET carries `EX 300`,
/// request 2's hit sends `EXPIRE <key> 300` for exactly chunks 1 and 2 on
/// its lookup connection, after its GETs and before its SET, and the misses
/// send none. The EXPIRE are counted as sent and received but not as EXISTS.
fn assert_idle_ttl_case(kv_toml: &str, connections: usize, object_len: usize) {
    let (server, _) = replay_idle_ttl_trace(
        Hooks::default(),
        &format!("speedup = 2\nidle_ttl = \"600s\"\n{kv_toml}"),
        connections,
    );
    let log = server.log();
    let mut sets: Vec<_> = log.iter().filter(|o| o.cmd == "SET").collect();
    sets.sort_by_key(|o| o.key.clone());
    let mut want: Vec<Vec<u8>> = [1, 2, 3, 4, 7, 9].map(|c| key(c, 0)).to_vec();
    want.sort();
    assert_eq!(sets.iter().map(|o| o.key.clone()).collect::<Vec<_>>(), want);
    for set in &sets {
        assert_eq!(set.args, ["EX", "300"], "{set:?}");
    }
    assert_eq!(server.value_len(&key(1, 0)), Some(object_len));

    let expires: Vec<_> = log.iter().filter(|o| o.cmd == "EXPIRE").collect();
    assert_eq!(
        expires.iter().map(|o| o.key.clone()).collect::<Vec<_>>(),
        vec![key(1, 0), key(2, 0)],
        "{log:?}"
    );
    let at = |cmd: &str, chunk: u64, nth: usize| {
        log.iter()
            .enumerate()
            .filter(|(_, o)| o.cmd == cmd && o.key == key(chunk, 0))
            .nth(nth)
            .unwrap_or_else(|| panic!("no {cmd} {chunk} #{nth}"))
    };
    let (exists_at, exists) = at("EXISTS", 1, 1);
    let (last_get, _) = at("GET", 2, 0);
    let (set7, _) = at("SET", 7, 0);
    for (i, e) in log.iter().enumerate().filter(|(_, o)| o.cmd == "EXPIRE") {
        assert_eq!(e.args, ["300"], "{e:?}");
        assert_eq!(e.conn, exists.conn, "EXPIRE not on the lookup connection");
        assert!(i > exists_at && i > last_get && i < set7, "{log:?}");
    }

    // 4 + 3 + 1 EXISTS; every command but the precheck's counted as sent.
    assert_eq!(metrics::KV_EXISTS_COUNT.value(), 8);
    let commands = log
        .iter()
        .filter(|o| matches!(o.cmd.as_str(), "EXISTS" | "GET" | "SET" | "EXPIRE"))
        .count() as u64;
    assert_eq!(commands, 8 + 2 + 6 + 2);
    assert_eq!(metrics::REQUESTS_SENT.value(), commands);
    assert_eq!(metrics::RESPONSES_RECEIVED.value(), commands);
    // Bytes also count each connection's PING.
    let bytes: usize = log
        .iter()
        .map(|o| {
            let mut args = vec![o.cmd.len()];
            if o.cmd != "PING" {
                args.push(o.key.len());
            }
            if o.cmd == "SET" {
                args.push(object_len);
            }
            args.extend(o.args.iter().map(String::len));
            encoded_len(&args)
        })
        .sum();
    assert_eq!(metrics::BYTES_TX.value(), bytes as u64);
}

/// Length of a RESP command whose arguments have the lengths `args`.
fn encoded_len(args: &[usize]) -> usize {
    let header = |n: usize| 1 + n.to_string().len() + 2;
    header(args.len()) + args.iter().map(|&n| header(n) + n + 2).sum::<usize>()
}

/// [`assert_idle_ttl_case`] with `client = "lmcache"` storing inline, and
/// objects of 64 B, below `ZC_VALUE_THRESHOLD` (copied `fire_set_ex`).
#[test]
fn kv_replay_idle_ttl_lmcache_copied() {
    common::kv::isolated("kv_replay_idle_ttl_lmcache_copied", || {
        assert_idle_ttl_case("", 1, 4 * CHUNK_TOKENS as usize);
    });
}

/// [`assert_idle_ttl_case`] with `client = "lmcache"`, `store_connections = 1`
/// and objects of 8192 B, above `ZC_VALUE_THRESHOLD` (zero-copy
/// `fire_set_ex_with_guard`).
#[test]
fn kv_replay_idle_ttl_lmcache_zero_copy() {
    common::kv::isolated("kv_replay_idle_ttl_lmcache_zero_copy", || {
        assert_idle_ttl_case(
            "kv_bytes_per_token = 512\nstore_connections = 1",
            2,
            512 * CHUNK_TOKENS as usize,
        );
    });
}

/// [`assert_idle_ttl_case`] with `client = "vllm"` and 64 B objects.
#[test]
fn kv_replay_idle_ttl_vllm_copied() {
    common::kv::isolated("kv_replay_idle_ttl_vllm_copied", || {
        assert_idle_ttl_case(
            "client = \"vllm\"\nload_connections = 1\nstore_connections = 1",
            3,
            4 * CHUNK_TOKENS as usize,
        );
    });
}

/// [`assert_idle_ttl_case`] with `client = "vllm"` and 8192 B objects.
#[test]
fn kv_replay_idle_ttl_vllm_zero_copy() {
    common::kv::isolated("kv_replay_idle_ttl_vllm_zero_copy", || {
        assert_idle_ttl_case(
            "kv_bytes_per_token = 512\nclient = \"vllm\"\nload_connections = 1\n\
             store_connections = 1",
            3,
            512 * CHUNK_TOKENS as usize,
        );
    });
}

/// Without `idle_ttl`, the trace of [`assert_idle_ttl_case`] sends plain
/// SET with no arguments after the value, and no EXPIRE.
fn assert_no_idle_ttl(kv_toml: &str, connections: usize) {
    let (server, _) = replay_idle_ttl_trace(
        Hooks::default(),
        &format!("speedup = 2\n{kv_toml}"),
        connections,
    );
    let log = server.log();
    let sets: Vec<_> = log.iter().filter(|o| o.cmd == "SET").collect();
    assert_eq!(sets.len(), 6, "{log:?}");
    for set in sets {
        assert!(set.args.is_empty(), "{set:?}");
    }
    assert!(server.ops("EXPIRE").is_empty(), "{log:?}");
}

/// [`assert_no_idle_ttl`] with `client = "lmcache"` and 64 B objects.
#[test]
fn kv_replay_without_idle_ttl_lmcache_copied_sends_plain_set() {
    common::kv::isolated(
        "kv_replay_without_idle_ttl_lmcache_copied_sends_plain_set",
        || assert_no_idle_ttl("", 1),
    );
}

/// [`assert_no_idle_ttl`] with `client = "vllm"` and 8192 B objects.
#[test]
fn kv_replay_without_idle_ttl_vllm_zero_copy_sends_plain_set() {
    common::kv::isolated(
        "kv_replay_without_idle_ttl_vllm_zero_copy_sends_plain_set",
        || {
            assert_no_idle_ttl(
                "kv_bytes_per_token = 512\nclient = \"vllm\"\nload_connections = 1\n\
                 store_connections = 1",
                3,
            )
        },
    );
}

/// With `idle_ttl`, an EXPIRE answering 0 (the object expired or was evicted
/// after its GET) does not fail the request: request 2 completes with its
/// hit and its store.
#[test]
fn kv_replay_idle_ttl_expire_answering_zero_is_not_an_error() {
    common::kv::isolated(
        "kv_replay_idle_ttl_expire_answering_zero_is_not_an_error",
        || {
            let (server, _) = replay_idle_ttl_trace(
                Hooks {
                    expire_answers_zero: true,
                    ..Default::default()
                },
                "speedup = 2\nidle_ttl = \"600s\"",
                1,
            );
            assert_eq!(server.ops("EXPIRE"), vec![key(1, 0), key(2, 0)]);
            assert_eq!(server.ops("SET").len(), 6);
        },
    );
}

/// With `idle_ttl`, a connection closed before its EXPIRE is answered fails
/// the request, as a close during the load does: the server has answered
/// its EXISTS and GETs, so it is not handed back to run again. The replay
/// reconnects and finishes the other requests.
#[test]
fn kv_replay_idle_ttl_close_during_expire_fails_the_request() {
    common::kv::isolated(
        "kv_replay_idle_ttl_close_during_expire_fails_the_request",
        || {
            let server = Server::with_hooks(Hooks {
                close_on_expire: Some(key(1, 0)),
                ..Default::default()
            });
            let rows = replay(
                &server,
                &idle_ttl_trace(),
                "speedup = 2\nidle_ttl = \"600s\"",
            );
            let ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            assert_eq!(ids, [1, 3], "{rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            // Request 2 ran once: its GETs and its EXPIRE were sent once, and
            // its SET never.
            assert_eq!(server.ops("GET"), vec![key(1, 0), key(2, 0)]);
            assert_eq!(server.ops("EXPIRE"), vec![key(1, 0)]);
            assert!(!server.sets().contains(&key(7, 0)), "{:?}", server.log());
        },
    );
}

/// With `idle_ttl`, the wait for the EXPIRE replies is in neither the
/// request's ready time nor its store time. With one connection it delays the
/// next request, whose schedule lag and ready time include it.
#[test]
fn kv_replay_idle_ttl_expire_wait_is_not_in_ready_time() {
    common::kv::isolated(
        "kv_replay_idle_ttl_expire_wait_is_not_in_ready_time",
        || {
            let hold = Duration::from_secs(3);
            let (_, rows) = replay_idle_ttl_trace(
                Hooks {
                    delay_expire: Some((key(1, 0), hold)),
                    ..Default::default()
                },
                "connection.request_timeout = \"20s\"\nspeedup = 2\nidle_ttl = \"600s\"",
                1,
            );
            let hold = hold.as_nanos() as u64;
            let row = |id| rows.iter().find(|r| r.req_id == id).unwrap();
            let r2 = row(2);
            assert!(r2.ready_ns < hold && r2.store_ns < hold, "{r2:?}");
            // Request 3 is due 150 ms after request 2.
            let r3 = row(3);
            let lag = r3.lag_ns.unwrap();
            assert!(lag > hold / 2 && r3.ready_ns >= lag, "{r3:?}");
        },
    );
}

/// With `idle_ttl`, answered EXPIRE leave nothing in the connection's
/// deadline queue: a request sent on it more than `request_timeout` later
/// does not time out.
#[test]
fn kv_replay_idle_ttl_answered_expire_do_not_time_out_later() {
    common::kv::isolated(
        "kv_replay_idle_ttl_answered_expire_do_not_time_out_later",
        || {
            let ct = CHUNK_TOKENS;
            let server = Server::default();
            let rows = replay(
                &server,
                &[
                    request(1, 0, &[1, 2, 3, 4], 4 * ct),
                    request(2, 300, &[1, 2, 3, 4], 4 * ct),
                    request(3, 6300, &[9], ct),
                ],
                "connection.request_timeout = \"3s\"\nspeedup = 1\nidle_ttl = \"600s\"",
            );
            assert_eq!(server.ops("EXPIRE").len(), 4);
            assert_eq!(rows.len(), 3, "{rows:?}");
            assert_eq!(metrics::REQUEST_TIMEOUTS.value(), 0);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
        },
    );
}

/// With `idle_ttl`, an error reply to an EXPIRE fails the request before its
/// store, and the connection takes the next request.
#[test]
fn kv_replay_idle_ttl_expire_error_reply_fails_the_request() {
    common::kv::isolated(
        "kv_replay_idle_ttl_expire_error_reply_fails_the_request",
        || {
            let server = Server::with_hooks(Hooks {
                error_on_expire: Some(key(1, 0)),
                ..Default::default()
            });
            let rows = replay(
                &server,
                &idle_ttl_trace(),
                "speedup = 2\nidle_ttl = \"600s\"",
            );
            let ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            assert_eq!(ids, [1, 3], "{rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert_eq!(metrics::REQUEST_ERRORS.value(), 1);
            let log = server.log();
            assert!(!server.sets().contains(&key(7, 0)), "{log:?}");
            let conn = |cmd: &str, chunk| {
                log.iter()
                    .find(|o| o.cmd == cmd && o.key == key(chunk, 0))
                    .unwrap()
                    .conn
            };
            assert_eq!(conn("SET", 9), conn("EXPIRE", 1), "{log:?}");
        },
    );
}

// ── Version 2 traces (`cachesim kv tiers`) ─────────────────────────────────

/// Local tiers of the given capacities: GPU in tokens, CPU in chunks of
/// [`CHUNK_TOKENS`] at 4 bytes of KV per token, no disk.
fn tiers(gpu_tokens: u64, cpu_chunks: u64) -> kvtrace::TierConfig {
    kvtrace::TierConfig {
        gpu_capacity_tokens: gpu_tokens,
        cpu_bytes: cpu_chunks * 4 * u64::from(CHUNK_TOKENS),
        disk_bytes: 0,
    }
}

/// Print one `COUNTS` line per row, in `req_id` order, with the count
/// columns of `requests_out` the version 1 and version 2 replays of a trace
/// are compared on, and one `SERVER` line with the EXISTS, GETs and SETs
/// the server was sent.
fn print_counts(server: &Server, rows: &[common::kv::Row]) {
    let mut rows = rows.to_vec();
    rows.sort_by_key(|r| r.req_id);
    for r in &rows {
        println!(
            "COUNTS req {} local {} chunks {} lookup_hit {} hit {} cached {} new {} gets {} \
             get_nil {} sets {} exists {}",
            r.req_id,
            r.local_chunks,
            r.chunks,
            r.lookup_hit_chunks,
            r.hit_chunks,
            r.cached_tokens,
            r.new_tokens,
            r.gets,
            r.get_nil,
            r.sets,
            r.exists,
        );
    }
    println!(
        "SERVER exists {} gets {} sets {}",
        server.ops("EXISTS").len(),
        server.ops("GET").len(),
        server.sets().len()
    );
}

/// The `COUNTS` and `SERVER` lines of a child's output.
fn counts(stdout: &str) -> Vec<&str> {
    stdout
        .lines()
        .filter(|l| l.starts_with("COUNTS ") || l.starts_with("SERVER "))
        .collect()
}

/// Requests with shared prefixes, repeats, a request shorter than one chunk
/// and one that diverges after a cached prefix.
fn tiers_trace() -> Vec<kvtrace::Request> {
    let ct = CHUNK_TOKENS;
    vec![
        request(1, 0, &[1, 2, 3, 4], 4 * ct),
        request(2, 1, &[1, 2, 5], 3 * ct + 5),
        request(3, 2, &[1, 2, 3, 4], 4 * ct),
        request(4, 3, &[], 7),
        request(5, 4, &[6], ct + 1),
        request(6, 5, &[1, 2, 5, 7], 4 * ct + 2),
    ]
}

/// The design document's control (cachesim `docs/design/local-tiers.md`,
/// "Validation"): a version 2 trace filtered with every tier at zero
/// capacity replays with the same per-request counts, and the same EXISTS,
/// GETs and SETs at the server, as the version 1 trace it was made from.
#[test]
fn kv_replay_version_2_with_every_tier_off_matches_version_1() {
    let Some(out) = common::kv::isolated_arms(
        "kv_replay_version_2_with_every_tier_off_matches_version_1",
        &["v1", "v2"],
        |arm| {
            let trace = if arm == "v1" {
                write_trace(&tiers_trace())
            } else {
                let path = common::kv::write_filtered_trace(&tiers_trace(), tiers(0, 0));
                for r in common::kv::read_trace(&path) {
                    assert_eq!((r.local_chunks, r.gpu_skip_chunks), (0, 0), "{r:?}");
                }
                path
            };
            let server = Server::default();
            let (result, rows) = replay_file(&server, trace, "", 1, "resp");
            result.unwrap();
            assert_eq!(rows.len(), 6, "{rows:?}");
            print_counts(&server, &rows);
        },
    ) else {
        return;
    };
    let (v1, v2) = (counts(&out[0]), counts(&out[1]));
    assert_eq!(v1.len(), 7, "{}", out[0]);
    assert_eq!(v1, v2);
}

/// A version 2 trace filtered through a CPU tier that holds every chunk:
/// the requests whose prefix the CPU holds send fewer EXISTS and GETs than
/// the version 1 trace, the same SETs (the tiers are write-through and the
/// remote is unbounded), and report the same cached tokens, the local
/// chunks counted as cached. Request 4's every full chunk is local.
#[test]
fn kv_replay_version_2_cpu_tier_sends_fewer_exists_and_gets_and_the_same_sets() {
    let ct = CHUNK_TOKENS;
    let trace = [
        request(1, 0, &[1, 2, 3, 4], 4 * ct),
        request(2, 1, &[1, 2, 3, 4, 5, 6], 6 * ct + 1),
        request(3, 2, &[7, 8], 2 * ct),
        request(4, 3, &[1, 2, 5], 3 * ct + 1),
    ];
    let Some(out) = common::kv::isolated_arms(
        "kv_replay_version_2_cpu_tier_sends_fewer_exists_and_gets_and_the_same_sets",
        &["v1", "v2"],
        |arm| {
            let trace = if arm == "v1" {
                write_trace(&trace)
            } else {
                let path = common::kv::write_filtered_trace(&trace, tiers(0, 64));
                let local: Vec<_> = common::kv::read_trace(&path)
                    .iter()
                    .map(|r| (r.local_chunks, r.chunks.len(), r.gpu_skip_chunks))
                    .collect();
                assert_eq!(local, [(0, 4, 0), (4, 2, 0), (0, 2, 0), (3, 0, 0)]);
                path
            };
            let server = Server::default();
            let (result, rows) = replay_file(&server, trace, "", 1, "resp");
            result.unwrap();
            assert_eq!(rows.len(), 4, "{rows:?}");
            print_counts(&server, &rows);
        },
    ) else {
        return;
    };
    let (v1, v2) = (counts(&out[0]), counts(&out[1]));
    assert_eq!(v1.last(), Some(&"SERVER exists 15 gets 7 sets 8"), "{v1:?}");
    assert_eq!(v2.last(), Some(&"SERVER exists 8 gets 0 sets 8"), "{v2:?}");
    // Per request: the same cached and new tokens and SETs.
    let field = |line: &str, name: &str| -> u64 {
        let words: Vec<&str> = line.split(' ').collect();
        let at = words.iter().position(|w| *w == name).unwrap();
        words[at + 1].parse().unwrap()
    };
    for (a, b) in v1.iter().zip(&v2).filter(|(a, _)| a.starts_with("COUNTS")) {
        for name in ["req", "cached", "new", "sets"] {
            assert_eq!(field(a, name), field(b, name), "{name}: {a} / {b}");
        }
    }
    assert_eq!(field(v2[1], "exists"), 2, "{v2:?}");
    assert_eq!(field(v2[3], "local"), 3, "{v2:?}");
}

/// A version 2 request whose `chunks` is empty because the local tiers
/// served every full chunk is counted as a request at its timestamp, with
/// its local chunks cached, and not as having no full chunk; a request
/// shorter than one chunk still is.
#[test]
fn kv_replay_version_2_request_served_locally_counts_its_cached_tokens() {
    common::kv::isolated(
        "kv_replay_version_2_request_served_locally_counts_its_cached_tokens",
        || {
            let ct = CHUNK_TOKENS;
            let trace = common::kv::write_filtered_trace(
                &[
                    request(1, 0, &[1, 2], 2 * ct + 3),
                    request(2, 1, &[1, 2], 2 * ct + 3),
                    request(3, 2, &[], 5),
                ],
                tiers(0, 64),
            );
            let server = Server::default();
            let (result, rows) = replay_file(&server, trace, "", 1, "resp");
            result.unwrap();
            assert_eq!(rows.len(), 3, "{rows:?}");
            let r = rows.iter().find(|r| r.req_id == 2).unwrap();
            assert_eq!((r.local_chunks, r.chunks), (2, 0), "{r:?}");
            assert_eq!(
                (r.cached_tokens, r.new_tokens),
                (u64::from(2 * ct), 3),
                "{r:?}"
            );
            assert_eq!((r.exists, r.gets, r.sets), (0, 0, 0), "{r:?}");

            assert_eq!(metrics::KV_REQUESTS.value(), 3);
            assert_eq!(metrics::KV_NO_FULL_CHUNK.value(), 1);
            assert_eq!(metrics::KV_LOOKUPS.value(), 1);
            assert_eq!(metrics::KV_CACHED_TOKENS.value(), u64::from(2 * ct));
            assert_eq!(metrics::KV_EXISTS_COUNT.value(), 2);
            assert_eq!(server.ops("EXISTS").len(), 2);
        },
    );
}

/// LMCache's second EXISTS round (cachesim `docs/design/local-tiers.md`,
/// "What it computes"): request 2 has a local hit (`L = 1`, chunk 2 in a
/// one-chunk CPU tier) and a remote hit past the GPU's skip (`r = 1 > g =
/// 0`), so with `client = "lmcache"` it sends one more EXISTS, for chunk 1,
/// before its GET. With `client = "vllm"` the round is not modelled.
#[test]
fn kv_replay_version_2_second_exists_round_is_lmcache_only() {
    common::kv::isolated_arms(
        "kv_replay_version_2_second_exists_round_is_lmcache_only",
        &["lmcache", "vllm"],
        |client| {
            let ct = CHUNK_TOKENS;
            let trace = common::kv::write_filtered_trace(
                &[
                    request(1, 0, &[1, 2], 2 * ct),
                    request(2, 300, &[2, 1, 3], 3 * ct + 1),
                ],
                tiers(0, 1),
            );
            let read = common::kv::read_trace(&trace);
            assert_eq!(
                (
                    read[1].local_chunks,
                    read[1].gpu_skip_chunks,
                    &read[1].chunks
                ),
                (1, 0, &vec![1, 3]),
                "{read:?}"
            );
            // Request 2's lookup waits for request 1's two SETs, which
            // `client = "vllm"` sends on another connection.
            let server = Server::with_hooks(Hooks {
                wait_before_exists: vec![WaitBeforeExists::on_repeat(key(1, 0), 2)],
                ..Default::default()
            });
            let (kv_toml, connections) = if client == "vllm" {
                (
                    "speedup = 1\nclient = \"vllm\"\nload_connections = 1\nstore_connections = 1",
                    3,
                )
            } else {
                ("", 1)
            };
            let (result, rows) = replay_file(&server, trace, kv_toml, connections, "resp");
            result.unwrap();
            let r = rows.iter().find(|r| r.req_id == 2).unwrap();
            assert_eq!((r.lookup_hit_chunks, r.hit_chunks), (1, 1), "{r:?}");
            assert_eq!((r.gets, r.sets), (1, 1), "{r:?}");
            assert_eq!(r.cached_tokens, u64::from(2 * ct), "{r:?}");
            let second_round = usize::from(client == "lmcache");
            assert_eq!(r.exists, 2 + second_round as u64, "{r:?}");
            let exists = server.ops("EXISTS");
            assert_eq!(exists.len(), 2 + 2 + second_round, "{exists:?}");
            assert_eq!(
                metrics::KV_EXISTS_COUNT.value(),
                (2 + 2 + second_round) as u64
            );
            if client == "lmcache" {
                // Request 2's lookup of chunks 1 and 3, then the second round
                // over the chunk it loads, before the GET.
                assert_eq!(exists[2..], [key(1, 0), key(3, 0), key(1, 0)]);
                let log = server.log();
                let last_exists = log.iter().rposition(|o| o.cmd == "EXISTS").unwrap();
                let get = log.iter().position(|o| o.cmd == "GET").unwrap();
                assert!(last_exists < get, "{log:?}");
            }
        },
    );
}

/// A version 2 request whose first `gpu_skip_chunks` chunks the GPU holds
/// sends no GET for them and counts them as cached; with `idle_ttl` it sends
/// EXPIRE only for the objects it sent a GET for. Request 3's chunks 1 and 2
/// are in a four-chunk GPU tier after request 2 evicted chunks 3 and 4.
#[test]
fn kv_replay_version_2_gpu_skip_sends_no_get_and_no_expire() {
    common::kv::isolated(
        "kv_replay_version_2_gpu_skip_sends_no_get_and_no_expire",
        || {
            let ct = CHUNK_TOKENS;
            let trace = common::kv::write_filtered_trace(
                &[
                    request(1, 0, &[1, 2, 3, 4], 4 * ct + 1),
                    request(2, 1, &[5, 6], 2 * ct + 1),
                    request(3, 2, &[1, 2, 3, 4], 4 * ct + 1),
                ],
                tiers(4 * u64::from(ct), 0),
            );
            let skips: Vec<_> = common::kv::read_trace(&trace)
                .iter()
                .map(|r| (r.local_chunks, r.gpu_skip_chunks))
                .collect();
            assert_eq!(skips, [(0, 0), (0, 0), (0, 2)]);
            let server = Server::default();
            let (result, rows) = replay_file(
                &server,
                trace,
                "speedup = 2\nidle_ttl = \"600s\"",
                1,
                "resp",
            );
            result.unwrap();
            let r = rows.iter().find(|r| r.req_id == 3).unwrap();
            assert_eq!(
                (r.gpu_skip_chunks, r.lookup_hit_chunks, r.hit_chunks),
                (2, 4, 4),
                "{r:?}"
            );
            assert_eq!((r.exists, r.gets, r.sets), (4, 2, 0), "{r:?}");
            assert_eq!(r.cached_tokens, u64::from(4 * ct), "{r:?}");
            assert_eq!(server.ops("GET"), vec![key(3, 0), key(4, 0)]);
            assert_eq!(server.ops("EXPIRE"), vec![key(3, 0), key(4, 0)]);
        },
    );
}

/// A version 2 trace whose filter sized its tiers with another geometry
/// than the config's is refused before the run starts, naming both.
#[test]
fn kv_replay_version_2_refuses_a_different_recorded_geometry() {
    common::kv::isolated(
        "kv_replay_version_2_refuses_a_different_recorded_geometry",
        || {
            let ct = CHUNK_TOKENS;
            let trace = common::kv::write_filtered_trace_with(
                &[request(1, 0, &[1, 2], 2 * ct)],
                tiers(0, 0),
                8,
            );
            let config = load_config(&format!(
                r#"
                [target]
                endpoints = ["127.0.0.1:1"]

                [workload.kv_replay]
                trace = "{}"
                kv_bytes_per_token = 4

                [admin]
                format = "quiet"
                "#,
                trace.display(),
            ));
            let err = run_benchmark_full(
                config,
                None,
                create_formatter(OutputFormat::Quiet, ColorMode::Never),
                Arc::new(AtomicBool::new(true)),
            )
            .unwrap_err()
            .to_string();
            std::fs::remove_file(&trace).unwrap();
            assert!(
                err.contains("kvtrace.tiers.geometry (kv_bytes_per_token 8,")
                    && err.contains("the config's (kv_bytes_per_token 4,"),
                "{err}"
            );
            assert!(!err.contains("  "), "{err}");
        },
    );
}

// ── del_dead ─────────────────────────────────────────────────────────────

/// A trace request of `session`, at `req_id` ms.
fn session_request(req_id: u64, session: u64, chunks: &[u64]) -> kvtrace::Request {
    session_request_at(req_id, session, req_id as i64, chunks)
}

/// A trace request of `session` at `ms`.
fn session_request_at(req_id: u64, session: u64, ms: i64, chunks: &[u64]) -> kvtrace::Request {
    let mut r = request(req_id, ms, chunks, chunks.len() as u32 * CHUNK_TOKENS + 1);
    r.session_id = Some(session);
    r
}

/// `[workload.kv_replay]` lines for each arm of the tests that run a store
/// inline, on a store connection, or with `client = "vllm"`.
fn store_arm(arm: &str) -> &'static str {
    match arm {
        "inline" => "",
        "store_connections" => "store_connections = 1\n",
        "vllm" => "client = \"vllm\"\nstore_connections = 1\n",
        other => panic!("arm {other}"),
    }
}

/// Position in the server's log of the first `cmd` of `chunk`.
fn log_pos(server: &Server, cmd: &str, chunk: u64) -> usize {
    server
        .log()
        .iter()
        .position(|o| o.cmd == cmd && o.key == key(chunk, 0))
        .unwrap_or_else(|| panic!("no {cmd} of chunk {chunk}"))
}

/// Session 1 touches chunks 1-3 over two requests; session 2, live until
/// after session 1 ends, touches chunk 1 too.
fn two_sessions() -> Vec<kvtrace::Request> {
    vec![
        session_request(1, 1, &[1, 2]),
        session_request(2, 2, &[1, 7]),
        session_request(3, 1, &[1, 2, 3]),
        session_request(4, 2, &[1, 7, 8]),
    ]
}

/// `del_dead = "session-end"`: when session 1's last request has stored, the
/// chunks it touched that no live session has are DELed (2 and 3). Chunk 1,
/// which live session 2 touched, is kept until session 2 ends. Each DEL comes
/// after the SETs of the request that ended the session.
#[test]
fn kv_replay_del_dead_session_end_deletes_the_sessions_unshared_chunks() {
    common::kv::isolated(
        "kv_replay_del_dead_session_end_deletes_the_sessions_unshared_chunks",
        || {
            let server = Server::default();
            let rows = replay(&server, &two_sessions(), r#"del_dead = "session-end""#);
            assert_eq!(rows.len(), 4, "{rows:?}");
            assert_eq!(
                server.ops("DEL"),
                [2, 3, 1, 7, 8].map(|c| key(c, 0)).to_vec()
            );
            // Session 1 ends after request 3's SET of chunk 3; chunk 1 is
            // deleted only after session 2's last SET.
            assert!(log_pos(&server, "DEL", 2) > log_pos(&server, "SET", 3));
            assert!(log_pos(&server, "DEL", 1) > log_pos(&server, "SET", 8));
            // Request 4 found chunk 1, which session 1's end left in place.
            let r4 = rows.iter().find(|r| r.req_id == 4).unwrap();
            assert_eq!(r4.lookup_hit_chunks, 2, "{r4:?}");
            assert_eq!(metrics::KV_DELS.value(), 5);
            assert_eq!(metrics::KV_DELS_REMOVED.value(), 5);
            assert_eq!(metrics::KV_DELS_DIVERGENCE.value(), 0);
            assert_eq!(metrics::KV_DEL_ERRORS.value(), 0);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
            assert_eq!(server.value_len(&key(1, 0)), None);
        },
    );
}

/// `del_dead = "session-end+divergence"`: request 3 does not extend session
/// 1's previous request, so after its lookup and before its SETs the chunks
/// of request 1 past the shared prefix are DELed, except chunk 3, which live
/// session 2 touched.
#[test]
fn kv_replay_del_dead_divergence_deletes_the_previous_suffix_before_the_sets() {
    common::kv::isolated(
        "kv_replay_del_dead_divergence_deletes_the_previous_suffix_before_the_sets",
        || {
            let server = Server::default();
            let trace = [
                session_request(1, 1, &[1, 2, 3, 4]),
                session_request(2, 2, &[1, 2, 3, 9]),
                session_request(3, 1, &[1, 2, 5, 6]),
                session_request(4, 1, &[1, 2, 5, 6, 7]),
                session_request(5, 2, &[1, 2, 3, 9]),
            ];
            let rows = replay(&server, &trace, r#"del_dead = "session-end+divergence""#);
            assert_eq!(rows.len(), 5, "{rows:?}");
            // Divergence: 4. Session 1's end: 4 (again), 5, 6, 7; chunks 1-3
            // are held by session 2. Session 2's end: 1, 2, 3, 9.
            assert_eq!(
                server.ops("DEL"),
                [4, 4, 5, 6, 7, 1, 2, 3, 9].map(|c| key(c, 0)).to_vec()
            );
            let del = log_pos(&server, "DEL", 4);
            assert!(del > log_pos(&server, "EXISTS", 6), "DEL before the lookup");
            assert!(del < log_pos(&server, "SET", 5), "DEL after the SETs");
            assert_eq!(metrics::KV_DELS_DIVERGENCE.value(), 1);
            assert_eq!(metrics::KV_DELS.value(), 9);
            // The second DEL of chunk 4 finds nothing.
            assert_eq!(metrics::KV_DELS_REMOVED.value(), 8);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
        },
    );
}

/// `del_dead = "off"`, and the key left unset: no DEL is sent, and the
/// server receives the same commands either way.
#[test]
fn kv_replay_del_dead_off_sends_no_del() {
    let Some(out) = common::kv::isolated_arms(
        "kv_replay_del_dead_off_sends_no_del",
        &["unset", "off"],
        |arm| {
            let server = Server::default();
            let toml = if arm == "off" {
                r#"del_dead = "off""#
            } else {
                ""
            };
            let rows = replay(&server, &two_sessions(), toml);
            assert_eq!(rows.len(), 4, "{rows:?}");
            assert!(server.ops("DEL").is_empty());
            assert_eq!(metrics::KV_DELS.value(), 0);
            let ops: Vec<String> = server
                .log()
                .iter()
                .map(|o| format!("{} {}", o.cmd, String::from_utf8_lossy(&o.key)))
                .collect();
            println!("OPS {ops:?} TX {}", metrics::BYTES_TX.value());
        },
    ) else {
        return;
    };
    let ops = |s: &str| {
        s.lines()
            .find(|l| l.starts_with("OPS "))
            .unwrap()
            .to_string()
    };
    assert_eq!(ops(&out[0]), ops(&out[1]));
}

/// With `store_connections` or `client = "vllm"`, a request's SETs are
/// queued and its session-end DEL goes on the connection that sent the last
/// SET, after that SET's reply. The SET is held 300 ms.
#[test]
fn kv_replay_del_dead_session_end_follows_queued_stores() {
    common::kv::isolated_arms(
        "kv_replay_del_dead_session_end_follows_queued_stores",
        &["store_connections", "vllm"],
        |arm| {
            let hold = Duration::from_millis(300);
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(2, 0), hold)),
                ..Default::default()
            });
            let client = if arm == "vllm" {
                "client = \"vllm\"\n"
            } else {
                ""
            };
            let rows = replay_on(
                &server,
                &[session_request(1, 1, &[1, 2])],
                &format!("{client}store_connections = 1\ndel_dead = \"session-end\""),
                2,
            );
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert_eq!(server.ops("DEL"), [key(1, 0), key(2, 0)]);
            let set = first_op(&server, "SET", 2);
            let del = first_op(&server, "DEL", 1);
            assert_eq!(
                del.conn, set.conn,
                "{arm}: DEL not on the storing connection"
            );
            assert!(
                del.at.saturating_duration_since(set.at) >= hold,
                "{arm}: DEL before the SET was answered"
            );
            assert_eq!(server.value_len(&key(2, 0)), None);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
        },
    );
}

/// What config load refuses with `del_dead` on: `[resp] module = "largeobj"`
/// and `protocol = "dma"`, whose stores a plain DEL is not known to remove;
/// and at trace load a request without a session id, and a version 2 trace.
#[test]
fn kv_replay_del_dead_refuses_what_it_cannot_follow() {
    common::kv::isolated("kv_replay_del_dead_refuses_what_it_cannot_follow", || {
        let config = |extra: &str| {
            let path = temp_path("del-dead.toml");
            std::fs::write(
                &path,
                format!(
                    "[target]\nendpoints = [\"127.0.0.1:1\"]\n{extra}\n\
                     [workload.kv_replay]\ntrace = \"t\"\nkv_bytes_per_token = 4\n\
                     del_dead = \"session-end\"\n"
                ),
            )
            .unwrap();
            let c = cachecannon::config::Config::load(&path);
            std::fs::remove_file(&path).unwrap();
            c.map(|_| ()).map_err(|e| e.to_string())
        };
        config("").unwrap();
        let err = config("[resp]\nmodule = \"largeobj\"").unwrap_err();
        assert!(
            err.contains("del_dead cannot be combined with [resp] module = \"largeobj\""),
            "{err}"
        );

        let server = Server::default();
        // Request 2 has no session id.
        let trace = write_trace(&[
            session_request(1, 1, &[1]),
            request(2, 1, &[2], CHUNK_TOKENS),
        ]);
        let (result, rows) = replay_file(&server, trace, r#"del_dead = "session-end""#, 1, "resp");
        let err = result.unwrap_err();
        assert!(
            err.contains("del_dead needs a session_id on every request; request 2 (req_id 2)"),
            "{err}"
        );
        assert!(rows.is_empty());

        let trace = common::kv::write_filtered_trace(&[session_request(1, 1, &[1])], tiers(0, 0));
        let (result, _) = replay_file(&server, trace, r#"del_dead = "session-end""#, 1, "resp");
        let err = result.unwrap_err();
        assert!(err.contains("del_dead needs a version 1 trace"), "{err}");
    });
}

/// With a session-end DEL to send, a request's store time still ends at its
/// last SET's reply: the DEL, held 1.5 s, is in no store time, whichever
/// connection stores.
#[test]
fn kv_replay_del_dead_store_time_leaves_out_the_session_end_del() {
    common::kv::isolated_arms(
        "kv_replay_del_dead_store_time_leaves_out_the_session_end_del",
        &["inline", "store_connections", "vllm"],
        |arm| {
            let hold = Duration::from_millis(1500);
            let server = Server::with_hooks(Hooks {
                delay_del: Some((key(1, 0), hold)),
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &[session_request(1, 1, &[1, 2])],
                &format!(
                    "{}connection.request_timeout = \"30s\"\ndel_dead = \"session-end\"",
                    store_arm(arm)
                ),
                2,
            );
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert_eq!(rows[0].sets, 2, "{arm}: {rows:?}");
            assert!(
                rows[0].store_ns < hold.as_nanos() as u64,
                "{arm}: store_ns {} includes the DEL",
                rows[0].store_ns
            );
            assert_eq!(server.ops("DEL"), [key(1, 0), key(2, 0)]);
        },
    );
}

/// A divergence DEL leaves the chunks that a request of the same session
/// claimed after the previous one holds. Request 2 diverges from request 1;
/// its GET of chunk 1 is held 1.5 s, and meanwhile request 3, on the other
/// connection, finds all of request 1's chunks again. Request 2's DEL then
/// removes neither 2 nor 3, and request 4 finds all three.
#[test]
fn kv_replay_del_dead_divergence_keeps_what_a_later_request_of_the_session_holds() {
    common::kv::isolated(
        "kv_replay_del_dead_divergence_keeps_what_a_later_request_of_the_session_holds",
        || {
            let server = Server::with_hooks(Hooks {
                delay_get: Some((key(1, 0), Duration::from_millis(1500))),
                ..Default::default()
            });
            let trace = [
                session_request_at(1, 1, 0, &[1, 2, 3]),
                session_request_at(2, 1, 500, &[1, 8]),
                session_request_at(3, 1, 1000, &[1, 2, 3]),
                session_request_at(4, 1, 3000, &[1, 2, 3, 4]),
            ];
            let rows = replay_on(
                &server,
                &trace,
                "speedup = 1\nconnection.request_timeout = \"30s\"\n\
                 del_dead = \"session-end+divergence\"",
                2,
            );
            assert_eq!(rows.len(), 4, "{rows:?}");
            let row = |id: u64| rows.iter().find(|r| r.req_id == id).unwrap();
            assert_eq!(row(3).lookup_hit_chunks, 3, "{rows:?}");
            assert_eq!(row(4).lookup_hit_chunks, 3, "{rows:?}");
            // Request 3 diverges from request 2 too, and DELs chunk 8, which
            // no later request holds (request 2 had not stored it yet). The
            // rest are the session's end, in the order it touched them.
            assert_eq!(metrics::KV_DELS_DIVERGENCE.value(), 1);
            assert_eq!(
                server.ops("DEL"),
                [8, 1, 2, 3, 8, 4].map(|c| key(c, 0)).to_vec()
            );
        },
    );
}

/// A divergence DEL is sent with `client = "vllm"` too, before the SETs are
/// queued, and leaves out the previous request's chunks the request holds:
/// request 2 ([1, 9, 3]) DELs chunk 2 of request 1 ([1, 2, 3]), not 3.
#[test]
fn kv_replay_del_dead_divergence_leaves_the_requests_own_chunks() {
    common::kv::isolated_arms(
        "kv_replay_del_dead_divergence_leaves_the_requests_own_chunks",
        &["inline", "vllm"],
        |arm| {
            let server = Server::default();
            let trace = [
                session_request(1, 1, &[1, 2, 3]),
                session_request(2, 1, &[1, 9, 3]),
            ];
            let rows = replay_on(
                &server,
                &trace,
                &format!("{}del_dead = \"session-end+divergence\"", store_arm(arm)),
                2,
            );
            assert_eq!(rows.len(), 2, "{rows:?}");
            assert_eq!(
                server.ops("DEL"),
                [2, 1, 2, 3, 9].map(|c| key(c, 0)).to_vec(),
                "{arm}"
            );
            assert_eq!(metrics::KV_DELS_DIVERGENCE.value(), 1, "{arm}");
            assert!(
                log_pos(&server, "DEL", 2) < log_pos(&server, "SET", 9),
                "{arm}"
            );
        },
    );
}

/// A DEL answered with an error is counted and does not fail the request.
#[test]
fn kv_replay_del_dead_error_reply_does_not_fail_the_request() {
    common::kv::isolated(
        "kv_replay_del_dead_error_reply_does_not_fail_the_request",
        || {
            let server = Server::with_hooks(Hooks {
                error_on_del: Some(key(1, 0)),
                ..Default::default()
            });
            let rows = replay(
                &server,
                &[session_request(1, 1, &[1, 2])],
                r#"del_dead = "session-end""#,
            );
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert_eq!(metrics::KV_DELS.value(), 2);
            assert_eq!(metrics::KV_DELS_REMOVED.value(), 1);
            assert_eq!(metrics::KV_DEL_ERRORS.value(), 1);
            assert_eq!(metrics::REQUEST_ERRORS.value(), 1);
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
            assert_eq!(
                server.value_len(&key(1, 0)),
                Some(4 * CHUNK_TOKENS as usize)
            );
        },
    );
}

/// A session-end DEL pipeline whose connection closes at its first DEL fails
/// the request, which is counted once, on whichever connection it was sent.
/// At most `pipeline_depth` (4, the tests' default) of its 6 DELs are in
/// flight: 4 were sent, and the 2 never sent are counted in
/// `kv_dels_skipped`.
#[test]
fn kv_replay_del_dead_failed_session_end_del_fails_the_request() {
    common::kv::isolated_arms(
        "kv_replay_del_dead_failed_session_end_del_fails_the_request",
        &["inline", "store_connections", "vllm"],
        |arm| {
            let server = Server::with_hooks(Hooks {
                close_on_del: Some(key(1, 0)),
                ..Default::default()
            });
            let rows = replay_on(
                &server,
                &[session_request(1, 1, &[1, 2, 3, 4, 5, 6])],
                &format!("{}del_dead = \"session-end\"", store_arm(arm)),
                2,
            );
            assert!(rows.is_empty(), "{arm}: {rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1, "{arm}");
            assert_eq!(metrics::KV_REQUESTS.value(), 0, "{arm}");
            assert_eq!(metrics::KV_DELS.value(), 4, "{arm}");
            assert_eq!(metrics::KV_DELS_SKIPPED.value(), 2, "{arm}");
        },
    );
}

/// The DELs of a divergence pipeline that fails partway are not counted in
/// `kv_dels_skipped`, which counts session-end DELs only. Request 2 diverges
/// from request 1 and DELs chunks 2-6; the connection closes at the first,
/// after 4 (`pipeline_depth`) were sent, and request 2 fails. Request 3 ends
/// the session, so request 2's failure skips no session-end DEL.
#[test]
fn kv_replay_del_dead_failed_divergence_del_skips_nothing() {
    common::kv::isolated(
        "kv_replay_del_dead_failed_divergence_del_skips_nothing",
        || {
            let server = Server::with_hooks(Hooks {
                close_on_del: Some(key(2, 0)),
                ..Default::default()
            });
            let trace = [
                session_request_at(1, 1, 0, &[1, 2, 3, 4, 5, 6]),
                session_request_at(2, 1, 1500, &[1, 9]),
                session_request_at(3, 1, 3000, &[1, 9, 10]),
            ];
            let rows = replay_on(
                &server,
                &trace,
                "speedup = 1\nconnection.request_timeout = \"30s\"\n\
                 del_dead = \"session-end+divergence\"",
                2,
            );
            assert_eq!(rows.len(), 2, "{rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1);
            assert_eq!(metrics::KV_DELS_DIVERGENCE.value(), 4);
            assert_eq!(metrics::KV_DELS_SKIPPED.value(), 0);
        },
    );
}

/// A diverging request with no full chunk shares no prefix with the previous
/// request, so all of the previous request's chunks are candidates: request
/// 2 DELs chunks 1 and 2, and the session's end DELs them again.
#[test]
fn kv_replay_del_dead_divergence_without_a_full_chunk() {
    common::kv::isolated_arms(
        "kv_replay_del_dead_divergence_without_a_full_chunk",
        &["inline", "vllm"],
        |arm| {
            let server = Server::default();
            let trace = [session_request(1, 1, &[1, 2]), session_request(2, 1, &[])];
            let rows = replay_on(
                &server,
                &trace,
                &format!("{}del_dead = \"session-end+divergence\"", store_arm(arm)),
                2,
            );
            assert_eq!(rows.len(), 2, "{arm}: {rows:?}");
            assert_eq!(metrics::KV_DELS_DIVERGENCE.value(), 2, "{arm}");
            assert_eq!(
                server.ops("DEL"),
                [1, 2, 1, 2].map(|c| key(c, 0)).to_vec(),
                "{arm}"
            );
        },
    );
}

/// A failed request still counts toward its session's end. In `early`
/// request 1, session 1's first, fails at its SET of chunk 2: session 1 ends
/// with request 3 and DELs chunks 2 and 3 (session 2 holds 1). In `last`
/// request 3, the session's last, fails at its SET of chunk 3: it sends no
/// DEL, and its 2 objects are counted in `kv_dels_skipped`; session 2's end
/// DELs chunk 1 all the same.
#[test]
fn kv_replay_del_dead_a_failed_request_releases_its_session() {
    common::kv::isolated_arms(
        "kv_replay_del_dead_a_failed_request_releases_its_session",
        &["early", "last", "early-store_connections", "early-vllm"],
        |arm| {
            let (when, store) = arm.split_once('-').unwrap_or((arm, "inline"));
            let bad = if when == "last" { 3 } else { 2 };
            let server = Server::with_hooks(Hooks {
                close_on_set: Some(key(bad, 0)),
                ..Default::default()
            });
            // 1.5 s apart, so that the sessions' DELs keep their order on a
            // loaded host.
            let trace = [
                session_request_at(1, 1, 0, &[1, 2]),
                session_request_at(2, 2, 1500, &[1, 7]),
                session_request_at(3, 1, 3000, &[1, 2, 3]),
                session_request_at(4, 2, 4500, &[1, 7, 8]),
            ];
            let rows = replay_on(
                &server,
                &trace,
                &format!(
                    "{}speedup = 1\ndel_dead = \"session-end\"",
                    store_arm(store)
                ),
                2,
            );
            assert_eq!(rows.len(), 3, "{arm}: {rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1, "{arm}");
            let (dels, skipped): (&[u64], u64) = if when == "last" {
                (&[1, 7, 8], 2)
            } else {
                (&[2, 3, 1, 7, 8], 0)
            };
            assert_eq!(
                server.ops("DEL"),
                dels.iter().map(|&c| key(c, 0)).collect::<Vec<_>>(),
                "{arm}"
            );
            assert_eq!(metrics::KV_DELS_SKIPPED.value(), skipped, "{arm}");
        },
    );
}

/// A store dropped at a full `store_queue` still ends its session, and the
/// session-end DEL goes on the lookup connection. Request 1's SET is held
/// 1.5 s, request 2's store waits in the queue, and request 3's is dropped.
#[test]
fn kv_replay_del_dead_a_dropped_store_ends_its_session() {
    common::kv::isolated_arms(
        "kv_replay_del_dead_a_dropped_store_ends_its_session",
        &["store_connections", "vllm"],
        |arm| {
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), Duration::from_millis(1500))),
                ..Default::default()
            });
            let trace = [
                session_request_at(1, 1, 0, &[1]),
                session_request_at(2, 2, 300, &[2]),
                session_request_at(3, 3, 600, &[3]),
            ];
            let rows = replay_on(
                &server,
                &trace,
                &format!(
                    "{}store_queue = 1\nspeedup = 1\nconnection.request_timeout = \"30s\"\n\
                     del_dead = \"session-end\"",
                    store_arm(arm)
                ),
                3,
            );
            assert_eq!(rows.len(), 3, "{arm}: {rows:?}");
            let r3 = rows.iter().find(|r| r.req_id == 3).unwrap();
            assert!(r3.store_dropped, "{arm}: {rows:?}");
            assert_eq!(metrics::KV_STORES_DROPPED.value(), 1, "{arm}");
            let mut dels = server.ops("DEL");
            dels.sort();
            let mut want = [1, 2, 3].map(|c| key(c, 0)).to_vec();
            want.sort();
            assert_eq!(dels, want, "{arm}");
            assert_eq!(
                first_op(&server, "DEL", 3).conn,
                first_op(&server, "EXISTS", 3).conn,
                "{arm}: the dropped store's DEL not on its lookup connection"
            );
        },
    );
}

// ── release = "session-sequential" ───────────────────────────────────────

/// When the server received the first `cmd` of `chunk`.
fn op_at(server: &Server, cmd: &str, chunk: u64) -> std::time::Instant {
    first_op(server, cmd, chunk).at
}

/// `[workload.kv_replay]` lines for a session-sequential replay at
/// `speedup`, with a request timeout long enough for the held SETs.
fn session_sequential(speedup: u32, store: &str) -> String {
    format!(
        "{}release = \"session-sequential\"\nspeedup = {speedup}\n\
         connection.request_timeout = \"10s\"",
        store_arm(store)
    )
}

/// A session's next request starts only once its previous one has finished,
/// its SETs answered, on whichever connection stored them. Request 1's SET
/// is held 700 ms; requests 2 and 3, 100 ms later each in the trace, wait
/// for it, while session 2 runs meanwhile.
#[test]
fn kv_replay_session_sequential_never_overlaps_a_sessions_requests() {
    common::kv::isolated_arms(
        "kv_replay_session_sequential_never_overlaps_a_sessions_requests",
        &["inline", "store_connections", "vllm"],
        |arm| {
            let hold = Duration::from_millis(700);
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), hold)),
                ..Default::default()
            });
            let trace = [
                session_request_at(1, 1, 0, &[1]),
                session_request_at(2, 2, 0, &[10]),
                session_request_at(3, 1, 100, &[1, 2]),
                session_request_at(4, 1, 200, &[1, 2, 3]),
            ];
            let rows = replay_on(&server, &trace, &session_sequential(1, arm), 3);
            assert_eq!(rows.len(), 4, "{arm}: {rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0, "{arm}");
            // Request 3's lookup comes after request 1's SET was answered,
            // and request 4's after request 3's last SET was received.
            let set1_answered = op_at(&server, "SET", 1) + hold;
            assert!(
                op_at(&server, "EXISTS", 2) >= set1_answered,
                "{arm}: request 3 looked up before request 1 stored"
            );
            assert!(
                op_at(&server, "EXISTS", 3) > op_at(&server, "SET", 2),
                "{arm}: request 4 looked up before request 3 stored"
            );
            // Session 2 did not wait for session 1.
            assert!(
                op_at(&server, "EXISTS", 10) < set1_answered,
                "{arm}: session 2 waited for session 1"
            );
            assert!(rows.iter().all(|r| r.lag_ns.is_some()), "{arm}: {rows:?}");
        },
    );
}

/// The gap between two requests of a session runs from the end of the
/// first: request 2 is 400 ms after request 1 in the trace, and request 1's
/// SET is held 600 ms, so request 2 looks up at least 1 s after that SET
/// arrived. Released from request 1's start it would be 400 ms; at the end
/// with no gap, 600 ms.
#[test]
fn kv_replay_session_sequential_gap_runs_from_the_previous_requests_end() {
    common::kv::isolated(
        "kv_replay_session_sequential_gap_runs_from_the_previous_requests_end",
        || {
            let hold = Duration::from_millis(600);
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), hold)),
                ..Default::default()
            });
            let trace = [
                session_request_at(1, 1, 0, &[1]),
                session_request_at(2, 1, 400, &[2]),
            ];
            let rows = replay_on(&server, &trace, &session_sequential(1, "inline"), 2);
            assert_eq!(rows.len(), 2, "{rows:?}");
            let d = op_at(&server, "EXISTS", 2).duration_since(op_at(&server, "SET", 1));
            assert!(
                d >= Duration::from_millis(1000),
                "request 2 looked up {d:?} after request 1's SET arrived"
            );
            // Its lag is counted from that due time, not from its timestamp:
            // a lag over the 600 ms hold would mean it was.
            let r2 = rows.iter().find(|r| r.req_id == 2).unwrap();
            assert!(
                r2.lag_ns.unwrap() < hold.as_nanos() as u64,
                "request 2's lag {:?}",
                r2.lag_ns
            );
        },
    );
}

/// `speedup` divides both a session's first timestamp and its gaps. At
/// speedup 4, session 2's first request (at 2 s) is due at 500 ms, and
/// request 2's 2 s gap after request 1 is 500 ms after request 1's SET (held
/// 300 ms) is answered: 800 ms after it arrived. Unscaled it would be 2.3 s.
#[test]
fn kv_replay_session_sequential_speedup_scales_the_gap() {
    common::kv::isolated(
        "kv_replay_session_sequential_speedup_scales_the_gap",
        || {
            let hold = Duration::from_millis(300);
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), hold)),
                ..Default::default()
            });
            let trace = [
                session_request_at(1, 1, 0, &[1]),
                session_request_at(2, 1, 2000, &[2]),
                session_request_at(3, 2, 2000, &[3]),
            ];
            let rows = replay_on(&server, &trace, &session_sequential(4, "inline"), 2);
            assert_eq!(rows.len(), 3, "{rows:?}");
            let d = op_at(&server, "EXISTS", 2).duration_since(op_at(&server, "SET", 1));
            assert!(
                d >= Duration::from_millis(800) && d < Duration::from_millis(1600),
                "request 2 looked up {d:?} after request 1's SET arrived, expected 800 ms \
                 and well below 2.3 s"
            );
            let first = op_at(&server, "EXISTS", 3).duration_since(op_at(&server, "EXISTS", 1));
            assert!(
                first >= Duration::from_millis(400) && first < Duration::from_millis(1500),
                "session 2 started {first:?} after session 1, expected about 500 ms"
            );
        },
    );
}

/// A request that fails, its connection closed at its SET or its SET timed
/// out, releases its session's next request all the same, and the run
/// finishes.
#[test]
fn kv_replay_session_sequential_failed_request_does_not_stall_its_session() {
    common::kv::isolated_arms(
        "kv_replay_session_sequential_failed_request_does_not_stall_its_session",
        &["inline", "store_connections", "vllm", "timeout"],
        |arm| {
            let (hooks, kv_toml) = if arm == "timeout" {
                (
                    // A 2 s timeout, so that only the held SET times out on
                    // a loaded host.
                    Hooks {
                        delay_set: Some((key(1, 0), Duration::from_secs(6))),
                        ..Default::default()
                    },
                    "release = \"session-sequential\"\nspeedup = 1\n\
                     connection.request_timeout = \"2s\""
                        .to_string(),
                )
            } else {
                (
                    Hooks {
                        close_on_set: Some(key(1, 0)),
                        ..Default::default()
                    },
                    session_sequential(1, arm),
                )
            };
            let server = Server::with_hooks(hooks);
            let trace = [
                session_request_at(1, 1, 0, &[1]),
                session_request_at(2, 2, 50, &[10]),
                session_request_at(3, 1, 100, &[2]),
                session_request_at(4, 1, 200, &[3]),
            ];
            let started = std::time::Instant::now();
            let rows = replay_on(&server, &trace, &kv_toml, 3);
            let took = started.elapsed();
            let mut ids: Vec<u64> = rows.iter().map(|r| r.req_id).collect();
            ids.sort();
            assert_eq!(ids, [2, 3, 4], "{arm}: {rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 1, "{arm}");
            assert!(
                op_at(&server, "EXISTS", 2) > op_at(&server, "SET", 1),
                "{arm}: request 3 looked up before request 1 failed"
            );
            assert!(took < RUN_BOUND, "{arm}: the run took {took:?}");
        },
    );
}

/// Two requests with no `session_id` and the same `req_id` are one session:
/// the second, read while the first is still storing, runs after it, and
/// every request finishes.
#[test]
fn kv_replay_session_sequential_requests_sharing_a_req_id_all_finish() {
    common::kv::isolated(
        "kv_replay_session_sequential_requests_sharing_a_req_id_all_finish",
        || {
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), Duration::from_millis(500))),
                ..Default::default()
            });
            let trace = [
                request(7, 0, &[1], CHUNK_TOKENS + 1),
                request(7, 100, &[2], CHUNK_TOKENS + 1),
                request(8, 200, &[3], CHUNK_TOKENS + 1),
            ];
            let started = std::time::Instant::now();
            let rows = replay_on(&server, &trace, &session_sequential(1, "inline"), 3);
            let took = started.elapsed();
            assert_eq!(rows.len(), 3, "{rows:?}");
            assert_eq!(metrics::KV_REQUESTS_FAILED.value(), 0);
            assert!(took < RUN_BOUND, "the run took {took:?}");
        },
    );
}

/// `max_sessions = 1`: session 2, whose first request is between session
/// 1's two in the trace, starts only once session 1's last request has
/// stored.
#[test]
fn kv_replay_session_sequential_max_sessions_admits_in_trace_order() {
    common::kv::isolated(
        "kv_replay_session_sequential_max_sessions_admits_in_trace_order",
        || {
            let server = Server::with_hooks(Hooks {
                delay_set: Some((key(1, 0), Duration::from_millis(300))),
                ..Default::default()
            });
            let trace = [
                session_request_at(1, 1, 0, &[1]),
                session_request_at(2, 2, 50, &[10]),
                session_request_at(3, 3, 60, &[20]),
                session_request_at(4, 1, 100, &[2]),
            ];
            let rows = replay_on(
                &server,
                &trace,
                &format!("{}\nmax_sessions = 1", session_sequential(1, "inline")),
                3,
            );
            assert_eq!(rows.len(), 4, "{rows:?}");
            assert!(
                op_at(&server, "EXISTS", 10) > op_at(&server, "SET", 2),
                "session 2 started before session 1 ended"
            );
            assert!(
                op_at(&server, "EXISTS", 20) > op_at(&server, "SET", 10),
                "session 3 started before session 2 ended"
            );
        },
    );
}
