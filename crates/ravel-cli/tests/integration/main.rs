// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Consolidated integration test suite for `ravel-cli`.

mod cli_binary;
mod mcp_assembly;
#[cfg(unix)]
mod mcp_attach;
mod mcp_stdio;
mod render_cli;
