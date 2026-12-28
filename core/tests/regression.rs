//! Regression tests for bugs found while building blip against a real Signal
//! account (M0 - M2).
//!
//! Each test names the bug it pins. If one starts failing, the corresponding
//! live bug is back.

mod common;

use std::{cell::RefCell, rc::Rc, time::Duration};

use blip_core::messages::message_from_content;
use blip_core::model::{MessageStatus, Thread};
use blip_core::run_stream_loop;
use blip_core::{from_thread, to_thread, CORE_STACK_SIZE};

use common::{data_message, sync_sent, typing, OUR_ACI, PEER_ACI};

/// Bug: `from_thread(NoteToSelf, "")` called `ServiceId::parse("")` and then
/// `.expect()`d, panicking the core thread instead of reporting an error.
#[test]
fn from_thread_note_to_self_without_aci_is_an_error() {
    assert_eq!(
        from_thread(&Thread::NoteToSelf, ""),
        Err(blip_core::ThreadError::MissingAci),
    );
}

/// Same panic class, reached with a malformed contact id.
#[test]
fn from_thread_invalid_contact_id_is_an_error() {
    assert_eq!(
        from_thread(&Thread::Contact("not-a-uuid".into()), OUR_ACI),
        Err(blip_core::ThreadError::InvalidServiceId(
            "not-a-uuid".into()
        )),
    );
}

#[test]
fn from_thread_note_to_self_with_unparsable_aci_is_an_error() {
    assert_eq!(
        from_thread(&Thread::NoteToSelf, "not-a-uuid"),
        Err(blip_core::ThreadError::InvalidServiceId(
            "not-a-uuid".into()
        )),
    );
}

#[test]
fn thread_round_trips_through_presage() {
    let contact = Thread::Contact(PEER_ACI.into());
    let presage = from_thread(&contact, OUR_ACI).expect("contact maps");
    assert_eq!(to_thread(&presage, OUR_ACI), contact);

    let group = Thread::Group(std::array::from_fn(|i| i as u8));
    let presage = from_thread(&group, OUR_ACI).expect("group maps");
    assert_eq!(to_thread(&presage, OUR_ACI), group);

    // Note to Self is a contact thread on our own ACI.
    let presage = from_thread(&Thread::NoteToSelf, OUR_ACI).expect("note to self maps");
    assert_eq!(to_thread(&presage, OUR_ACI), Thread::NoteToSelf);
}

#[test]
fn to_thread_maps_a_foreign_thread_without_session_aci() {
    // An empty ACI must not be "equal" to a real contact id.
    let presage = from_thread(&Thread::Contact(PEER_ACI.into()), "").expect("contact maps");
    assert_eq!(to_thread(&presage, ""), Thread::Contact(PEER_ACI.into()));
}

#[test]
fn message_from_content_inbound_is_not_outgoing() {
    let content = data_message(PEER_ACI, OUR_ACI, 1_700_000_000_000, "hi there");
    let message = message_from_content(&content, OUR_ACI, Some("Peer".into()))
        .expect("text message normalizes");

    assert_eq!(message.thread, Thread::Contact(PEER_ACI.into()));
    assert_eq!(message.body, "hi there");
    assert!(!message.outgoing);
    assert_eq!(message.sender_aci.as_deref(), Some(PEER_ACI));
    assert_eq!(message.sender_name.as_deref(), Some("Peer"));
    assert_eq!(message.sent_at, 1_700_000_000_000);
    assert_eq!(message.id, message.sent_at);
    assert_eq!(message.status, None, "inbound messages carry no status");
}

/// Bug: messages sent from *our* primary device arrive as a
/// `SynchronizeMessage::Sent`, which was previously dropped or rendered as
/// inbound. They must read as our own outgoing messages.
#[test]
fn message_from_content_self_sync_is_outgoing_note_to_self() {
    let content = sync_sent(OUR_ACI, 1_700_000_000_001, "sent from phone");
    let message = message_from_content(&content, OUR_ACI, None).expect("self sync normalizes");

    assert!(message.outgoing, "own sends must be outgoing");
    assert_eq!(message.thread, Thread::NoteToSelf);
    assert_eq!(message.body, "sent from phone");
    assert_eq!(message.sender_name, None);
    assert_eq!(
        message.status,
        Some(MessageStatus::Sent),
        "replayed outgoing messages preserve Sent status across restarts"
    );
    assert_eq!(message.sent_at, 1_700_000_000_001);
}

#[test]
fn message_from_content_ignores_non_text_and_empty_bodies() {
    assert!(
        message_from_content(&typing(PEER_ACI, OUR_ACI, 1), OUR_ACI, None).is_none(),
        "typing notifications are not messages"
    );
    assert!(
        message_from_content(&data_message(PEER_ACI, OUR_ACI, 2, ""), OUR_ACI, None).is_none(),
        "empty bodies are not messages"
    );
    assert!(
        message_from_content(&data_message(PEER_ACI, OUR_ACI, 3, "  "), OUR_ACI, None).is_some(),
        "whitespace is still a message"
    );
}

/// Bug: the core thread aborted with `thread 'blip-core' has overflowed its
/// stack` on first run - libsignal's protocol futures need far more than the
/// 2 MB default spawned-thread stack.
#[test]
fn core_stack_size_is_well_above_the_default() {
    let default = 2 * 1024 * 1024;
    assert!(
        CORE_STACK_SIZE > default,
        "core stack ({CORE_STACK_SIZE}) must exceed the {default}-byte default"
    );
    assert_eq!(CORE_STACK_SIZE, 32 * 1024 * 1024);
}

/// Bug: when the websocket dropped, the receive loop returned and the client
/// went permanently deaf while the window kept running.
#[tokio::test(start_paused = true)]
async fn stream_loop_reconnects_after_a_stream_ends() {
    let mut opened = 0;
    let handled = Rc::new(RefCell::new(Vec::new()));
    let mut errors: Vec<String> = Vec::new();

    run_stream_loop(
        || {
            opened += 1;
            let items: Vec<u32> = vec![opened as u32];
            async move { Ok::<_, std::convert::Infallible>(futures::stream::iter(items)) }
        },
        Duration::from_secs(5),
        2,
        |item| {
            let handled = handled.clone();
            async move { handled.borrow_mut().push(item) }
        },
        |e| errors.push(e.to_string()),
    )
    .await;

    assert_eq!(opened, 2, "loop must try a second connection");
    assert_eq!(
        *handled.borrow(),
        vec![1, 2],
        "items from both connections are handled"
    );
    assert_eq!(errors.len(), 2);
    assert!(
        errors.iter().all(|e| e.contains("ended after 1 item")),
        "unexpected logs: {errors:?}"
    );
}

/// The other failure mode: the *factory* itself errors (socket refused, auth
/// rejected). The loop must retry rather than give up.
#[tokio::test(start_paused = true)]
async fn stream_loop_retries_after_a_factory_error() {
    let mut opened = 0;
    let handled = Rc::new(RefCell::new(Vec::new()));
    let mut errors: Vec<String> = Vec::new();

    run_stream_loop(
        || {
            opened += 1;
            async move {
                if opened == 1 {
                    Err("connection refused")
                } else {
                    Ok(futures::stream::iter(vec![7u32]))
                }
            }
        },
        Duration::from_secs(5),
        2,
        |item| {
            let handled = handled.clone();
            async move { handled.borrow_mut().push(item) }
        },
        |e| errors.push(e.to_string()),
    )
    .await;

    assert_eq!(opened, 2, "an error must not end the loop");
    assert_eq!(
        *handled.borrow(),
        vec![7],
        "the retry delivers messages again"
    );
    assert!(
        errors[0].contains("connection refused"),
        "error must be logged: {errors:?}"
    );
}

/// The retry delay is actually awaited (paused clock auto-advances).
#[tokio::test(start_paused = true)]
async fn stream_loop_waits_before_reconnecting() {
    let mut opened = 0;
    let started = tokio::time::Instant::now();

    run_stream_loop(
        || {
            opened += 1;
            async move {
                if opened < 3 {
                    Err("boom")
                } else {
                    Ok(futures::stream::empty::<u32>())
                }
            }
        },
        Duration::from_secs(5),
        3,
        |_| async {},
        |_| {},
    )
    .await;

    assert_eq!(opened, 3);
    // Three attempts, the last one no retry delay after it.
    assert_eq!(started.elapsed(), Duration::from_secs(10));
}

/// Bug: the command loop used `std::sync::mpsc::Receiver::recv()` inside an
/// async task, freezing the whole LocalSet - the UI could never send. Commands
/// must make progress while the (never-ending) stream task is running.
#[tokio::test(start_paused = true)]
async fn commands_progress_while_the_stream_loop_runs() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<u32>();
    let local = tokio::task::LocalSet::new();

    local
        .run_until(async {
            // A stream that never yields and never ends, like the real one.
            let stream_task = local.spawn_local(async {
                run_stream_loop(
                    || async {
                        Ok::<_, std::convert::Infallible>(futures::stream::pending::<u32>())
                    },
                    Duration::from_secs(5),
                    usize::MAX,
                    |_item| async {},
                    |_e| {},
                )
                .await;
            });

            tx.send(42).expect("channel open");
            let command = rx.recv().await.expect("command delivered");
            assert_eq!(command, 42);

            stream_task.abort();
        })
        .await;
}

/// The stream loop and the command loop are on the same LocalSet; both must be
/// driven, i.e. stream items must not starve commands (or vice versa).
#[tokio::test(start_paused = true)]
async fn stream_items_and_commands_interleave() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<u32>();
    let handled = Rc::new(RefCell::new(0usize));
    let local = tokio::task::LocalSet::new();

    local
        .run_until(async {
            let counter = handled.clone();
            let stream_task = local.spawn_local(async move {
                run_stream_loop(
                    || async move {
                        Ok::<_, std::convert::Infallible>(futures::stream::iter(0u32..3))
                    },
                    Duration::from_secs(1),
                    usize::MAX,
                    move |_item| {
                        let counter = counter.clone();
                        async move {
                            *counter.borrow_mut() += 1;
                        }
                    },
                    |_e| {},
                )
                .await;
            });

            let mut commands = 0;
            for expected in 0..3u32 {
                tx.send(expected).expect("channel open");
                assert_eq!(rx.recv().await.expect("command"), expected);
                commands += 1;
                // Let the LocalSet poll the stream task too.
                tokio::task::yield_now().await;
            }
            assert_eq!(commands, 3, "every command was handled");
            assert_eq!(
                *handled.borrow(),
                3,
                "stream items keep flowing alongside commands"
            );

            stream_task.abort();
        })
        .await;
}

/// Bug: `data_dir()` called `env::var("HOME").expect(...)`, panicking on
/// Windows and ignoring `XDG_DATA_HOME` on Linux / Application Support on macOS.
#[test]
fn data_dir_resolves_per_platform_and_returns_error_when_unset() {
    use blip_core::core::{data_dir_for, DataDirPlatform};
    use std::ffi::OsStr;
    use std::path::PathBuf;

    let os = OsStr::new;

    assert_eq!(
        data_dir_for(
            DataDirPlatform::Linux,
            Some(os("/custom/xdg")),
            Some(os("/home/alice")),
            None,
            None,
        ),
        Ok(PathBuf::from("/custom/xdg/blip"))
    );
    assert_eq!(
        data_dir_for(
            DataDirPlatform::Linux,
            Some(os("")),
            Some(os("/home/alice")),
            None,
            None,
        ),
        Ok(PathBuf::from("/home/alice/.local/share/blip")),
        "empty XDG_DATA_HOME falls back to HOME"
    );
    assert!(data_dir_for(DataDirPlatform::Linux, None, None, None, None).is_err());

    assert_eq!(
        data_dir_for(
            DataDirPlatform::MacOs,
            Some(os("/ignored")),
            Some(os("/Users/alice")),
            None,
            None,
        ),
        Ok(PathBuf::from(
            "/Users/alice/Library/Application Support/blip"
        ))
    );
    assert!(data_dir_for(DataDirPlatform::MacOs, None, None, None, None).is_err());

    assert_eq!(
        data_dir_for(
            DataDirPlatform::Windows,
            None,
            None,
            Some(os("C:\\Users\\alice\\AppData\\Local")),
            Some(os("C:\\Users\\alice")),
        ),
        Ok(PathBuf::from("C:\\Users\\alice\\AppData\\Local").join("blip"))
    );
    assert_eq!(
        data_dir_for(
            DataDirPlatform::Windows,
            None,
            None,
            Some(os("")),
            Some(os("C:\\Users\\alice")),
        ),
        Ok(PathBuf::from("C:\\Users\\alice").join("blip"))
    );
    assert!(data_dir_for(DataDirPlatform::Windows, None, None, None, None).is_err());
}

#[test]
fn fallback_sent_message_preserves_body_attachment_and_sent_status() {
    use blip_core::core::fallback_sent_message;
    use blip_core::model::Attachment;

    let thread = Thread::Contact(PEER_ACI.into());
    let att = Attachment {
        content_type: "image/png".into(),
        file_name: Some("photo.png".into()),
        size: Some(42),
        width: None,
        height: None,
        caption: Some("hi".into()),
        digest: Some("ab".repeat(32)),
        local_path: Some("/cache/ab".into()),
        flags: 0,
    };

    let msg = fallback_sent_message(&thread, 1_700_000_000_123, "hi".into(), Some(att.clone()));
    assert_eq!(msg.thread, thread);
    assert_eq!(msg.id, 1_700_000_000_123);
    assert_eq!(msg.sent_at, 1_700_000_000_123);
    assert!(msg.outgoing);
    assert_eq!(msg.status, Some(MessageStatus::Sent));
    assert_eq!(msg.body, "hi");
    assert_eq!(msg.attachments, vec![att]);
}
