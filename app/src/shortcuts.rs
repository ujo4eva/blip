//! Keyboard routing that must agree across the sidebar, drawer, and lightbox.
//!
//! These are pure so a single Escape press can be tested without an egui
//! frame. The window consumes the key once and applies the result.

/// Which surface an unmodified Escape dismisses.
///
/// The lightbox sits above everything, followed by an open quick-react bar,
/// then a focused search field, then the group drawer behind them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeTarget {
    Lightbox,
    QuickReact,
    Search,
    GroupDrawer,
}

pub fn escape_target(
    lightbox_open: bool,
    quick_react_open: bool,
    search_focused: bool,
    group_drawer_open: bool,
) -> Option<EscapeTarget> {
    if lightbox_open {
        Some(EscapeTarget::Lightbox)
    } else if quick_react_open {
        Some(EscapeTarget::QuickReact)
    } else if search_focused {
        Some(EscapeTarget::Search)
    } else if group_drawer_open {
        Some(EscapeTarget::GroupDrawer)
    } else {
        None
    }
}

/// Whether the sidebar search field should handle Escape this frame.
///
/// egui's pass setup clears focus on Escape before [`crate`] code runs, so a
/// field that had focus last frame and has none now still owns the key.
/// Focus that moved to another widget does not.
pub fn search_owns_escape(
    focused_is_search: bool,
    focus_is_empty: bool,
    search_had_focus: bool,
) -> bool {
    focused_is_search || (focus_is_empty && search_had_focus)
}

/// Next position in a visible list for Alt+Up (`delta = -1`) or Alt+Down
/// (`delta = +1`).
///
/// `current` is the position in the *visible* list, not the chat-vec index.
/// With nothing selected (or the selection filtered out), Down starts at the
/// top and Up starts at the bottom. The ends clamp instead of wrapping.
pub fn keyboard_nav_index(current: Option<usize>, len: usize, delta: isize) -> Option<usize> {
    if len == 0 || delta == 0 {
        return None;
    }
    let next = match current {
        Some(pos) => {
            let last = len as isize - 1;
            (pos as isize + delta).clamp(0, last) as usize
        }
        None if delta > 0 => 0,
        None => len - 1,
    };
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_dismisses_only_the_topmost_layer() {
        assert_eq!(
            escape_target(true, true, true, true),
            Some(EscapeTarget::Lightbox)
        );
        assert_eq!(
            escape_target(false, true, true, true),
            Some(EscapeTarget::QuickReact)
        );
        assert_eq!(
            escape_target(false, false, true, true),
            Some(EscapeTarget::Search)
        );
        assert_eq!(
            escape_target(false, false, false, true),
            Some(EscapeTarget::GroupDrawer)
        );
        assert_eq!(escape_target(false, false, false, false), None);
    }

    #[test]
    fn search_still_owns_escape_after_egui_clears_focus() {
        assert!(search_owns_escape(true, false, true));
        assert!(
            search_owns_escape(false, true, true),
            "pass setup already unfocused it"
        );
        assert!(!search_owns_escape(false, true, false));
        assert!(
            !search_owns_escape(false, false, true),
            "focus moved elsewhere"
        );
    }

    #[test]
    fn keyboard_nav_clamps_and_starts_from_the_right_end() {
        assert_eq!(keyboard_nav_index(None, 0, 1), None);
        assert_eq!(keyboard_nav_index(Some(1), 4, 0), None);

        assert_eq!(keyboard_nav_index(None, 4, 1), Some(0));
        assert_eq!(keyboard_nav_index(None, 4, -1), Some(3));

        assert_eq!(keyboard_nav_index(Some(1), 4, 1), Some(2));
        assert_eq!(keyboard_nav_index(Some(1), 4, -1), Some(0));
        assert_eq!(keyboard_nav_index(Some(0), 4, -1), Some(0), "no wrap");
        assert_eq!(keyboard_nav_index(Some(3), 4, 1), Some(3), "no wrap");
    }
}
