//! Single-instance support: a named pipe on Windows, a unix socket on Linux.

use super::{imp, path_from_bytes, path_to_bytes};
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Stream};
use std::io::{Read, Write};
use std::path::PathBuf;

/// A message from a second process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstanceMessage {
    /// Bring the window to front.
    Activate,
    /// Open this file.
    Open(PathBuf),
}

const MAGIC: &[u8; 4] = b"GLN1";
const MAX_MESSAGE: usize = 1 << 20;

fn encode(msg: &InstanceMessage) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    match msg {
        InstanceMessage::Activate => out.push(0),
        InstanceMessage::Open(p) => {
            out.push(1);
            out.extend_from_slice(&path_to_bytes(p));
        }
    }
    out
}

fn decode(bytes: &[u8]) -> Option<InstanceMessage> {
    let rest = bytes.strip_prefix(MAGIC)?;
    match rest.split_first()? {
        (0, _) => Some(InstanceMessage::Activate),
        (1, path) if !path.is_empty() => Some(InstanceMessage::Open(path_from_bytes(path))),
        _ => None,
    }
}

/// Tries to hand the message over to an already running instance.
/// Returns `true` if a running instance accepted it.
pub fn send_to_running_instance(msg: &InstanceMessage) -> bool {
    let Ok(name) = imp::instance_socket_name() else {
        return false;
    };
    imp::allow_foreground_handoff();
    let mut stream = match Stream::connect(name) {
        Ok(s) => s,
        Err(e) => {
            tracing::info!("no running instance: {e}");
            return false;
        }
    };
    let ok = stream.write_all(&encode(msg)).is_ok() && stream.flush().is_ok();
    drop(stream);
    ok
}

/// The listening side, owned by the first instance.
pub struct InstanceServer {
    _thread: std::thread::JoinHandle<()>,
}

impl InstanceServer {
    /// Starts listening. `on_message` runs on a background thread.
    /// Fails if another instance already listens.
    pub fn start(on_message: impl Fn(InstanceMessage) + Send + 'static) -> std::io::Result<Self> {
        let name = imp::instance_socket_name()?;
        let listener = ListenerOptions::new().name(name).try_overwrite(true).create_sync()?;
        let thread = std::thread::Builder::new()
            .name("instance-server".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    let mut conn = match conn {
                        Ok(c) => c,
                        Err(e) => {
                            tracing::warn!("instance connection failed: {e}");
                            continue;
                        }
                    };
                    let mut buf = Vec::new();
                    let read = (&mut conn).take(MAX_MESSAGE as u64).read_to_end(&mut buf);
                    if read.is_err() {
                        continue;
                    }
                    match decode(&buf) {
                        Some(msg) => {
                            tracing::info!("instance message: {msg:?}");
                            on_message(msg);
                        }
                        None => tracing::warn!("invalid instance message ({} bytes)", buf.len()),
                    }
                }
            })?;
        Ok(Self { _thread: thread })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_roundtrip() {
        for m in [
            InstanceMessage::Activate,
            InstanceMessage::Open(PathBuf::from("/x/Фото 1.jpg")),
        ] {
            assert_eq!(decode(&encode(&m)), Some(m));
        }
        assert_eq!(decode(b"junk"), None);
        assert_eq!(decode(b"GLN1\x01"), None);
    }
}
