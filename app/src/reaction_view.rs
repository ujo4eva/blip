//! Reaction presentation: emoji display normalization, pill grouping, and tooltips.
//!
//! Pure helpers tested below without egui runtime state. `epaint` 0.33 bundles
//! `NotoEmoji-Regular` and `emoji-icon-font`, but its `invisible_char` list
//! omits Unicode variation selectors (`U+FE0E`/`U+FE0F`), which would otherwise
//! draw a tofu box beside emojis like `❤️`. [`display_emoji`] strips variation
//! selectors for screen display while keeping the canonical wire string intact.

use blip_core::Reaction;

/// Signal's default quick-reaction set, sent verbatim on the wire.
pub const QUICK_REACTIONS: &[&str] = &["👍", "❤️", "😂", "😮", "😢", "🙏"];

/// One grouped pill rendered under a message bubble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionPill {
    /// Canonical emoji sent on the wire when toggling this pill.
    pub emoji: String,
    pub count: usize,
    pub reacted_by_us: bool,
    pub tooltip: String,
}

/// Strip Unicode variation selectors (`U+FE0E`/`U+FE0F`) so `epaint` renders
/// emojis cleanly without trailing missing-glyph boxes.
pub fn display_emoji(emoji: &str) -> String {
    emoji
        .chars()
        .filter(|&c| c != '\u{FE0E}' && c != '\u{FE0F}')
        .collect()
}

/// Group per-reactor [`Reaction`]s into display pills in order of first
/// appearance. Emojis that differ only by a variation selector (e.g. `❤️` vs
/// `❤`) merge into one pill.
pub fn group_reactions(reactions: &[Reaction]) -> Vec<ReactionPill> {
    let mut keys: Vec<String> = Vec::new();
    let mut pills: Vec<(String, usize, bool, Vec<String>)> = Vec::new();

    for reaction in reactions {
        let key = display_emoji(&reaction.emoji);
        let reactor = if reaction.outgoing {
            "You".to_string()
        } else {
            reaction
                .reactor_name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| reaction.reactor_aci.chars().take(8).collect())
        };

        if let Some(pos) = keys.iter().position(|k| k == &key) {
            let entry = &mut pills[pos];
            entry.1 += 1;
            entry.2 |= reaction.outgoing;
            entry.3.push(reactor);
        } else {
            keys.push(key);
            pills.push((reaction.emoji.clone(), 1, reaction.outgoing, vec![reactor]));
        }
    }

    pills
        .into_iter()
        .map(|(emoji, count, reacted_by_us, names)| ReactionPill {
            emoji,
            count,
            reacted_by_us,
            tooltip: names.join(", "),
        })
        .collect()
}

/// Text shown inside a reaction pill: just the glyph for a single reactor, or
/// `<glyph> <count>` for multiples.
pub fn pill_label(pill: &ReactionPill) -> String {
    let glyph = display_emoji(&pill.emoji);
    if pill.count > 1 {
        format!("{glyph} {}", pill.count)
    } else {
        glyph
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reaction(emoji: &str, aci: &str, name: Option<&str>, outgoing: bool) -> Reaction {
        Reaction {
            emoji: emoji.into(),
            reactor_aci: aci.into(),
            reactor_name: name.map(Into::into),
            outgoing,
        }
    }

    #[test]
    fn display_emoji_strips_variation_selectors() {
        assert_eq!(display_emoji("❤️"), "❤");
        assert_eq!(display_emoji("👍"), "👍");
        assert_eq!(display_emoji("❤\u{FE0E}"), "❤");
    }

    #[test]
    fn group_reactions_combines_same_emoji_and_preserves_order() {
        let list = vec![
            reaction("👍", "ada-aci", Some("Ada"), false),
            reaction("❤️", "charles-aci", None, false),
            reaction("👍", "self-aci", None, true),
            reaction("❤", "bob-aci", Some("Bob"), false),
        ];

        let pills = group_reactions(&list);
        assert_eq!(
            pills,
            vec![
                ReactionPill {
                    emoji: "👍".into(),
                    count: 2,
                    reacted_by_us: true,
                    tooltip: "Ada, You".into(),
                },
                ReactionPill {
                    emoji: "❤️".into(),
                    count: 2,
                    reacted_by_us: false,
                    tooltip: "charles-, Bob".into(),
                },
            ]
        );
    }

    #[test]
    fn pill_label_hides_count_of_one_and_shows_multiples() {
        let single = ReactionPill {
            emoji: "❤️".into(),
            count: 1,
            reacted_by_us: false,
            tooltip: "Ada".into(),
        };
        assert_eq!(pill_label(&single), "❤");

        let multi = ReactionPill {
            emoji: "👍".into(),
            count: 3,
            reacted_by_us: true,
            tooltip: "Ada, Bob, You".into(),
        };
        assert_eq!(pill_label(&multi), "👍 3");
    }
}
