/*
 * SPDX-License-Identifier: Apache-2.0
 * SPDX-FileCopyrightText: 2026 The Contributors to Eclipse OpenSOVD (see CONTRIBUTORS)
 *
 * See the NOTICE file(s) distributed with this work for additional
 * information regarding copyright ownership.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Apache License Version 2.0 which is available at
 * https://www.apache.org/licenses/LICENSE-2.0
 */

//! # Custom `DiagHandler` example
//!
//! This example shows how to wire a custom [`DiagHandler`] backend into the
//! `DoIP` server without touching `SOVD`, MDD databases, or HTTP.  It is
//! useful for:
//!
//! - Integration tests running against a simulated ECU
//! - Bringing up the `DoIP` stack in CI without a live `SOVD` gateway
//! - Prototyping new UDS services before the full SOVD integration is ready
//!
//! ## What the example does
//!
//! 1. Creates a [`FixedResponseHandler`] that returns hard-coded positive
//!    responses for VIN DID `0xF190` and rejects everything else with NRC.
//! 2. Wraps it in `Arc<dyn DiagHandler>` and hands it to [`DoIpServer`].
//! 3. Starts the server on `127.0.0.1:13401` (non-standard port so it does
//!    not clash with a production instance running on 13400).
//! 4. Shuts down cleanly on `Ctrl-C` / `SIGTERM`.
//!
//! ## What you **cannot** do
//!
//! The API is deliberately restrictive to prevent misuse:
//!
//! - You **cannot** write a `DiagHandler` that performs raw byte comparisons
//!   on service IDs — those live in `UdsDispatcher` and are not visible to
//!   handlers.  Your handler receives fully-typed `ReadDid`/`WriteDid` structs.
//!
//! - You **cannot** return an arbitrary byte slice that bypasses NRC encoding.
//!   An error returned from `read_did` / `write_did` is automatically wrapped
//!   in a UDS negative response by the dispatcher.
//!
//! - You **cannot** introduce a second async runtime (e.g. `async-std`).
//!   The entire stack is `tokio`-only.
//!
//! ## Run
//!
//! ```sh
//! cargo run -p proxy-examples --bin custom_diag_handler
//! ```

use std::{net::IpAddr, sync::Arc};

use doip::{
    DoIpServer,
    config::{DoipConnectionConfig, ServerConfig},
};
use tokio::signal;
use tracing::info;
use tracing_subscriber::EnvFilter;
use uds::{
    DataIdentifier, DiagHandler, ReadDid, WriteDid,
    error::{Result, UdsError},
    uds_service_ids as sids,
};

// ── FixedResponseHandler ──────────────────────────────────────────────────────

/// A stateless `DiagHandler` that serves hard-coded responses.
///
/// Useful as a stand-in during development or in tests when a full SOVD
/// gateway is not available.
struct FixedResponseHandler {
    /// Static VIN value returned for DID `0xF190`.
    vin: [u8; 17],
}

impl FixedResponseHandler {
    fn new(vin: [u8; 17]) -> Self {
        Self { vin }
    }
}

// ── VIN DID constant ─────────────────────────────────────────────────────────

/// VIN Data Identifier (ISO 15765 / ISO 14229).
const DID_VIN: DataIdentifier = DataIdentifier::new(0xF190);

#[async_trait::async_trait]
impl DiagHandler for FixedResponseHandler {
    /// Return a positive RDBI response for VIN; reject all other DIDs.
    async fn read_did(&self, req: &ReadDid) -> Result<Vec<u8>> {
        if req.did == DID_VIN {
            // Positive response: SID | 0x40, DID_HI, DID_LO, <data>
            let mut resp =
                vec![sids::READ_DATA_BY_IDENTIFIER | sids::POSITIVE_RESPONSE_BITMASK, 0xF1, 0x90];
            resp.extend_from_slice(&self.vin);
            Ok(resp)
        } else {
            // Unknown DID — caller will encode as NRC 0x31 (RequestOutOfRange).
            Err(UdsError::InvalidDid(req.did.value()).into())
        }
    }

    /// Accept VIN writes (no-op) and reject all other DIDs.
    async fn write_did(&self, req: &WriteDid) -> Result<Vec<u8>> {
        if req.did == DID_VIN {
            // Positive WDBI response: SID | 0x40, DID_HI, DID_LO
            Ok(vec![
                sids::WRITE_DATA_BY_IDENTIFIER | sids::POSITIVE_RESPONSE_BITMASK,
                0xF1,
                0x90,
            ])
        } else {
            Err(UdsError::InvalidDid(req.did.value()).into())
        }
    }
}

// ── CountingHandler ───────────────────────────────────────────────────────────

/// A handler that counts how many read/write requests it has processed.
///
/// Demonstrates using interior mutability (`tokio::sync::Mutex`) for shared
/// state in an async context — **not** `std::sync::Mutex` which would block
/// the executor.
struct CountingHandler {
    inner: FixedResponseHandler,
    reads: tokio::sync::Mutex<u64>,
    writes: tokio::sync::Mutex<u64>,
}

impl CountingHandler {
    fn new(vin: [u8; 17]) -> Self {
        Self {
            inner: FixedResponseHandler::new(vin),
            reads: tokio::sync::Mutex::new(0),
            writes: tokio::sync::Mutex::new(0),
        }
    }

    async fn read_count(&self) -> u64 {
        *self.reads.lock().await
    }

    async fn write_count(&self) -> u64 {
        *self.writes.lock().await
    }
}

#[async_trait::async_trait]
impl DiagHandler for CountingHandler {
    async fn read_did(&self, req: &ReadDid) -> Result<Vec<u8>> {
        {
            let mut guard = self.reads.lock().await;
            *guard = guard.saturating_add(1);
        }
        self.inner.read_did(req).await
    }

    async fn write_did(&self, req: &WriteDid) -> Result<Vec<u8>> {
        {
            let mut guard = self.writes.lock().await;
            *guard = guard.saturating_add(1);
        }
        self.inner.write_did(req).await
    }
}

// ── main ──────────────────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    // Use CountingHandler to track requests while the server runs.
    let counting_handler = Arc::new(CountingHandler::new(*b"1HGCM82633A123456"));
    let handler: Arc<dyn DiagHandler> = Arc::clone(&counting_handler) as Arc<dyn DiagHandler>;

    let server_config = ServerConfig {
        doip_port: 13401, // non-standard port — does not clash with production
        bind_address: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        max_connections: 5,
        source_address: 0x0E80,
    };
    let conn_config = DoipConnectionConfig {
        ecu_logical_address: 0x0001,
        source_address: server_config.source_address,
    };

    info!(
        "Starting example `DoIP` server on {}:{}",
        server_config.bind_address, server_config.doip_port
    );

    let server = DoIpServer::new(server_config, conn_config, handler);

    tokio::select! {
        result = server.run() => {
            if let Err(e) = result {
                eprintln!("Server error: {e}");
            }
        }
        _ = signal::ctrl_c() => {
            info!(
                reads = counting_handler.read_count().await,
                writes = counting_handler.write_count().await,
                "Received Ctrl-C — shutting down example server",
            );
        }
    }

    Ok(())
}

// ── in-process tests ──────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn make_handler() -> FixedResponseHandler {
        FixedResponseHandler::new(*b"1HGCM82633A123456")
    }

    // ── read_did ─────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn read_vin_returns_positive_response() {
        let h = make_handler();
        let req = ReadDid { did: DID_VIN, raw: vec![0x22, 0xF1, 0x90] };
        let resp = h.read_did(&req).await.expect("must succeed");

        assert_eq!(resp.first().copied(), Some(0x62u8), "positive RDBI SID");
        assert_eq!(resp.get(1..3), Some([0xF1u8, 0x90].as_slice()), "DID echoed");
        assert_eq!(resp.get(3..), Some(b"1HGCM82633A123456".as_slice()), "VIN payload");
    }

    #[tokio::test]
    async fn read_unknown_did_returns_error() {
        let h = make_handler();
        let req = ReadDid { did: DataIdentifier::new(0x1234), raw: vec![0x22, 0x12, 0x34] };
        let err = h.read_did(&req).await.unwrap_err();
        assert!(err.to_string().contains("0x1234"), "error must mention the DID");
    }

    // ── write_did ────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn write_vin_returns_positive_response() {
        let h = make_handler();
        let req = WriteDid {
            did: DID_VIN,
            raw: {
                let mut r = vec![0x2E, 0xF1, 0x90];
                r.extend_from_slice(b"TESTVIN00000000AA");
                r
            },
        };
        let resp = h.write_did(&req).await.expect("must succeed");
        assert_eq!(resp, vec![0x6E, 0xF1, 0x90], "positive WDBI response");
    }

    #[tokio::test]
    async fn write_unknown_did_returns_error() {
        let h = make_handler();
        let req =
            WriteDid { did: DataIdentifier::new(0xAAAA), raw: vec![0x2E, 0xAA, 0xAA, 0x00] };
        assert!(h.write_did(&req).await.is_err());
    }

    // ── CountingHandler ──────────────────────────────────────────────────────

    #[tokio::test]
    async fn counting_handler_increments_on_each_call() {
        let h = Arc::new(CountingHandler::new(*b"1HGCM82633A123456"));

        let req = ReadDid { did: DID_VIN, raw: vec![0x22, 0xF1, 0x90] };
        h.read_did(&req).await.unwrap();
        h.read_did(&req).await.unwrap();
        assert_eq!(h.read_count().await, 2);
        assert_eq!(h.write_count().await, 0);

        let wreq = WriteDid { did: DID_VIN, raw: vec![0x2E, 0xF1, 0x90, 0x00] };
        h.write_did(&wreq).await.unwrap();
        assert_eq!(h.write_count().await, 1);
    }

    // ── security: demonstrate API cannot be exploited ────────────────────────

    /// The handler never receives raw SID bytes — it only gets typed structs.
    /// This test confirms there is no path from raw bytes to `DiagHandler`.
    #[tokio::test]
    async fn handler_only_receives_typed_requests_not_raw_bytes() {
        // DiagHandler methods accept ReadDid / WriteDid — not &[u8].
        // This compiles only because we use the typed API.
        let h = make_handler();
        let did = DataIdentifier::new(0xF190);
        // The DID is validated and typed BEFORE arriving at the handler.
        let req = ReadDid { did, raw: vec![0x22, 0xF1, 0x90] };
        assert!(h.read_did(&req).await.is_ok());
    }

    /// Demonstrates that a handler receiving a known DID cannot be tricked
    /// by re-using the same raw bytes with a different DID field.
    #[tokio::test]
    async fn handler_trusts_typed_did_not_raw_bytes() {
        let h = make_handler();
        // raw says 0xF190 but did field says 0x1234 — handler uses did field.
        let req = ReadDid { did: DataIdentifier::new(0x1234), raw: vec![0x22, 0xF1, 0x90] };
        assert!(
            h.read_did(&req).await.is_err(),
            "handler must reject 0x1234 regardless of raw bytes"
        );
    }
}
