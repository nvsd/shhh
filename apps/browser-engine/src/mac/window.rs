//! The window: frameless and borderless, hanging from the top of the screen under the notch.
//! Short of full screen, a black wrapper surrounds the page ([`crate::layout`]). Opening grows
//! it out of the notch by animating a mask from the notch's rect to the whole window; closing
//! runs that backwards.

use std::cell::Cell;
use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSScreen, NSStatusWindowLevel, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_quartz_core::{
    CACornerMask, CALayer, CAMediaTimingFunction, CATransaction, kCACornerCurveContinuous,
    kCAMediaTimingFunctionEaseOut,
};

use crate::layout::{self, Layout, Rect, Size};
use crate::machine::ANIMATION;

/// The notch on 14" and 16" MacBook Pros, for displays without one.
const FALLBACK_NOTCH_W: f64 = 185.0;
/// The notch's own bottom corners, where the window starts and ends.
const NOTCH_RADIUS: f64 = 10.0;

define_class!(
    /// A borderless window that can still take the keyboard.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    struct KeyWindow;

    impl KeyWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            true
        }
    }
);

pub struct Shell {
    window: Retained<KeyWindow>,
    /// The content view: the black wrapper.
    wrapper: Retained<NSView>,
    /// Holds the page, with its corners rounded.
    page: Retained<NSView>,
    /// CEF's view inside `page`, once the browser exists.
    cef: Cell<Option<*mut NSView>>,
    /// Grows the window out of the notch and back.
    mask: Retained<CALayer>,
    layout: Cell<Layout>,
}

fn ns(r: Rect) -> CGRect {
    CGRect { origin: CGPoint { x: r.x, y: r.y }, size: CGSize { width: r.w, height: r.h } }
}

fn black() -> Retained<objc2_core_graphics::CGColor> {
    NSColor::blackColor().CGColor()
}

/// The display with a notch (else the main one), and the notch's width and height there: the
/// menu bar's height on a display without one.
fn screen(mtm: MainThreadMarker) -> (Rect, (f64, f64)) {
    let screens = NSScreen::screens(mtm);
    let notched = screens.iter().find(|s| s.safeAreaInsets().top > 0.0);
    let Some(screen) = notched.or_else(|| NSScreen::mainScreen(mtm)) else {
        return (Rect { x: 0.0, y: 0.0, w: 1512.0, h: 982.0 }, (FALLBACK_NOTCH_W, 32.0));
    };
    let f = screen.frame();
    let whole = Rect { x: f.origin.x, y: f.origin.y, w: f.size.width, h: f.size.height };
    let top = screen.safeAreaInsets().top;
    if top > 0.0 {
        let (l, r) = (screen.auxiliaryTopLeftArea(), screen.auxiliaryTopRightArea());
        let w = r.origin.x - (l.origin.x + l.size.width);
        return (whole, (if w > 0.0 { w } else { FALLBACK_NOTCH_W }, top));
    }
    let v = screen.visibleFrame();
    let bar = (f.origin.y + f.size.height) - (v.origin.y + v.size.height);
    (whole, (FALLBACK_NOTCH_W, bar.clamp(24.0, 40.0)))
}

impl Shell {
    pub fn new() -> Shell {
        let mtm = MainThreadMarker::new().expect("the browser's window is made on the main thread");
        let zero = ns(Rect { x: 0.0, y: 0.0, w: 400.0, h: 300.0 });
        let this = KeyWindow::alloc(mtm).set_ivars(());
        let window: Retained<KeyWindow> = unsafe {
            msg_send![super(this), initWithContentRect: zero, styleMask: NSWindowStyleMask::Borderless, backing: NSBackingStoreType::Buffered, defer: false]
        };
        // SAFETY: the window is kept alive by `Shell` and never closed, only ordered out.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        // No shadow: its rim shows as a grey hairline around the black wrapper.
        window.setHasShadow(false);
        // Above the menu bar, so the wrapper runs up into the notch; Shhh's island stays above
        // this, one level up.
        window.setLevel(NSStatusWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );

        let wrapper = NSView::initWithFrame(NSView::alloc(mtm), zero);
        wrapper.setWantsLayer(true);
        let page = NSView::initWithFrame(NSView::alloc(mtm), zero);
        page.setWantsLayer(true);
        page.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        wrapper.addSubview(&page);
        window.setContentView(Some(&wrapper));

        let bottom = CACornerMask::LayerMinXMinYCorner | CACornerMask::LayerMaxXMinYCorner;
        if let Some(layer) = wrapper.layer() {
            layer.setBackgroundColor(Some(&black()));
            layer.setMaskedCorners(bottom);
            // SAFETY: a constant AppKit provides.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
        }
        if let Some(layer) = page.layer() {
            layer.setBackgroundColor(Some(&black()));
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
        }
        let mask = CALayer::new();
        mask.setBackgroundColor(Some(&black()));
        mask.setMaskedCorners(bottom);
        mask.setCornerCurve(unsafe { kCACornerCurveContinuous });

        let (scr, notch) = screen(mtm);
        let first = layout::layout(Size::Half, scr, notch);
        Shell { window, wrapper, page, cef: Cell::new(None), mask, layout: Cell::new(first) }
    }

    /// Moves the window to `size`: grown out of the notch when `drop`, grown or shrunk from
    /// where it was otherwise. The window jumps to its new frame at once and a mask animates
    /// from the old shape, so the page is laid out once, at its final size.
    pub fn place(&self, size: Size, drop: bool) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let (scr, notch) = screen(mtm);
        let was = self.layout.get();
        let lay = layout::layout(size, scr, notch);
        self.layout.set(lay);
        let (from, from_radius) = if drop {
            (lay.notch, NOTCH_RADIUS)
        } else {
            // The old window, in the new one's coordinates.
            let w = was.window;
            (Rect { x: w.x - lay.window.x, y: w.y - lay.window.y, w: w.w, h: w.h }, was.outer)
        };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.window.setFrame_display(ns(lay.window), true);
        self.fit(lay);
        self.mask.setFrame(ns(from));
        self.mask.setCornerRadius(from_radius);
        if let Some(layer) = self.wrapper.layer() {
            // SAFETY: the mask is a plain layer of our own, not another view's.
            unsafe { layer.setMask(Some(&self.mask)) };
        }
        CATransaction::commit();
        self.window.orderFrontRegardless();
        self.animate(|| {
            self.mask.setFrame(ns(Rect { x: 0.0, y: 0.0, w: lay.window.w, h: lay.window.h }));
            self.mask.setCornerRadius(lay.outer);
        });
    }

    /// Folds the window back into the notch. [`Shell::hide`] takes it away after.
    pub fn retract(&self) {
        let lay = self.layout.get();
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.mask.setFrame(ns(Rect { x: 0.0, y: 0.0, w: lay.window.w, h: lay.window.h }));
        self.mask.setCornerRadius(lay.outer);
        if let Some(layer) = self.wrapper.layer() {
            unsafe { layer.setMask(Some(&self.mask)) };
        }
        CATransaction::commit();
        self.animate(|| {
            self.mask.setFrame(ns(lay.notch));
            self.mask.setCornerRadius(NOTCH_RADIUS);
        });
    }

    pub fn hide(&self) {
        self.window.orderOut(None);
        self.unmask();
    }

    pub fn focus(&self) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        #[allow(deprecated)]
        objc2_app_kit::NSApp(mtm).activateIgnoringOtherApps(true);
        self.window.makeKeyAndOrderFront(None);
    }

    /// The view the page goes in, for CEF.
    pub fn page_view(&self) -> *mut c_void {
        Retained::as_ptr(&self.page).cast_mut().cast()
    }

    /// The page's size, for CEF.
    pub fn page_bounds(&self) -> cef::Rect {
        let p = self.layout.get().page;
        cef::Rect { x: 0, y: 0, width: p.w as i32, height: p.h as i32 }
    }

    /// CEF made its view in the page: keep it filling the page.
    pub fn adopt(&self, view: *mut c_void) {
        let view = view.cast::<NSView>();
        if view.is_null() {
            return;
        }
        self.cef.set(Some(view));
        // SAFETY: CEF's view lives as long as the browser, which outlives every use here (the
        // window only changes while the browser is open).
        if let Some(view) = unsafe { view.as_ref() } {
            view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        }
        self.fit(self.layout.get());
    }

    /// CEF is closing the page: take its view out of the window.
    pub fn release(&self) {
        // SAFETY: as in `adopt`; the view is still alive while CEF closes it.
        if let Some(view) = self.cef.take().and_then(|v| unsafe { v.as_ref() }) {
            view.removeFromSuperview();
        }
    }

    fn fit(&self, lay: Layout) {
        self.page.setFrame(ns(lay.page));
        if let Some(layer) = self.wrapper.layer() {
            layer.setCornerRadius(lay.outer);
        }
        if let Some(layer) = self.page.layer() {
            layer.setCornerRadius(lay.inner);
        }
        // SAFETY: as in `adopt`.
        if let Some(view) = self.cef.get().and_then(|v| unsafe { v.as_ref() }) {
            view.setFrame(ns(Rect { x: 0.0, y: 0.0, w: lay.page.w, h: lay.page.h }));
        }
    }

    fn unmask(&self) {
        if let Some(layer) = self.wrapper.layer() {
            unsafe { layer.setMask(None) };
        }
    }

    /// Runs `change` as one eased animation of [`ANIMATION`] seconds.
    fn animate(&self, change: impl FnOnce()) {
        CATransaction::begin();
        CATransaction::setAnimationDuration(ANIMATION);
        // SAFETY: a constant Core Animation provides.
        let ease = CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionEaseOut });
        CATransaction::setAnimationTimingFunction(Some(&ease));
        change();
        CATransaction::commit();
    }
}
