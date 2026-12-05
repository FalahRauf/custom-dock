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
/// Ambang `t` (lebih tinggi = bentuk sedikit lebih kecil ke dalam).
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

/// Topeng halus bersama: bentuk gabungan diburamkan lalu ditajamkan di ambang `t`. Dihitung sekali di
/// permukaan tersendiri, lalu dipakai semua lapisan kaca sebagai topeng biasa (tanpa blur lagi).
pub fn goo_brush(comp: &Compositor, m: &CompositionBrush, t: f32) -> Result<CompositionEffectBrush> {
    let out: IGraphicsEffect = goo_at(param("m")?, t)?.cast()?;
    let brush = comp.CreateEffectFactory(&out)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("m"), m)?;
    Ok(brush)
}

/// Bagian tengah bentuk (jarak >= geser dari tepi atas & bawah), diperhalus. `down`/`up` = topeng halus digeser.
fn core(sigma: f32, down: &str, up: &str) -> Result<IGraphicsEffectSource> {
    blur(op(DEST_IN, param(down)?, param(up)?)?, sigma)
}

/// Kaca gembungan: tengahnya buram, tepinya (mengikuti lengkung gembungan) bening. `ms` = topeng halus bersama.
pub fn shared_glass_brush(
    comp: &Compositor,
    blur_sigma: f32,
    saturation: f32,
    core_sigma: f32,
    ms: &CompositionBrush,
    md: &CompositionBrush,
    mu: &CompositionBrush,
) -> Result<CompositionEffectBrush> {
    let b = blur(param("backdrop")?, blur_sigma)?;
    let sat: IGraphicsEffectSource = D2dEffect::make(CLSID_D2D1Saturation, vec![prop_f32(saturation.clamp(0.0, 2.0))?], vec![b]).cast()?;
    let inner = op(DEST_IN, sat, core(core_sigma, "md", "mu")?)?;
    let out: IGraphicsEffect = op(DEST_IN, inner, param("ms")?)?.cast()?;
    let brush = comp.CreateEffectFactory(&out)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("backdrop"), &comp.CreateBackdropBrush()?)?;
    for (n, v) in [("ms", ms), ("md", md), ("mu", mu)] {
        brush.SetSourceParameter(&HSTRING::from(n), v)?;
    }
    Ok(brush)
}

/// Kilau putih di tepi dalam bentuk (ikut naik bersama gembungan).
pub fn shared_spec_brush(comp: &Compositor, alpha: f32, core_sigma: f32, ms: &CompositionBrush, hd: &CompositionBrush, hu: &CompositionBrush) -> Result<CompositionEffectBrush> {
    let band = op(DEST_OUT_, param("ms")?, core(core_sigma, "hd", "hu")?)?;
    let out: IGraphicsEffect = op(DEST_IN, flood(alpha)?, band)?.cast()?;
    let brush = comp.CreateEffectFactory(&out)?.CreateBrush()?;
    for (n, v) in [("ms", ms), ("hd", hd), ("hu", hu)] {
        brush.SetSourceParameter(&HSTRING::from(n), v)?;
    }
    Ok(brush)
}

fn flood(alpha: f32) -> Result<IGraphicsEffectSource> {
    let color: IPropertyValue = PropertyValue::CreateSingleArray(&[1.0, 1.0, 1.0, alpha.clamp(0.0, 1.0)])?.cast()?;
    D2dEffect::make(CLSID_D2D1Flood, vec![color], vec![]).cast()
}

/// Garis tepi: pita antara topeng halus (ambang 0.5) dan topeng halus yang sedikit lebih kecil. Tanpa blur.
pub fn band_brush(comp: &Compositor, outer: &CompositionBrush, inner: &CompositionBrush, alpha: f32) -> Result<CompositionEffectBrush> {
    let band = op(DEST_OUT_, param("o")?, param("i")?)?;
    let out: IGraphicsEffect = op(DEST_IN, flood(alpha)?, band)?.cast()?;
    let brush = comp.CreateEffectFactory(&out)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("o"), outer)?;
    brush.SetSourceParameter(&HSTRING::from("i"), inner)?;
    Ok(brush)
}
