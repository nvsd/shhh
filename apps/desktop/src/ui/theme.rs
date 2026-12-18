//! Shhh's design tokens: Seven Years (Zack's design system) converted to Rune, value for value
//! from its `tokens.css`. Surfaces, inks at four strengths, hairlines, the purple accent, the
//! status colours, type roles and shadows all come from there; only the source logo colours are
//! Shhh's own. Change a value here and every component follows.

use rune::tok::TextStyle;
use rune::{Color, Shadow, oklch, oklcha};
use shhh_core::Channel;

/// Every colour the interface uses, for one theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    /// surface-0: the window.
    pub bg: Color,
    /// bg-sidebar: the conversation list, surface-1 over the window.
    pub side: Color,
    /// bg-content: the conversation, surface-2 over the window.
    pub content: Color,
    /// bg-hover (overlay-1): a row or button under the pointer, field fills.
    pub hov: Color,
    /// bg-selected / bg-pressed (overlay-2).
    pub rise: Color,
    /// Your own message bubble (overlay-2).
    pub bub: Color,
    /// bg-surface (surface-3 over the window): composer, menus, dialogs.
    pub over: Color,
    /// Floating bars (headers) over a blurred backdrop: the pane colour, see-through.
    pub side_bar: Color,
    pub content_bar: Color,
    /// surface-3 as the token defines it, see-through, for the floating composer.
    pub glass: Color,
    /// The selected row inside a menu (overlay-2).
    pub osel: Color,
    /// border-default (line-1).
    pub line: Color,
    /// border-strong (line-2): hairlines around surfaces, fields and secondary buttons.
    pub line2: Color,
    /// text primary, secondary, tertiary, quaternary.
    pub ink: Color,
    pub ink2: Color,
    pub ink3: Color,
    pub ink4: Color,
    /// accent (color-purple): links, the focused field, the selected tab.
    pub sig: Color,
    /// --ai (color-purple): anything AI wrote.
    pub ai: Color,
    /// --unread (color-magenta): unread markers that need colour.
    pub unread: Color,
    /// --error (color-red). Always paired with words.
    pub bad: Color,
    pub yellow: Color,
    pub blue: Color,
    pub green: Color,
    /// Tint strength for coloured fills (--tint / --tint-strong).
    pub tint: f32,
    pub c_sms: Color,
    pub c_fi: Color,
    pub c_dc: Color,
    pub c_mail: Color,
    /// text-on-fill (gray-1): text on an accent fill.
    pub on_sig: Color,
    /// Text on an ink fill (a Primary button, a filled count): surface-0.
    pub on_ink: Color,
    /// focus-ring-color (color-default).
    pub focus: Color,
    pub scrim: Color,
    /// The shadow colour of shadow-2's far layer.
    pub shadow: Color,
}

fn encode(v: f32) -> f32 {
    if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn decode(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// `top` painted over an opaque `base`, blended the way CSS blends (in encoded sRGB).
pub fn over(top: Color, base: Color) -> Color {
    let mix = |t: f32, b: f32| decode(encode(t) * top.a + encode(b) * (1.0 - top.a));
    Color { r: mix(top.r, base.r), g: mix(top.g, base.g), b: mix(top.b, base.b), a: 1.0 }
}

fn hex(v: u32) -> Color {
    Color::srgb(v)
}

impl Theme {
    pub fn dark() -> Theme {
        let s0 = oklch(0.177, 0.007, 258.37);
        let lines = |a: f32| oklcha(0.93, 0.003, 247.86, a);
        let ink = |a: f32| oklcha(0.99, 0.0, 0.0, a);
        Theme {
            dark: true,
            bg: s0,
            side: over(oklcha(0.284, 0.006, 258.36, 0.68), s0),
            content: over(oklcha(0.185, 0.005, 248.11, 0.9), s0),
            hov: lines(0.04),
            rise: lines(0.1),
            bub: lines(0.1),
            over: over(oklcha(0.284, 0.006, 258.36, 0.8), s0),
            side_bar: over(oklcha(0.284, 0.006, 258.36, 0.68), s0).alpha(0.94),
            content_bar: over(oklcha(0.185, 0.005, 248.11, 0.9), s0).alpha(0.94),
            glass: oklcha(0.284, 0.006, 258.36, 0.8),
            osel: lines(0.1),
            line: lines(0.08),
            line2: lines(0.15),
            ink: ink(1.0),
            ink2: ink(0.72),
            ink3: ink(0.58),
            ink4: ink(0.34),
            sig: oklch(0.594, 0.245, 294.11),
            ai: oklch(0.594, 0.245, 294.11),
            unread: oklch(0.653, 0.258, 355.57),
            bad: oklch(0.635, 0.242, 23.73),
            yellow: oklch(0.707, 0.174, 63.99),
            blue: oklch(0.619, 0.206, 255.51),
            green: oklch(0.66, 0.179, 154.62),
            tint: 0.18,
            c_sms: hex(0x8AB4F8),
            c_fi: hex(0x81C995),
            c_dc: hex(0x949CF7),
            c_mail: hex(0xF28B82),
            on_sig: oklch(1.0, 0.0, 0.0),
            on_ink: s0,
            focus: ink(1.0),
            scrim: oklcha(0.0, 0.0, 0.0, 0.4),
            shadow: Color::BLACK.alpha(0.4),
        }
    }

    pub fn light() -> Theme {
        let s0 = oklch(0.97, 0.003, 264.54);
        let lines = |a: f32| oklcha(0.121, 0.004, 245.47, a);
        let ink = |a: f32| oklcha(0.206, 0.0, 0.0, a);
        Theme {
            dark: false,
            bg: s0,
            side: over(oklcha(0.954, 0.005, 258.32, 0.7), s0),
            content: over(oklcha(0.97, 0.003, 264.54, 0.9), s0),
            hov: lines(0.04),
            rise: lines(0.08),
            bub: lines(0.08),
            over: over(oklcha(0.991, 0.002, 247.84, 0.8), s0),
            side_bar: over(oklcha(0.954, 0.005, 258.32, 0.7), s0).alpha(0.94),
            content_bar: over(oklcha(0.97, 0.003, 264.54, 0.9), s0).alpha(0.94),
            glass: oklcha(0.991, 0.002, 247.84, 0.8),
            osel: lines(0.08),
            line: lines(0.07),
            line2: lines(0.15),
            ink: ink(1.0),
            ink2: ink(0.72),
            ink3: ink(0.62),
            ink4: ink(0.34),
            sig: oklch(0.549, 0.228, 294.32),
            ai: oklch(0.549, 0.228, 294.32),
            unread: oklch(0.6, 0.244, 355.79),
            bad: oklch(0.584, 0.235, 23.74),
            yellow: oklch(0.668, 0.164, 64.33),
            blue: oklch(0.589, 0.209, 255.49),
            green: oklch(0.632, 0.173, 154.34),
            tint: 0.12,
            c_sms: hex(0x1A73E8),
            c_fi: hex(0x188038),
            c_dc: hex(0x5865F2),
            c_mail: hex(0xEA4335),
            on_sig: oklch(1.0, 0.0, 0.0),
            on_ink: s0,
            focus: ink(1.0),
            scrim: oklcha(0.121, 0.004, 245.47, 0.2),
            shadow: Color::BLACK.alpha(0.08),
        }
    }

    pub fn of(dark: bool) -> Theme {
        if dark { Theme::dark() } else { Theme::light() }
    }

    /// Seven Years' elevation: shadow-1 (switch thumbs), shadow-2 (composer, menus), shadow-3
    /// (dialogs). Each is two layers.
    pub fn elevation(&self, level: u8) -> [Shadow; 2] {
        let sh = |y: f32, blur: f32, a: f32| Shadow { x: 0.0, y, blur, spread: 0.0, color: Color::BLACK.alpha(a), inset: false };
        match (level, self.dark) {
            (1, true) => [sh(1.0, 2.0, 0.4), sh(0.0, 0.0, 0.0)],
            (1, false) => [sh(1.0, 2.0, 0.18), sh(0.0, 0.0, 0.0)],
            (2, true) => [sh(1.0, 2.0, 0.3), sh(14.0, 36.0, 0.4)],
            (2, false) => [sh(1.0, 2.0, 0.06), sh(10.0, 28.0, 0.08)],
            (_, true) => [sh(2.0, 4.0, 0.4), sh(24.0, 64.0, 0.6)],
            (_, false) => [sh(2.0, 4.0, 0.08), sh(24.0, 64.0, 0.16)],
        }
    }

    /// A coloured fill at the theme's tint strength, over a surface (drawers, banners).
    pub fn tinted(&self, c: Color, base: Color) -> Color {
        over(c.alpha(self.tint), base)
    }

    /// The colour of a channel's mark.
    pub fn channel(&self, c: Channel) -> Color {
        match c {
            Channel::GoogleMessages => self.c_sms,
            Channel::GoogleFi => self.c_fi,
            Channel::Discord => self.c_dc,
            Channel::Email => self.c_mail,
            Channel::Ai => self.ai,
            Channel::Other => self.ink3,
        }
    }
}

impl Theme {
    /// The colour of a source's mark: the channel's colour, or the AI provider's own.
    pub fn brand(&self, b: super::icons::Brand) -> Color {
        use super::icons::Brand;
        let dark = self.dark;
        match b {
            Brand::Messages => self.c_sms,
            Brand::Fi => self.c_fi,
            Brand::Discord => self.c_dc,
            Brand::Gmail => self.c_mail,
            Brand::Claude => Color::srgb(if dark { 0xE08A6C } else { 0xC15F3C }),
            Brand::OpenAi => self.ink,
            Brand::Gemini => Color::srgb(if dark { 0xA996E0 } else { 0x6E56B8 }),
            Brand::Antigravity => Color::srgb(if dark { 0x669DF6 } else { 0x3B78E7 }),
            Brand::Ai => self.ink2,
            Brand::Other => self.ink3,
        }
    }
}

/// Type roles: Seven Years' type scale, Inter throughout and JetBrains Mono for code.
pub mod ty {
    use super::*;

    /// meta 12/16: times, captions, group labels, previews.
    pub const META: TextStyle = TextStyle::new(12.0, 400.0).lh(16.0);
    pub const META_500: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0);
    pub const META_600: TextStyle = TextStyle::new(12.0, 600.0).lh(16.0);
    pub const META_NUM: TextStyle = TextStyle::new(12.0, 400.0).lh(16.0).features("'tnum' 1");
    pub const META_NUM_500: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0).features("'tnum' 1");
    /// control 13/18: body text, buttons, fields, menus.
    pub const SM: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
    pub const SM_500: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);
    pub const SM_600: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0);
    pub const SM_NUM: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0).features("'tnum' 1");
    pub const SM_NUM_600: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0).features("'tnum' 1");
    /// row-title 14/20: names in rows and messages.
    pub const UI: TextStyle = TextStyle::new(14.0, 400.0).lh(20.0);
    pub const UI_500: TextStyle = TextStyle::new(14.0, 500.0).lh(20.0);
    pub const UI_600: TextStyle = TextStyle::new(14.0, 600.0).lh(20.0);
    pub const UI_NUM: TextStyle = TextStyle::new(14.0, 400.0).lh(20.0).features("'tnum' 1");
    /// message 15/24.
    pub const MSG: TextStyle = TextStyle::new(15.0, 400.0).lh(24.0);
    pub const MSG_500: TextStyle = TextStyle::new(15.0, 500.0).lh(24.0);
    pub const READ: TextStyle = MSG;
    /// panel-title 16/24 semibold: pane titles, dialog titles.
    pub const TITLE: TextStyle = TextStyle::new(16.0, 600.0).lh(24.0);
    pub const HEAD: TextStyle = TITLE;
    pub const HEAD_400: TextStyle = TextStyle::new(16.0, 400.0).lh(24.0);
    /// page-title 22/28 semibold: empty states and the first-run headline.
    pub const EMPTY: TextStyle = TextStyle::new(22.0, 600.0).lh(28.0);
    pub const DISPLAY: TextStyle = EMPTY;
    /// Shortcut keys: meta size.
    pub const KEY: TextStyle = TextStyle::new(12.0, 400.0).lh(16.0).features("'tnum' 1");
    /// code 13/20, JetBrains Mono.
    pub const CODE: TextStyle = TextStyle::new(13.0, 400.0).lh(20.0).mono();
    /// caption 11/16 semibold: filled counts and tags.
    pub const COUNT: TextStyle = TextStyle::new(11.0, 600.0).lh(16.0).features("'tnum' 1");
}

/// Bundled fonts: Inter (variable) and JetBrains Mono (variable, Latin). Both under the SIL OFL;
/// licences sit beside them in `assets/fonts`.
pub const FONTS: &[&[u8]] = &[
    include_bytes!("../../assets/fonts/InterVariable.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono.ttf"),
];

pub const FAMILIES: (&str, &str) = ("Inter", "JetBrains Mono");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_themes_keep_the_signal_distinct_from_ink() {
        for t in [Theme::dark(), Theme::light()] {
            assert_ne!(t.sig, t.ink);
            assert_ne!(t.unread, t.sig);
            assert_ne!(t.bg, t.over);
        }
    }
}
