# A paced prefill test slowed to 391/s by its own server

- **Opened:** 2026-12-20
- **Status:** CLOSED. The recording server in `tests/common/mod.rs` left Nagle's
  algorithm on, and its replies waited for the client's delayed ACK. The servers
  there now set `TCP_NODELAY`. On Linux the test failed 45 of 80 runs before the
  change and 0 of 80 after. No product change, and the test's bounds are
  unchanged.

`a_drained_endpoint_does_not_slow_the_other`
(`tests/prefill_rate_limit_two_endpoints.rs`) was rewritten in #319 (`0cabc65`)
to run at pipeline 4 and to assert the rate before and after one endpoint
drains. In CI run 50524840934, on the branch head `9556a9e`, it failed three
times, each with no stop of the host recorded:

| Job | Before the drain | After |
|-----|------------------|-------|
| `Test (release)`, attempt 1 | 2000/s | 391/s |
| `Test (release)`, attempt 2 | 2001/s | 391/s |
| `Test (ubuntu-latest)`, attempt 1 | 1030/s | 390/s |

The same test passed in every job of the merge commit's own run (50593333472),
so the failure is intermittent, and `main` was not red.

## Mechanism

The client sends up to four SETs in one send, and fewer when the pacer refuses it
part way. The server wrote each 5-byte reply on its own, on a socket with Nagle
on, so with two or more SETs the replies after the first could be held until the
client acknowledged it. In the traced runs a group of one SET never ended with a
reply held. The client sends nothing until it has room for a whole batch, so
nothing carried that ACK, and it waited for the kernel's delayed-ACK timer. Each connection then completes one batch per timer period.

After the drain 4 connections are left, and 4 connections x 4 SETs / 391 per
second is 41 ms. Before the drain 8 connections in this state send about 780/s.
The stall can start before the drain, which is the `ubuntu-latest` failure
above. That failure was the same one, and not contention on the runner.

Passing runs stall too. In the traced arm, every connection of the 14 passing
runs had 19 to 35 gaps of at least 35 ms after a held reply, over the whole
prefill. Those gaps covered 47 to 77% of its time, and the run still held
2000/s. In the 26 failing runs the median connection had 76 such gaps, covering
90% of its time. What moves a run from the first state to the second was not
traced. A run can also leave the second state: two failing runs were slow only
before the drain (773/s and 868/s) and held 2000/s after it.

## Evidence

One 16-vCPU guest on kernel 6.12.116 (Debian 13), test pinned to 4 CPUs, seven
arms interleaved, run alone (not inside the full suite). The predictions were
written down before the runs.

| Arm | Runs | Failed |
|-----|------|--------|
| Unchanged, release | 40 | 19 |
| Unchanged, debug | 40 | 26 |
| Unchanged, release, with tracing in the server | 40 | 26 |
| Unchanged, release, `quickack 1` on the loopback route | 40 | 0 |
| `TCP_NODELAY` in the server, release | 40 | 0 |
| `TCP_NODELAY` in the server, debug | 40 | 0 |
| `TCP_NODELAY`, release, pacer mutant | 10 | 10 |

- The `quickack` arm ran the same binary as the first arm. Only the kernel's ACK
  policy differed. The kernel's count of delayed ACKs sent had a median of 426 per
  run in the first arm, 0 with `quickack` and 4 with `TCP_NODELAY`.
- The pacer mutant sleeps at least 30 ms when the pacer refuses a connection. It
  shows that the test still fails on a slow pacer.
- The traced arm recorded, after each reply, the bytes the kernel had not yet
  sent. Group each connection's SETs that arrived within 2 ms of each other.
  After the drain, 3847 groups ended with reply bytes held and all 3847 were
  followed by a gap of at least 35 ms before the connection's next SET, 44 ms at
  the median. Of the 766 groups that ended with none held, 1 was.
- Failing runs in the first arm read 355 to 367/s after the drain, against
  391/s in CI. The period was 44 ms in the guest and 41 ms in CI. I attribute
  the difference to the kernels' timer frequency, which I did not check.
- One debug run failed on `too few SETs after the drain` (74). The three arms
  without the stall left at least 299.

`docs/journal/2026-10-19-topology-following.md` attributed a 650 ms queue wait
to the same cause in another test server, without a trace. That server already
set `TCP_NODELAY`.

## Ruled out

- **Release builds.** Debug builds failed 26 of 40. Reopen if the test fails in
  release with `TCP_NODELAY` set.
- **The pacer, `requeue_drained_prefill` and `route_partition`.** The product
  code was the same in the failing arms and in the arms that never failed.
- **The bound, on the Linux guest.** With the server fixed, the lowest rate in any
  run there was 1995/s against a bound of 1700/s. This does not cover a heavily
  loaded host: on a shared 16-core Mac at load averages of about 58 to over 200,
  the test failed 5 of 14 runs with this change and 5 of 14 without it. That
  failure is not explained here.

## Why the old test did not show it

It ran at pipeline 1, where a batch is one SET with one reply, so no second
reply is held. This is from reading the code; pipeline 1 was not run here.

## Correction to a commit message

`a313267`, on the branch of #319, says that two random ports leave 0.1-12% of
the keys for after the first endpoint drained. For 4000 keys over 3960 pairs of
ports, the larger queue was longer by 0 to 774 keys (19%), 154 (3.9%) at the
median. The message is left as it is.
