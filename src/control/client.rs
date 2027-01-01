//! Talking to the daemon.

use super::proto::{Request, Response, socket_path};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub fn request(req: &Request) -> Result<Response, String> {
    request_at(&socket_path(), req)
}

pub fn request_at(path: &std::path::Path, req: &Request) -> Result<Response, String> {
    let mut stream = UnixStream::connect(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
            format!("the control daemon is not running (no socket at {})", path.display())
        }
        std::io::ErrorKind::PermissionDenied => format!(
            "no permission to use {}: add your user to the daemon's group (NixOS: programs.amdgpu-readable.users)",
            path.display()
        ),
        _ => format!("cannot connect to {}: {e}", path.display()),
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(20))).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
    let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).map_err(|e| format!("no reply from the daemon: {e}"))?;
    if reply.is_empty() {
        return Err("the daemon closed the connection without replying".into());
    }
    serde_json::from_str(&reply).map_err(|e| format!("bad reply from the daemon: {e}"))
}
