//! Bentuk lonceng Gauss untuk gembungan kaca dock, dibuat lewat Direct2D lalu diberikan ke Composition.
use std::sync::OnceLock;
use windows_numerics::Vector2;
use windows::Graphics::IGeometrySource2D;
use windows::UI::Composition::CompositionPath;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN};
use windows::Win32::Graphics::Direct2D::{D2D1CreateFactory, ID2D1Factory, ID2D1Geometry, D2D1_FACTORY_TYPE_MULTI_THREADED};
use windows::Win32::System::WinRT::Graphics::Direct2D::{IGeometrySource2DInterop, IGeometrySource2DInterop_Impl};
use windows_core::{implement, Interface, Ref, Result};

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct Source(ID2D1Geometry);

impl windows::Graphics::IGeometrySource2D_Impl for Source_Impl {}

impl IGeometrySource2DInterop_Impl for Source_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.0.clone())
    }
    fn TryGetGeometryUsingFactory(&self, _: Ref<ID2D1Factory>) -> Result<ID2D1Geometry> {
        Err(windows::Win32::Foundation::E_NOTIMPL.into())
    }
}

struct Factory(ID2D1Factory);
unsafe impl Send for Factory {}
unsafe impl Sync for Factory {}

fn factory() -> Result<ID2D1Factory> {
    static F: OnceLock<Option<Factory>> = OnceLock::new();
    let f = F.get_or_init(|| unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_MULTI_THREADED, None).ok().map(Factory) });
    f.as_ref().map(|f| f.0.clone()).ok_or_else(|| windows::Win32::Foundation::E_FAIL.into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Isi: lengkung di atas, ditutup ke bawah sampai `depth` (di dalam kartu).
    Fill,
    /// Hanya garis lengkungnya (untuk garis tepi).
    Line,
    /// Lensa: lengkung di atas dan cerminannya di bawah (dikurangi 2 px). Dipakai untuk menghapus garis tepi
    /// kartu hanya di tempat gembungan sudah cukup tinggi, jadi garis kartu dan garis gembungan menyambung.
    Lens,
}

/// Setengah lonceng Gauss setinggi `rise` (ke atas = y negatif) dari puncak x = 0 ke sisi `side` (-1/+1)
/// sejauh 3·sigma, menyambung mulus (garis singgung datar) ke y = 0. Isi dibuat sedikit melewati puncak
/// supaya dua setengahnya menyatu tanpa celah.
pub fn bell_path(rise: f32, sigma: f32, depth: f32, side: f32, kind: Kind) -> Result<CompositionPath> {
    let half = 3.0 * sigma;
    let tail = (-0.5f32 * 9.0).exp();
    let n = 64;
    let start = if kind == Kind::Line { 0.0 } else { -1.0 };
    let curve = |t: f32| -> (f32, f32) {
        let d = start + (half - start) * t;
        let u = d.max(0.0) / sigma;
        let g = (((-0.5 * u * u).exp()) - tail) / (1.0 - tail);
        (side * d, rise * g.max(0.0))
    };
    let mut pts = Vec::with_capacity(2 * n + 4);
    for i in 0..=n {
        let (x, h) = curve(i as f32 / n as f32);
        pts.push(Vector2 { X: x, Y: -h });
    }
    match kind {
        Kind::Fill => {
            pts.push(Vector2 { X: side * half, Y: depth });
            pts.push(Vector2 { X: side * start, Y: depth });
        }
        Kind::Lens => {
            for i in (0..=n).rev() {
                let (x, h) = curve(i as f32 / n as f32);
                pts.push(Vector2 { X: x, Y: (h - 2.0).max(-h) });
            }
        }
        Kind::Line => {}
    }
    let open = kind == Kind::Line;
    unsafe {
        let geo = factory()?.CreatePathGeometry()?;
        let sink = geo.Open()?;
        sink.BeginFigure(pts[0], if open { D2D1_FIGURE_BEGIN_HOLLOW } else { D2D1_FIGURE_BEGIN_FILLED });
        sink.AddLines(&pts[1..]);
        sink.EndFigure(if open { D2D1_FIGURE_END_OPEN } else { D2D1_FIGURE_END_CLOSED });
        sink.Close()?;
        let src: IGeometrySource2D = Source(geo.cast()?).into();
        CompositionPath::Create(&src)
    }
}
