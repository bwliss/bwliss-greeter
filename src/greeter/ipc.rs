// SPDX-License-Identifier: MPL-2.0
//! Greetd Unix socket IPC protocol client and background worker.

use std::env;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

const MAX_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GreetdRequest {
    CreateSession { username: String },
    PostAuthMessageResponse { response: Option<String> },
    StartSession { cmd: Vec<String>, env: Vec<String> },
    CancelSession,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMessageType {
    Visible,
    Secret,
    Info,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GreetdErrorType {
    AuthError,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GreetdResponse {
    Success,
    Error {
        error_type: GreetdErrorType,
        description: String,
    },
    AuthMessage {
        auth_message_type: AuthMessageType,
        auth_message: String,
    },
}

pub enum GreetdCommand {
    CreateSession { username: String },
    SubmitResponse { response: Option<String> },
    StartSession { cmd: Vec<String>, env: Vec<String> },
    CancelSession,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GreetdEvent {
    SessionCreated,
    AuthPrompt {
        secret: bool,
        message: String,
    },
    AuthInfo {
        message: String,
        is_error: bool,
    },
    AuthSuccess,
    AuthFailed {
        message: String,
    },
    Error {
        message: String,
    },
    SessionStarted,
    Disconnected {
        message: String,
    },
}

pub fn roundtrip(stream: &mut UnixStream, req: &GreetdRequest) -> Result<GreetdResponse, String> {
    let payload = serde_json::to_vec(req).map_err(|err| format!("serialize greetd: {err}"))?;
    let len = u32::try_from(payload.len())
        .map_err(|_| "greetd request too large".to_owned())?
        .to_le_bytes();
    stream
        .write_all(&len)
        .and_then(|_| stream.write_all(&payload))
        .and_then(|_| stream.flush())
        .map_err(|err| format!("write greetd socket: {err}"))?;

    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .map_err(|err| format!("read greetd length: {err}"))?;
    let msg_len = u32::from_le_bytes(len_buf) as usize;
    if msg_len == 0 || msg_len > MAX_MESSAGE_BYTES {
        return Err(format!("invalid greetd message length: {msg_len}"));
    }
    let mut body = vec![0u8; msg_len];
    stream
        .read_exact(&mut body)
        .map_err(|err| format!("read greetd body: {err}"))?;
    serde_json::from_slice(&body).map_err(|err| format!("parse greetd response: {err}"))
}

pub struct GreetdWorker {
    tx: Sender<GreetdCommand>,
    rx: Receiver<GreetdEvent>,
}

impl GreetdWorker {
    pub fn connect_or_preview(force_preview: bool) -> Self {
        let sock_path = (!force_preview).then(|| env::var("GREETD_SOCK").ok()).flatten();
        let (cmd_tx, cmd_rx) = mpsc::channel::<GreetdCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<GreetdEvent>();
        let is_preview = sock_path.as_deref().is_none_or(str::is_empty);

        if is_preview {
            let _ = atomical::spawn_named("bwliss-greeter-preview", move || {
                preview_loop(cmd_rx, evt_tx);
            });
        } else {
            let path = sock_path.unwrap_or_default();
            let _ = atomical::spawn_named("bwliss-greeter-ipc", move || {
                socket_loop(&path, cmd_rx, evt_tx);
            });
        }

        Self {
            tx: cmd_tx,
            rx: evt_rx,
        }
    }

    pub fn send(&self, cmd: GreetdCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn poll(&self) -> Option<GreetdEvent> {
        self.rx.try_recv().ok()
    }
}

fn preview_loop(cmd_rx: Receiver<GreetdCommand>, evt_tx: Sender<GreetdEvent>) {
    let mut awaiting_secret = false;
    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            GreetdCommand::CreateSession { .. } => {
                awaiting_secret = true;
                let _ = evt_tx.send(GreetdEvent::AuthPrompt {
                    secret: true,
                    message: "Password".to_owned(),
                });
            }
            GreetdCommand::SubmitResponse { response } => {
                thread::sleep(Duration::from_millis(420));
                if awaiting_secret && response.as_deref() == Some("wrong") {
                    let _ = evt_tx.send(GreetdEvent::AuthFailed {
                        message: "Incorrect password".to_owned(),
                    });
                    awaiting_secret = false;
                } else {
                    let _ = evt_tx.send(GreetdEvent::AuthSuccess);
                }
            }
            GreetdCommand::StartSession { .. } => {
                let _ = evt_tx.send(GreetdEvent::SessionStarted);
                break;
            }
            GreetdCommand::CancelSession => {
                awaiting_secret = false;
            }
        }
    }
}

fn socket_loop(path: &str, cmd_rx: Receiver<GreetdCommand>, evt_tx: Sender<GreetdEvent>) {
    let mut stream = match UnixStream::connect(path) {
        Ok(s) => s,
        Err(err) => {
            let _ = evt_tx.send(GreetdEvent::Disconnected {
                message: format!("Cannot connect to greetd: {err}"),
            });
            return;
        }
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    while let Ok(cmd) = cmd_rx.recv() {
        let (stage, req) = match cmd {
            GreetdCommand::CreateSession { username } => {
                (SessionStage::Creating, GreetdRequest::CreateSession { username })
            }
            GreetdCommand::SubmitResponse { response } => {
                (SessionStage::Authenticating, GreetdRequest::PostAuthMessageResponse { response })
            }
            GreetdCommand::StartSession { cmd, env } => {
                (SessionStage::Starting, GreetdRequest::StartSession { cmd, env })
            }
            GreetdCommand::CancelSession => {
                (SessionStage::Canceling, GreetdRequest::CancelSession)
            }
        };
        match roundtrip(&mut stream, &req) {
            Ok(GreetdResponse::Success) => match stage {
                SessionStage::Starting => {
                    let _ = evt_tx.send(GreetdEvent::SessionStarted);
                    break;
                }
                SessionStage::Canceling => {}
                SessionStage::Creating => {
                    let _ = evt_tx.send(GreetdEvent::SessionCreated);
                    let _ = evt_tx.send(GreetdEvent::AuthSuccess);
                }
                SessionStage::Authenticating => {
                    let _ = evt_tx.send(GreetdEvent::AuthSuccess);
                }
            },
            Ok(GreetdResponse::AuthMessage {
                auth_message_type,
                auth_message,
            }) => match auth_message_type {
                AuthMessageType::Secret => {
                    let _ = evt_tx.send(GreetdEvent::AuthPrompt {
                        secret: true,
                        message: auth_message,
                    });
                }
                AuthMessageType::Visible => {
                    let _ = evt_tx.send(GreetdEvent::AuthPrompt {
                        secret: false,
                        message: auth_message,
                    });
                }
                AuthMessageType::Info => {
                    let _ = evt_tx.send(GreetdEvent::AuthInfo {
                        message: auth_message,
                        is_error: false,
                    });
                    let _ = roundtrip(
                        &mut stream,
                        &GreetdRequest::PostAuthMessageResponse { response: None },
                    );
                }
                AuthMessageType::Error => {
                    let _ = evt_tx.send(GreetdEvent::AuthInfo {
                        message: auth_message,
                        is_error: true,
                    });
                    let _ = roundtrip(
                        &mut stream,
                        &GreetdRequest::PostAuthMessageResponse { response: None },
                    );
                }
            },
            Ok(GreetdResponse::Error {
                error_type,
                description,
            }) => match error_type {
                GreetdErrorType::AuthError => {
                    let _ = evt_tx.send(GreetdEvent::AuthFailed {
                        message: if description.trim().is_empty() {
                            "Incorrect password".to_owned()
                        } else {
                            description
                        },
                    });
                }
                GreetdErrorType::Error => {
                    let _ = evt_tx.send(GreetdEvent::Error {
                        message: if description.trim().is_empty() {
                            "greetd returned an error".to_owned()
                        } else {
                            description
                        },
                    });
                }
            },
            Err(message) => {
                let _ = evt_tx.send(GreetdEvent::Disconnected { message });
                break;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionStage {
    Creating,
    Authenticating,
    Starting,
    Canceling,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_greetd_json_over_unix_socket() {
        let (mut server, mut client) = UnixStream::pair().unwrap();
        let handle = thread::spawn(move || {
            let mut len_buf = [0u8; 4];
            server.read_exact(&mut len_buf).unwrap();
            let len = u32::from_le_bytes(len_buf) as usize;
            let mut body = vec![0u8; len];
            server.read_exact(&mut body).unwrap();
            let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(val["type"], "create_session");
            assert_eq!(val["username"], "miles");
            let reply = br#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password:"}"#;
            server.write_all(&(reply.len() as u32).to_le_bytes()).unwrap();
            server.write_all(reply).unwrap();
        });
        let resp = roundtrip(
            &mut client,
            &GreetdRequest::CreateSession {
                username: "miles".to_owned(),
            },
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(
            resp,
            GreetdResponse::AuthMessage {
                auth_message_type: AuthMessageType::Secret,
                auth_message: "Password:".to_owned(),
            }
        );
    }
}
