//! Where the browser sits: a frameless window hanging from the top of the screen, centred on the
//! notch, at half, most or all of the screen. Short of full screen, a black wrapper
//! [`PAD`] points wide surrounds the page, its corners concentric with the page's.
//!
//! Rects are in Cocoa's coordinates (origin bottom-left, points), so the code stays testable by
//! eye without AppKit.

/// How much of the screen the browser takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// 50% of the screen's width and height.
    Half,
    /// 80%.
    Most,
    /// All of it, under the notch.
    Full,
}

impl Size {
    pub fn parse(word: &str) -> Option<Size> {
        match word {
            "half" | "50" | "50%" => Some(Size::Half),
            "most" | "80" | "80%" => Some(Size::Most),
            "full" | "100" | "100%" => Some(Size::Full),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Size::Half => "half",
            Size::Most => "most",
            Size::Full => "full",
        }
    }

    fn fraction(self) -> f64 {
        match self {
            Size::Half => 0.5,
            Size::Most => 0.8,
            Size::Full => 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The black wrapper's width around the page, short of full screen.
pub const PAD: f64 = 4.0;
/// The page's corner radius, short of full screen. The wrapper's is this plus [`PAD`], so the
/// two curves stay concentric.
pub const RADIUS: f64 = 14.0;

/// One size's geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// The window, in screen coordinates.
    pub window: Rect,
    /// The page, in the window's content coordinates.
    pub page: Rect,
    /// The wrapper's bottom corners. Its top runs into the top of the screen, like the notch.
    pub outer: f64,
    /// The page's corners.
    pub inner: f64,
    /// The notch, in the window's content coordinates: where the window grows from.
    pub notch: Rect,
}

/// `screen` is the whole display; `notch` the camera housing's width and height (or the menu
/// bar's height, on a display without one).
pub fn layout(size: Size, screen: Rect, notch: (f64, f64)) -> Layout {
    let (w, h) = match size {
        Size::Full => (screen.w, screen.h),
        _ => ((screen.w * size.fraction()).round(), (screen.h * size.fraction()).round()),
    };
    let w = w.max(notch.0 + 2.0 * (RADIUS + PAD));
    let window = Rect { x: screen.x + ((screen.w - w) / 2.0).round(), y: screen.y + screen.h - h, w, h };
    let (pad, outer, inner) = match size {
        Size::Full => (0.0, 0.0, 0.0),
        _ => (PAD, RADIUS + PAD, RADIUS),
    };
    // Under the notch: the page starts below the camera, one wrapper-width further down.
    let top = notch.1 + pad;
    let page = Rect { x: pad, y: pad, w: w - 2.0 * pad, h: (h - pad - top).max(1.0) };
    let notch = Rect { x: ((w - notch.0) / 2.0).round(), y: h - notch.1, w: notch.0, h: notch.1 };
    Layout { window, page, outer, inner, notch }
}
