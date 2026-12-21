//! Visual design tokens. Every colour and size in the UI comes from here.
//!
//! Colours live in a [`Palette`] so the scheme can change at runtime; the
//! painter carries the active one (`p.theme`). Sizes and text styles are the
//! same in every scheme.

use crate::paint::{Color, hex, hexa, mix};
use crate::text::{FontId, Style};

/// Every colour the UI uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Chat area background.
    pub bg: Color,
    /// The window itself, which everything stands on.
    pub panel: Color,
    /// The sheets beside the conversation: the open agent with its sessions, and the side panel's boxes.
    /// On a dark canvas as the conversation's own; on a light one between it and the window, so that they
    /// do not stand out more than what is read.
    pub sheet: Color,
    /// Raised surfaces: composer, cards, menus.
    pub surface: Color,
    /// Hovered element.
    pub hover: Color,
    /// Selected or pressed element.
    pub active: Color,
    /// Hairline dividers.
    pub border: Color,
    /// Borders of controls and floating surfaces.
    pub border_strong: Color,
    /// Border of the focused input.
    pub border_focus: Color,
    /// Primary text.
    pub text: Color,
    /// Secondary text.
    pub text_muted: Color,
    /// Hints, placeholders and captions.
    pub text_faint: Color,
    /// The single accent colour: what to press, and what needs the user. The theme's own, or in the
    /// colour of the agent looked at ([`Palette::in_color`]).
    pub accent: Color,
    /// The accent for what is small or thin (a caret, a dot, a ring): deep enough to be seen on the canvas.
    pub mark: Color,
    /// Text and icons drawn on the accent colour.
    pub on_accent: Color,
    /// Text selection highlight.
    pub selection: Color,
    /// Errors and destructive actions; lines a diff removes.
    pub danger: Color,
    /// Lines a diff adds; an open pull request.
    pub positive: Color,
    /// A merged pull request.
    pub merged: Color,
    /// Drop shadows under floating surfaces.
    pub shadow: Color,
    /// The light on the top of the canvas, in a theme that has one of its own (its alpha says how much of
    /// it); without one, that of the agent looked at.
    pub light: Color,
    /// Background of code blocks.
    pub code_bg: Color,
    /// Links in replies.
    pub link: Color,
    /// Laid over a picture so text on it stays legible.
    pub scrim: Color,
    /// Text drawn on [`Palette::scrim`].
    pub on_scrim: Color,
    /// Syntax colours: keyword, string, number, comment, function, type.
    pub syntax: [Color; 6],
    /// The colours that tell the parts of a diagram apart (series, slices, lanes), in the order
    /// they are given out: blue, orange, aqua, yellow, magenta, green, violet, red. Neighbours in
    /// this order stay apart for eyes that do not tell red from green (measured as the distance
    /// between neighbours in `OKLab` with protanopia and deuteranopia simulated: 8 or more of 100),
    /// and every one is seen on the theme's canvases (`chart_colours_are_seen` in `diagram.rs`).
    /// Change one only with both measured again.
    pub chart: [Color; 8],
}

impl Palette {
    /// Blends every colour towards `other` by `t` (for theme transitions).
    #[must_use]
    pub fn mix(&self, other: &Self, t: f32) -> Self {
        let m = |a, b| mix(a, b, t);
        Self {
            bg: m(self.bg, other.bg),
            panel: m(self.panel, other.panel),
            sheet: m(self.sheet, other.sheet),
            surface: m(self.surface, other.surface),
            hover: m(self.hover, other.hover),
            active: m(self.active, other.active),
            border: m(self.border, other.border),
            border_strong: m(self.border_strong, other.border_strong),
            border_focus: m(self.border_focus, other.border_focus),
            text: m(self.text, other.text),
            text_muted: m(self.text_muted, other.text_muted),
            text_faint: m(self.text_faint, other.text_faint),
            accent: m(self.accent, other.accent),
            mark: m(self.mark, other.mark),
            on_accent: m(self.on_accent, other.on_accent),
            selection: m(self.selection, other.selection),
            danger: m(self.danger, other.danger),
            positive: m(self.positive, other.positive),
            merged: m(self.merged, other.merged),
            shadow: m(self.shadow, other.shadow),
            light: m(self.light, other.light),
            code_bg: m(self.code_bg, other.code_bg),
            link: m(self.link, other.link),
            scrim: m(self.scrim, other.scrim),
            on_scrim: m(self.on_scrim, other.on_scrim),
            syntax: std::array::from_fn(|i| m(self.syntax[i], other.syntax[i])),
            chart: std::array::from_fn(|i| m(self.chart[i], other.chart[i])),
        }
    }

    /// Whether text is dark on a light background.
    #[must_use]
    pub fn is_light(&self) -> bool {
        self.bg[0] + self.bg[1] + self.bg[2] > 1.5
    }

    /// These colours with the accent in the hue of `color`, an agent's own: as strong whatever the hue, so
    /// that what stands on it reads and a button looks as much a button for every agent.
    #[must_use]
    pub fn in_color(self, color: Color) -> Self {
        let (chroma, hue) = hue(color);
        // An agent in a grey has a grey accent, never a hue made up for it.
        let of = |lightness: f32, most: f32| oklch(lightness, most.min(chroma), hue);
        if self.is_light() {
            Self { accent: of(0.80, 0.125), on_accent: of(0.24, 0.05), mark: of(0.52, 0.14), ..self }
        } else {
            Self { accent: of(0.80, 0.13), on_accent: of(0.20, 0.03), mark: of(0.80, 0.13), ..self }
        }
    }

    /// What stands under the row that is open, on a sheet: the sheet with a breath of the accent.
    #[must_use]
    pub fn current(&self) -> Color {
        mix(self.sheet, self.accent, if self.is_light() { 0.30 } else { 0.17 })
    }

    /// What the user's own messages stand on.
    #[must_use]
    pub fn bubble(&self) -> Color {
        mix(self.surface, self.accent, if self.is_light() { 0.20 } else { 0.14 })
    }
}

/// A diagram's colours on a dark canvas: soft enough to sit among the greys, each still a hue.
const CHART_ON_DARK: [Color; 8] = [
    hex(0x4B8DDA),
    hex(0xD87245),
    hex(0x41A48A),
    hex(0xC89241),
    hex(0xD35F8B),
    hex(0x41A744),
    hex(0x988CDE),
    hex(0xDC706E),
];
/// The same hues on a light canvas, deep enough to be seen on white and on paper.
const CHART_ON_LIGHT: [Color; 8] = [
    hex(0x1F61AC),
    hex(0xC35F2F),
    hex(0x1F9478),
    hex(0xC68B25),
    hex(0xC06A8D),
    hex(0x066812),
    hex(0x4F38AA),
    hex(0xB83B3A),
];

/// Near-black with vibrant blue controls: the default.
pub const BLACK: Palette = Palette {
    bg: hex(0x131314),
    panel: hex(0x0A0A0B),
    sheet: hex(0x131314),
    surface: hex(0x1C1C1E),
    hover: hex(0x222225),
    active: hex(0x2A2A2E),
    border: hex(0x252528),
    border_strong: hex(0x343438),
    border_focus: hex(0x4E4E55),
    text: hex(0xF1F1F3),
    text_muted: hex(0xA9A9B2),
    text_faint: hex(0x74747D),
    accent: hex(0x3270FA),
    mark: hex(0x5B8EFF),
    on_accent: hex(0xFFFFFF),
    selection: hexa(0xFFFFFF, 0.16),
    danger: hex(0xF26D6D),
    positive: hex(0x6CCB8B),
    merged: hex(0xB392F0),
    shadow: hexa(0x000000, 0.6),
    light: hexa(0x3270FA, 0.0),
    code_bg: hex(0x18181A),
    link: hex(0x7DB3FF),
    scrim: hexa(0x000000, 0.6),
    on_scrim: hex(0xF5F5F5),
    // GitHub Dark.
    syntax: [hex(0xFF7B72), hex(0xA5D6FF), hex(0x79C0FF), hex(0x8B949E), hex(0xD2A8FF), hex(0xFFA657)],
    chart: CHART_ON_DARK,
};

/// Clean white with vibrant blue controls.
pub const WHITE: Palette = Palette {
    bg: hex(0xFFFFFF),
    panel: hex(0xF3F4F7),
    sheet: hex(0xFAFAFC),
    surface: hex(0xFFFFFF),
    hover: hex(0xECEDF1),
    active: hex(0xE2E4EA),
    border: hex(0xE7E8ED),
    border_strong: hex(0xD5D8E0),
    border_focus: hex(0xA6ABB8),
    text: hex(0x16181F),
    text_muted: hex(0x525764),
    text_faint: hex(0x8A8F9C),
    accent: hex(0x1F5EFF),
    mark: hex(0x1F5EFF),
    on_accent: hex(0xFFFFFF),
    selection: hexa(0x2563EB, 0.16),
    danger: hex(0xDC2626),
    positive: hex(0x15803D),
    merged: hex(0x8250DF),
    shadow: hexa(0x0F0F14, 0.09),
    light: hexa(0x1F5EFF, 0.0),
    code_bg: hex(0xF6F7F9),
    link: hex(0x1F5EFF),
    scrim: hexa(0x0C0C0F, 0.55),
    on_scrim: hex(0xFFFFFF),
    // GitHub Light.
    syntax: [hex(0xCF222E), hex(0x0A3069), hex(0x0550AE), hex(0x6E7781), hex(0x8250DF), hex(0x953800)],
    chart: CHART_ON_LIGHT,
};

/// Warm cream and sepia with a copper accent: light, with little blue.
pub const AMBER: Palette = Palette {
    bg: hex(0xFCF8F0),
    panel: hex(0xF2EBDE),
    sheet: hex(0xF8F2E8),
    surface: hex(0xFFFDF8),
    hover: hex(0xEDE4D4),
    active: hex(0xE6DAC6),
    border: hex(0xEAE0CF),
    border_strong: hex(0xDACDB6),
    border_focus: hex(0xBBA988),
    text: hex(0x2B2117),
    text_muted: hex(0x66573F),
    text_faint: hex(0x8F7E65),
    accent: hex(0xB9581F),
    mark: hex(0xB9581F),
    on_accent: hex(0xFFFFFF),
    selection: hexa(0xBF6129, 0.2),
    danger: hex(0xB93A2C),
    positive: hex(0x4D7C2A),
    merged: hex(0x7A4FA0),
    shadow: hexa(0x3C280F, 0.1),
    light: hexa(0xB9581F, 0.0),
    code_bg: hex(0xF6F0E4),
    link: hex(0xA3501C),
    scrim: hexa(0x1E140A, 0.55),
    on_scrim: hex(0xFFF9F0),
    // Gruvbox Light.
    syntax: [hex(0x9D0006), hex(0x79740E), hex(0x8F3F71), hex(0x928374), hex(0x076678), hex(0xB57614)],
    chart: CHART_ON_LIGHT,
};

/// The blue of deep water with a teal light in it: dark, and all of one colour.
pub const OCEAN: Palette = Palette {
    bg: hex(0x0C1A26),
    panel: hex(0x07121B),
    sheet: hex(0x0C1A26),
    surface: hex(0x122433),
    hover: hex(0x172C3D),
    active: hex(0x1E3A4F),
    border: hex(0x17293A),
    border_strong: hex(0x264156),
    border_focus: hex(0x3F617C),
    text: hex(0xE8F1F6),
    text_muted: hex(0x9DB4C3),
    text_faint: hex(0x668092),
    accent: hex(0x2FB8C9),
    mark: hex(0x2FB8C9),
    on_accent: hex(0x04161B),
    selection: hexa(0xFFFFFF, 0.16),
    danger: hex(0xF26D6D),
    positive: hex(0x6CCB8B),
    merged: hex(0xB392F0),
    shadow: hexa(0x000000, 0.6),
    light: hexa(0x2FB8C9, 1.0),
    code_bg: hex(0x0F1F2C),
    link: hex(0x7FD3E6),
    scrim: hexa(0x000000, 0.6),
    on_scrim: hex(0xF5F5F5),
    // GitHub Dark.
    syntax: [hex(0xFF7B72), hex(0xA5D6FF), hex(0x79C0FF), hex(0x8B949E), hex(0xD2A8FF), hex(0xFFA657)],
    chart: CHART_ON_DARK,
};

/// The colour schemes offered in settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scheme {
    /// [`BLACK`].
    #[default]
    Black,
    /// [`WHITE`].
    White,
    /// [`AMBER`].
    Amber,
    /// [`OCEAN`].
    Ocean,
}

impl Scheme {
    /// Every scheme, in settings order.
    pub const ALL: [Self; 4] = [Self::Black, Self::White, Self::Amber, Self::Ocean];

    /// Its colours.
    #[must_use]
    pub fn palette(self) -> &'static Palette {
        match self {
            Self::Black => &BLACK,
            Self::White => &WHITE,
            Self::Amber => &AMBER,
            Self::Ocean => &OCEAN,
        }
    }

    /// Name shown in settings.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Black => "Black",
            Self::White => "White",
            Self::Amber => "Amber",
            Self::Ocean => "Deep Ocean",
        }
    }

    /// Value stored in the config file.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Black => "black",
            Self::White => "white",
            Self::Amber => "amber",
            Self::Ocean => "ocean",
        }
    }

    /// Parses a config value; unknown values fall back to the default.
    /// Schemes since retired map to the nearest one left.
    #[must_use]
    pub fn from_key(key: Option<&str>) -> Self {
        match key {
            Some("light") => Self::White,
            Some("parchment") => Self::Amber,
            _ => Self::ALL.into_iter().find(|s| Some(s.key()) == key).unwrap_or_default(),
        }
    }

    /// Whether the OS chrome (title bar) should be light.
    #[must_use]
    pub fn is_light(self) -> bool {
        self.palette().is_light()
    }
}

/// The colour of the agent called `name`, the same wherever its face
/// appears and on every scheme: the one the user `chose` (`#rrggbb`), or,
/// with none, one picked from the name, so the same name always gets the
/// same colour.
#[must_use]
pub fn agent_color(name: &str, chose: &str) -> Color {
    if let Some([r, g, b]) = parse_hex(chose) {
        return [r, g, b, 1.0];
    }
    // FNV-1a over the name as names are compared: case and marks ignored.
    let mut hash: u32 = 0x811C_9DC5;
    for c in name.chars().flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()) {
        hash = (hash ^ c as u32).wrapping_mul(0x0100_0193);
    }
    // Bright and soft: a face reads on dark and light canvases alike.
    oklch(0.78, 0.115, (hash % 360) as f32)
}

/// The colour a platform's mark is known in, for a provider called (or
/// filed under) `name`: Claude's orange, Meta's blue, `OpenRouter`'s purple
/// (its "Grape") and so on. `None` for a mark that is black or white by its
/// owner's design (`OpenAI`, Anthropic, Ollama: each shows its own in those
/// two only) or that the app knows no colour of: those are drawn in the
/// theme's own ink. A colour is a platform's own or none: never one made up
/// so that a mark has one.
#[must_use]
pub fn provider_color(name: &str) -> Option<Color> {
    let name = name.to_lowercase();
    let colors = [
        ("claude", 0xD9_7757),
        ("meta", 0x00_82FB),
        ("muse", 0x00_82FB),
        ("google", 0x42_85F4),
        ("gemini", 0x42_85F4),
        ("mistral", 0xFA_520F),
        ("groq", 0xF5_5036),
        ("deepseek", 0x4D_6BFE),
        ("openrouter", 0x76_24F4),
    ];
    colors.iter().find(|(platform, _)| name.contains(platform)).map(|(_, rgb)| hex(*rgb))
}

/// An sRGB colour (0–1 each) from `#rrggbb`, `rrggbb` or `#rgb`.
#[must_use]
pub fn parse_hex(text: &str) -> Option<[f32; 3]> {
    let digits = text.trim().trim_start_matches('#');
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize, width: usize| {
        let value = u8::from_str_radix(&digits[at * width..(at + 1) * width], 16).ok()?;
        Some(f32::from(if width == 1 { value * 17 } else { value }) / 255.0)
    };
    let width = match digits.len() {
        3 => 1,
        6 => 2,
        _ => return None,
    };
    Some([channel(0, width)?, channel(1, width)?, channel(2, width)?])
}

/// `rgb` (sRGB, 0–1 each) as `#rrggbb`.
#[must_use]
pub fn to_hex(rgb: [f32; 3]) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(rgb[0]), byte(rgb[1]), byte(rgb[2]))
}

/// How strong the hue of `color` is and which it is, in degrees: its chroma and hue in OKLCH.
fn hue(color: Color) -> (f32, f32) {
    let linear = |c: f32| if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let (r, g, b) = (linear(color[0]), linear(color[1]), linear(color[2]));
    let long = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let medium = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let short = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let green_red = 1.977_998_5 * long - 2.428_592_2 * medium + 0.450_593_7 * short;
    let blue_yellow = 0.025_904_037 * long + 0.782_771_77 * medium - 0.808_675_77 * short;
    (green_red.hypot(blue_yellow), blue_yellow.atan2(green_red).to_degrees().rem_euclid(360.0))
}

/// An opaque sRGB colour from OKLCH (perceptual lightness 0–1, chroma,
/// hue in degrees), its chroma reduced until it fits sRGB.
fn oklch(lightness: f32, chroma: f32, hue: f32) -> Color {
    let (sin, cos) = hue.to_radians().sin_cos();
    let mut chroma = chroma;
    loop {
        // OKLab's axes, then the cone responses (long, medium, short).
        let (green_red, blue_yellow) = (chroma * cos, chroma * sin);
        let long = (lightness + 0.396_337_8 * green_red + 0.215_803_76 * blue_yellow).powi(3);
        let medium = (lightness - 0.105_561_35 * green_red - 0.063_854_17 * blue_yellow).powi(3);
        let short = (lightness - 0.089_484_18 * green_red - 1.291_485_5 * blue_yellow).powi(3);
        let linear = [
            4.076_741_7 * long - 3.307_711_6 * medium + 0.230_969_94 * short,
            -1.268_438 * long + 2.609_757_4 * medium - 0.341_319_38 * short,
            -0.004_196_086 * long - 0.703_418_6 * medium + 1.707_614_7 * short,
        ];
        if chroma < 0.005 || linear.iter().all(|c| (0.0..=1.0).contains(c)) {
            let encode = |c: f32| {
                let c = c.clamp(0.0, 1.0);
                if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
            };
            return [encode(linear[0]), encode(linear[1]), encode(linear[2]), 1.0];
        }
        chroma *= 0.85;
    }
}

/// Corner radius of small elements: list rows, buttons.
pub const RADIUS_SM: f32 = 7.0;
/// Corner radius of containers: menus, cards, dialogs.
pub const RADIUS: f32 = 10.0;
/// Corner radius of large surfaces: the composer and bubbles.
pub const RADIUS_LG: f32 = 16.0;
/// Corner radius of the canvas the main area sits on.
pub const CANVAS_RADIUS: f32 = 12.0;
/// Space between the window's edge and the canvas.
pub const GAP: f32 = 8.0;
/// Height of the title bar strip along the window's top.
pub const TITLE_HEIGHT: f32 = 36.0;
/// Sidebar width.
pub const SIDEBAR_WIDTH: f32 = 260.0;
/// Height of the header bar above the main area.
pub const HEADER_HEIGHT: f32 = 52.0;
/// Maximum width of the message column.
pub const COLUMN_WIDTH: f32 = 760.0;

/// Message body text.
pub const BODY: Style = Style::regular(14.5);
/// Secondary UI text.
pub const SMALL: Style = Style::regular(13.0);
/// Captions and hints.
pub const TINY: Style = Style::regular(11.5);
/// Buttons and list items.
pub const LABEL: Style = Style::semibold(13.0);
/// What a row of the settings is called, and what it is set to.
pub const ROW: Style = Style::regular(14.0);
/// The line under that name, and what else the settings say.
pub const ROW_NOTE: Style = Style::regular(12.5);
/// Small headings and captions that need weight.
pub const CAPTION: Style = Style::semibold(11.5);
/// A page's name in its header.
pub const HEADING: Style = Style::semibold(15.0);
/// The name on a card that stands beside others, where a page's would not fit.
pub const CARD: Style = Style::semibold(14.0);
/// Page and section titles.
pub const TITLE: Style = Style::semibold(22.0);
/// An icon from the icon font, `size` pixels square.
#[must_use]
pub const fn icon(size: f32) -> Style {
    Style { font: FontId::ICON, size, line_height: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_get_their_own_colour() {
        let colors: Vec<Color> =
            ["Scout", "Newsletter", "Inbound", "Research", "Twitter"].iter().map(|n| agent_color(n, "")).collect();
        for c in &colors {
            assert!(c.iter().all(|v| (0.0..=1.0).contains(v)) && (c[3] - 1.0).abs() < f32::EPSILON, "{c:?}");
        }
        let apart = |a: &Color, b: &Color| a.iter().zip(b).any(|(x, y)| (x - y).abs() > 0.01);
        assert!(colors.windows(2).all(|w| apart(&w[0], &w[1])), "different names, different colours");
        assert_eq!(agent_color("Scout", ""), agent_color("scout!", ""), "folded");
        // A chosen colour is worn as it is; nonsense falls back to the name's.
        let amber = parse_hex("#e8a55e").unwrap();
        assert_eq!(agent_color("Mira", "#e8a55e")[..3], amber);
        assert_eq!(agent_color("Mira", "nope"), agent_color("Mira", ""));
    }

    #[test]
    fn a_mark_wears_its_platforms_colour_or_none() {
        // As a provider is called, or as its address names it.
        for (name, rgb) in [
            ("OpenRouter", 0x76_24F4),
            ("openrouter.ai", 0x76_24F4),
            ("DeepSeek", 0x4D_6BFE),
            ("claude", 0xD9_7757),
            ("Gemini", 0x42_85F4),
        ] {
            assert_eq!(provider_color(name), Some(hex(rgb)), "{name}");
        }
        // A mark its owner shows in black and white only is drawn in the theme's ink.
        for name in ["OpenAI", "api.openai.com", "Anthropic", "Ollama", "codex", "Custom", ""] {
            assert_eq!(provider_color(name), None, "{name}");
        }
    }

    /// How much two opaque colours stand apart, as WCAG has it: 1 is not at all, 4.5 reads as text.
    fn contrast(a: Color, b: Color) -> f32 {
        let linear = |c: f32| if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let light = |c: Color| 0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2]);
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn an_accent_in_any_agents_colour_reads_on_every_theme() {
        // Around the wheel, in the greys, and in the extremes a user may pick.
        let mut colors: Vec<Color> = (0..24).map(|step| oklch(0.78, 0.115, step as f32 * 15.0)).collect();
        colors.extend([0xFF_FFFF, 0x00_0000, 0x80_8080, 0xFF_0000, 0x00_FF00, 0x00_00FF, 0xFF_FF00].map(hex));
        for scheme in Scheme::ALL {
            let own = *scheme.palette();
            let agents = colors.iter().map(|color| own.in_color(*color));
            for t in std::iter::once(own).chain(agents) {
                let said = format!("{scheme:?} {}", to_hex([t.accent[0], t.accent[1], t.accent[2]]));
                assert!(contrast(t.on_accent, t.accent) >= 4.0, "a button's words: {said}");
                assert!(contrast(t.mark, t.bg) >= 3.0, "a caret on the canvas: {said}");
                assert!(contrast(t.text, t.current()) >= 7.0, "the open session's title: {said}");
                assert!(contrast(t.text, t.bubble()) >= 7.0, "the user's words: {said}");
                assert!(contrast(t.text_muted, t.sheet) >= 4.5, "a session's title: {said}");
            }
        }
        // A hue is kept: an orange agent never gets a green button.
        for degrees in [20.0, 140.0, 300.0] {
            let (_, back) = hue(BLACK.in_color(oklch(0.7, 0.1, degrees)).accent);
            assert!((back - degrees).abs() < 6.0, "{degrees} became {back}");
        }
    }

    #[test]
    fn hex_colours_parse_and_round_trip() {
        assert_eq!(parse_hex("#E8A55E").map(to_hex).as_deref(), Some("#e8a55e"));
        assert_eq!(parse_hex(" f00 ").map(to_hex).as_deref(), Some("#ff0000"), "short and bare");
        for bad in ["", "#", "#12345", "#gggggg", "#1234567", "#é12345"] {
            assert!(parse_hex(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn scheme_keys_round_trip() {
        for scheme in Scheme::ALL {
            assert_eq!(Scheme::from_key(Some(scheme.key())), scheme);
        }
        assert_eq!(Scheme::from_key(Some("neon")), Scheme::Black);
        assert_eq!(Scheme::from_key(None), Scheme::Black);
        // Retired schemes land on the nearest one.
        assert_eq!(Scheme::from_key(Some("ember")), Scheme::Black);
        assert_eq!(Scheme::from_key(Some("light")), Scheme::White);
        assert_eq!(Scheme::from_key(Some("parchment")), Scheme::Amber);
    }
}
