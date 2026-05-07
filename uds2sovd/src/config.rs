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

//! Top-level proxy configuration.
//!
//! [`Config`] is the root TOML configuration struct.  It aggregates
//! sub-configs owned by each crate so each layer can be configured
//! independently:
//!
//! - [`doip::config::ServerConfig`] — `DoIP` TCP server settings.
//! - [`sovd::config::SovdConfig`] — SOVD gateway settings.
//! - [`sovd::config::EcuConfig`] — ECU identity and addressing.
//! - [`LoggingConfig`] / [`LogFormat`] — tracing configuration.

use doip::config::ServerConfig;
use serde::Deserialize;
use sovd::config::{EcuConfig, SovdConfig};
use uds::error::{ProxyError, Result};

// ── Config ────────────────────────────────────────────────────────────────────

/// Top-level proxy configuration loaded from a TOML file.
///
/// Each section maps to a dedicated sub-config owned by the relevant crate,
/// enabling the crates to be configured and used independently.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Config {
    /// `DoIP` server settings (port, bind address, source address).
    pub server: ServerConfig,
    /// SOVD gateway connection settings.
    pub sovd: SovdConfig,
    /// ECU identity and addressing settings.
    pub ecu: EcuConfig,
    /// Logging configuration.
    pub logging: LoggingConfig,
}

impl Config {
    /// Load configuration from a TOML file.
    ///
    /// Falls back to `Config::default()` when the file cannot be read or
    /// parsed — the caller receives the specific error so it can decide
    /// whether to abort or continue with defaults.
    ///
    /// # Errors
    /// Returns an error if the file cannot be read or the TOML cannot be
    /// parsed into [`Config`].
    pub fn from_file<P: AsRef<std::path::Path>>(path: P) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| ProxyError::Config(format!("Failed to read config file: {e}")))?;

        toml::from_str(&content)
            .map_err(|e| ProxyError::Config(format!("Failed to parse config: {e}")))
    }
}

// ── LogFormat ────────────────────────────────────────────────────────────────

/// Log output format.
///
/// Serialises as a lowercase string: `format = "pretty"` or `format = "json"`.
#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    /// Human-readable multi-line output (default).
    #[default]
    Pretty,
    /// Machine-readable single-line JSON output.
    Json,
}

// ── LoggingConfig ─────────────────────────────────────────────────────────────

/// Logging output configuration.
#[derive(Debug, Clone, Deserialize)]
pub struct LoggingConfig {
    /// Log level filter (e.g. `info`, `debug`, `trace`).
    pub level: String,
    /// Output format.
    pub format: LogFormat,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".to_string(),
            format: LogFormat::Pretty,
        }
    }
}
