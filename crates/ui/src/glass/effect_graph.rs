use std::cell::RefCell;
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl};
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL};
use windows::Win32::Graphics::Direct2D::{CLSID_D2D1ColorMatrix, CLSID_D2D1Composite, CLSID_D2D1Flood, CLSID_D2D1GaussianBlur, CLSID_D2D1Saturation};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
};
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectBrush, CompositionEffectSourceParameter, Compositor,
};
use windows_core::{implement, Interface, Result, GUID, HSTRING, PCWSTR};

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct D2dEffect {
    name: RefCell<HSTRING>,
    id: GUID,
    props: Vec<IPropertyValue>,
    sources: Vec<IGraphicsEffectSource>,
}

impl D2dEffect {
    fn make(id: GUID, props: Vec<IPropertyValue>, sources: Vec<IGraphicsEffectSource>) -> IGraphicsEffect {
        D2dEffect { name: RefCell::new(HSTRING::new()), id, props, sources }.into()
    }
}

impl IGraphicsEffectSource_Impl for D2dEffect_Impl {}

impl IGraphicsEffect_Impl for D2dEffect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.borrow().clone())
    }
    fn SetName(&self, name: &HSTRING) -> Result<()> {
        *self.name.borrow_mut() = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for D2dEffect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }
    fn GetNamedPropertyMapping(&self, _: &PCWSTR, _: *mut u32, _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.props.len() as u32)
    }
    fn GetProperty(&self, i: u32) -> Result<IPropertyValue> {
        self.props.get(i as usize).cloned().ok_or(E_INVALIDARG.into())
    }
    fn GetSource(&self, i: u32) -> Result<IGraphicsEffectSource> {
        self.sources.get(i as usize).cloned().ok_or(E_INVALIDARG.into())
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(self.sources.len() as u32)
    }
}

fn prop_f32(v: f32) -> Result<IPropertyValue> {
    PropertyValue::CreateSingle(v)?.cast()
}
fn prop_u32(v: u32) -> Result<IPropertyValue> {
    PropertyValue::CreateUInt32(v)?.cast()
}
pub fn backdrop_blur_brush(comp: &Compositor, blur_sigma: f32, saturation: f32) -> Result<CompositionEffectBrush> {
    let blur_sigma = blur_sigma.clamp(0.5, 100.0);
    let saturation = saturation.clamp(0.0, 2.0);
    const SRC: &str = "backdrop";
    let source: IGraphicsEffectSource = CompositionEffectSourceParameter::Create(&HSTRING::from(SRC))?.cast()?;
    let blur = D2dEffect::make(CLSID_D2D1GaussianBlur, vec![prop_f32(blur_sigma)?, prop_u32(0)?, prop_u32(1)?], vec![source]);
    let sat = D2dEffect::make(CLSID_D2D1Saturation, vec![prop_f32(saturation)?], vec![blur.cast()?]);
    let brush = comp.CreateEffectFactory(&sat)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from(SRC), &comp.CreateBackdropBrush()?)?;
    Ok(brush)
}

/// Garis tepi gabungan dua bentuk (kartu dock + gembungan): garis kartu dibuang di dalam gembungan,
/// garis gembungan dibuang di dalam kartu, lalu keduanya ditumpuk. Hasilnya satu garis tepi yang menyatu.
pub fn rim_union_brush(
    comp: &Compositor,
    rc: &CompositionBrush,
    fb: &CompositionBrush,
    rb: &CompositionBrush,
    fc: &CompositionBrush,
) -> Result<CompositionEffectBrush> {
    const OVER: u32 = 0;
    const DEST_IN: u32 = 3;
    const DEST_OUT: u32 = 5;
    let src = |n: &str| -> Result<IGraphicsEffectSource> { CompositionEffectSourceParameter::Create(&HSTRING::from(n))?.cast() };
    let mk = |mode: u32, a: IGraphicsEffectSource, b: IGraphicsEffectSource| -> Result<IGraphicsEffectSource> {
        D2dEffect::make(CLSID_D2D1Composite, vec![prop_u32(mode)?], vec![a, b]).cast()
    };
    let a = mk(DEST_OUT, src("rc")?, src("fb")?)?;
    // Garis gembungan (+ lengkung ujung): hanya bagian di dalam gembungan dan di luar kartu.
    let b = mk(DEST_OUT, mk(DEST_IN, src("rb")?, src("fb")?)?, src("fc")?)?;
    let both: IGraphicsEffect = mk(OVER, a, b)?.cast()?;
    let brush = comp.CreateEffectFactory(&both)?.CreateBrush()?;
    for (n, b) in [("rc", rc), ("fb", fb), ("rb", rb), ("fc", fc)] {
        brush.SetSourceParameter(&HSTRING::from(n), b)?;
    }
    Ok(brush)
}

const DEST_IN: u32 = 3;
const DEST_OUT_: u32 = 5;

fn param(n: &str) -> Result<IGraphicsEffectSource> {
    CompositionEffectSourceParameter::Create(&HSTRING::from(n))?.cast()
}
fn op(mode: u32, a: IGraphicsEffectSource, b: IGraphicsEffectSource) -> Result<IGraphicsEffectSource> {
    D2dEffect::make(CLSID_D2D1Composite, vec![prop_u32(mode)?], vec![a, b]).cast()
}
fn blur(src: IGraphicsEffectSource, sigma: f32) -> Result<IGraphicsEffectSource> {
    D2dEffect::make(CLSID_D2D1GaussianBlur, vec![prop_f32(sigma.clamp(0.5, 100.0))?, prop_u32(0)?, prop_u32(1)?], vec![src]).cast()
}
/// Penghalus bentuk ("gooey"): topeng diburamkan lalu alfanya ditajamkan lagi di ambang 0.5.
/// Semua sudut tajam dan sambungan (kaki gembungan, ujung dock) jadi lengkung mulus; bagian setipis
/// rambut hilang. Tepi lurus tetap di tempatnya.
pub const GOO: f32 = 4.0;
fn goo(src: IGraphicsEffectSource) -> Result<IGraphicsEffectSource> {
    goo_at(src, 0.5)
}
/// Sama seperti `goo`, tapi ambangnya `t` (ambang lebih tinggi = bentuk sedikit lebih kecil ke dalam).
fn goo_at(src: IGraphicsEffectSource, t: f32) -> Result<IGraphicsEffectSource> {
    const K: f32 = 9.0;
    let blurred = D2dEffect::make(CLSID_D2D1GaussianBlur, vec![prop_f32(GOO)?, prop_u32(0)?, prop_u32(0)?], vec![src]).cast()?;
    #[rustfmt::skip]
    let m: [f32; 20] = [
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, K,
        1.0, 1.0, 1.0, 0.5 - t * K,
    ];
    let matrix: IPropertyValue = PropertyValue::CreateSingleArray(&m)?.cast()?;
    let clamp: IPropertyValue = PropertyValue::CreateBoolean(true)?.cast()?;
    D2dEffect::make(CLSID_D2D1ColorMatrix, vec![matrix, prop_u32(2)?, clamp], vec![blurred]).cast()
}
fn g(n: &str) -> Result<IGraphicsEffectSource> {
    goo(param(n)?)
}
fn flood_rgba(c: [f32; 4]) -> Result<IGraphicsEffectSource> {
    let color: IPropertyValue = PropertyValue::CreateSingleArray(&c)?.cast()?;
    D2dEffect::make(CLSID_D2D1Flood, vec![color], vec![]).cast()
}

/// Warna rata (tint / kaca solid) di dalam bentuk gabungan yang sudah dihaluskan.
pub fn union_fill_brush(comp: &Compositor, rgba: [f32; 4], m: &CompositionBrush) -> Result<CompositionEffectBrush> {
    let out: IGraphicsEffect = op(DEST_IN, flood_rgba(rgba)?, g("m")?)?.cast()?;
    let brush = comp.CreateEffectFactory(&out)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("m"), m)?;
    Ok(brush)
}

/// Latar (buram `sigma`) di dalam bentuk gabungan yang sudah dihaluskan.
pub fn union_backdrop_brush(comp: &Compositor, sigma: f32, saturation: f32, m: &CompositionBrush) -> Result<CompositionEffectBrush> {
    let b = blur(param("backdrop")?, sigma)?;
    let sat: IGraphicsEffectSource = D2dEffect::make(CLSID_D2D1Saturation, vec![prop_f32(saturation.clamp(0.0, 2.0))?], vec![b]).cast()?;
    let out: IGraphicsEffect = op(DEST_IN, sat, g("m")?)?.cast()?;
    let brush = comp.CreateEffectFactory(&out)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("backdrop"), &comp.CreateBackdropBrush()?)?;
    brush.SetSourceParameter(&HSTRING::from("m"), m)?;
    Ok(brush)
}

/// Bagian tengah bentuk: yang jaraknya >= geser dari tepi atas & bawah (md/mu = topeng digeser turun/naik), diperhalus.
fn core(sigma: f32, down: &str, up: &str) -> Result<IGraphicsEffectSource> {
    // Tanpa penghalus di sini: hasilnya diburamkan juga, dan efek yang terlalu rumit ditolak Windows.
    blur(op(DEST_IN, param(down)?, param(up)?)?, sigma)
}

/// Kaca untuk bentuk gabungan (kartu + gembungan): tengahnya buram, tepinya (mengikuti lengkung gembungan) bening.
pub fn union_glass_brush(
    comp: &Compositor,
    blur_sigma: f32,
    saturation: f32,
    core_sigma: f32,
    m: &CompositionBrush,
    md: &CompositionBrush,
    mu: &CompositionBrush,
) -> Result<CompositionEffectBrush> {
    let b = blur(param("backdrop")?, blur_sigma)?;
    let sat: IGraphicsEffectSource = D2dEffect::make(CLSID_D2D1Saturation, vec![prop_f32(saturation.clamp(0.0, 2.0))?], vec![b]).cast()?;
    let inner = op(DEST_IN, sat, core(core_sigma, "md", "mu")?)?;
    // Bagian tengah sudah jauh di dalam bentuk; topeng mentah cukup untuk memangkas sisa buram.
    let out: IGraphicsEffect = op(DEST_IN, inner, param("m")?)?.cast()?;
    let brush = comp.CreateEffectFactory(&out)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("backdrop"), &comp.CreateBackdropBrush()?)?;
    for (n, v) in [("m", m), ("md", md), ("mu", mu)] {
        brush.SetSourceParameter(&HSTRING::from(n), v)?;
    }
    Ok(brush)
}

/// Kilau putih di sepanjang tepi dalam bentuk gabungan (ikut naik bersama gembungan).
pub fn union_spec_brush(comp: &Compositor, alpha: f32, core_sigma: f32, m: &CompositionBrush, hd: &CompositionBrush, hu: &CompositionBrush) -> Result<CompositionEffectBrush> {
    let color: IPropertyValue = PropertyValue::CreateSingleArray(&[1.0, 1.0, 1.0, alpha.clamp(0.0, 1.0)])?.cast()?;
    let flood: IGraphicsEffectSource = D2dEffect::make(CLSID_D2D1Flood, vec![color], vec![]).cast()?;
    let band = op(DEST_OUT_, g("m")?, core(core_sigma, "hd", "hu")?)?;
    let out: IGraphicsEffect = op(DEST_IN, flood, band)?.cast()?;
    let brush = comp.CreateEffectFactory(&out)?.CreateBrush()?;
    for (n, v) in [("m", m), ("hd", hd), ("hu", hu)] {
        brush.SetSourceParameter(&HSTRING::from(n), v)?;
    }
    Ok(brush)
}

fn flood(alpha: f32) -> Result<IGraphicsEffectSource> {
    let color: IPropertyValue = PropertyValue::CreateSingleArray(&[1.0, 1.0, 1.0, alpha.clamp(0.0, 1.0)])?.cast()?;
    D2dEffect::make(CLSID_D2D1Flood, vec![color], vec![]).cast()
}

/// Garis tepi dari bentuk gabungan yang dihaluskan: pita antara ambang 0.5 (tepi isi) dan ambang sedikit
/// lebih tinggi (sedikit ke dalam). Satu topeng, dua simpul penghalus: selalu menyambung dan murah.
pub fn union_rim_brush(comp: &Compositor, m: &CompositionBrush, inner_t: f32, alpha: f32) -> Result<CompositionEffectBrush> {
    let band = op(DEST_OUT_, goo(param("m")?)?, goo_at(param("m2")?, inner_t)?)?;
    let out: IGraphicsEffect = op(DEST_IN, flood(alpha)?, band)?.cast()?;
    let brush = comp.CreateEffectFactory(&out)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("m"), m)?;
    brush.SetSourceParameter(&HSTRING::from("m2"), m)?;
    Ok(brush)
}
