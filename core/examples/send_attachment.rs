//! Send one attachment from the command line, to verify the M4 send path
//! against a real phone before any UI is built on it (M4 spec, risk 1).
//!
//! It drives the real core through `SignalCore` and `Command::SendAttachment`,
//! the exact path the app will use, rather than calling presage directly.
//!
//! ```text
//! cargo run -p blip-core --example send_attachment                  # list chats
//! cargo run -p blip-core --example send_attachment -- "Note to Self" ~/photo.jpg "a caption"
//! ```
//!
//! The chat is matched by title, case-insensitively (exact match first, then
//! a unique substring). After sending it waits briefly for a delivery or read
//! receipt; group receipts are not reported (see the README).

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};
use std::{env, path::PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use blip_core::model::{Chat, Thread};
use blip_core::{Command, Event, SignalCore};

/// How long to wait for the core to load and drain its queue.
const SYNC_TIMEOUT: Duration = Duration::from_secs(120);
/// How long an upload + send may take (100 MiB on a slow link is minutes).
const SEND_TIMEOUT: Duration = Duration::from_secs(600);
/// How long to wait for the peer's phone to acknowledge the message.
const RECEIPT_TIMEOUT: Duration = Duration::from_secs(60);

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let target = args.first().cloned();
    let path = args.get(1).map(PathBuf::from);
    let caption = args.get(2).cloned();
    if target.is_some() && path.is_none() {
        bail!("usage: send_attachment <chat title> <file> [caption]");
    }
    if let Some(path) = &path {
        // Fail before connecting; the core re-checks size and type itself.
        if !path.is_file() {
            bail!("{} is not a file", path.display());
        }
    }

    let core = SignalCore::spawn().map_err(|e| anyhow!("core: {e}"))?;
    let chats = wait_for_sync(&core)?;

    let (Some(target), Some(path)) = (target, path) else {
        println!("chats (pass a title as the first argument):");
        for chat in &chats {
            println!(
                "  {}{}",
                chat.title,
                if chat.is_group { "  [group]" } else { "" }
            );
        }
        return shut_down(core);
    };

    let chat = find_chat(&chats, &target)?;
    let path = path.canonicalize().context("resolving the file path")?;
    println!("sending {} to \"{}\"...", path.display(), chat.title);
    core.commands
        .send(Command::SendAttachment {
            thread: chat.thread.clone(),
            path,
            caption,
        })
        .map_err(|_| anyhow!("core thread exited"))?;

    let message_id = wait_for_echo(&core, &chat.thread)?;
    if matches!(chat.thread, Thread::Contact(_)) {
        wait_for_receipt(&core, &chat.thread, message_id);
    }
    println!("now check the phone: the attachment should appear and open there.");
    shut_down(core)
}

/// Wait until the core has loaded the session and drained the queue, and
/// return the chat list it bootstrapped.
fn wait_for_sync(core: &SignalCore) -> Result<Vec<Chat>> {
    let deadline = Instant::now() + SYNC_TIMEOUT;
    let mut chats = Vec::new();
    println!("connecting...");
    loop {
        match next_event(core, deadline)? {
            Event::Linked { phone, .. } => println!("linked as {phone}"),
            Event::Chats(list) => chats = list,
            Event::Synced => return Ok(chats),
            Event::Unlinked(e) => bail!("session: {e}"),
            Event::Reconnecting(e) => eprintln!("(core reconnecting) {e}"),
            Event::Error(e) if e.starts_with("session:") => bail!("{e}"),
            Event::Error(e) => eprintln!("(core) {e}"),
            _ => {}
        }
    }
}

/// Wait for our own message to come back from the store; returns its id.
fn wait_for_echo(core: &SignalCore, thread: &Thread) -> Result<u64> {
    let deadline = Instant::now() + SEND_TIMEOUT;
    loop {
        match next_event(core, deadline)? {
            Event::Message(m) if m.outgoing && &m.thread == thread && !m.attachments.is_empty() => {
                let a = &m.attachments[0];
                println!(
                    "sent: id {} | {} | {} | {} bytes | caption {:?}",
                    m.id,
                    a.file_name.as_deref().unwrap_or("(no name)"),
                    a.content_type,
                    a.size.map_or("?".into(), |s| s.to_string()),
                    (!m.body.is_empty()).then_some(&m.body),
                );
                return Ok(m.id);
            }
            Event::SendFailed { error, .. } => bail!("{error}"),
            Event::Error(e) if e.starts_with("send attachment:") => bail!("{e}"),
            Event::Error(e) => eprintln!("(core) {e}"),
            _ => {}
        }
    }
}

/// Report the first delivery/read receipt for `message_id`, if one arrives.
fn wait_for_receipt(core: &SignalCore, thread: &Thread, message_id: u64) {
    println!(
        "waiting up to {}s for a receipt...",
        RECEIPT_TIMEOUT.as_secs()
    );
    let deadline = Instant::now() + RECEIPT_TIMEOUT;
    while let Ok(event) = next_event(core, deadline) {
        if let Event::Status {
            thread: t,
            message_id: id,
            status,
        } = event
        {
            if &t == thread && id == message_id {
                println!("receipt: {status:?}");
                return;
            }
        }
    }
    println!("no receipt yet (the phone may be offline); check it directly.");
}

fn next_event(core: &SignalCore, deadline: Instant) -> Result<Event> {
    let left = deadline.saturating_duration_since(Instant::now());
    match core.events.recv_timeout(left) {
        Ok(event) => Ok(event),
        Err(RecvTimeoutError::Timeout) => bail!("timed out"),
        Err(RecvTimeoutError::Disconnected) => bail!("core thread exited"),
    }
}

/// Match a chat by title: exact (case-insensitive) first, then a unique
/// substring, so "mum" finds "Mum" and an ambiguous query says so.
fn find_chat<'a>(chats: &'a [Chat], query: &str) -> Result<&'a Chat> {
    let q = query.to_lowercase();
    if let Some(chat) = chats.iter().find(|c| c.title.to_lowercase() == q) {
        return Ok(chat);
    }
    let matches: Vec<&Chat> = chats
        .iter()
        .filter(|c| c.title.to_lowercase().contains(&q))
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => bail!("no chat titled \"{query}\"; run with no arguments to list chats"),
        many => bail!(
            "\"{query}\" matches several chats: {}",
            many.iter()
                .map(|c| c.title.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn shut_down(core: SignalCore) -> Result<()> {
    let _ = core.commands.send(Command::ShutDown);
    Ok(())
}
