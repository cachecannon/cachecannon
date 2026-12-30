//! `[workload.kv_replay]` over `protocol = "dma"`.
//!
//! Config load requires `client = "vllm"` with `protocol = "dma"` because
//! [`DmaClient`] has one registered receive buffer per connection and runs one
//! transfer at a time (`connection.pipeline_depth = 1`).
//!
//! - Lookup connections run [`super::drive_lookup`] on the DMA connection's
//!   RESP control channel ([`DmaClient::control`]), sending the same `EXISTS`
//!   pipeline as over RESP; core `EXISTS` answering 1 for keys written by the
//!   module is verified against `valkey-large-object` over both TCP
//!   (`BLOB.TCP_SET`) and EFA (`BLOB.RDMA_SET`).
//!   They never issue GETs, so they skip registering a receive buffer.
//! - Load-priority (`load_connections`) and store-priority (`store_connections`)
//!   connections run [`super::drive_tasks`] through [`TaskTransport`], executing
//!   one [`DmaClient::get`] into the connection's registered buffer or one
//!   [`DmaClient::set_registered`] from a window of the registered value pool
//!   sized to the object.
//!
//! Outcomes and per-request metrics are those of the RESP path. Per transfer,
//! `bytes_rx` and `bytes_tx` count the payload moved over the fabric, as the
//! `protocol = "dma"` workload does, not RESP framing.

use super::{
    Failure, KvConn, KvReplay, Loaded, Loading, Scratch, Storing, TaskTransport, dispatcher,
    drive_lookup, drive_tasks,
};
use crate::client::{RequestResult, RequestType};
use crate::dma::{DmaClient, DmaClientError, source_window};
use crate::metrics;
use crate::worker::{DisconnectReason, InFlight, record_counters, recv_with_timeout, value_offset};
use rand_xoshiro::Xoshiro256PlusPlus;
use std::time::Instant;

/// A DMA connection running `client = "vllm"` GET and SET tasks.
struct DmaKv<'a> {
    client: &'a mut DmaClient,
    /// Whether a SET carries a CRC-32c for the server to verify
    /// ([`crate::config::Dma::checksums_writes`]).
    write_checksums: bool,
}

/// Replay trace requests on one connected DMA client until the run stops or
/// the connection fails. The DMA counterpart of [`super::drive`].
pub(crate) async fn drive_dma(
    client: &mut DmaClient,
    write_checksums: bool,
    ctx: &KvConn<'_>,
    rng: &mut Xoshiro256PlusPlus,
) -> Result<(), DisconnectReason> {
    let Some(dispatch) = dispatcher() else {
        // `on_start` installs it before spawning connections.
        unreachable!("kv replay connection without a dispatcher");
    };
    debug_assert!(
        dispatch.vllm.get(),
        "protocol = \"dma\" requires client = \"vllm\""
    );
    if dispatch.loading.get() < dispatch.load_target.get() {
        let _loading = Loading::new(&dispatch);
        debug_assert!(
            client.has_buffer(),
            "load-priority DMA connection missing registered receive buffer"
        );
        let mut transport = DmaKv {
            client,
            write_checksums,
        };
        return drive_tasks(&mut transport, ctx, rng, &dispatch, true).await;
    }
    if dispatch.storing.get() < dispatch.store_target.get() {
        let _storing = Storing::new(&dispatch);
        debug_assert!(
            client.has_buffer(),
            "store-priority DMA connection missing registered receive buffer"
        );
        let mut transport = DmaKv {
            client,
            write_checksums,
        };
        return drive_tasks(&mut transport, ctx, rng, &dispatch, false).await;
    }
    debug_assert!(
        !client.has_buffer(),
        "lookup-only DMA connection should skip the registered receive buffer"
    );
    drive_lookup(client.control(), ctx, rng, &dispatch).await
}

impl TaskTransport for DmaKv<'_> {
    fn is_alive(&self) -> bool {
        self.client.is_alive()
    }

    async fn get_one(
        &mut self,
        inflight: &mut InFlight,
        s: &Scratch,
        i: usize,
    ) -> Result<Loaded, Failure> {
        let started = Instant::now();
        metrics::REQUESTS_SENT.increment();
        inflight.push(started);
        let reply = recv_with_timeout(self.client.get(s.key(i)), inflight)
            .await
            .map_err(|failed| Failure::Disconnect(failed.close(self.client)))?;
        inflight.pop();
        let latency_ns = started.elapsed().as_nanos() as u64;
        let get = match reply {
            Ok(Some(receipt)) => {
                note_transfer(
                    RequestType::Get,
                    latency_ns,
                    receipt.bytes_written,
                    Some(true),
                    None,
                );
                GetResult::Hit
            }
            Ok(None) => {
                note_transfer(RequestType::Get, latency_ns, 0, Some(false), None);
                GetResult::Nil
            }
            Err(error) => {
                failed(&error, self.client)?;
                note_transfer(RequestType::Get, latency_ns, 0, None, Some(&error));
                GetResult::ErrorReply
            }
        };
        let mut found = Loaded::default();
        apply_get(&mut found, s.objects[i].chunk_index as usize, get);
        Ok(found)
    }

    async fn set_one(
        &mut self,
        ctx: &KvConn<'_>,
        rng: &mut Xoshiro256PlusPlus,
        inflight: &mut InFlight,
        s: &Scratch,
        i: usize,
    ) -> Result<(), Failure> {
        let pool_len = ctx.value_pool.len();
        let len = s.objects[i].size as usize;
        // No staging copy: the server reads the value from the pool
        // window it lives in, as the `protocol = "dma"` workload's SETs do.
        let at = value_offset(rng, len, pool_len);
        let Some(window) = source_window(at, len) else {
            // `open_fabric` spawns no connection task when the pool
            // does not register, so this connection cannot exist.
            tracing::error!("kv replay: the value pool is not registered on this worker");
            self.client.close();
            return Err(Failure::Disconnect(DisconnectReason::SendError));
        };
        let checksum = self
            .write_checksums
            .then(|| crate::dma::checksum(&ctx.value_pool[at..at + len]));
        let started = Instant::now();
        metrics::REQUESTS_SENT.increment();
        inflight.push(started);
        let reply = recv_with_timeout(
            self.client.set_registered(s.key(i), &window, checksum),
            inflight,
        )
        .await
        .map_err(|failed| Failure::Disconnect(failed.close(self.client)))?;
        inflight.pop();
        let latency_ns = started.elapsed().as_nanos() as u64;
        match reply {
            Ok(receipt) => note_transfer(
                RequestType::Set,
                latency_ns,
                receipt.bytes_written,
                None,
                None,
            ),
            Err(error) => {
                failed(&error, self.client)?;
                note_transfer(RequestType::Set, latency_ns, 0, None, Some(&error));
            }
        }
        Ok(())
    }

    /// Config load refuses `del_dead` with `protocol = "dma"`, so no DMA
    /// connection is asked for a DEL.
    async fn del_chunks(
        &mut self,
        _kv: &KvReplay,
        _inflight: &mut InFlight,
        _chunks: &[u64],
        _depth: usize,
    ) -> Result<(), Failure> {
        tracing::error!("kv replay: del_dead over protocol = \"dma\" is refused at config load");
        Err(Failure::Request)
    }
}

/// What a GET of the load returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GetResult {
    Hit,
    /// No receipt although EXISTS said 1: evicted between the two.
    Nil,
    /// The server answered with an error.
    ErrorReply,
}

/// Apply one GET of chunk `chunk` to `found`, as the RESP path does: a nil
/// counts in `kv_get_nil` and ends the cached prefix at its chunk; an error
/// reply ends it the same way and is counted in `request_errors` by
/// [`note_transfer`].
fn apply_get(found: &mut Loaded, chunk: usize, get: GetResult) {
    match get {
        GetResult::Hit => {}
        GetResult::Nil => {
            found.nil += 1;
            metrics::KV_GET_NIL.increment();
            found.cut = Some(found.cut.map_or(chunk, |c| c.min(chunk)));
        }
        GetResult::ErrorReply => {
            found.cut = Some(found.cut.map_or(chunk, |c| c.min(chunk)));
        }
    }
}

/// How a failed transfer leaves the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disposition {
    /// The server answered with an error; the control channel is still in step.
    ErrorReply,
    /// The connection closed.
    Closed,
    /// Anything else: the control channel, the fabric, or a receipt that
    /// failed its checks. The connection is dropped, as the
    /// `protocol = "dma"` workload drops it.
    Broken,
}

fn disposition(error: &DmaClientError) -> Disposition {
    match error {
        DmaClientError::Resp(ringline_redis::Error::Redis(_)) => Disposition::ErrorReply,
        DmaClientError::Resp(ringline_redis::Error::ConnectionClosed) => Disposition::Closed,
        _ => Disposition::Broken,
    }
}

/// `Ok` for an error reply, which the request carries on past; otherwise the
/// failure that ends the request and the connection.
fn failed(error: &DmaClientError, client: &mut DmaClient) -> Result<(), Failure> {
    match disposition(error) {
        Disposition::ErrorReply => {
            tracing::debug!("kv replay: dma transfer error reply: {error}");
            Ok(())
        }
        Disposition::Closed => Err(Failure::Disconnect(DisconnectReason::Eof)),
        Disposition::Broken => {
            tracing::debug!("kv replay: dma transfer failed: {error}");
            client.close();
            Err(Failure::Disconnect(DisconnectReason::RecvError))
        }
    }
}

/// Count one answered transfer: latency, payload bytes, and the counters the
/// RESP path's `on_result` callback and `record_counters` update. `error` is
/// the error reply, if the server answered with one; `hit` is a GET's
/// hit or miss, `None` for a SET or an error reply.
fn note_transfer(
    request_type: RequestType,
    latency_ns: u64,
    bytes: usize,
    hit: Option<bool>,
    error: Option<&DmaClientError>,
) {
    match request_type {
        RequestType::Get => {
            metrics::BYTES_RX.add(bytes as u64);
            let _ = metrics::GET_LATENCY.increment(latency_ns);
        }
        RequestType::Set => {
            metrics::BYTES_TX.add(bytes as u64);
            let _ = metrics::SET_LATENCY.increment(latency_ns);
        }
        _ => {}
    }
    let _ = metrics::RESPONSE_LATENCY.increment(latency_ns);
    // A KV replay has no rate limiter, so there is no schedule slip to add.
    let _ = metrics::PERCEIVED_LATENCY.increment(latency_ns);
    record_counters(&RequestResult {
        id: 0,
        success: error.is_none(),
        is_error_response: error.is_some(),
        latency_ns,
        // The payload never crosses the socket, so there is no first byte to
        // timestamp.
        ttfb_ns: None,
        request_type,
        hit,
        key_id: None,
        backfill: false,
        prefill: false,
        append: false,
        redirect: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dma::DmaError;

    #[test]
    fn a_nil_get_ends_the_prefix_and_counts_as_nil() {
        let mut found = Loaded::default();
        apply_get(&mut found, 0, GetResult::Hit);
        assert_eq!((found.cut, found.nil), (None, 0));
        apply_get(&mut found, 2, GetResult::Nil);
        assert_eq!((found.cut, found.nil), (Some(2), 1));
        // A later nil does not extend the prefix again.
        apply_get(&mut found, 3, GetResult::Nil);
        assert_eq!((found.cut, found.nil), (Some(2), 2));
        // An error reply cuts the prefix without counting a nil.
        apply_get(&mut found, 1, GetResult::ErrorReply);
        assert_eq!((found.cut, found.nil), (Some(1), 2));
    }

    #[test]
    fn only_an_error_reply_keeps_the_connection() {
        let redis = DmaClientError::Resp(ringline_redis::Error::Redis("ERR x".into()));
        assert_eq!(disposition(&redis), Disposition::ErrorReply);
        let closed = DmaClientError::Resp(ringline_redis::Error::ConnectionClosed);
        assert_eq!(disposition(&closed), Disposition::Closed);
        // A checksum mismatch or an oversized receipt: the bytes in the buffer
        // cannot be trusted, and the DMA workload drops the connection too.
        let integrity = DmaClientError::Dma(DmaError::Integrity("bad".into()));
        assert_eq!(disposition(&integrity), Disposition::Broken);
        let protocol = DmaClientError::Dma(DmaError::Protocol("bad".into()));
        assert_eq!(disposition(&protocol), Disposition::Broken);
    }
}
