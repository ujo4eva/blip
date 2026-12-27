//! Send or remove one reaction from the command line, to verify M5's reaction
//! wire format against a real phone before wiring UI (M5 spec, risk 1).
//!
//! Drives the real core through `SignalCore` and `Command::SendReaction`, the
//! exact path the app uses.
//!
//! ```text
//! cargo run -p blip-core --example send_reaction                             # list chats
//! cargo run -p blip-core --example send_reaction -- "Note to Self"           # list recent messages
//! cargo run -p blip-core --example send_reaction -- "Note to Self" latest 👍 # react to newest message
//! cargo run -p blip-core --example send_reaction -- "Note to Self" <id> ❤️   # react to specific id
//! cargo run -p blip-core --example send_reaction -- "Note to Self" <id> --remove
//! ```

use std::env;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use blip_core::model::{Chat, Message, Thread};
use blip_core::{Command, Event, SignalCore};

const SYNC_TIMEOUT: Duration = Duration::from_secs(120);
const SEND_TIMEOUT: Duration = Duration::from_secs(60);

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let target_chat = args.first().cloned();
    let target_msg = args.get(1).cloned();
    let emoji_arg = args.get(2).cloned();

    if target_msg.is_some() && emoji_arg.is_none() {
        bail!("usage: send_reaction <chat title> <message_id|latest> <emoji|--remove>");
    }

    let core = SignalCore::spawn().map_err(|e| anyhow!("core: {e}"))?;
    let (chats, messages) = wait_for_sync(&core)?;

    let Some(query) = target_chat else {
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

    let chat = find_chat(&chats, &query)?;
    let thread_messages: Vec<&Message> = messages
        .iter()
        .filter(|m| m.thread == chat.thread)
        .collect();

    let (Some(msg_arg), Some(emoji_arg)) = (target_msg, emoji_arg) else {
        println!(
            "recent messages in \"{}\" (pass an id or \"latest\" plus an emoji or --remove):",
            chat.title
        );
        for m in thread_messages.iter().rev().take(10).rev() {
            let who = if m.outgoing {
                "you"
            } else {
                m.sender_name.as_deref().unwrap_or("them")
            };
            let preview = if !m.body.is_empty() {
                m.body.replace('\n', " ")
            } else if !m.attachments.is_empty() {
                format!("[{} attachment(s)]", m.attachments.len())
            } else {
                "(empty)".into()
            };
            println!("  {} | {:>12} | {}", m.id, who, preview);
        }
        return shut_down(core);
    };

    let target_message_id = if msg_arg == "latest" {
        thread_messages
            .last()
            .map(|m| m.id)
            .ok_or_else(|| anyhow!("no stored messages in \"{}\"", chat.title))?
    } else {
        msg_arg
            .parse::<u64>()
            .map_err(|_| anyhow!("invalid message id: {msg_arg:?}"))?
    };

    let emoji = if emoji_arg == "--remove" {
        String::new()
    } else {
        emoji_arg
    };

    if emoji.is_empty() {
        println!(
            "removing reaction on {} in \"{}\"...",
            target_message_id, chat.title
        );
    } else {
        println!(
            "reacting with {} on {} in \"{}\"...",
            emoji, target_message_id, chat.title
        );
    }

    core.commands
        .send(Command::SendReaction {
            thread: chat.thread.clone(),
            target_message_id,
            emoji,
        })
        .map_err(|_| anyhow!("core thread exited"))?;

    wait_for_reaction_echo(&core, &chat.thread, target_message_id)?;
    println!("now check the phone: the reaction change should appear on that message.");
    shut_down(core)
}

fn wait_for_sync(core: &SignalCore) -> Result<(Vec<Chat>, Vec<Message>)> {
    let deadline = Instant::now() + SYNC_TIMEOUT;
    let mut chats = Vec::new();
    let mut messages = Vec::new();
    println!("connecting...");
    loop {
        match next_event(core, deadline)? {
            Event::Linked { phone, .. } => println!("linked as {phone}"),
            Event::Chats(list) => chats = list,
            Event::Message(m) => messages.push(m),
            Event::Synced => return Ok((chats, messages)),
            Event::Unlinked(e) => bail!("session: {e}"),
            Event::Reconnecting(e) => eprintln!("(core reconnecting) {e}"),
            Event::Error(e) if e.starts_with("session:") => bail!("{e}"),
            Event::Error(e) => eprintln!("(core) {e}"),
            _ => {}
        }
    }
}

fn wait_for_reaction_echo(
    core: &SignalCore,
    thread: &Thread,
    target_message_id: u64,
) -> Result<()> {
    let deadline = Instant::now() + SEND_TIMEOUT;
    loop {
        match next_event(core, deadline)? {
            Event::Reaction {
                thread: t,
                target_message_id: id,
                emoji,
                remove,
                outgoing: true,
                ..
            } if &t == thread && id == target_message_id => {
                if remove {
                    println!("removed reaction ({emoji}) on {id}");
                } else {
                    println!("sent reaction {emoji} on {id}");
                }
                return Ok(());
            }
            Event::ReactionFailed { error, .. } => bail!("{error}"),
            Event::Error(e) if e.starts_with("send reaction:") => bail!("{e}"),
            Event::Error(e) => eprintln!("(core) {e}"),
            _ => {}
        }
    }
}

fn next_event(core: &SignalCore, deadline: Instant) -> Result<Event> {
    let left = deadline.saturating_duration_since(Instant::now());
    match core.events.recv_timeout(left) {
        Ok(event) => Ok(event),
        Err(RecvTimeoutError::Timeout) => bail!("timed out"),
        Err(RecvTimeoutError::Disconnected) => bail!("core thread exited"),
    }
}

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
