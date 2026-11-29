//! The library's appearance, as the web app's Settings, Appearance keeps it: light, dark or the system's, a theme,
//! OLED black, squared or rounded corners and an accent colour. It lives in the library, so every device and browser
//! that opens it wears the same. The colours are the server's (`server/src/appearance.js`), value for value: Classic
//! is the original palette written out by hand, the other themes a hue and a saturation run through a lightness
//! ladder per mode.

use serde_json::{Map, Value, json};

/// The key of the appearance in the library's shared settings.
pub const KEY: &str = "appearance";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Light,
    Dark,
    /// Whatever the system is set to, following it when it changes.
    System,
}

impl Scheme {
    pub const ALL: [Scheme; 3] = [Scheme::Light, Scheme::Dark, Scheme::System];

    pub fn id(self) -> &'static str {
        match self {
            Scheme::Light => "light",
            Scheme::Dark => "dark",
            Scheme::System => "system",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Scheme::Light => "Light",
            Scheme::Dark => "Dark",
            Scheme::System => "System",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corners {
    Rounded,
    Squared,
}

impl Corners {
    pub fn id(self) -> &'static str {
        match self {
            Corners::Rounded => "rounded",
            Corners::Squared => "squared",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    Classic,
    Graphite,
    Slate,
    Sepia,
}

impl Theme {
    pub const ALL: [Theme; 4] = [Theme::Classic, Theme::Graphite, Theme::Slate, Theme::Sepia];

    pub fn id(self) -> &'static str {
        match self {
            Theme::Classic => "classic",
            Theme::Graphite => "graphite",
            Theme::Slate => "slate",
            Theme::Sepia => "sepia",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Theme::Classic => "Classic",
            Theme::Graphite => "Graphite",
            Theme::Slate => "Slate",
            Theme::Sepia => "Sepia",
        }
    }

    /// Hue in degrees and saturation in percent of the theme's greys.
    fn tint(self) -> (f32, f32) {
        match self {
            Theme::Classic => (230., 9.),
            Theme::Graphite => (40., 6.),
            Theme::Slate => (214., 10.),
            Theme::Sepia => (32., 18.),
        }
    }
}

/// The accent colours the web app offers; any other `#rrggbb` is a custom one.
pub const ACCENTS: [(&str, [u8; 3]); 6] = [
    ("Blue", [0x5b, 0x8c, 0xff]),
    ("Violet", [0xa7, 0x8b, 0xfa]),
    ("Green", [0x6c, 0xc4, 0x8d]),
    ("Amber", [0xe8, 0xa3, 0x3d]),
    ("Rose", [0xe8, 0x79, 0x8a]),
    ("Slate", [0x9a, 0xa7, 0xb8]),
];

/// A colour as the web app writes it: CSS `hsl()` or `#rrggbb`, each with an opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    /// Hue in degrees, saturation and lightness in percent.
    Hsl {
        h: f32,
        s: f32,
        l: f32,
        a: f32,
    },
    Rgb {
        rgb: [u8; 3],
        a: f32,
    },
}

impl Color {
    /// As CSS writes it, which is how the server sends it to the browser extension.
    pub fn css(self) -> String {
        match self {
            Color::Hsl { h, s, l, a } if a >= 1. => format!("hsl({h} {s}% {l}%)"),
            Color::Hsl { h, s, l, a } => format!("hsl({h} {s}% {l}% / {a})"),
            Color::Rgb { rgb, a } if a >= 1. => to_hex(rgb),
            Color::Rgb { rgb: [r, g, b], a } => format!("rgba({r}, {g}, {b}, {a})"),
        }
    }
}

const fn hex(rgb: u32) -> Color {
    Color::Rgb { rgb: [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8], a: 1. }
}

const fn hex_alpha(rgb: u32, a: f32) -> Color {
    Color::Rgb { rgb: [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8], a }
}

/// What every surface is painted with. The web app's custom properties, without the shadows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub bg: Color,
    pub panel: Color,
    pub panel2: Color,
    pub panel3: Color,
    pub raise: Color,
    pub hover: Color,
    pub track: Color,
    pub border: Color,
    pub border_strong: Color,
    pub text: Color,
    pub text_dim: Color,
    pub text_faint: Color,
    pub overlay: Color,
    pub float: Color,
    pub scrim: Color,
    pub stage: Color,
    pub checker_a: Color,
    pub checker_b: Color,
    pub danger: Color,
    pub ok: Color,
}

/// The original dark palette, value for value.
const CLASSIC_DARK: Palette = Palette {
    bg: hex(0x121316),
    panel: hex(0x18191d),
    panel2: hex(0x1f2025),
    panel3: hex(0x26272d),
    raise: hex(0x2e2f36),
    hover: hex_alpha(0xffffff, 0.055),
    track: hex_alpha(0xffffff, 0.06),
    border: hex_alpha(0xffffff, 0.07),
    border_strong: hex_alpha(0xffffff, 0.12),
    text: hex(0xececef),
    text_dim: hex(0xa1a3ab),
    text_faint: hex(0x6c6e77),
    overlay: hex_alpha(0x202127, 0.97),
    float: hex_alpha(0x24252b, 0.97),
    scrim: hex_alpha(0x060709, 0.6),
    stage: hex(0x0b0c0f),
    checker_a: hex(0x1c1d22),
    checker_b: hex(0x202127),
    danger: hex(0xff5f5f),
    ok: hex(0x3ddc97),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Light,
    Dark,
    Oled,
}

/// A mode's lightness ladder, in percent. Dark and OLED share the text; OLED drops the surfaces to black and
/// thickens the hairlines, so edges still read without a lit panel behind them.
struct Ladder {
    bg: f32,
    panel: f32,
    panel2: f32,
    panel3: f32,
    text: f32,
    dim: f32,
    faint: f32,
    scrim: f32,
    hairline: f32,
}

impl Mode {
    fn ladder(self) -> Ladder {
        match self {
            Mode::Dark => Ladder {
                bg: 7.5,
                panel: 10.5,
                panel2: 13.5,
                panel3: 16.5,
                text: 93.,
                dim: 65.,
                faint: 45.,
                scrim: 0.6,
                hairline: 0.07,
            },
            Mode::Oled => Ladder {
                bg: 0.,
                panel: 3.,
                panel2: 5.5,
                panel3: 9.,
                text: 93.,
                dim: 65.,
                faint: 50.,
                scrim: 0.72,
                hairline: 0.12,
            },
            Mode::Light => Ladder {
                bg: 95.,
                panel: 92.,
                panel2: 98.,
                panel3: 87.,
                text: 12.,
                dim: 34.,
                faint: 47.,
                scrim: 0.32,
                hairline: 0.1,
            },
        }
    }
}

fn palette(theme: Theme, mode: Mode) -> Palette {
    if theme == Theme::Classic && mode == Mode::Dark {
        return CLASSIC_DARK;
    }
    let (h, s) = theme.tint();
    let m = mode.ladder();
    let dark = mode != Mode::Light;
    let hsl = |l: f32| Color::Hsl { h, s, l: l.clamp(0., 100.), a: 1. };
    let alpha = |l: f32, a: f32| Color::Hsl { h, s, l: l.clamp(0., 100.), a };
    Palette {
        bg: hsl(m.bg),
        panel: hsl(m.panel),
        panel2: hsl(m.panel2),
        panel3: hsl(m.panel3),
        raise: hsl(if dark { m.panel3 + 3.5 } else { m.panel3 - 3. }),
        hover: alpha(m.text, 0.055),
        track: alpha(m.text, 0.06),
        border: alpha(m.text, m.hairline),
        border_strong: alpha(m.text, m.hairline + 0.05),
        text: hsl(m.text),
        text_dim: hsl(m.dim),
        text_faint: hsl(m.faint),
        overlay: alpha(if dark { (m.panel2 + m.panel3) / 2. } else { m.panel2 }, 0.97),
        float: alpha(if dark { m.panel3 + 1. } else { m.panel2 }, 0.97),
        scrim: Color::Hsl { h: 0., s: 0., l: 0., a: m.scrim },
        stage: hsl(if dark { m.bg - 3. } else { m.panel3 - 4. }),
        checker_a: hsl(if dark { m.panel2 + 1.5 } else { m.panel3 + 2. }),
        checker_b: hsl(if dark { m.panel2 + 3. } else { m.panel3 + 4. }),
        danger: if dark { hex(0xff5f5f) } else { Color::Hsl { h: 0., s: 68., l: 48., a: 1. } },
        ok: if dark { hex(0x3ddc97) } else { Color::Hsl { h: 155., s: 60., l: 30., a: 1. } },
    }
}

/// The accent and what goes with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Accent {
    pub color: [u8; 3],
    /// The second stop of the accent's gradients: the same colour turned 35 degrees round the hue wheel.
    pub second: [u8; 3],
    /// Text and icons on the accent: white, unless that drops under 3:1.
    pub ink: [u8; 3],
    /// The accent as ink on the surfaces, darkened on light ones so labels keep their contrast.
    pub text_light: [u8; 3],
    pub text_dark: [u8; 3],
}

impl Accent {
    pub fn new(color: [u8; 3]) -> Accent {
        let ink = if contrast(luminance(color), 1.) >= 3. { [0xff, 0xff, 0xff] } else { [0x14, 0x12, 0x0d] };
        Accent { color, second: rotate_hue(color, 35.), ink, text_light: mix(color, [0, 0, 0], 0.38), text_dark: color }
    }

    /// The wash for selected rows, selection fills and focus rings.
    pub fn soft(&self) -> Color {
        Color::Rgb { rgb: self.color, a: 0.16 }
    }
}

/// The choices, as stored in the library. A value missing or unknown follows the default.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Appearance {
    pub scheme: Scheme,
    pub theme: Theme,
    pub oled: bool,
    pub corners: Corners,
    pub accent: [u8; 3],
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance {
            scheme: Scheme::Dark,
            theme: Theme::Classic,
            oled: false,
            corners: Corners::Rounded,
            accent: ACCENTS[0].1,
        }
    }
}

/// One choice changed in Settings: written to the library as one key, the others left as they were.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    Scheme(Scheme),
    Theme(Theme),
    Oled(bool),
    Corners(Corners),
    Accent([u8; 3]),
}

impl Change {
    pub fn key(self) -> &'static str {
        match self {
            Change::Scheme(_) => "scheme",
            Change::Theme(_) => "theme",
            Change::Oled(_) => "oled",
            Change::Corners(_) => "corners",
            Change::Accent(_) => "accent",
        }
    }

    pub fn value(self) -> Value {
        match self {
            Change::Scheme(scheme) => scheme.id().into(),
            Change::Theme(theme) => theme.id().into(),
            Change::Oled(oled) => oled.into(),
            Change::Corners(corners) => corners.id().into(),
            Change::Accent(accent) => to_hex(accent).into(),
        }
    }

    /// Writes the change into the stored appearance, keeping keys this version doesn't know.
    pub fn apply_to(self, stored: &mut Map<String, Value>) {
        stored.insert(self.key().to_string(), self.value());
    }
}

impl Appearance {
    /// Reads the stored choices as the server does: what is missing or not one of the choices is the default.
    pub fn from_stored(stored: Option<&Value>) -> Appearance {
        let default = Appearance::default();
        let Some(stored) = stored.and_then(Value::as_object) else { return default };
        let text = |key: &str| stored.get(key).and_then(Value::as_str);
        Appearance {
            scheme: text("scheme")
                .and_then(|id| Scheme::ALL.into_iter().find(|scheme| scheme.id() == id))
                .unwrap_or(default.scheme),
            theme: text("theme")
                .and_then(|id| Theme::ALL.into_iter().find(|theme| theme.id() == id))
                .unwrap_or(default.theme),
            oled: stored.get("oled").and_then(Value::as_bool).unwrap_or(default.oled),
            corners: match text("corners") {
                Some("squared") => Corners::Squared,
                Some("rounded") => Corners::Rounded,
                _ => default.corners,
            },
            accent: text("accent").and_then(parse_hex).unwrap_or(default.accent),
        }
    }

    pub fn with(self, change: Change) -> Appearance {
        match change {
            Change::Scheme(scheme) => Appearance { scheme, ..self },
            Change::Theme(theme) => Appearance { theme, ..self },
            Change::Oled(oled) => Appearance { oled, ..self },
            Change::Corners(corners) => Appearance { corners, ..self },
            Change::Accent(accent) => Appearance { accent, ..self },
        }
    }

    /// Whether the dark palettes apply, given whether the system is dark.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self.scheme {
            Scheme::Light => false,
            Scheme::Dark => true,
            Scheme::System => system_dark,
        }
    }

    pub fn palette(self, dark: bool) -> Palette {
        let mode = match (dark, self.oled) {
            (false, _) => Mode::Light,
            (true, false) => Mode::Dark,
            (true, true) => Mode::Oled,
        };
        palette(self.theme, mode)
    }

    /// A theme's background, panel and text in light and in dark, for its swatch in Settings.
    pub fn preview(theme: Theme, dark: bool) -> [Color; 3] {
        let palette = palette(theme, if dark { Mode::Dark } else { Mode::Light });
        [palette.bg, palette.panel3, palette.text]
    }

    /// The server's answer to `GET /api/settings/appearance`, the part its clients paint with: the browser
    /// extension wears the library's look from it.
    pub fn resolved(self) -> Value {
        let accent = Accent::new(self.accent);
        let preset = ACCENTS.iter().find(|(_, rgb)| *rgb == self.accent);
        json!({
            "scheme": self.scheme.id(),
            "theme": self.theme.id(),
            "corners": self.corners.id(),
            "oled": self.oled,
            "accent": {
                "id": preset.map_or("custom".to_string(), |(label, _)| label.to_lowercase()),
                "label": preset.map_or("Custom", |(label, _)| label),
                "hex": to_hex(self.accent),
                "hex2": to_hex(accent.second),
                "ink": to_hex(accent.ink),
                "soft": accent.soft().css(),
                "text": { "light": to_hex(accent.text_light), "dark": to_hex(accent.text_dark) },
            },
            "palettes": {
                "light": css_palette(self.theme, Mode::Light),
                "dark": css_palette(self.theme, Mode::Dark),
                "oled": css_palette(self.theme, Mode::Oled),
            },
        })
    }
}

/// A palette as the web app's custom properties, shadows included.
fn css_palette(theme: Theme, mode: Mode) -> Value {
    let palette = palette(theme, mode);
    let dark = mode != Mode::Light;
    let (hue, _) = theme.tint();
    let shadow = if dark {
        "0 18px 50px rgba(0, 0, 0, 0.5), 0 2px 8px rgba(0, 0, 0, 0.35)".to_string()
    } else {
        format!("0 18px 50px hsl({hue} 12% 20% / 0.14), 0 2px 8px hsl({hue} 12% 20% / 0.08)")
    };
    json!({
        "bg": palette.bg.css(),
        "panel": palette.panel.css(),
        "panel2": palette.panel2.css(),
        "panel3": palette.panel3.css(),
        "raise": palette.raise.css(),
        "hover": palette.hover.css(),
        "track": palette.track.css(),
        "border": palette.border.css(),
        "borderStrong": palette.border_strong.css(),
        "text": palette.text.css(),
        "textDim": palette.text_dim.css(),
        "textFaint": palette.text_faint.css(),
        "overlay": palette.overlay.css(),
        "float": palette.float.css(),
        "scrim": palette.scrim.css(),
        "stage": palette.stage.css(),
        "checkerA": palette.checker_a.css(),
        "checkerB": palette.checker_b.css(),
        "shadow": shadow,
        // how dark the stylesheet's other shadows are: they multiply their opacity by it
        "shade": if dark { "1" } else { "0.35" },
        "danger": palette.danger.css(),
        "ok": palette.ok.css(),
    })
}

/// `#rrggbb`, any case.
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

pub fn to_hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// WCAG relative luminance.
fn luminance(rgb: [u8; 3]) -> f64 {
    let channel = |value: u8| {
        let c = value as f64 / 255.;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2])
}

fn contrast(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn round_channel(value: f64) -> u8 {
    value.clamp(0., 255.).round() as u8
}

fn mix(color: [u8; 3], toward: [u8; 3], amount: f64) -> [u8; 3] {
    [0, 1, 2].map(|at| round_channel(color[at] as f64 + (toward[at] as f64 - color[at] as f64) * amount))
}

fn rotate_hue(color: [u8; 3], degrees: f64) -> [u8; 3] {
    let [r, g, b] = color.map(|value| value as f64 / 255.);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.;
    let d = max - min;
    if d == 0. {
        return color;
    }
    let s = d / (1. - (2. * l - 1.).abs());
    let h = if max == r {
        ((g - b) / d) % 6.
    } else if max == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    };
    let hue = ((h * 60. + degrees) % 360. + 360.) % 360.;
    let c = (1. - (2. * l - 1.).abs()) * s;
    let x = c * (1. - ((hue / 60.) % 2. - 1.).abs());
    let m = l - c / 2.;
    let (r1, g1, b1) = match hue {
        hue if hue < 60. => (c, x, 0.),
        hue if hue < 120. => (x, c, 0.),
        hue if hue < 180. => (0., c, x),
        hue if hue < 240. => (0., x, c),
        hue if hue < 300. => (x, 0., c),
        _ => (c, 0., x),
    };
    [r1, g1, b1].map(|value| round_channel((value + m) * 255.))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hsl(h: f32, s: f32, l: f32, a: f32) -> Color {
        Color::Hsl { h, s, l, a }
    }

    // Expected values come from the server's resolveAppearance, run in node.
    #[test]
    fn the_palettes_are_the_servers() {
        let slate = Appearance { theme: Theme::Slate, ..Appearance::default() };
        let light = slate.palette(false);
        assert_eq!(light.bg, hsl(214., 10., 95., 1.));
        assert_eq!(light.raise, hsl(214., 10., 84., 1.));
        assert_eq!(light.border, hsl(214., 10., 12., 0.1));
        assert_eq!(light.stage, hsl(214., 10., 83., 1.));
        assert_eq!(light.danger, hsl(0., 68., 48., 1.));
        let dark = slate.palette(true);
        assert_eq!(dark.overlay, hsl(214., 10., 15., 0.97));
        assert_eq!(dark.stage, hsl(214., 10., 4.5, 1.));
        let oled = Appearance { oled: true, ..slate }.palette(true);
        assert_eq!(oled.bg, hsl(214., 10., 0., 1.));
        assert_eq!(oled.float, hsl(214., 10., 10., 0.97));
        assert_eq!(oled.text_faint, hsl(214., 10., 50., 1.));
        assert_eq!(Appearance::default().palette(true), CLASSIC_DARK);
    }

    #[test]
    fn accents_carry_their_ink_and_second_stop() {
        let rose = Accent::new([0xe8, 0x79, 0x8a]);
        assert_eq!(
            (to_hex(rose.second), to_hex(rose.ink), to_hex(rose.text_light)),
            ("#e8a979".to_string(), "#14120d".to_string(), "#904b56".to_string())
        );
        let blue = Accent::new(ACCENTS[0].1);
        assert_eq!(
            (to_hex(blue.second), to_hex(blue.ink), to_hex(blue.text_light)),
            ("#8a5bff".to_string(), "#ffffff".to_string(), "#38579e".to_string())
        );
        assert_eq!(to_hex(Accent::new([0xe8, 0xa3, 0x3d]).second), "#c9e83d");
    }

    #[test]
    fn stored_choices_are_read_as_the_server_reads_them() {
        let stored: Value = serde_json::from_str(
            r##"{"scheme":"system","theme":"classic","oled":true,"corners":"rounded","accent":"#E8798A","later":1}"##,
        )
        .unwrap();
        let appearance = Appearance::from_stored(Some(&stored));
        assert_eq!(
            appearance,
            Appearance {
                scheme: Scheme::System,
                theme: Theme::Classic,
                oled: true,
                corners: Corners::Rounded,
                accent: [0xe8, 0x79, 0x8a]
            }
        );
        assert!(appearance.is_dark(true) && !appearance.is_dark(false));
        let nonsense: Value =
            serde_json::from_str(r#"{"scheme":"purple","theme":"nope","oled":"yes","corners":1,"accent":"red"}"#)
                .unwrap();
        assert_eq!(Appearance::from_stored(Some(&nonsense)), Appearance::default());
        assert_eq!(Appearance::from_stored(None), Appearance::default());

        let mut map = stored.as_object().unwrap().clone();
        Change::Accent([1, 2, 3]).apply_to(&mut map);
        Change::Scheme(Scheme::Light).apply_to(&mut map);
        assert_eq!(map["accent"], "#010203");
        assert_eq!(map["scheme"], "light");
        assert_eq!(map["later"], 1, "keys of newer versions stay");
    }

    // Expected values come from the server's resolveAppearance, run in node.
    #[test]
    fn the_extension_gets_the_look_the_server_would_send() {
        let default = Appearance::default().resolved();
        assert_eq!(default["accent"]["id"], "blue");
        assert_eq!(default["accent"]["hex2"], "#8a5bff");
        assert_eq!(default["accent"]["soft"], "rgba(91, 140, 255, 0.16)");
        assert_eq!(default["accent"]["text"]["light"], "#38579e");
        let light = &default["palettes"]["light"];
        assert_eq!(light["bg"], "hsl(230 9% 95%)");
        assert_eq!(light["hover"], "hsl(230 9% 12% / 0.055)");
        assert_eq!(light["scrim"], "hsl(0 0% 0% / 0.32)");
        assert_eq!(light["shadow"], "0 18px 50px hsl(230 12% 20% / 0.14), 0 2px 8px hsl(230 12% 20% / 0.08)");
        assert_eq!(light["shade"], "0.35");
        assert_eq!(light["danger"], "hsl(0 68% 48%)");
        assert_eq!(default["palettes"]["dark"]["bg"], "#121316");
        assert_eq!(default["palettes"]["dark"]["hover"], "rgba(255, 255, 255, 0.055)");

        let chosen = Appearance {
            scheme: Scheme::Light,
            theme: Theme::Slate,
            oled: true,
            corners: Corners::Squared,
            accent: [0xe8, 0x79, 0x8a],
        }
        .resolved();
        assert_eq!(
            (&chosen["scheme"], &chosen["corners"], &chosen["oled"]),
            (&json!("light"), &json!("squared"), &json!(true))
        );
        assert_eq!((&chosen["accent"]["label"], &chosen["accent"]["ink"]), (&json!("Rose"), &json!("#14120d")));
        assert_eq!(chosen["palettes"]["dark"]["raise"], "hsl(214 10% 20%)");
        assert_eq!(chosen["palettes"]["dark"]["hover"], "hsl(214 10% 93% / 0.055)");
        assert_eq!(chosen["palettes"]["oled"]["bg"], "hsl(214 10% 0%)");
        assert_eq!(Appearance { accent: [1, 2, 3], ..Appearance::default() }.resolved()["accent"]["id"], "custom");
    }
}
