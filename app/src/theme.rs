//! Color palettes, Omarchy theme integration, and typography setup.
//!
//! blip ships its own dark and light palettes (cool slate surfaces with a
//! cobalt-indigo accent) and, in [`ThemeMode::Auto`], automatically follows
//! the live Omarchy desktop theme (`colors.toml`) when present, hot-reloading
//! whenever the file changes on disk.
//!
//! Pure parsing and color-math helpers are unit-tested below without an egui
//! runtime.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
};

/// Named font family for semibold/bold headings, chat titles, and sender names.
/// Falls back cleanly to proportional when no bold face is found on disk.
pub const FONT_BOLD: &str = "bold";

/// How often [`ThemeState::poll`] checks Omarchy's `colors.toml` mtime.
const OMARCHY_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// User-selectable theme mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    /// Follow live Omarchy `colors.toml` if present; otherwise follow OS theme.
    #[default]
    Auto,
    /// Built-in blip dark palette.
    Dark,
    /// Built-in blip light palette.
    Light,
}

impl ThemeMode {
    pub fn cycle(self) -> Self {
        match self {
            ThemeMode::Auto => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Auto,
        }
    }

    pub fn label(self, omarchy_active: bool) -> &'static str {
        match self {
            ThemeMode::Auto if omarchy_active => "Theme: Omarchy (click to switch)",
            ThemeMode::Auto => "Theme: Auto (click to switch)",
            ThemeMode::Dark => "Theme: Dark (click to switch)",
            ThemeMode::Light => "Theme: Light (click to switch)",
        }
    }
}

/// Complete color palette for every surface, text level, bubble, and accent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    /// Deepest window chrome.
    pub window: Color32,
    /// Sidebar, conversation header, and inspector panel background.
    pub panel: Color32,
    /// Conversation transcript canvas behind message bubbles.
    pub chat: Color32,
    /// Raised interactive surfaces: search pill, composer pill, cards, chips.
    pub surface: Color32,
    /// Hover fill for list rows and buttons.
    pub surface_hover: Color32,
    /// Selected chat row / pressed fill.
    pub surface_active: Color32,
    /// Hairline borders and panel dividers.
    pub outline: Color32,
    /// Popovers, quick-react bar, and tooltips.
    pub overlay: Color32,
    /// Subtle drop shadow tint.
    pub shadow: Color32,
    /// Primary readable text.
    pub text: Color32,
    /// Secondary text: previews, subtitles, file sizes.
    pub secondary: Color32,
    /// Subtle metadata: timestamps, placeholders, hints.
    pub dim: Color32,
    /// Primary interactive accent (unread badges, active filter, send button).
    pub accent: Color32,
    pub accent_hover: Color32,
    /// High-contrast foreground drawn on top of [`Self::accent`].
    pub on_accent: Color32,
    /// Incoming message bubble surface.
    pub bubble_in: Color32,
    /// Outgoing message bubble surface.
    pub bubble_out: Color32,
    /// Primary text inside outgoing bubbles.
    pub bubble_out_text: Color32,
    /// Read-receipt double checkmark tint.
    pub read: Color32,
    /// Connected / synced status dot.
    pub success: Color32,
    /// Connecting / pending status dot.
    pub warning: Color32,
    /// Error status dot / destructive hover.
    pub danger: Color32,
    /// Hyperlink text tint.
    pub link: Color32,
    /// Harmonious palette for deterministic avatar discs and group sender names.
    pub sender_palette: [Color32; 8],
}

impl Palette {
    /// Built-in dark palette: calm cool-slate surfaces with cobalt-indigo accent.
    pub fn dark() -> Self {
        Self {
            dark: true,
            window: Color32::from_rgb(0x0e, 0x11, 0x17),
            panel: Color32::from_rgb(0x14, 0x18, 0x20),
            chat: Color32::from_rgb(0x0e, 0x11, 0x17),
            surface: Color32::from_rgb(0x1d, 0x23, 0x2f),
            surface_hover: Color32::from_rgb(0x25, 0x2d, 0x3b),
            surface_active: Color32::from_rgb(0x2b, 0x35, 0x46),
            outline: Color32::from_rgb(0x28, 0x30, 0x3e),
            overlay: Color32::from_rgb(0x1f, 0x26, 0x33),
            shadow: Color32::from_black_alpha(120),
            text: Color32::from_rgb(0xea, 0xee, 0xf5),
            secondary: Color32::from_rgb(0x9a, 0xa5, 0xb8),
            dim: Color32::from_rgb(0x7c, 0x87, 0x9b),
            accent: Color32::from_rgb(0x52, 0x8b, 0xff),
            accent_hover: Color32::from_rgb(0x6c, 0x9e, 0xff),
            on_accent: Color32::from_rgb(0xff, 0xff, 0xff),
            bubble_in: Color32::from_rgb(0x1b, 0x21, 0x2c),
            bubble_out: Color32::from_rgb(0x1f, 0x3b, 0x6b),
            bubble_out_text: Color32::from_rgb(0xf2, 0xf6, 0xff),
            read: Color32::from_rgb(0x63, 0xc7, 0xff),
            success: Color32::from_rgb(0x4a, 0xc9, 0x7e),
            warning: Color32::from_rgb(0xf2, 0xb8, 0x4b),
            danger: Color32::from_rgb(0xf1, 0x65, 0x72),
            link: Color32::from_rgb(0x7c, 0xb3, 0xff),
            sender_palette: [
                Color32::from_rgb(0x6b, 0xa3, 0xff), // cobalt
                Color32::from_rgb(0x56, 0xc8, 0xa8), // teal
                Color32::from_rgb(0xe8, 0x96, 0x63), // amber
                Color32::from_rgb(0xd4, 0x82, 0xdf), // orchid
                Color32::from_rgb(0x88, 0xc7, 0x6b), // sage
                Color32::from_rgb(0xf0, 0x7b, 0x8b), // rose
                Color32::from_rgb(0x63, 0xc5, 0xda), // sky
                Color32::from_rgb(0xe3, 0xb8, 0x5c), // gold
            ],
        }
    }

    /// Built-in light palette: crisp neutral surfaces with deep cobalt accent.
    pub fn light() -> Self {
        Self {
            dark: false,
            window: Color32::from_rgb(0xf2, 0xf4, 0xf8),
            panel: Color32::from_rgb(0xff, 0xff, 0xff),
            chat: Color32::from_rgb(0xf4, 0xf6, 0xfa),
            surface: Color32::from_rgb(0xec, 0xef, 0xf5),
            surface_hover: Color32::from_rgb(0xe3, 0xe8, 0xf1),
            surface_active: Color32::from_rgb(0xda, 0xe3, 0xf3),
            outline: Color32::from_rgb(0xdc, 0xe2, 0xec),
            overlay: Color32::from_rgb(0xff, 0xff, 0xff),
            shadow: Color32::from_black_alpha(28),
            text: Color32::from_rgb(0x16, 0x1b, 0x24),
            secondary: Color32::from_rgb(0x57, 0x62, 0x75),
            dim: Color32::from_rgb(0x73, 0x7e, 0x91),
            accent: Color32::from_rgb(0x2d, 0x6c, 0xdf),
            accent_hover: Color32::from_rgb(0x23, 0x5a, 0xc2),
            on_accent: Color32::from_rgb(0xff, 0xff, 0xff),
            bubble_in: Color32::from_rgb(0xff, 0xff, 0xff),
            bubble_out: Color32::from_rgb(0xdc, 0xe8, 0xff),
            bubble_out_text: Color32::from_rgb(0x14, 0x20, 0x38),
            read: Color32::from_rgb(0x1d, 0x7a, 0xd9),
            success: Color32::from_rgb(0x21, 0x96, 0x53),
            warning: Color32::from_rgb(0xc7, 0x82, 0x16),
            danger: Color32::from_rgb(0xd1, 0x3b, 0x4b),
            link: Color32::from_rgb(0x1e, 0x5c, 0xc8),
            sender_palette: [
                Color32::from_rgb(0x29, 0x62, 0xc9), // cobalt
                Color32::from_rgb(0x16, 0x83, 0x6b), // teal
                Color32::from_rgb(0xbf, 0x5d, 0x22), // terracotta
                Color32::from_rgb(0x8e, 0x3e, 0xa8), // plum
                Color32::from_rgb(0x3f, 0x7f, 0x2a), // forest
                Color32::from_rgb(0xc2, 0x3a, 0x56), // crimson
                Color32::from_rgb(0x18, 0x79, 0x99), // ocean
                Color32::from_rgb(0x9e, 0x6f, 0x14), // ochre
            ],
        }
    }

    /// Derive a full layered palette from Omarchy's `colors.toml` fields.
    pub fn from_omarchy(colors: &HashMap<String, String>) -> Option<Self> {
        let bg = colors.get("background").and_then(|s| parse_hex_color(s))?;
        let fg = colors.get("foreground").and_then(|s| parse_hex_color(s))?;
        let dark = match colors.get("mode").map(|s| s.as_str()) {
            Some("dark") => true,
            Some("light") => false,
            _ => relative_luminance(bg) < 0.45,
        };
        let accent = colors
            .get("accent")
            .or_else(|| colors.get("blue"))
            .or_else(|| colors.get("color4"))
            .and_then(|s| parse_hex_color(s))
            .unwrap_or(if dark {
                Self::dark().accent
            } else {
                Self::light().accent
            });

        let dark_bg = colors
            .get("dark_background")
            .and_then(|s| parse_hex_color(s));
        let lighter_bg = colors
            .get("lighter_background")
            .and_then(|s| parse_hex_color(s));
        let selection = colors.get("selection").and_then(|s| parse_hex_color(s));

        let window =
            dark_bg.unwrap_or_else(|| mix(bg, Color32::BLACK, if dark { 0.14 } else { 0.04 }));
        let panel = if dark {
            mix(window, bg, 0.55)
        } else {
            mix(bg, Color32::WHITE, 0.35)
        };
        let chat = if dark { mix(window, bg, 0.35) } else { bg };
        let surface = lighter_bg.unwrap_or_else(|| mix(bg, fg, if dark { 0.10 } else { 0.06 }));
        let surface_hover = mix(surface, fg, if dark { 0.08 } else { 0.06 });
        let surface_active =
            selection.unwrap_or_else(|| mix(surface, accent, if dark { 0.22 } else { 0.16 }));
        let outline = mix(bg, fg, if dark { 0.18 } else { 0.14 });
        let overlay = mix(panel, fg, if dark { 0.08 } else { 0.03 });

        let secondary = colors
            .get("light_foreground")
            .and_then(|s| parse_hex_color(s))
            .filter(|_| dark)
            .unwrap_or_else(|| mix(bg, fg, 0.68));
        let dim = mix(bg, fg, 0.48);

        let bubble_in = if dark {
            mix(bg, fg, 0.09)
        } else {
            mix(bg, Color32::WHITE, 0.72)
        };
        let bubble_out = if dark {
            mix(bg, accent, 0.30)
        } else {
            mix(bg, accent, 0.18)
        };
        let bubble_out_text = if relative_luminance(bubble_out) < 0.45 {
            mix(fg, Color32::WHITE, 0.35)
        } else {
            mix(fg, Color32::BLACK, 0.20)
        };

        let on_accent = if relative_luminance(accent) > 0.42 {
            Color32::from_rgb(0x11, 0x13, 0x18)
        } else {
            Color32::WHITE
        };

        let pick = |names: &[&str], fallback: Color32| {
            names
                .iter()
                .find_map(|k| colors.get(*k).and_then(|v| parse_hex_color(v)))
                .unwrap_or(fallback)
        };

        let red = pick(&["red", "bright_red", "color1"], Self::dark().danger);
        let orange = pick(
            &["orange", "yellow", "color3"],
            Color32::from_rgb(0xe1, 0x87, 0x5c),
        );
        let yellow = pick(
            &["yellow", "bright_yellow", "color11"],
            Self::dark().warning,
        );
        let green = pick(&["green", "bright_green", "color2"], Self::dark().success);
        let cyan = pick(
            &["cyan", "bright_cyan", "color6"],
            Color32::from_rgb(0x63, 0xc5, 0xda),
        );
        let blue = pick(&["blue", "bright_blue", "color4"], accent);
        let magenta = pick(
            &["magenta", "bright_magenta", "color5"],
            Color32::from_rgb(0xd3, 0x86, 0x9b),
        );

        Some(Self {
            dark,
            window,
            panel,
            chat,
            surface,
            surface_hover,
            surface_active,
            outline,
            overlay,
            shadow: Color32::from_black_alpha(if dark { 120 } else { 28 }),
            text: fg,
            secondary,
            dim,
            accent,
            accent_hover: mix(accent, fg, 0.16),
            on_accent,
            bubble_in,
            bubble_out,
            bubble_out_text,
            read: blue,
            success: green,
            warning: yellow,
            danger: red,
            link: accent,
            sender_palette: [accent, green, orange, magenta, cyan, red, blue, yellow],
        })
    }

    /// Apply this palette to egui's global [`egui::Style`] and [`egui::Visuals`].
    pub fn apply(&self, ctx: &egui::Context) {
        let mut visuals = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };

        visuals.dark_mode = self.dark;
        visuals.override_text_color = Some(self.text);
        visuals.panel_fill = self.panel;
        visuals.window_fill = self.overlay;
        visuals.extreme_bg_color = self.surface;
        visuals.faint_bg_color = self.surface;
        visuals.code_bg_color = self.surface;
        visuals.hyperlink_color = self.link;
        visuals.warn_fg_color = self.warning;
        visuals.error_fg_color = self.danger;

        visuals.window_corner_radius = CornerRadius::same(12);
        visuals.window_stroke = Stroke::new(1.0_f32, self.outline);
        visuals.menu_corner_radius = CornerRadius::same(10);
        visuals.popup_shadow = egui::epaint::Shadow {
            offset: [0, 4],
            blur: 14,
            spread: 0,
            color: self.shadow,
        };
        visuals.window_shadow = visuals.popup_shadow;

        visuals.selection.bg_fill = self
            .accent
            .gamma_multiply(if self.dark { 0.35 } else { 0.25 });
        visuals.selection.stroke = Stroke::new(1.0_f32, self.accent);

        visuals.widgets.noninteractive.bg_fill = self.panel;
        visuals.widgets.noninteractive.weak_bg_fill = self.panel;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.outline);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

        visuals.widgets.inactive.bg_fill = self.surface;
        visuals.widgets.inactive.weak_bg_fill = self.surface;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, self.outline);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

        visuals.widgets.hovered.bg_fill = self.surface_hover;
        visuals.widgets.hovered.weak_bg_fill = self.surface_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.outline);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
        visuals.widgets.hovered.expansion = 0.0;

        visuals.widgets.active.bg_fill = self.surface_active;
        visuals.widgets.active.weak_bg_fill = self.surface_active;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.active.corner_radius = CornerRadius::same(8);
        visuals.widgets.active.expansion = 0.0;

        visuals.widgets.open.bg_fill = self.surface_active;
        visuals.widgets.open.weak_bg_fill = self.surface_active;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, self.outline);
        visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.open.corner_radius = CornerRadius::same(8);

        let mut style = (*ctx.style()).clone();
        style.visuals = visuals;
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.scroll = egui::style::ScrollStyle::floating();
        style.interaction.tooltip_delay = 0.35;

        style.text_styles = [
            (
                TextStyle::Small,
                FontId::new(11.5, FontFamily::Proportional),
            ),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(13.5, FontFamily::Proportional),
            ),
            (
                TextStyle::Heading,
                FontId::new(19.0, FontFamily::Name(FONT_BOLD.into())),
            ),
            (
                TextStyle::Monospace,
                FontId::new(13.0, FontFamily::Monospace),
            ),
        ]
        .into();

        ctx.set_style(style);
    }
}

/// Manages the active [`Palette`], user theme mode, and live Omarchy watching.
pub struct ThemeState {
    pub mode: ThemeMode,
    pub palette: Palette,
    pub omarchy_active: bool,
    omarchy_mtime: Option<SystemTime>,
    last_system_dark: Option<bool>,
    last_check: Instant,
}

impl ThemeState {
    pub fn init(ctx: &egui::Context) -> Self {
        install_fonts(ctx);
        let mut state = Self {
            mode: ThemeMode::Auto,
            palette: Palette::dark(),
            omarchy_active: false,
            omarchy_mtime: None,
            last_system_dark: None,
            last_check: Instant::now() - OMARCHY_POLL_INTERVAL,
        };
        state.refresh(ctx, true);
        state
    }

    #[cfg(test)]
    pub fn for_test() -> Self {
        Self {
            mode: ThemeMode::Dark,
            palette: Palette::dark(),
            omarchy_active: false,
            omarchy_mtime: None,
            last_system_dark: None,
            last_check: Instant::now(),
        }
    }

    /// Cycle through `Auto -> Dark -> Light -> Auto` and apply immediately.
    pub fn cycle(&mut self, ctx: &egui::Context) {
        self.mode = self.mode.cycle();
        self.refresh(ctx, true);
    }

    /// Periodically check whether Omarchy's active theme file or OS theme changed.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.mode != ThemeMode::Auto {
            return;
        }
        if self.last_check.elapsed() < OMARCHY_POLL_INTERVAL {
            return;
        }
        self.refresh(ctx, false);
    }

    fn refresh(&mut self, ctx: &egui::Context, force: bool) {
        self.last_check = Instant::now();
        let next = match self.mode {
            ThemeMode::Dark => {
                self.omarchy_active = false;
                self.omarchy_mtime = None;
                self.last_system_dark = None;
                Some(Palette::dark())
            }
            ThemeMode::Light => {
                self.omarchy_active = false;
                self.omarchy_mtime = None;
                self.last_system_dark = None;
                Some(Palette::light())
            }
            ThemeMode::Auto => {
                let path = find_omarchy_colors_file();
                let mtime = path
                    .as_deref()
                    .and_then(|p| std::fs::metadata(p).ok())
                    .and_then(|m| m.modified().ok());
                let system_dark = ctx
                    .input(|i| i.raw.system_theme)
                    .map(|t| t == egui::Theme::Dark)
                    .unwrap_or(true);
                if !force
                    && auto_theme_unchanged(
                        self.omarchy_active,
                        self.omarchy_mtime,
                        self.last_system_dark,
                        path.is_some(),
                        mtime,
                        system_dark,
                    )
                {
                    return;
                }
                self.omarchy_mtime = mtime;
                self.last_system_dark = Some(system_dark);
                if let Some(palette) = path.as_deref().and_then(load_omarchy_palette) {
                    self.omarchy_active = true;
                    Some(palette)
                } else {
                    self.omarchy_active = false;
                    Some(if system_dark {
                        Palette::dark()
                    } else {
                        Palette::light()
                    })
                }
            }
        };

        if let Some(palette) = next {
            if force || palette != self.palette {
                self.palette = palette;
                self.palette.apply(ctx);
            }
        }
    }
}

/// Whether `ThemeMode::Auto` has no Omarchy or OS Light/Dark change to apply.
fn auto_theme_unchanged(
    omarchy_active: bool,
    omarchy_mtime: Option<SystemTime>,
    last_system_dark: Option<bool>,
    next_omarchy_present: bool,
    next_mtime: Option<SystemTime>,
    next_system_dark: bool,
) -> bool {
    omarchy_active == next_omarchy_present
        && omarchy_mtime == next_mtime
        && (omarchy_active || last_system_dark == Some(next_system_dark))
}

/// Helper for bold text using the registered [`FONT_BOLD`] family.
pub fn bold_text(text: impl Into<String>, size: f32, color: Color32) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::new(size, FontFamily::Name(FONT_BOLD.into())))
        .color(color)
}

/// Install crisp system sans-serif regular and bold faces while keeping egui's
/// bundled emoji fallback fonts intact.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let regular_candidates = [
        "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
        "/usr/share/fonts/inter/Inter-Regular.ttf",
        "/usr/share/fonts/TTF/Inter-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/Roboto-Regular.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/HelveticaNeue.ttc",
        "C:\\Windows\\Fonts\\segoeui.ttf",
    ];
    let bold_candidates = [
        "/usr/share/fonts/inter/Inter-SemiBold.ttf",
        "/usr/share/fonts/TTF/Inter-SemiBold.ttf",
        "/usr/share/fonts/noto/NotoSans-Medium.ttf",
        "/usr/share/fonts/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/TTF/Roboto-Bold.ttf",
        "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "C:\\Windows\\Fonts\\segoeuib.ttf",
    ];

    if let Some(bytes) = first_existing_file(&regular_candidates) {
        fonts
            .font_data
            .insert("ui_regular".into(), FontData::from_owned(bytes).into());
        if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
            list.insert(0, "ui_regular".into());
        }
    }

    let mut bold_chain = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some(bytes) = first_existing_file(&bold_candidates) {
        fonts
            .font_data
            .insert("ui_bold".into(), FontData::from_owned(bytes).into());
        bold_chain.insert(0, "ui_bold".into());
    }
    fonts
        .families
        .insert(FontFamily::Name(FONT_BOLD.into()), bold_chain);

    ctx.set_fonts(fonts);
}

fn first_existing_file(paths: &[&str]) -> Option<Vec<u8>> {
    paths.iter().find_map(|path| std::fs::read(path).ok())
}

/// Locate Omarchy's active `colors.toml` across current and legacy state paths.
pub fn find_omarchy_colors_file() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(state_home) = std::env::var("XDG_STATE_HOME") {
        if !state_home.is_empty() {
            candidates.push(PathBuf::from(state_home).join("omarchy/current/theme/colors.toml"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            let home = PathBuf::from(home);
            candidates.push(home.join(".local/state/omarchy/current/theme/colors.toml"));
            candidates.push(home.join(".config/omarchy/current/theme/colors.toml"));
        }
    }
    if let Ok(config_home) = std::env::var("XDG_CONFIG_HOME") {
        if !config_home.is_empty() {
            candidates.push(PathBuf::from(config_home).join("omarchy/current/theme/colors.toml"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn load_omarchy_palette(path: &Path) -> Option<Palette> {
    let contents = std::fs::read_to_string(path).ok()?;
    parse_omarchy_colors_toml(&contents)
}

/// Parse Omarchy's flat `key = "value"` `colors.toml` into a [`Palette`].
pub fn parse_omarchy_colors_toml(contents: &str) -> Option<Palette> {
    let mut map = HashMap::new();
    for raw_line in contents.lines() {
        // Strip comments outside quotes by splitting before any unquoted `#`
        // (hex values live inside `"#rrggbb"`).
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((key, rest)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = rest.trim();
        let parsed = if let Some(after_open) = value.strip_prefix('"') {
            after_open.split_once('"').map(|(v, _)| v.trim())
        } else if let Some(after_open) = value.strip_prefix('\'') {
            after_open.split_once('\'').map(|(v, _)| v.trim())
        } else {
            Some(value.split('#').next().unwrap_or("").trim())
        };
        if let Some(val) = parsed {
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val.to_string());
            }
        }
    }
    Palette::from_omarchy(&map)
}

/// Parse `#RRGGBB` or `RRGGBB` into a [`Color32`].
pub fn parse_hex_color(input: &str) -> Option<Color32> {
    let hex = input.trim().strip_prefix('#').unwrap_or(input.trim());
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}

/// Linearly blend `a` toward `b` by `t` in `[0.0, 1.0]`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| -> u8 {
        ((x as f32) * (1.0 - t) + (y as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        lerp(a.r(), b.r()),
        lerp(a.g(), b.g()),
        lerp(a.b(), b.b()),
        lerp(a.a(), b.a()),
    )
}

/// Approximate relative sRGB luminance in `[0.0, 1.0]`.
pub fn relative_luminance(c: Color32) -> f32 {
    let chan = |v: u8| -> f32 {
        let s = v as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * chan(c.r()) + 0.7152 * chan(c.g()) + 0.0722 * chan(c.b())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_parsing_accepts_valid_and_rejects_malformed() {
        assert_eq!(
            parse_hex_color("#7daea3"),
            Some(Color32::from_rgb(0x7d, 0xae, 0xa3))
        );
        assert_eq!(
            parse_hex_color("282828"),
            Some(Color32::from_rgb(0x28, 0x28, 0x28))
        );
        assert_eq!(parse_hex_color("#fff"), None);
        assert_eq!(parse_hex_color("not-a-color"), None);
    }

    #[test]
    fn mix_interpolates_endpoints_and_midpoint() {
        let a = Color32::from_rgb(0, 0, 0);
        let b = Color32::from_rgb(100, 200, 50);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 0.5), Color32::from_rgb(50, 100, 25));
    }

    #[test]
    fn parses_omarchy_gruvbox_colors_toml() {
        let toml = r##"
# Gruvbox theme
mode = "dark"
accent = "#7daea3"
selection = "#504945"
background = "#282828"
dark_background = "#1e1e1e"
lighter_background = "#3c3836"
foreground = "#d4be98"
red = "#ea6962"
green = "#a9b665"
blue = "#7daea3"
"##;
        let palette = parse_omarchy_colors_toml(toml).expect("valid omarchy theme");
        assert!(palette.dark);
        assert_eq!(palette.accent, Color32::from_rgb(0x7d, 0xae, 0xa3));
        assert_eq!(palette.text, Color32::from_rgb(0xd4, 0xbe, 0x98));
        assert_eq!(palette.window, Color32::from_rgb(0x1e, 0x1e, 0x1e));
        assert_eq!(palette.surface, Color32::from_rgb(0x3c, 0x38, 0x36));
        assert_eq!(palette.surface_active, Color32::from_rgb(0x50, 0x49, 0x45));
    }

    #[test]
    fn infers_light_mode_from_background_when_mode_omitted() {
        let toml = r##"
background = "#fafafa"
foreground = "#1a1a1a"
accent = "#2d6cdf"
"##;
        let palette = parse_omarchy_colors_toml(toml).expect("minimal light theme");
        assert!(!palette.dark);
        assert_eq!(palette.on_accent, Color32::WHITE);
    }

    #[test]
    fn theme_mode_cycles_predictably() {
        assert_eq!(ThemeMode::Auto.cycle(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.cycle(), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.cycle(), ThemeMode::Auto);
    }

    #[test]
    fn auto_theme_detects_os_dark_light_switches_without_omarchy() {
        assert!(auto_theme_unchanged(
            false,
            None,
            Some(true),
            false,
            None,
            true
        ));
        assert!(
            !auto_theme_unchanged(false, None, Some(true), false, None, false),
            "OS flip dark -> light must trigger refresh"
        );
        assert!(
            !auto_theme_unchanged(false, None, None, false, None, true),
            "initial check with no cached system theme must refresh"
        );
        let t1 = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(10));
        let t2 = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(20));
        assert!(auto_theme_unchanged(true, t1, Some(true), true, t1, false));
        assert!(!auto_theme_unchanged(true, t1, Some(true), true, t2, true));
    }
}
