//! Shhh's design tokens, ported one to one from the design canvas's `tokens.css`.
//!
//! One cool ink ground per theme, three inks, one signal indigo (unread, focus, actions), amber
//! for anything AI writes, red for trouble (always with words), and one colour per channel mark.
//! Change a value here and every component follows.

use rune::tok::{Family, TextStyle};
use rune::Color;
use shhh_core::Channel;

/// Every colour the interface uses, for one theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    /// The ground everything sits on.
    pub bg: Color,
    /// A row under the pointer.
    pub hov: Color,
    /// The selected row, fields, the composer, pills.
    pub rise: Color,
    /// Your own message bubble.
    pub bub: Color,
    /// Overlays: palette, settings, sheets.
    pub over: Color,
    /// The selected option inside an overlay.
    pub osel: Color,
    pub line: Color,
    pub ink: Color,
    pub ink2: Color,
    pub ink3: Color,
    /// Signal: unread, focus, links and actions.
    pub sig: Color,
    /// Anything AI wrote.
    pub ai: Color,
    /// Trouble. Always paired with words.
    pub bad: Color,
    pub c_sms: Color,
    pub c_fi: Color,
    pub c_dc: Color,
    pub c_mail: Color,
    /// Text on a signal fill.
    pub on_sig: Color,
    pub scrim: Color,
    pub shadow: Color,
}


impl Theme {
    pub fn dark() -> Theme {
        Theme {
            dark: true,
            bg: Color::srgb(0x0E0F13),
            hov: Color::srgb(0x15171C),
            rise: Color::srgb(0x1B1D25),
            bub: Color::srgb(0x22252F),
            over: Color::srgb(0x1E2129),
            osel: Color::srgb(0x262933),
            line: Color::srgb(0x2A2D37),
            ink: Color::srgb(0xECEDF1),
            ink2: Color::srgb(0xA9ADB9),
            ink3: Color::srgb(0x8C91A0),
            sig: Color::srgb(0x9AA4FF),
            ai: Color::srgb(0xE3B35F),
            bad: Color::srgb(0xFF8273),
            c_sms: Color::srgb(0x6AA5FF),
            c_fi: Color::srgb(0x3CCB8A),
            c_dc: Color::srgb(0x8C95FF),
            c_mail: Color::srgb(0xFF7366),
            on_sig: Color::srgb(0x0E0F13),
            scrim: Color::srgb(0x050608).alpha(0.62),
            shadow: Color::BLACK.alpha(0.55),
        }
    }

    pub fn light() -> Theme {
        Theme {
            dark: false,
            bg: Color::srgb(0xF9F9FB),
            hov: Color::srgb(0xF1F2F5),
            rise: Color::srgb(0xEAEBF0),
            bub: Color::srgb(0xE6E8F0),
            over: Color::srgb(0xFFFFFF),
            osel: Color::srgb(0xEEEFF3),
            line: Color::srgb(0xDDDFE7),
            ink: Color::srgb(0x15161B),
            ink2: Color::srgb(0x4C4F5A),
            ink3: Color::srgb(0x5F6370),
            sig: Color::srgb(0x4338D6),
            ai: Color::srgb(0x855300),
            bad: Color::srgb(0xBE2D1A),
            c_sms: Color::srgb(0x1A66E0),
            c_fi: Color::srgb(0x0A7D4C),
            c_dc: Color::srgb(0x5059E0),
            c_mail: Color::srgb(0xD0382A),
            on_sig: Color::srgb(0xF9F9FB),
            scrim: Color::srgb(0x15161B).alpha(0.28),
            shadow: Color::srgb(0x15161B).alpha(0.16),
        }
    }

    pub fn of(dark: bool) -> Theme {
        if dark { Theme::dark() } else { Theme::light() }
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
            Brand::Ai => self.ink2,
            Brand::Other => self.ink3,
        }
    }
}

/// Type roles. Inter for everything in the app; Newsreader only for the first-run headline and
/// empty states; Geist Mono only for code.
pub mod ty {
    use super::*;

    pub const SERIF: Family = Family::Named("Newsreader");

    /// 12/16: times, captions, group labels.
    pub const META: TextStyle = TextStyle::new(12.0, 400.0).lh(16.0);
    pub const META_500: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0);
    pub const META_600: TextStyle = TextStyle::new(12.0, 600.0).lh(16.0);
    pub const META_NUM: TextStyle = TextStyle::new(12.0, 400.0).lh(16.0).features("'tnum' 1");
    pub const META_NUM_500: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0).features("'tnum' 1");
    /// 13/18: previews, notes, secondary lines.
    pub const SM: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
    pub const SM_500: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);
    pub const SM_600: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0);
    pub const SM_NUM: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0).features("'tnum' 1");
    pub const SM_NUM_600: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0).features("'tnum' 1");
    /// 14/20: names, options, controls.
    pub const UI: TextStyle = TextStyle::new(14.0, 400.0).lh(20.0);
    pub const UI_500: TextStyle = TextStyle::new(14.0, 500.0).lh(20.0);
    pub const UI_600: TextStyle = TextStyle::new(14.0, 600.0).lh(20.0);
    /// 15/22: messages.
    pub const MSG: TextStyle = TextStyle::new(15.0, 400.0).lh(22.0).tracking(-0.045);
    pub const MSG_500: TextStyle = TextStyle::new(15.0, 500.0).lh(22.0).tracking(-0.045);
    /// 15/24: long reading (email bodies, AI answers).
    pub const READ: TextStyle = TextStyle::new(15.0, 400.0).lh(24.0).tracking(-0.045);
    /// 16/22 semibold: pane titles.
    pub const TITLE: TextStyle = TextStyle::new(16.0, 600.0).lh(22.0).tracking(-0.176);
    /// 18/24 semibold: overlay headings.
    pub const HEAD: TextStyle = TextStyle::new(18.0, 600.0).lh(24.0).tracking(-0.252);
    pub const HEAD_400: TextStyle = TextStyle::new(18.0, 400.0).lh(24.0).tracking(-0.252);
    /// Newsreader 24/30: empty states.
    pub const EMPTY: TextStyle = TextStyle::new(24.0, 400.0).lh(30.0).tracking(-0.24).family(SERIF);
    /// Newsreader 44/50: the first-run headline.
    pub const DISPLAY: TextStyle = TextStyle::new(44.0, 400.0).lh(50.0).tracking(-0.79).family(SERIF);
    /// 11/16 medium, tabular: keyboard shortcut chips.
    pub const KEY: TextStyle = TextStyle::new(11.0, 500.0).lh(16.0).tracking(0.22).features("'tnum' 1");
    /// Geist Mono 13/20: code.
    pub const CODE: TextStyle = TextStyle::new(13.0, 400.0).lh(20.0).mono();
    /// The unread count inside its pill.
    pub const COUNT: TextStyle = TextStyle::new(11.0, 600.0).lh(18.0).features("'tnum' 1");
}

/// Bundled fonts: Inter (variable), Newsreader and Geist Mono. All under the SIL OFL; licences
/// sit beside them in `assets/fonts`.
pub const FONTS: &[&[u8]] = &[
    include_bytes!("../../assets/fonts/InterVariable.ttf"),
    include_bytes!("../../assets/fonts/Newsreader-Regular.ttf"),
    include_bytes!("../../assets/fonts/GeistMono.ttf"),
];

pub const FAMILIES: (&str, &str) = ("Inter", "Geist Mono");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_themes_keep_the_signal_distinct_from_ink() {
        for t in [Theme::dark(), Theme::light()] {
            assert_ne!(t.sig, t.ink);
            assert_ne!(t.ai, t.sig);
            assert_ne!(t.bg, t.rise);
        }
    }
}
