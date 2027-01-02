//! Reads an uploaded PDF in a process of its own.
//!
//! A PDF can be built to eat memory or to keep a reader busy for ever. The server starts its
//! own program again as `read-statement` ([`super::command`]), hands it the file, and waits a
//! few seconds. Whatever happens to that process, the server keeps running. It gets no
//! environment, so none of the server's secrets, and the password travels over the pipe with
//! the file, never as an argument.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::time::timeout;

use super::{Statement, StatementBank, StatementError};

/// The argument that makes the server's program read one statement and stop.
pub const COMMAND: &str = "read-statement";
/// Reading takes well under a second, so this is only for files built to be slow.
const READ_TIME: Duration = Duration::from_secs(10);
/// How long an upload waits for the one before it.
const WAIT_TIME: Duration = Duration::from_secs(20);
/// One at a time: the limit on memory counts for the server as a whole.
static TURN: Semaphore = Semaphore::const_new(1);

/// What goes ahead of the PDF on the pipe, as one line of JSON.
#[derive(Serialize, Deserialize)]
pub(super) struct Request {
    pub password: Option<String>,
    pub bank: Option<StatementBank>,
}

/// Read a PDF with the program at `reader`. The outer error is the server's own trouble.
pub async fn read(
    reader: &Path,
    pdf: &[u8],
    password: Option<String>,
    bank: Option<StatementBank>,
) -> io::Result<Result<Vec<Statement>, StatementError>> {
    read_within(READ_TIME, reader, pdf, password, bank).await
}

/// [`read`] with another limit on the time the reader gets.
pub async fn read_within(
    limit: Duration,
    reader: &Path,
    pdf: &[u8],
    password: Option<String>,
    bank: Option<StatementBank>,
) -> io::Result<Result<Vec<Statement>, StatementError>> {
    let Ok(Ok(_turn)) = timeout(WAIT_TIME, TURN.acquire()).await else {
        return Ok(Err(StatementError::Busy));
    };
    let mut child = Command::new(reader)
        .arg(COMMAND)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut head = serde_json::to_vec(&Request { password, bank })?;
    head.push(b'\n');
    let input = child.stdin.take();

    let finished = timeout(limit, async move {
        if let Some(mut input) = input {
            // A reader that gave up early closes the pipe. Its exit says why.
            let _ = async {
                input.write_all(&head).await?;
                input.write_all(pdf).await?;
                input.shutdown().await
            }
            .await;
        }
        child.wait_with_output().await
    })
    .await;

    let Ok(output) = finished else {
        return Ok(Err(StatementError::TooComplex));
    };
    let output = output?;
    if output.status.success() {
        return Ok(serde_json::from_slice(&output.stdout)?);
    }
    // No exit code means it was killed, which is what running into a limit looks like.
    Ok(Err(match output.status.code() {
        Some(_) => StatementError::Damaged,
        None => StatementError::TooComplex,
    }))
}
