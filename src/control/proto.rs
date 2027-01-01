//! Wire protocol between the GUI/CLI and the daemon: one JSON object per line over a unix socket.

use super::settings::Settings;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn socket_path() -> PathBuf {
    std::env::var_os("AMDGPU_READABLE_SOCKET").map(PathBuf::from).unwrap_or_else(|| "/run/amdgpu-readable.sock".into())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Ping,
    ListDevices,
    /// Saved settings and the state of the fan manager for one GPU.
    Status { device: String },
    /// Validate and apply settings; with `persist` they are also saved and restored at boot.
    Apply {
        device: String,
        settings: Settings,
        #[serde(default)]
        persist: bool,
    },
    /// Restore defaults (automatic fan, stock clocks, ...) and forget the saved settings.
    Reset { device: String },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
    /// Human-readable steps that were performed.
    #[serde(default)]
    pub log: Vec<String>,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
}

impl Response {
    pub fn ok(data: serde_json::Value) -> Self {
        Self { ok: true, data: Some(data), ..Default::default() }
    }

    pub fn ok_log(log: Vec<String>) -> Self {
        Self { ok: true, log, ..Default::default() }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self { ok: false, error: Some(msg.into()), ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_use_a_flat_tagged_format() {
        let r: Request = serde_json::from_str(r#"{"cmd":"apply","device":"0000:03:00.0","settings":{"power_cap_w":120},"persist":true}"#).unwrap();
        match r {
            Request::Apply { device, settings, persist } => {
                assert_eq!(device, "0000:03:00.0");
                assert_eq!(settings.power_cap_w, Some(120.0));
                assert!(persist);
            }
            other => panic!("{other:?}"),
        }
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"ping"}"#).is_ok());
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"rm -rf"}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"apply","device":"x","settings":{"bogus":1}}"#).is_err());
    }
}
