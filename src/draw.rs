//! Drawing of the browser's own surfaces: Direct2D and DirectWrite on the CPU,
//! into one shared memory DC. No graphics device is ever made.
//!
//! All coordinates are physical pixels of the client area. UI thread only,
//! except `Bitmap`, which is plain data and may be decoded on any thread that
//! has COM initialised.

use crate::settings::{self, K};
use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::{GENERIC_READ, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VT_UI2;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

/// A buffer larger than this many pixels is given back after the paint.
const KEEP_PIXELS: i32 = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect { pub l: f32, pub t: f32, pub r: f32, pub b: f32 }

impl Rect {
    pub const fn new(l: f32, t: f32, r: f32, b: f32) -> Rect { Rect { l, t, r, b } }
    /// Left, top, width, height.
    pub fn at(x: f32, y: f32, w: f32, h: f32) -> Rect { Rect { l: x, t: y, r: x + w, b: y + h } }
    pub fn w(&self) -> f32 { self.r - self.l }
    pub fn h(&self) -> f32 { self.b - self.t }
    pub fn is_empty(&self) -> bool { self.r <= self.l || self.b <= self.t }
    pub fn inset(&self, d: f32) -> Rect { self.inset2(d, d) }
    pub fn inset2(&self, x: f32, y: f32) -> Rect { Rect { l: self.l + x, t: self.t + y, r: self.r - x, b: self.b - y } }
    pub fn offset(&self, x: f32, y: f32) -> Rect { Rect { l: self.l + x, t: self.t + y, r: self.r + x, b: self.b + y } }
    pub fn contains(&self, x: f32, y: f32) -> bool { x >= self.l && x < self.r && y >= self.t && y < self.b }
    pub fn intersect(&self, o: &Rect) -> Rect { Rect { l: self.l.max(o.l), t: self.t.max(o.t), r: self.r.min(o.r), b: self.b.min(o.b) } }
    pub fn intersects(&self, o: &Rect) -> bool { !self.intersect(o).is_empty() }
    /// A box of this size in the middle, on whole pixels.
    pub fn center(&self, w: f32, h: f32) -> Rect {
        Rect::at((self.l + (self.w() - w) / 2.0).round(), (self.t + (self.h() - h) / 2.0).round(), w, h)
    }
    /// Rounded outwards, so invalidating it covers everything drawn in it.
    pub fn to_rect(&self) -> RECT {
        RECT { left: self.l.floor() as i32, top: self.t.floor() as i32, right: self.r.ceil() as i32, bottom: self.b.ceil() as i32 }
    }
    fn d2d(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.l, top: self.t, right: self.r, bottom: self.b } }
}
impl From<RECT> for Rect {
    fn from(r: RECT) -> Rect { Rect { l: r.left as f32, t: r.top as f32, r: r.right as f32, b: r.bottom as f32 } }
}
impl From<Rect> for RECT {
    fn from(r: Rect) -> RECT { r.to_rect() }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align { #[default] Start, Center, End }

/// Text is one line, centred vertically in its box. `size` is in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style { pub size: f32, pub color: u32, pub weight: u16, pub align: Align, pub ellipsis: bool }

impl Style {
    pub const fn new(size: f32, color: u32) -> Style { Style { size, color, weight: 400, align: Align::Start, ellipsis: true } }
    pub const fn weight(mut self, w: u16) -> Style { self.weight = w; self }
    pub const fn align(mut self, a: Align) -> Style { self.align = a; self }
}
impl Default for Style { fn default() -> Style { Style::new(13.0, 0) } }

// ---------------------------------------------------------------- state

struct Surface { dc: HDC, bmp: HBITMAP, old: HGDIOBJ, w: i32, h: i32 }

impl Surface {
    fn new(w: i32, h: i32) -> Option<Surface> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() { return None; }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h,
                    biPlanes: 1, biBitCount: 32, ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) => { let old = SelectObject(dc, bmp.into()); Some(Surface { dc, bmp, old, w, h }) }
                Err(_) => { let _ = DeleteDC(dc); None }
            }
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Target { rt: ID2D1DCRenderTarget, brush: ID2D1SolidColorBrush }

type FormatKey = (u32, u16, Align, bool);

struct Shared {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    stroke: ID2D1StrokeStyle,
    /// Taken out while painting, so a paint inside a paint gets its own.
    target: RefCell<Option<Target>>,
    surface: RefCell<Option<Surface>>,
    formats: RefCell<Vec<(FormatKey, IDWriteTextFormat)>>,
    family: RefCell<Option<Vec<u16>>>,
    failures: Cell<u32>,
}

thread_local! {
    // Never dropped: at process exit d2d1.dll may be gone before our thread's destructors run.
    static SHARED: ManuallyDrop<Option<Shared>> = ManuallyDrop::new(Shared::new().ok());
    static SYSTEM_DARK: Cell<Option<bool>> = const { Cell::new(None) };
}

fn shared<R>(f: impl FnOnce(&Shared) -> R) -> Option<R> { SHARED.with(|s| s.as_ref().map(f)) }

/// Points and matrices: the crate that names their types isn't a direct dependency.
fn pt<T: Copy + Default>(x: f32, y: f32) -> T {
    const { assert!(std::mem::size_of::<T>() == 8 && std::mem::align_of::<T>() == 4) };
    unsafe { std::mem::transmute_copy(&[x, y]) }
}

impl Shared {
    fn new() -> Result<Shared> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let stroke = d2d.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 10.0, dashStyle: D2D1_DASH_STYLE_SOLID, dashOffset: 0.0,
            }, None)?;
            Ok(Shared { d2d, dwrite, stroke, target: RefCell::default(), surface: RefCell::default(),
                formats: RefCell::default(), family: RefCell::default(), failures: Cell::new(0) })
        }
    }

    fn make_target(&self) -> Result<Target> {
        unsafe {
            let rt = self.d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0, dpiY: 96.0, ..Default::default()
            })?;
            let brush = rt.CreateSolidColorBrush(&rgba(0, 1.0), None)?;
            Ok(Target { rt, brush })
        }
    }

    fn family(&self) -> Vec<u16> {
        self.family.borrow_mut().get_or_insert_with(|| {
            let want = settings::s(K::FONT);
            let mut fonts = None;
            let _ = unsafe { self.dwrite.GetSystemFontCollection(&mut fonts, false) };
            let has = |name: &[u16]| fonts.as_ref().is_some_and(|f: &IDWriteFontCollection| {
                let (mut i, mut found) = (0, Default::default());
                unsafe { f.FindFamilyName(PCWSTR(name.as_ptr()), &mut i, &mut found) }.is_ok() && found.as_bool()
            });
            let wide = |s: &str| s.chars().filter(|c| *c != '\0').collect::<String>().encode_utf16().chain([0]).collect::<Vec<u16>>();
            let found = [&*want, "Segoe UI", "Tahoma", "Arial"].into_iter().filter(|s| !s.is_empty()).map(wide)
                .find(|n| has(n));
            found.unwrap_or_else(|| wide("Segoe UI"))
        }).clone()
    }

    fn format(&self, s: &Style) -> Result<IDWriteTextFormat> {
        let size = if s.size.is_finite() { s.size.clamp(1.0, 1000.0) } else { 13.0 };
        let key = (size.to_bits(), s.weight, s.align, s.ellipsis);
        if let Some((_, f)) = self.formats.borrow().iter().find(|(k, _)| *k == key) { return Ok(f.clone()); }
        let family = self.family();
        unsafe {
            let f = self.dwrite.CreateTextFormat(PCWSTR(family.as_ptr()), None, DWRITE_FONT_WEIGHT(s.weight.clamp(1, 999) as i32),
                DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetTextAlignment(match s.align {
                Align::Start => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::End => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            if s.ellipsis {
                let sign = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
                f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &sign)?;
            }
            let mut all = self.formats.borrow_mut();
            if all.len() >= 24 { all.remove(0); }
            all.push((key, f.clone()));
            Ok(f)
        }
    }
}

/// Call when `K::FONT` changes.
pub fn font_changed() {
    shared(|s| { s.formats.borrow_mut().clear(); *s.family.borrow_mut() = None; });
}

/// The installed font family in use, null-terminated: for a GDI control beside our own text.
pub fn family() -> Vec<u16> {
    shared(|s| s.family()).unwrap_or_else(|| "Segoe UI\0".encode_utf16().collect())
}

/// Gives back the paint buffer. The next paint makes a new one.
pub fn trim() {
    shared(|s| { s.surface.take(); });
}

/// Page titles come from anywhere: one line, no control characters, and an end.
fn wide(s: &str) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len().min(1024));
    let mut b = [0; 2];
    for c in s.chars() {
        if out.len() >= 1024 { break; }
        out.extend_from_slice(if c.is_control() { ' ' } else { c }.encode_utf16(&mut b));
    }
    out
}

/// Width in pixels.
pub fn measure(text: &str, style: &Style) -> f32 {
    if text.is_empty() { return 0.0; }
    shared(|s| unsafe {
        let f = s.format(style).ok()?;
        let layout = s.dwrite.CreateTextLayout(&wide(text), &f, 1e6, 1e4).ok()?;
        let mut m = Default::default();
        layout.GetMetrics(&mut m).ok()?;
        Some(m.widthIncludingTrailingWhitespace.ceil())
    }).flatten().unwrap_or(0.0)
}

// ---------------------------------------------------------------- paint

/// The whole of WM_PAINT. `f` is given the part that needs drawing, which holds
/// leftovers from earlier paints: it must cover all of it.
pub fn paint(hwnd: HWND, f: impl FnOnce(&Canvas, RECT)) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let d = ps.rcPaint;
        if !dc.is_invalid() && d.right > d.left && d.bottom > d.top {
            let ok = shared(|s| s.paint(dc, d, f)).unwrap_or(false);
            let _ = EndPaint(hwnd, &ps);
            // A lost target is made again by the next paint; a broken machine must not spin.
            shared(|s| {
                s.failures.set(if ok { 0 } else { s.failures.get() + 1 });
                if !ok && s.failures.get() < 4 { let _ = InvalidateRect(Some(hwnd), Some(&d), false); }
            });
        } else {
            let _ = EndPaint(hwnd, &ps);
        }
    }
}

impl Shared {
    fn paint(&self, dc: HDC, d: RECT, f: impl FnOnce(&Canvas, RECT)) -> bool {
        let (w, h) = (d.right - d.left, d.bottom - d.top);
        let held = self.surface.take().filter(|s| s.w >= w && s.h >= h);
        let Some(surface) = held.or_else(|| Surface::new(w, h)) else { return false };
        let held = self.target.take();
        let Some(target) = held.or_else(|| self.make_target().ok()) else { return false };
        let ok = unsafe {
            if target.rt.BindDC(surface.dc, &RECT { left: 0, top: 0, right: w, bottom: h }).is_err() { return false; }
            target.rt.BeginDraw();
            let shift: [f32; 6] = [1.0, 0.0, 0.0, 1.0, -d.left as f32, -d.top as f32];
            target.rt.SetTransform(shift.as_ptr().cast());
            f(&Canvas { s: self, rt: &target.rt, brush: &target.brush, seen: Cell::new(d.into()) }, d);
            match target.rt.EndDraw(None, None) {
                Ok(()) => { let _ = BitBlt(dc, d.left, d.top, w, h, Some(surface.dc), 0, 0, SRCCOPY); true }
                // Usually D2DERR_RECREATE_TARGET. Whatever it was, a new target is the cure.
                Err(_) => return false,
            }
        };
        if surface.w.saturating_mul(surface.h) <= KEEP_PIXELS {
            *self.surface.borrow_mut() = Some(surface);
            *self.target.borrow_mut() = Some(target);
        }
        ok
    }
}

pub struct Canvas<'a> { s: &'a Shared, rt: &'a ID2D1DCRenderTarget, brush: &'a ID2D1SolidColorBrush, seen: Cell<Rect> }

fn rgba(c: u32, a: f32) -> D2D1_COLOR_F {
    let p = |s: u32| ((c >> s) & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: p(16), g: p(8), b: p(0), a }
}

impl Canvas<'_> {
    fn ink(&self, color: u32, alpha: f32) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&rgba(color, alpha.clamp(0.0, 1.0))) };
        self.brush
    }
    /// Whether any of it is in the part being drawn. Drawing outside is already skipped.
    pub fn sees(&self, r: Rect) -> bool { r.intersects(&self.seen.get()) }

    pub fn fill(&self, r: Rect, color: u32) { self.fill_a(r, color, 1.0) }
    pub fn fill_a(&self, r: Rect, color: u32, alpha: f32) {
        if self.sees(r) { unsafe { self.rt.FillRectangle(&r.d2d(), self.ink(color, alpha)) } }
    }
    pub fn round(&self, r: Rect, radius: f32, color: u32, alpha: f32) {
        if !self.sees(r) { return; }
        unsafe { self.rt.FillRoundedRectangle(&rounded(r, radius), self.ink(color, alpha)) }
    }
    /// The line lies wholly inside the box.
    pub fn stroke_round(&self, r: Rect, radius: f32, color: u32, alpha: f32, width: f32) {
        if !self.sees(r) { return; }
        unsafe { self.rt.DrawRoundedRectangle(&rounded(r.inset(width / 2.0), radius - width / 2.0), self.ink(color, alpha), width, None) }
    }
    /// Round ends, centred on the points: a crisp 1 px line runs along half pixels (or use `fill`).
    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, color: u32) {
        let grown = Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)).inset(-width);
        if self.sees(grown) { unsafe { self.rt.DrawLine(pt(x0, y0), pt(x1, y1), self.ink(color, 1.0), width, &self.s.stroke) } }
    }
    /// `angle` as in CSS: 0 runs up, 90 to the right, 180 down.
    pub fn gradient(&self, r: Rect, c1: u32, c2: u32, angle: f32) {
        if !self.sees(r) { return; }
        let (sin, cos) = angle.to_radians().sin_cos();
        let half = (r.w() * sin.abs() + r.h() * cos.abs()) / 2.0;
        let (cx, cy) = (r.l + r.w() / 2.0, r.t + r.h() / 2.0);
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: rgba(c1, 1.0) }, D2D1_GRADIENT_STOP { position: 1.0, color: rgba(c2, 1.0) }];
        let brush = unsafe {
            self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).and_then(|stops| {
                self.rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: pt(cx - sin * half, cy + cos * half), endPoint: pt(cx + sin * half, cy - cos * half),
                }, None, &stops)
            })
        };
        match brush {
            Ok(b) => unsafe { self.rt.FillRectangle(&r.d2d(), &b) },
            Err(_) => self.fill(r, mix(c1, c2, 0.5)),
        }
    }
    pub fn text(&self, text: &str, r: Rect, style: &Style) {
        if text.is_empty() || !self.sees(r) { return; }
        let Ok(f) = self.s.format(style) else { return };
        unsafe {
            self.rt.DrawText(&wide(text), &f, &r.d2d(), self.ink(style.color, 1.0),
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL)
        }
    }
    /// A letter with its ink, not its line, in the middle of the box.
    pub fn letter(&self, text: &str, r: Rect, style: &Style) {
        let off = (|| unsafe {
            let f = self.s.format(style)?;
            let o = self.s.dwrite.CreateTextLayout(&wide(text), &f, r.w(), r.h())?.GetOverhangMetrics()?;
            Ok::<_, windows::core::Error>(((o.right - o.left) / 2.0, (o.bottom - o.top) / 2.0))
        })().unwrap_or_default();
        self.text(text, r.offset(-off.0, -off.1), style)
    }
    /// Stretched to the box.
    pub fn image(&self, b: &Bitmap, r: Rect, alpha: f32) { self.part(b, Rect::new(0.0, 0.0, b.w as f32, b.h as f32), r, alpha) }
    /// Fills the box, cropped evenly.
    pub fn image_cover(&self, b: &Bitmap, r: Rect) {
        if r.is_empty() { return; }
        let scale = (r.w() / b.w as f32).max(r.h() / b.h as f32);
        let (w, h) = (r.w() / scale, r.h() / scale);
        self.part(b, Rect::at((b.w as f32 - w) / 2.0, (b.h as f32 - h) / 2.0, w, h), r, 1.0)
    }
    /// A circle of it, cropped evenly.
    pub fn image_round(&self, b: &Bitmap, r: Rect) {
        if r.is_empty() || !self.sees(r) { return; }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0, dpiY: 96.0,
        };
        unsafe {
            let Ok(image) = self.rt.CreateBitmap(D2D_SIZE_U { width: b.w, height: b.h }, Some(b.px.as_ptr().cast()), b.w * 4, &props) else { return };
            let Ok(brush) = self.rt.CreateBitmapBrush(&image, None, None) else { return };
            let k = (r.w() / b.w as f32).max(r.h() / b.h as f32);
            let m: [f32; 6] = [k, 0.0, 0.0, k, r.l + (r.w() - b.w as f32 * k) / 2.0, r.t + (r.h() - b.h as f32 * k) / 2.0];
            brush.SetTransform(m.as_ptr().cast());
            self.rt.FillEllipse(&D2D1_ELLIPSE { point: pt(r.l + r.w() / 2.0, r.t + r.h() / 2.0), radiusX: r.w() / 2.0, radiusY: r.h() / 2.0 }, &brush);
        }
    }
    /// Only the pixels in view are handed over, and only for this paint: keeping a
    /// Direct2D copy of every icon would double what they cost.
    fn part(&self, b: &Bitmap, src: Rect, dst: Rect, alpha: f32) {
        let see = dst.intersect(&self.seen.get());
        if see.is_empty() { return; }
        let (kx, ky) = (src.w() / dst.w(), src.h() / dst.h());
        let x0 = ((src.l + (see.l - dst.l) * kx).floor() as i64 - 2).clamp(0, b.w as i64 - 1) as u32;
        let y0 = ((src.t + (see.t - dst.t) * ky).floor() as i64 - 2).clamp(0, b.h as i64 - 1) as u32;
        let x1 = ((src.l + (see.r - dst.l) * kx).ceil() as i64 + 2).clamp(x0 as i64 + 1, b.w as i64) as u32;
        let y1 = ((src.t + (see.b - dst.t) * ky).ceil() as i64 + 2).clamp(y0 as i64 + 1, b.h as i64) as u32;
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0, dpiY: 96.0,
        };
        let from = &b.px[(y0 as usize * b.w as usize + x0 as usize) * 4..];
        unsafe {
            let Ok(image) = self.rt.CreateBitmap(D2D_SIZE_U { width: x1 - x0, height: y1 - y0 }, Some(from.as_ptr().cast()), b.w * 4, &props) else { return };
            // Where the handed-over pixels land; the clip cuts them to the box.
            let all = Rect::new(dst.l + (x0 as f32 - src.l) / kx, dst.t + (y0 as f32 - src.t) / ky,
                dst.l + (x1 as f32 - src.l) / kx, dst.t + (y1 as f32 - src.t) / ky);
            self.clip(dst, || self.rt.DrawBitmap(&image, Some(&all.d2d()), alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None));
        }
    }
    /// Paints over what is outside rounded corners.
    pub fn corners(&self, r: Rect, radius: f32, color: u32) {
        unsafe {
            let g = (|| -> Result<ID2D1GeometryGroup> {
                let a: ID2D1Geometry = self.s.d2d.CreateRectangleGeometry(&r.inset(-1.0).d2d())?.cast()?;
                let b: ID2D1Geometry = self.s.d2d.CreateRoundedRectangleGeometry(&rounded(r, radius))?.cast()?;
                self.s.d2d.CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &[Some(a), Some(b)])
            })();
            if let Ok(g) = g { self.rt.FillGeometry(&g, self.ink(color, 1.0), None) }
        }
    }
    pub fn clip(&self, r: Rect, f: impl FnOnce()) {
        let before = self.seen.get();
        let now = r.intersect(&before);
        if now.is_empty() { return; }
        self.seen.set(now);
        unsafe {
            self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            f();
            self.rt.PopAxisAlignedClip();
        }
        self.seen.set(before);
    }
    /// Drawn to fill the box, which should be square: 16 px at 96 dpi looks right, with a width around 1.3.
    pub fn icon(&self, icon: Icon, r: Rect, color: u32, width: f32) {
        if !self.sees(r.inset(-width)) { return; }
        let (path, fill) = icon.path();
        // The three lines a window's buttons are made of have to land on whole pixels.
        let snap = matches!(icon, Icon::Min | Icon::Max | Icon::Plus | Icon::Restore | Icon::Split | Icon::Tab);
        let k = r.w().min(r.h()) / 24.0;
        let (ox, oy) = (r.l + (r.w() - 24.0 * k) / 2.0, r.t + (r.h() - 24.0 * k) / 2.0);
        let half = if snap { (width.round().max(1.0) as i32 % 2) as f32 / 2.0 } else { 0.0 };
        let width = if snap { width.round().max(1.0) } else { width };
        let at = |v: f32, o: f32| { let p = o + v * k; if snap { (p - half).round() + half } else { p } };
        let geometry = || -> Result<ID2D1PathGeometry> {
            unsafe {
                let g = self.s.d2d.CreatePathGeometry()?;
                let sink = g.Open()?;
                let mut n = path.split_ascii_whitespace();
                let mut open = false;
                while let Some(op) = n.next() {
                    let mut num = || n.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
                    match op {
                        "M" => {
                            if open { sink.EndFigure(D2D1_FIGURE_END_OPEN) }
                            let (x, y) = (num(), num());
                            sink.BeginFigure(pt(at(x, ox), at(y, oy)), if fill { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW });
                            open = true;
                        }
                        "L" => { let (x, y) = (num(), num()); sink.AddLine(pt(at(x, ox), at(y, oy))) }
                        // radius, 1 for clockwise, 1 for the long way round, x, y
                        "A" => {
                            let (rad, cw, long, x, y) = (num(), num(), num(), num(), num());
                            sink.AddArc(&D2D1_ARC_SEGMENT {
                                point: pt(at(x, ox), at(y, oy)), size: D2D_SIZE_F { width: rad * k, height: rad * k }, rotationAngle: 0.0,
                                sweepDirection: if cw > 0.5 { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                                arcSize: if long > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                            })
                        }
                        "C" => {
                            let v = [num(), num(), num(), num(), num(), num()];
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt(at(v[0], ox), at(v[1], oy)), point2: pt(at(v[2], ox), at(v[3], oy)), point3: pt(at(v[4], ox), at(v[5], oy)),
                            })
                        }
                        "Z" => { if open { sink.EndFigure(D2D1_FIGURE_END_CLOSED) } open = false; }
                        _ => debug_assert!(false, "icon path: {op}"),
                    }
                }
                if open { sink.EndFigure(D2D1_FIGURE_END_OPEN) }
                sink.Close()?;
                Ok(g)
            }
        };
        if let Ok(g) = geometry() {
            let brush = self.ink(color, 1.0);
            unsafe {
                if fill { self.rt.FillGeometry(&g, brush, None) }
                self.rt.DrawGeometry(&g, brush, width, &self.s.stroke);
            }
        }
    }
}

fn rounded(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    let radius = radius.min(r.w() / 2.0).min(r.h() / 2.0).max(0.0);
    D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Back, Forward, Reload, Stop, Close, Plus, Min, Max, Restore, Bookmark, BookmarkFilled, History, Download, Settings,
    Sound, Muted, Lock, Unlocked, Shield, Private, Search, Tab, Pin, Split, Moon, Puzzle, Expand, Folder, Grid, Sidebar,
    Pencil, PersonPlus,
}

impl Icon {
    pub const ALL: [Icon; 32] = [
        Icon::Back, Icon::Forward, Icon::Reload, Icon::Stop, Icon::Close, Icon::Plus, Icon::Min, Icon::Max, Icon::Restore,
        Icon::Bookmark, Icon::BookmarkFilled, Icon::History, Icon::Download, Icon::Settings, Icon::Sound, Icon::Muted, Icon::Lock,
        Icon::Unlocked, Icon::Shield, Icon::Private, Icon::Search, Icon::Tab, Icon::Pin, Icon::Split, Icon::Moon, Icon::Puzzle, Icon::Expand, Icon::Folder, Icon::Grid, Icon::Sidebar,
        Icon::Pencil, Icon::PersonPlus,
    ];
    /// A path in a 24 by 24 box, and whether it is filled.
    fn path(self) -> (&'static str, bool) {
        const MARK: &str = "M 6 20.5 L 6 5.5 A 2 1 0 8 3.5 L 16 3.5 A 2 1 0 18 5.5 L 18 20.5 L 12 16 Z";
        let p = match self {
            Icon::Back => "M 20 12 L 4 12 M 11 5 L 4 12 L 11 19",
            Icon::Forward => "M 4 12 L 20 12 M 13 5 L 20 12 L 13 19",
            Icon::Reload => "M 20 12 A 8 1 1 17.66 6.34 L 20 8.7 M 20 3.7 L 20 8.7 L 15 8.7",
            Icon::Stop | Icon::Close => "M 6 6 L 18 18 M 18 6 L 6 18",
            Icon::Plus => "M 12 5 L 12 19 M 5 12 L 19 12",
            Icon::Min => "M 5 12 L 19 12",
            Icon::Max => "M 5 5 L 19 5 L 19 19 L 5 19 Z",
            Icon::Restore => "M 4 8 L 16 8 L 16 20 L 4 20 Z M 8 4 L 20 4 L 20 16",
            Icon::Bookmark => MARK,
            Icon::BookmarkFilled => return (MARK, true),
            Icon::History => "M 4.6 9 A 8 1 1 4 12.5 M 4 4.5 L 4.6 9 L 9 8.4 M 12 7.5 L 12 12.5 L 15.5 14.5",
            Icon::Download => "M 12 4 L 12 15.5 M 7 10.5 L 12 15.5 L 17 10.5 M 5 20 L 19 20",
            Icon::Settings => "M 4 7 L 12 7 M 18 7 L 20 7 M 12 7 A 3 1 0 18 7 A 3 1 0 12 7 M 4 17 L 6 17 M 12 17 L 20 17 M 6 17 A 3 1 0 12 17 A 3 1 0 6 17",
            Icon::Sound => "M 4 9.5 L 7.5 9.5 L 12 5.5 L 12 18.5 L 7.5 14.5 L 4 14.5 Z M 15.5 9 A 4.2 1 0 15.5 15 M 18 6.2 A 8 1 0 18 17.8",
            Icon::Muted => "M 4 9.5 L 7.5 9.5 L 12 5.5 L 12 18.5 L 7.5 14.5 L 4 14.5 Z M 15.5 9.5 L 20.5 14.5 M 20.5 9.5 L 15.5 14.5",
            Icon::Lock => "M 7 10.5 L 17 10.5 A 1.5 1 0 18.5 12 L 18.5 18.5 A 1.5 1 0 17 20 L 7 20 A 1.5 1 0 5.5 18.5 L 5.5 12 A 1.5 1 0 7 10.5 Z M 8 10.5 L 8 8 A 4 1 0 16 8 L 16 10.5",
            Icon::Unlocked => "M 7 10.5 L 17 10.5 A 1.5 1 0 18.5 12 L 18.5 18.5 A 1.5 1 0 17 20 L 7 20 A 1.5 1 0 5.5 18.5 L 5.5 12 A 1.5 1 0 7 10.5 Z M 8 10.5 L 8 7 A 4 1 0 15.6 5.4",
            Icon::Shield => "M 12 3.5 L 19 6 L 19 11.5 C 19 16 16 19 12 20.8 C 8 19 5 16 5 11.5 L 5 6 Z",
            Icon::Private => "M 3 11 L 21 11 M 6.5 11 L 8 5 L 16 5 L 17.5 11 M 4 16.5 A 3 1 0 10 16.5 A 3 1 0 4 16.5 M 14 16.5 A 3 1 0 20 16.5 A 3 1 0 14 16.5 M 10 16.2 C 11 15.4 13 15.4 14 16.2",
            Icon::Search => "M 4 10.5 A 6.5 1 0 17 10.5 A 6.5 1 0 4 10.5 M 15.3 15.3 L 20 20",
            Icon::Tab => "M 4 5 L 20 5 L 20 19 L 4 19 Z M 4 10 L 20 10",
            Icon::Pin => "M 8.5 4 L 15.5 4 M 9.5 4 L 9.5 10.5 L 6.5 14.5 L 17.5 14.5 L 14.5 10.5 L 14.5 4 M 12 14.5 L 12 20.5",
            Icon::Split => "M 4 5 L 20 5 L 20 19 L 4 19 Z M 12 5 L 12 19",
            Icon::Expand => "M 14 4 L 20 4 L 20 10 M 20 4 L 13.5 10.5 M 10 20 L 4 20 L 4 14 M 4 20 L 10.5 13.5",
            Icon::Moon => "M 20 14 A 8.3 1 1 10 4 A 6.6 0 0 20 14 Z",
            Icon::Puzzle => "M 5 8 L 9 8 A 2.6 1 1 14 8 L 18 8 L 18 12 A 2.6 1 1 18 17 L 18 20.5 L 5 20.5 L 5 16.5 A 2.4 0 1 5 12 Z",
            Icon::Folder => "M 4 6 L 9.5 6 L 12 8.5 L 20 8.5 L 20 18.5 L 4 18.5 Z",
            Icon::Sidebar => "M 4 5 L 20 5 L 20 19 L 4 19 Z M 9.5 5 L 9.5 19",
            Icon::Pencil => "M 4 20 L 4 16 L 15.5 4.5 L 19.5 8.5 L 8 20 Z M 13 7 L 17 11",
            Icon::PersonPlus => "M 6.5 8 A 3.5 1 0 13.5 8 A 3.5 1 0 6.5 8 M 3.5 20 C 3.5 16.5 6.5 14.5 10 14.5 C 13.5 14.5 16.5 16.5 16.5 20 M 19.5 8 L 19.5 14 M 16.5 11 L 22.5 11",
            Icon::Grid => "M 5 5 L 10 5 L 10 10 L 5 10 Z M 14 5 L 19 5 L 19 10 L 14 10 Z M 5 14 L 10 14 L 10 19 L 5 19 Z M 14 14 L 19 14 L 19 19 L 14 19 Z",
        };
        (p, false)
    }
}

// ---------------------------------------------------------------- pictures

/// Premultiplied BGRA.
#[derive(Clone)]
pub struct Bitmap { w: u32, h: u32, px: Box<[u8]> }

impl Bitmap {
    /// Any format Windows can read, scaled down so its longer side is at most `max_px`.
    pub fn decode(bytes: &[u8], max_px: u32) -> Option<Bitmap> {
        if bytes.is_empty() { return None; }
        unsafe {
            let wic = factory()?;
            let stream = wic.CreateStream().ok()?;
            stream.InitializeFromMemory(bytes).ok()?;
            let d = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
            read(&wic, &d, max_px)
        }
    }
    pub fn from_file(path: &str, max_px: u32) -> Option<Bitmap> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        unsafe {
            let wic = factory()?;
            let d = wic.CreateDecoderFromFilename(PCWSTR(path.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
            read(&wic, &d, max_px)
        }
    }
    pub fn size(&self) -> (u32, u32) { (self.w, self.h) }
    pub fn pixels(&self) -> &[u8] { &self.px }
}

fn factory() -> Option<IWICImagingFactory> { unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() } }

unsafe fn read(wic: &IWICImagingFactory, d: &IWICBitmapDecoder, max_px: u32) -> Option<Bitmap> {
    let size = |f: &IWICBitmapFrameDecode| { let (mut w, mut h) = (0, 0); f.GetSize(&mut w, &mut h).ok().map(|_| (w, h)) };
    let max_px = max_px.clamp(1, 8192);
    // An .ico holds several sizes: the smallest that is big enough, or the biggest.
    let ico = d.GetContainerFormat().is_ok_and(|g| g == GUID_ContainerFormatIco);
    let count = if ico { d.GetFrameCount().ok()?.min(64) } else { 1 };
    let (frame, (w, h)) = (0..count).filter_map(|i| { let f = d.GetFrame(i).ok()?; let s = size(&f)?; Some((f, s)) })
        .min_by_key(|(_, (w, _))| if *w >= max_px { *w as u64 } else { u32::MAX as u64 * 2 - *w as u64 })?;
    if w == 0 || h == 0 || w as u64 * h as u64 > 200_000_000 { return None; }

    let mut source: IWICBitmapSource = frame.cast().ok()?;
    let longer = w.max(h);
    if longer > max_px {
        let fit = |v: u32| ((v as u64 * max_px as u64 + longer as u64 / 2) / longer as u64).max(1) as u32;
        let s = wic.CreateBitmapScaler().ok()?;
        s.Initialize(&source, fit(w), fit(h), WICBitmapInterpolationModeFant).ok()?;
        source = s.cast().ok()?;
    }
    let c = wic.CreateFormatConverter().ok()?;
    c.Initialize(&source, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
    source = c.cast().ok()?;
    if let Some(turn) = turned(&frame) {
        // Turning reads in any order, which a decoder does badly.
        let whole = wic.CreateBitmapFromSource(&source, WICBitmapCacheOnLoad).ok()?;
        let t = wic.CreateBitmapFlipRotator().ok()?;
        t.Initialize(&whole, turn).ok()?;
        source = t.cast().ok()?;
    }
    let (mut w, mut h) = (0, 0);
    source.GetSize(&mut w, &mut h).ok()?;
    let mut px = vec![0u8; (w as usize).checked_mul(h as usize)?.checked_mul(4)?].into_boxed_slice();
    if px.is_empty() { return None; }
    source.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
    Some(Bitmap { w, h, px })
}

/// How a camera was held, from the photo's EXIF.
unsafe fn turned(frame: &IWICBitmapFrameDecode) -> Option<WICBitmapTransformOptions> {
    let meta = frame.GetMetadataQueryReader().ok()?;
    let mut v = Default::default();
    // The named property covers every format; the raw tag is there without Windows' photo policies too.
    meta.GetMetadataByName(w!("System.Photo.Orientation"), &mut v)
        .or_else(|_| meta.GetMetadataByName(w!("/app1/ifd/{ushort=274}"), &mut v)).ok()?;
    let n = if v.Anonymous.Anonymous.vt == VT_UI2 { v.Anonymous.Anonymous.Anonymous.uiVal } else { 1 };
    let _ = PropVariantClear(&mut v);
    Some(match n {
        2 => WICBitmapTransformFlipHorizontal,
        3 => WICBitmapTransformRotate180,
        4 => WICBitmapTransformFlipVertical,
        5 => WICBitmapTransformOptions(WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0),
        6 => WICBitmapTransformRotate90,
        7 => WICBitmapTransformOptions(WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0),
        8 => WICBitmapTransformRotate270,
        _ => return None,
    })
}

// ---------------------------------------------------------------- colours

/// Whether we are dark now: the setting, or Windows' own choice for apps.
pub fn is_dark() -> bool {
    if settings::is(K::THEME, "dark") { return true; }
    if settings::is(K::THEME, "light") { return false; }
    SYSTEM_DARK.get().unwrap_or_else(refresh_theme)
}

/// Reads Windows' choice again (WM_SETTINGCHANGE "ImmersiveColorSet"). True when Windows is dark.
pub fn refresh_theme() -> bool {
    let (mut light, mut size) = (1u32, 4u32);
    let read = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some((&mut light as *mut u32).cast()), Some(&mut size))
    };
    let dark = read.is_ok() && light == 0;
    SYSTEM_DARK.set(Some(dark));
    dark
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette { pub frame: u32, pub ground: u32, pub ink: u32, pub muted: u32, pub wash: u32, pub hover: u32, pub hairline: u32, pub accent: u32 }

fn colour(k: K) -> u32 {
    settings::color(k).unwrap_or_else(|| match settings::default_of(&settings::def(k).kind) {
        settings::Val::S(s) => settings::parse_color(&s).unwrap_or(0),
        _ => 0,
    })
}

impl Palette {
    pub fn now() -> Palette { Palette::of(is_dark()) }
    pub fn of(dark: bool) -> Palette {
        let [frame, ground, ink, muted, wash] = if dark { [K::C_FRAME_D, K::C_GROUND_D, K::C_INK_D, K::C_MUTED_D, K::C_WASH_D] }
            else { [K::C_FRAME_L, K::C_GROUND_L, K::C_INK_L, K::C_MUTED_L, K::C_WASH_L] }.map(colour);
        Palette { frame, ground, ink, muted, wash, hover: mix(frame, wash, 0.5), hairline: mix(ground, ink, 0.12), accent: colour(K::C_ACCENT) }
    }
    /// Private tabs: always dark, with a breath of the accent.
    pub fn private() -> Palette {
        let p = Palette::of(true);
        let frame = mix(p.frame, p.accent, 0.16);
        let wash = mix(p.wash, p.accent, 0.22);
        Palette { frame, ground: mix(p.ground, p.accent, 0.10), wash, hover: mix(frame, wash, 0.5), hairline: mix(frame, p.ink, 0.16), ..p }
    }
}

/// `a` at 0, `b` at 1.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let c = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    c(16) | c(8) | c(0)
}
