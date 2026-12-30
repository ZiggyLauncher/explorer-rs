//! Direct2D drawing on a DirectComposition swap chain. All coordinates are DIPs.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::{DefaultHasher, Entry};
use std::hash::{Hash, Hasher};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::SHGetImageList;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::*;
use windows_numerics::Vector2;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub fn r(x: f32, y: f32, w: f32, h: f32) -> R {
    R { x, y, w, h }
}
impl R {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn hits(&self, o: &R) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    pub fn inset(&self, d: f32) -> R {
        r(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
    fn d2(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}
fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}
/// 0xAARRGGBB
fn col(c: u32) -> D2D1_COLOR_F {
    let f = |s: u32| (c >> s & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: f(16), g: f(8), b: f(0), a: f(24) }
}
pub fn fade(c: u32, a: f32) -> u32 {
    (((c >> 24) as f32 * a) as u32) << 24 | c & 0xff_ffff
}

/// Text styles. `T*` is the toolbar font, `L*` the list font, `G*` icon glyphs.
#[derive(Clone, Copy, PartialEq)]
pub enum F {
    T12,
    T12B,
    T14,
    T14B,
    T20B,
    L12,
    L12R,
    L12C,
    L12W,
    /// Item names: ClearType like the lists, but with natural spacing.
    N12,
    G8,
    G10,
    G12,
    G14,
    G16,
    G20,
}

pub struct Gfx {
    d3d: ID3D11Device,
    dxgi: IDXGIFactory2,
    fac: ID2D1Factory1,
    comp: IDCompositionDevice,
    pub dc: ID2D1DeviceContext,
    br: ID2D1SolidColorBrush,
    caps: ID2D1StrokeStyle1,
    dw: IDWriteFactory,
    fmts: Vec<IDWriteTextFormat>,
    paths: RefCell<HashMap<usize, ID2D1PathGeometry1>>,
    lists: [Option<IImageList>; 5],
    icons: RefCell<HashMap<(i32, usize), Option<ID2D1Bitmap1>>>,
    thumbs: RefCell<HashMap<u64, (Option<ID2D1Bitmap1>, u64)>>,
    thumb_bytes: Cell<usize>,
    frame: Cell<u64>,
    buf: RefCell<Vec<u16>>,
    /// Finished text layouts by (text, style, width, height), with the frame that last used them.
    texts: RefCell<HashMap<(u64, u8, u32, u32), (IDWriteTextLayout, u64)>>,
    pub scale: Cell<f32>,
}
pub struct Surf {
    sc: IDXGISwapChain1,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    bmp: Option<ID2D1Bitmap1>,
    size: (u32, u32),
}
impl F {
    /// Explorer draws its lists and panes with ClearType and whole-pixel spacing, its toolbars in greyscale.
    fn list(self) -> bool {
        matches!(self, F::L12 | F::L12R | F::L12C | F::L12W)
    }
}
const THUMB_CAP: usize = 96 << 20;

fn props(target: bool) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: if target { D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW } else { D2D1_BITMAP_OPTIONS_NONE },
        ..Default::default()
    }
}

/// Moves a new `Gfx` from the thread that made it to the UI thread, which is then its only user.
pub struct Handover(pub Gfx);
unsafe impl Send for Handover {}

/// Loads the fonts into DirectWrite's shared cache while the graphics device is being created.
pub fn warm_fonts() {
    unsafe {
        let Ok(dw) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) else { return };
        for (fam, s) in [(w!("Segoe UI"), "Name 0123"), (w!("Segoe UI Variable Small"), "Name 0123"), (w!("Segoe UI Variable Text"), "Name 0123"), (w!("Segoe Fluent Icons"), "\u{e80f}")] {
            if let Ok(f) = dw.CreateTextFormat(fam, None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 12.0, w!("en-us")) {
                let t: Vec<u16> = s.encode_utf16().collect();
                if let Ok(l) = dw.CreateTextLayout(&t, &f, 1000.0, 100.0) {
                    let _ = l.GetMetrics(&mut Default::default());
                }
            }
        }
    }
}

impl Gfx {
    pub fn new() -> Result<Self> {
        unsafe {
            let mut d3d = None;
            for ty in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                if D3D11CreateDevice(None, ty, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None).is_ok() {
                    break;
                }
            }
            let d3d = d3d.ok_or(E_FAIL)?;
            let dx: IDXGIDevice1 = d3d.cast()?;
            dx.SetMaximumFrameLatency(1)?;
            let fac: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dc = fac.CreateDevice(&dx)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let br = dc.CreateSolidColorBrush(&col(!0), None)?;
            let caps = fac.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 10.0, ..Default::default() },
                None,
            )?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let ui = w!("Segoe UI Variable Text");
            let small = w!("Segoe UI Variable Small");
            let ls = w!("Segoe UI");
            let ic = w!("Segoe Fluent Icons");
            use DWRITE_FONT_WEIGHT_NORMAL as N;
            use DWRITE_FONT_WEIGHT_SEMI_BOLD as SB;
            let (lead, mid, trail) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING);
            let mut fmts = vec![];
            for (fam, size, weight, align, wrap) in [
                (small, 12.0, N, lead, false),
                (small, 12.0, SB, lead, false),
                (ui, 14.0, N, lead, false),
                (ui, 14.0, SB, lead, false),
                (ui, 20.0, SB, lead, false),
                (ls, 12.0, N, lead, false),
                (ls, 12.0, N, trail, false),
                (ls, 12.0, N, mid, true),
                (ls, 12.0, N, lead, true),
                (ls, 12.0, N, lead, false),
                (ic, 8.0, N, mid, false),
                (ic, 10.0, N, mid, false),
                (ic, 12.0, N, mid, false),
                (ic, 14.0, N, mid, false),
                (ic, 16.0, N, mid, false),
                (ic, 20.0, N, mid, false),
            ] {
                let f = dw.CreateTextFormat(fam, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
                f.SetTextAlignment(align)?;
                f.SetParagraphAlignment(if wrap { DWRITE_PARAGRAPH_ALIGNMENT_NEAR } else { DWRITE_PARAGRAPH_ALIGNMENT_CENTER })?;
                f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_EMERGENCY_BREAK } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
                if fam.0 != ic.0 {
                    let dots = dw.CreateEllipsisTrimmingSign(&f)?;
                    f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &dots)?;
                }
                fmts.push(f);
            }
            Ok(Self {
                dxgi: dx.GetAdapter()?.GetParent()?,
                comp: DCompositionCreateDevice(&dx)?,
                d3d,
                fac,
                dc,
                br,
                caps,
                dw,
                fmts,
                paths: Default::default(),
                // SHIL_LARGE 32, SHIL_SMALL 16, SHIL_EXTRALARGE 48, SHIL_SYSSMALL, SHIL_JUMBO 256
                lists: [0, 1, 2, 3, 4].map(|i| SHGetImageList(i).ok()),
                icons: Default::default(),
                thumbs: Default::default(),
                thumb_bytes: Cell::new(0),
                frame: Cell::new(0),
                buf: Default::default(),
                texts: Default::default(),
                scale: Cell::new(1.0),
            })
        }
    }

    // ---------- surfaces ----------

    pub fn surface(&self, hwnd: HWND, w: u32, h: u32) -> Result<Surf> {
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w.max(1),
                Height: h.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3, // With two, one frame in twenty came too late for the display.
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let sc = self.dxgi.CreateSwapChainForComposition(&self.d3d, &desc, None)?;
            let target = self.comp.CreateTargetForHwnd(hwnd, true)?;
            let visual = self.comp.CreateVisual()?;
            visual.SetContent(&sc)?;
            target.SetRoot(&visual)?;
            self.comp.Commit()?;
            Ok(Surf { sc, _target: target, _visual: visual, bmp: None, size: (desc.Width, desc.Height) })
        }
    }
    pub fn begin(&self, s: &mut Surf, w: u32, h: u32, scale: f32) -> Result<()> {
        unsafe {
            let size = (w.max(1), h.max(1));
            if s.size != size {
                self.dc.SetTarget(None);
                s.bmp = None;
                s.sc.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                s.size = size;
            }
            if s.bmp.is_none() {
                let back: IDXGISurface = s.sc.GetBuffer(0)?;
                s.bmp = Some(self.dc.CreateBitmapFromDxgiSurface(&back, Some(&props(true)))?);
            }
            if self.scale.replace(scale) != scale {
                self.texts.borrow_mut().clear();
            }
            self.frame.set(self.frame.get() + 1);
            if self.texts.borrow().len() > 4000 {
                let old = self.frame.get().saturating_sub(3);
                self.texts.borrow_mut().retain(|_, t| t.1 >= old);
            }
            self.dc.SetTarget(s.bmp.as_ref().unwrap());
            self.dc.SetDpi(96.0 * scale, 96.0 * scale);
            self.dc.BeginDraw();
            self.dc.Clear(None);
            Ok(())
        }
    }
    /// Always presents in step with the display: no wasted frames, and window captures stay consistent.
    pub fn end(&self, s: &Surf) -> Result<()> {
        unsafe {
            self.dc.EndDraw(None, None)?;
            self.dc.SetTarget(None);
            s.sc.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    // ---------- shapes ----------

    /// Snap to the physical pixel grid.
    pub fn px(&self, v: f32) -> f32 {
        (v * self.scale.get()).round() / self.scale.get()
    }
    pub fn hair(&self) -> f32 {
        1.0 / self.scale.get()
    }
    fn snap(&self, a: R) -> R {
        let (x, y) = (self.px(a.x), self.px(a.y));
        r(x, y, self.px(a.right()) - x, self.px(a.bottom()) - y)
    }
    fn brush(&self, c: u32) -> &ID2D1SolidColorBrush {
        unsafe { self.br.SetColor(&col(c)) };
        &self.br
    }
    pub fn fill(&self, a: R, c: u32) {
        unsafe { self.dc.FillRectangle(&self.snap(a).d2(), self.brush(c)) }
    }
    pub fn round(&self, a: R, rad: f32, c: u32) {
        unsafe { self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: self.snap(a).d2(), radiusX: rad, radiusY: rad }, self.brush(c)) }
    }
    /// One physical pixel outline, drawn inside the rectangle.
    pub fn frame(&self, a: R, rad: f32, c: u32) {
        let h = self.hair();
        let q = self.snap(a).inset(h / 2.0);
        unsafe { self.dc.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: q.d2(), radiusX: rad, radiusY: rad }, self.brush(c), h, None) }
    }
    pub fn hline(&self, x: f32, y: f32, w: f32, c: u32) {
        let y = self.px(y);
        unsafe { self.dc.FillRectangle(&r(self.px(x), y, self.px(w), self.hair()).d2(), self.brush(c)) }
    }
    pub fn vline(&self, x: f32, y: f32, h: f32, c: u32) {
        let x = self.px(x);
        unsafe { self.dc.FillRectangle(&r(x, self.px(y), self.hair(), self.px(h)).d2(), self.brush(c)) }
    }
    pub fn clip(&self, a: R) {
        unsafe { self.dc.PushAxisAlignedClip(&self.snap(a).d2(), D2D1_ANTIALIAS_MODE_ALIASED) }
    }
    pub fn unclip(&self) {
        unsafe { self.dc.PopAxisAlignedClip() }
    }
    /// Mini path language: M L C Z like SVG, `O cx cy r` circle, `R x0 y0 x1 y1 rad` rounded box.
    fn geometry(&self, d: &'static str) -> Result<ID2D1PathGeometry1> {
        if let Some(g) = self.paths.borrow().get(&(d.as_ptr() as usize)) {
            return Ok(g.clone());
        }
        unsafe {
            let g = self.fac.CreatePathGeometry()?;
            let s = g.Open()?;
            let mut t = d.split_ascii_whitespace();
            let mut open = false;
            let arc = |x, y, q| s.AddArc(&D2D1_ARC_SEGMENT { point: v2(x, y), size: D2D_SIZE_F { width: q, height: q }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: D2D1_ARC_SIZE_SMALL });
            while let Some(op) = t.next() {
                let mut n = || t.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
                if matches!(op, "M" | "O" | "R") && std::mem::take(&mut open) {
                    s.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                match op {
                    "M" => {
                        s.BeginFigure(v2(n(), n()), D2D1_FIGURE_BEGIN_FILLED);
                        open = true;
                    }
                    "L" => s.AddLine(v2(n(), n())),
                    "C" => s.AddBezier(&D2D1_BEZIER_SEGMENT { point1: v2(n(), n()), point2: v2(n(), n()), point3: v2(n(), n()) }),
                    "O" => {
                        let (x, y, q) = (n(), n(), n());
                        s.BeginFigure(v2(x - q, y), D2D1_FIGURE_BEGIN_FILLED);
                        arc(x + q, y, q);
                        arc(x - q, y, q);
                        s.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                    "R" => {
                        let (x0, y0, x1, y1, q) = (n(), n(), n(), n(), n());
                        s.BeginFigure(v2(x0 + q, y0), D2D1_FIGURE_BEGIN_FILLED);
                        s.AddLine(v2(x1 - q, y0));
                        arc(x1, y0 + q, q);
                        s.AddLine(v2(x1, y1 - q));
                        arc(x1 - q, y1, q);
                        s.AddLine(v2(x0 + q, y1));
                        arc(x0, y1 - q, q);
                        s.AddLine(v2(x0, y0 + q));
                        arc(x0 + q, y0, q);
                        s.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                    "Z" if std::mem::take(&mut open) => s.EndFigure(D2D1_FIGURE_END_CLOSED),
                    _ => {}
                }
            }
            if open {
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            }
            s.Close()?;
            self.paths.borrow_mut().insert(d.as_ptr() as usize, g.clone());
            Ok(g)
        }
    }
    /// Stroke a 16x16 path at (x, y).
    pub fn path(&self, d: &'static str, x: f32, y: f32, c: u32) {
        let Ok(g) = self.geometry(d) else { return };
        let k = self.scale.get();
        // Device contexts map transforms in DIPs; dpi scaling is applied on top.
        let mut m = windows_numerics::Matrix3x2::identity();
        m.M31 = (x * k).round() / k;
        m.M32 = (y * k).round() / k;
        unsafe {
            self.dc.SetTransform(&m);
            self.dc.DrawGeometry(&g, self.brush(c), 1.0, &self.caps);
            self.dc.SetTransform(&windows_numerics::Matrix3x2::identity());
        }
    }

    /// Tab outline: rounded on top, flared outwards at the bottom.
    pub fn tab(&self, a: R, rad: f32, c: u32) {
        let a = self.snap(a);
        let build = || unsafe {
            let g = self.fac.CreatePathGeometry()?;
            let s = g.Open()?;
            let arc = |x, y, dir| s.AddArc(&D2D1_ARC_SEGMENT { point: v2(x, y), size: D2D_SIZE_F { width: rad, height: rad }, rotationAngle: 0.0, sweepDirection: dir, arcSize: D2D1_ARC_SIZE_SMALL });
            let (cw, ccw) = (D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE);
            let (l, t, r, b) = (a.x, a.y, a.right(), a.bottom());
            s.BeginFigure(v2(l - rad, b), D2D1_FIGURE_BEGIN_FILLED);
            arc(l, b - rad, ccw);
            s.AddLine(v2(l, t + rad));
            arc(l + rad, t, cw);
            s.AddLine(v2(r - rad, t));
            arc(r, t + rad, cw);
            s.AddLine(v2(r, b - rad));
            arc(r + rad, b, ccw);
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
            s.Close()?;
            Ok::<_, Error>(g)
        };
        if let Ok(g) = build() {
            unsafe { self.dc.FillGeometry(&g, self.brush(c), None) }
        }
    }

    // ---------- text ----------

    /// Like `text`, but cut off at the edge instead of ending in dots (the navigation pane does this).
    pub fn text_cut(&self, s: &str, f: F, a: R, c: u32) {
        self.clip(a);
        self.text(s, f, r(a.x, a.y, 10000.0, a.h), c);
        self.unclip();
    }

    pub fn text(&self, s: &str, f: F, a: R, c: u32) {
        let mut b = self.buf.borrow_mut();
        b.clear();
        b.extend(s.encode_utf16());
        self.text16(&b, f, a, c);
    }
    pub fn text16(&self, s: &[u16], f: F, a: R, c: u32) {
        if a.w <= 0.0 || s.is_empty() {
            return;
        }
        let mut h = DefaultHasher::new();
        s.hash(&mut h);
        let mut cache = self.texts.borrow_mut();
        // Measuring and wrapping text is the slowest part of a frame, so it is done once per text.
        let l = match cache.entry((h.finish(), f as u8, a.w.to_bits(), a.h.to_bits())) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let Ok(l) = self.layout(s, f, a.w, a.h) else { return };
                e.insert((l, 0))
            }
        };
        l.1 = self.frame.get();
        unsafe {
            self.dc.SetTextAntialiasMode(if f == F::N12 || f.list() { D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE } else { D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE });
            self.dc.DrawTextLayout(v2(a.x, a.y), &l.0, self.brush(c), D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        }
    }
    /// Icon glyph centred on (cx, cy).
    pub fn glyph(&self, g: u16, f: F, cx: f32, cy: f32, c: u32) {
        unsafe {
            self.dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.dc.DrawText(&[g], &self.fmts[f as usize], &r(cx - 16.0, cy - 16.0, 32.0, 32.0).d2(), self.brush(c), D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL)
        }
    }
    pub fn layout(&self, s: &[u16], f: F, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let t = &self.fmts[f as usize];
        unsafe { if f.list() { self.dw.CreateGdiCompatibleTextLayout(s, t, w, h, self.scale.get(), None, true) } else { self.dw.CreateTextLayout(s, t, w, h) } }
    }
    /// (width, height) of the text, wrapped to `max`.
    pub fn measure(&self, s: &str, f: F, max: f32) -> (f32, f32) {
        let w: Vec<u16> = s.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Ok(l) = self.layout(&w, f, max, 10000.0) {
            let _ = unsafe { l.GetMetrics(&mut m) };
        }
        (m.widthIncludingTrailingWhitespace, m.height)
    }
    pub fn width(&self, s: &str, f: F) -> f32 {
        self.measure(s, f, 10000.0).0
    }
    /// X offset of the caret before character `i`.
    pub fn caret_x(&self, s: &[u16], f: F, i: usize) -> f32 {
        let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        if let Ok(l) = self.layout(s, f, 100000.0, 32.0) {
            let _ = unsafe { l.HitTestTextPosition(i as u32, false, &mut x, &mut y, &mut m) };
        }
        x
    }
    pub fn char_at(&self, s: &[u16], f: F, x: f32) -> usize {
        let (mut t, mut i, mut m) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
        if let Ok(l) = self.layout(s, f, 100000.0, 32.0) {
            let _ = unsafe { l.HitTestPoint(x, 16.0, &mut t, &mut i, &mut m) };
        }
        (m.textPosition as usize + if t.as_bool() { m.length as usize } else { 0 }).min(s.len())
    }

    // ---------- images ----------

    fn bitmap(&self, w: u32, h: u32, px: &[u8]) -> Option<ID2D1Bitmap1> {
        unsafe { self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr() as _), w * 4, &props(false)).ok() }
    }
    fn draw(&self, b: &ID2D1Bitmap1, a: R, alpha: f32) {
        unsafe {
            let s = b.GetPixelSize();
            let k = self.scale.get();
            let exact = (a.w * k).round() as u32 == s.width;
            let mode = if exact { D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR } else { D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC };
            self.dc.DrawBitmap(b, Some(&self.snap(a).d2()), alpha, mode, None, None);
        }
    }
    /// System image-list icon (index in the low 24 bits, overlay in the high 8).
    pub fn icon(&self, idx: i32, x: f32, y: f32, size: f32, alpha: f32) {
        if idx < 0 && idx as u32 >> 24 == 255 {
            return;
        }
        let want = size * self.scale.get();
        // The small and large lists already hold icons at the system DPI.
        let list = if want <= 24.0 { 1 } else if want <= 40.0 { 0 } else if want <= 60.0 { 2 } else { 4 };
        let mut cache = self.icons.borrow_mut();
        let b = cache.entry((idx, list)).or_insert_with(|| unsafe {
            let ov = (idx as u32 >> 24) << 8;
            let h = self.lists[list].as_ref()?.GetIcon(idx & 0xff_ffff, ILD_TRANSPARENT.0 | ov).ok()?;
            let b = icon_bits(h).and_then(|(w, h, px)| self.bitmap(w, h, &px));
            let _ = DestroyIcon(h);
            b
        });
        if let Some(b) = b {
            self.draw(b, r(x, y, size, size), alpha);
        }
    }
    pub fn put_thumb(&self, key: u64, w: u32, h: u32, px: &[u8]) {
        let b = if px.is_empty() { None } else { self.bitmap(w, h, px) };
        self.thumb_bytes.set(self.thumb_bytes.get() + px.len());
        let mut t = self.thumbs.borrow_mut();
        t.insert(key, (b, self.frame.get()));
        if self.thumb_bytes.get() > THUMB_CAP {
            // Drop everything not drawn recently.
            let old = self.frame.get().saturating_sub(4);
            t.retain(|_, v| v.1 >= old);
            self.thumb_bytes.set(
                t.values()
                    .filter_map(|v| v.0.as_ref())
                    .map(|b| unsafe { b.GetPixelSize() })
                    .map(|s| (s.width * s.height * 4) as usize)
                    .sum(),
            );
        }
    }
    /// None = not loaded yet, Some(false) = there is no thumbnail, Some(true) = drawn.
    pub fn thumb(&self, key: u64, a: R, alpha: f32) -> Option<bool> {
        let mut t = self.thumbs.borrow_mut();
        let e = t.get_mut(&key)?;
        e.1 = self.frame.get();
        let Some(b) = &e.0 else { return Some(false) };
        let s = unsafe { b.GetPixelSize() };
        let (w, h) = (s.width as f32 / self.scale.get(), s.height as f32 / self.scale.get());
        let k = (a.w / w).min(a.h / h).min(1.0);
        let (w, h) = (w * k, h * k);
        self.draw(b, r(a.x + (a.w - w) / 2.0, a.y + (a.h - h) / 2.0, w, h), alpha);
        Some(true)
    }
    pub fn forget_thumbs(&self) {
        self.thumbs.borrow_mut().clear();
        self.thumb_bytes.set(0);
    }
}

fn icon_bits(h: HICON) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(h, &mut ii).ok()?;
        let bits = |b: HBITMAP| crate::shell::bitmap_bits(b);
        let color = bits(ii.hbmColor);
        let mask = bits(ii.hbmMask);
        let _ = DeleteObject(ii.hbmColor.into());
        let _ = DeleteObject(ii.hbmMask.into());
        let (w, h, mut px) = color?;
        if px.chunks_exact(4).all(|p| p[3] == 255) {
            // Old icon without alpha: transparency comes from the mask.
            if let Some((_, _, m)) = mask {
                px.chunks_exact_mut(4).zip(m.chunks_exact(4)).for_each(|(p, m)| p[3] = if m[0] != 0 { 0 } else { 255 });
            }
        }
        for p in px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = (*c as u32 * a / 255) as u8;
            }
        }
        Some((w, h, px))
    }
}
