//! Per-conversation composer state: draft text and one staged attachment.
//!
//! The draft is keyed by [`Thread`] so switching chats cannot send one
//! conversation's text or file into another. Pure, so the rules are tested
//! without an egui frame.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use blip_core::Thread;

/// Text and optional file taken from the composer when the user hits Send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingDraft {
    /// Trimmed caption or message body. Empty when the send is attachment-only.
    pub body: String,
    pub staged: Option<PathBuf>,
}

/// A staged attachment path along with its cached file size so the composer
/// never calls `std::fs::metadata` on every UI frame.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StagedAttachment {
    path: PathBuf,
    size: Option<u64>,
}

/// Drafts and staged files, one of each per thread.
#[derive(Debug, Default)]
pub struct Composer {
    drafts: HashMap<Thread, String>,
    staged: HashMap<Thread, StagedAttachment>,
}

impl Composer {
    /// Mutable draft for `thread`, created empty on first use.
    pub fn draft_mut(&mut self, thread: &Thread) -> &mut String {
        self.drafts.entry(thread.clone()).or_default()
    }

    pub fn staged(&self, thread: &Thread) -> Option<&Path> {
        self.staged.get(thread).map(|s| s.path.as_path())
    }

    pub fn staged_size(&self, thread: &Thread) -> Option<u64> {
        self.staged.get(thread).and_then(|s| s.size)
    }

    /// Stage `path`, caching its byte size once and replacing any file already
    /// waiting on this thread.
    pub fn stage(&mut self, thread: &Thread, path: PathBuf) {
        let size = std::fs::metadata(&path).ok().map(|m| m.len());
        self.stage_with_size(thread, path, size);
    }

    /// Stage `path` with a pre-read file size (avoids a duplicate `stat`).
    pub fn stage_with_size(&mut self, thread: &Thread, path: PathBuf, size: Option<u64>) {
        self.staged
            .insert(thread.clone(), StagedAttachment { path, size });
    }

    pub fn unstage(&mut self, thread: &Thread) {
        self.staged.remove(thread);
    }

    /// Take a sendable draft. `None` when there is nothing but whitespace and
    /// no file; a whitespace-only draft is cleared so the pill doesn't stick.
    ///
    /// The composer is emptied only when a draft is actually returned. Call
    /// [`Self::restore`] if the send cannot be handed to the backend.
    pub fn take(&mut self, thread: &Thread) -> Option<OutgoingDraft> {
        let body = self
            .drafts
            .get(thread)
            .map(|draft| draft.trim().to_string())
            .unwrap_or_default();
        let staged = self.staged.get(thread).map(|s| s.path.clone());
        if body.is_empty() && staged.is_none() {
            if let Some(draft) = self.drafts.get_mut(thread) {
                draft.clear();
            }
            return None;
        }
        if let Some(draft) = self.drafts.get_mut(thread) {
            draft.clear();
        }
        self.staged.remove(thread);
        Some(OutgoingDraft { body, staged })
    }

    /// Put a draft back after the backend rejects it.
    pub fn restore(&mut self, thread: &Thread, outgoing: OutgoingDraft) {
        self.drafts.insert(thread.clone(), outgoing.body);
        if let Some(path) = outgoing.staged {
            self.stage(thread, path);
        }
    }

    /// Put a failed send's text and/or staged file back only into slots the user
    /// has left empty, so an async send failure never clobbers a newer draft.
    pub fn restore_if_empty(&mut self, thread: &Thread, outgoing: OutgoingDraft) {
        if !outgoing.body.is_empty()
            && self
                .drafts
                .get(thread)
                .is_none_or(|existing| existing.trim().is_empty())
        {
            self.drafts.insert(thread.clone(), outgoing.body);
        }
        if let Some(path) = outgoing.staged {
            if !self.staged.contains_key(thread) {
                self.stage(thread, path);
            }
        }
    }
}

/// What pressing Enter in a focused composer should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerEnter {
    /// Submit the non-empty draft or staged attachment.
    Send,
    /// Consume bare Enter on an empty composer so it doesn't insert hidden
    /// blank lines and inflate the input pill.
    Swallow,
    /// Let the text editor handle the modified Enter (e.g. Shift+Enter newline).
    PassThrough,
}

/// Decide how Enter behaves in the composer given modifier state and readiness.
///
/// Any modifier (`Shift`, `Ctrl`, `Alt`, `Cmd`) prevents sending — egui's
/// `consume_key(Modifiers::NONE, Key::Enter)` otherwise matches modified presses.
pub fn composer_enter_action(
    any_modifier: bool,
    has_body: bool,
    has_staged: bool,
) -> ComposerEnter {
    if any_modifier {
        ComposerEnter::PassThrough
    } else if has_body || has_staged {
        ComposerEnter::Send
    } else {
        ComposerEnter::Swallow
    }
}

/// Whether unmodified Enter should send.
#[cfg(test)]
pub fn enter_sends(any_modifier: bool, has_body: bool, has_staged: bool) -> bool {
    composer_enter_action(any_modifier, has_body, has_staged) == ComposerEnter::Send
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(id: &str) -> Thread {
        Thread::Contact(id.into())
    }

    #[test]
    fn drafts_and_staged_files_stay_on_their_thread() {
        let mut composer = Composer::default();
        let ada = contact("ada");
        let charles = contact("charles");

        composer.draft_mut(&ada).push_str("hello ada");
        composer.draft_mut(&charles).push_str("hello charles");
        composer.stage(&ada, PathBuf::from("/tmp/ada.png"));

        assert_eq!(composer.draft_mut(&ada), "hello ada");
        assert_eq!(composer.draft_mut(&charles), "hello charles");
        assert_eq!(composer.staged(&ada), Some(Path::new("/tmp/ada.png")));
        assert_eq!(composer.staged(&charles), None);

        composer.stage(&ada, PathBuf::from("/tmp/replacement.png"));
        assert_eq!(
            composer.staged(&ada),
            Some(Path::new("/tmp/replacement.png"))
        );
        composer.unstage(&ada);
        assert_eq!(composer.staged(&ada), None);
        assert_eq!(composer.draft_mut(&charles), "hello charles");
    }

    #[test]
    fn take_trims_clears_and_restores_only_that_thread() {
        let mut composer = Composer::default();
        let ada = contact("ada");
        let charles = contact("charles");
        composer.draft_mut(&ada).push_str("  hello \n");
        composer.stage(&ada, PathBuf::from("/tmp/a.png"));
        composer.draft_mut(&charles).push_str("stay");

        let taken = composer.take(&ada).expect("sendable");
        assert_eq!(taken.body, "hello");
        assert_eq!(taken.staged.as_deref(), Some(Path::new("/tmp/a.png")));
        assert_eq!(composer.draft_mut(&ada), "");
        assert_eq!(composer.staged(&ada), None);
        assert_eq!(composer.draft_mut(&charles), "stay");

        composer.restore(&ada, taken);
        assert_eq!(composer.draft_mut(&ada), "hello");
        assert_eq!(composer.staged(&ada), Some(Path::new("/tmp/a.png")));
        assert_eq!(composer.draft_mut(&charles), "stay");
    }

    #[test]
    fn whitespace_only_draft_is_cleared_and_not_sent() {
        let mut composer = Composer::default();
        let ada = contact("ada");
        composer.draft_mut(&ada).push_str(" \n\t ");
        assert_eq!(composer.take(&ada), None);
        assert_eq!(composer.draft_mut(&ada), "");
    }

    #[test]
    fn attachment_only_send_keeps_an_empty_caption() {
        let mut composer = Composer::default();
        let ada = contact("ada");
        composer.draft_mut(&ada).push_str("   ");
        composer.stage(&ada, PathBuf::from("/tmp/notes.pdf"));
        let taken = composer.take(&ada).expect("file alone is sendable");
        assert_eq!(taken.body, "");
        assert_eq!(taken.staged.as_deref(), Some(Path::new("/tmp/notes.pdf")));
    }

    #[test]
    fn enter_sends_only_for_a_ready_unshifted_composer() {
        assert!(enter_sends(false, true, false));
        assert!(enter_sends(false, false, true));
        assert!(!enter_sends(true, true, true), "shift+enter is a newline");
        assert!(!enter_sends(false, false, false));

        assert_eq!(
            composer_enter_action(false, true, false),
            ComposerEnter::Send
        );
        assert_eq!(
            composer_enter_action(false, false, false),
            ComposerEnter::Swallow,
            "bare Enter on an empty composer must not insert blank lines"
        );
        assert_eq!(
            composer_enter_action(true, true, false),
            ComposerEnter::PassThrough,
            "modified Enter (Shift/Ctrl/Alt/Cmd) must never submit"
        );
    }

    #[test]
    fn stage_with_size_caches_byte_length() {
        let mut composer = Composer::default();
        let ada = contact("ada");
        composer.stage_with_size(&ada, PathBuf::from("/tmp/fake.bin"), Some(4096));
        assert_eq!(composer.staged(&ada), Some(Path::new("/tmp/fake.bin")));
        assert_eq!(composer.staged_size(&ada), Some(4096));
        composer.unstage(&ada);
        assert_eq!(composer.staged_size(&ada), None);
    }

    #[test]
    fn restore_if_empty_recovers_failed_sends_without_clobbering_new_drafts() {
        let mut composer = Composer::default();
        let ada = contact("ada");
        let failed = OutgoingDraft {
            body: "important message".into(),
            staged: Some(PathBuf::from("/tmp/failed.png")),
        };

        // Empty composer gets both body and staged file back.
        composer.restore_if_empty(&ada, failed.clone());
        assert_eq!(composer.draft_mut(&ada), "important message");
        assert_eq!(composer.staged(&ada), Some(Path::new("/tmp/failed.png")));

        // If the user already typed a new draft or staged another file, keep theirs.
        composer.draft_mut(&ada).clear();
        composer.draft_mut(&ada).push_str("typing something new");
        composer.stage(&ada, PathBuf::from("/tmp/new.pdf"));
        composer.restore_if_empty(&ada, failed);
        assert_eq!(composer.draft_mut(&ada), "typing something new");
        assert_eq!(composer.staged(&ada), Some(Path::new("/tmp/new.pdf")));
    }
}
