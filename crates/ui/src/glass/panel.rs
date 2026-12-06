use super::effect_graph::{backdrop_blur_brush, band_brush, goo_brush, shared_glass_brush, shared_spec_brush};
use std::cell::{Cell, RefCell};
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionBrush, CompositionClip, CompositionColorBrush, CompositionPathGeometry, CompositionLinearGradientBrush, CompositionMappingMode, CompositionMaskBrush, CompositionObject,
    CompositionRoundedRectangleGeometry, CompositionSpriteShape, CompositionStretch, CompositionSurfaceBrush, CompositionVisualSurface, ContainerVisual, Compositor,
    ExpressionAnimation, ShapeVisual, SpriteVisual,
};
use windows_core::HSTRING;
use windows_core::{Interface, Result};
use windows_numerics::{Vector2, Vector3};

const RIM_BOTTOM: f32 = 0.8;
const RIM_MID: f32 = 0.42;

const LQ_RING: f32 = 0.3;
const LQ_BOTTOM: f32 = 0.45;
const FRINGE_A: u8 = 70;
const FRINGE_PX: f32 = 26.0;
const FRINGE_INSET: f32 = 1.5;
const GLOW_INSET: f32 = 3.0;
const GLOW_W: f32 = 4.0;
/// Sampai mana (dari tepi) lapisan lensa terlihat sebelum memudar.
const LENS_FADE: f32 = 0.34;
/// Mode gembungan: jarak dari tepi bentuk gabungan tempat kaca mulai buram, dan lebar kilau tepi (pecahan tinggi kartu).
const LENS_SHIFT: f32 = 0.2;
const SPEC_SHIFT: f32 = 0.09;
/// Tebal garis tepi kaca diam (meniru pita garis tepi gembungan).
const IDLE_RIM_T: f32 = 1.7;
/// Ruang kosong di bawah kanvas pada permukaan topeng (lihat `Bump::set_canvas`).
const MASK_PAD: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Full,
    Light,
    Solid,
}

#[derive(Clone, Copy)]
pub struct GlassParams {
    pub size: (f32, f32),
    pub radius: f32,
    pub blur_sigma: f32,
    pub saturation: f32,
    pub tint: Color,
    pub rim: Color,
    pub solid: Color,
    pub highlight: f32,
    pub liquify: bool,
}

impl GlassParams {
    pub fn light(size: (f32, f32), radius: f32) -> Self {
        GlassParams {
            size,
            radius,
            blur_sigma: 24.0,
            saturation: 1.6,
            tint: Color { A: 46, R: 255, G: 255, B: 255 },
            rim: Color { A: 140, R: 255, G: 255, B: 255 },
            solid: Color { A: 215, R: 226, G: 228, B: 236 },
            highlight: 1.0,
            liquify: false,
        }
    }

    pub fn dark(size: (f32, f32), radius: f32) -> Self {
        GlassParams {
            tint: Color { A: 150, R: 20, G: 20, B: 24 },
            rim: Color { A: 70, R: 255, G: 255, B: 255 },
            solid: Color { A: 235, R: 28, G: 28, B: 32 },
            ..Self::light(size, radius)
        }
    }
}

pub struct GlassPanel {
    comp: Compositor,
    p: Cell<GlassParams>,
    tier: Cell<Tier>,
    glass: SpriteVisual,
    tint: SpriteVisual,
    tint_brush: CompositionColorBrush,
    lens: SpriteVisual,
    lens_h: Cell<f32>,
    rim_brush: CompositionLinearGradientBrush,
    rim_shape: CompositionSpriteShape,
    rim_wh: Cell<(f32, f32)>,
    fringe_brush: CompositionLinearGradientBrush,
    fringe_geo: CompositionRoundedRectangleGeometry,
    fringe_off: Cell<bool>,
    spec: SpriteVisual,
    spec_brush: CompositionLinearGradientBrush,
    glow_shape: CompositionSpriteShape,
    glow_geo: CompositionRoundedRectangleGeometry,
    glow_brush: CompositionLinearGradientBrush,
    rim: ShapeVisual,
    clip_geo: CompositionRoundedRectangleGeometry,
    rim_geo: CompositionRoundedRectangleGeometry,
    bump: RefCell<Option<Bump>>,
    /// Mode gembungan aktif (saat hover). Saat diam dipakai kaca sederhana yang ringan untuk DWM.
    live: Cell<bool>,
}

/// Kuas yang sudah dibuat untuk satu mode (gembungan / diam), dipakai ulang selama parameternya sama.
struct Painted {
    key: String,
    glass: Option<CompositionBrush>,
    tint: Option<CompositionBrush>,
    lens: Option<CompositionBrush>,
    spec: Option<CompositionBrush>,
}

/// Gembungan kaca cair di atas kartu (gaya Lucent): kaca ikut naik di bawah ikon yang di-hover.
/// Kaca, tint, dan lensa digambar selebar kanvas lalu dipotong oleh "topeng" gabungan kartu + elips gembungan,
/// sehingga keduanya menyatu jadi satu bentuk kaca tanpa lapisan ganda.
struct Bump {
    surfaces: Vec<CompositionVisualSurface>,
    roots: Vec<ContainerVisual>,
    /// Isi kartu: [topeng padat, topeng pudar (lensa), isi kartu untuk memotong garis gembungan].
    card_vis: Vec<ShapeVisual>,
    card_geos: Vec<CompositionRoundedRectangleGeometry>,
    /// Gembungan: [topeng padat, topeng pudar, isi untuk memotong garis kartu, garis tepi gembungan].
    bump_vis: Vec<ShapeVisual>,
    clip_geos: Vec<CompositionRoundedRectangleGeometry>,
    /// (bentuk setengah lonceng, geometrinya, geser vertikal, sisi -1 kiri / +1 kanan, hanya garis?)
    bells: Vec<(CompositionSpriteShape, CompositionPathGeometry, f32, f32, super::bell::Kind)>,
    /// Topeng padat yang digeser turun/naik: untuk tepi bening (md/mu) dan kilau (hd/hu) yang ikut lengkung gembungan.
    shifted: [CompositionSurfaceBrush; 4],
    /// Garis tepi bentuk potongan (dipakai di ujung dock yang membengkak), hanya terlihat di dalam gembungan.
    edge_geos: Vec<CompositionRoundedRectangleGeometry>,
    /// Animasi ekspresi yang terpasang (lebar kartu & posisi gembungan). Mengisi nilai statis di Composition
    /// menghentikan animasi, jadi setelah `set_card` semuanya dipasang ulang.
    anims: RefCell<Vec<(CompositionObject, &'static str, ExpressionAnimation)>>,
    bell_anims: RefCell<Vec<(CompositionObject, &'static str, ExpressionAnimation)>>,
    fade_brush: CompositionLinearGradientBrush,
    m_solid: CompositionSurfaceBrush,
    m_fade: CompositionSurfaceBrush,
    /// Topeng halus bersama (bentuk gabungan yang sudah dihaluskan sekali).
    ms: CompositionSurfaceBrush,
    smooth_vis: Vec<SpriteVisual>,
    rim_sprite: SpriteVisual,
    card: Cell<(f32, f32, f32, f32, f32)>,
    /// Kaca diam (tanpa topeng/efek berat): potongan kartu, garis tepi, dan gradasi yang meniru tampilan gembungan.
    idle_vis: ShapeVisual,
    idle_clip: CompositionClip,
    idle_clip_geo: CompositionRoundedRectangleGeometry,
    idle_rim_geo: CompositionRoundedRectangleGeometry,
    idle_fade: CompositionLinearGradientBrush,
    idle_spec: CompositionLinearGradientBrush,
    /// Ujung kiri/kanan kaca diam. Di mode gembungan, inti kaca & kilau diburamkan ke segala arah, jadi di
    /// ujung dock kaca jadi bening dan kilau melebar ke samping. Kaca diam meniru itu dengan gradasi
    /// mendatar: blur latar x (pudar vertikal x pudar mendatar), dan kilau = pita vertikal + pita ujung x pudar vertikal.
    idle_hfade: CompositionLinearGradientBrush,
    idle_hspec: CompositionLinearGradientBrush,
    idle_vmask: CompositionLinearGradientBrush,
    idle_end: SpriteVisual,
    spec_a: Cell<f32>,
    live_cache: RefCell<Option<Painted>>,
    idle_cache: RefCell<Option<Painted>>,
    /// (tinggi naik maksimum, sigma lonceng, kedalaman bagian bawah di dalam kartu)
    shape: Cell<(f32, f32, f32)>,
}

impl Bump {
    fn set_card(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> Result<()> {
        self.card.set((x, y, w, h, r));
        let (rise, _, _) = self.shape.get();
        for (v, g) in self.card_vis.iter().zip(&self.card_geos) {
            v.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
            v.SetSize(Vector2 { X: w, Y: h })?;
            g.SetSize(Vector2 { X: w, Y: h })?;
            g.SetCornerRadius(Vector2 { X: r, Y: r })?;
        }
        let top = rise + 4.0;
        for g in &self.clip_geos {
            g.SetOffset(Vector2 { X: x, Y: y - top })?;
            // Cukup tinggi supaya jari-jari vertikal (r + top) tidak terpotong: lengkung ujung lalu bertemu
            // lengkung sudut kartu tepat di titik terluar (y + r), tanpa tangga kecil.
            g.SetSize(Vector2 { X: w, Y: (top + h).max(2.0 * (r + top) + 2.0) })?;
            // Sudut lonjong: ujung kapsul melengkung naik mulus ke gembungan (ujung dock ikut membengkak).
            g.SetCornerRadius(Vector2 { X: r, Y: r + top })?;
        }
        for g in &self.edge_geos {
            g.SetOffset(Vector2 { X: x, Y: y - top })?;
            g.SetSize(Vector2 { X: w, Y: top + h })?;
            g.SetCornerRadius(Vector2 { X: r, Y: r + top })?;
        }
        for (shape, _, dy, _, _) in &self.bells {
            shape.SetOffset(Vector2 { X: x + w / 2.0, Y: y + dy })?;
        }
        self.idle_clip_geo.SetOffset(Vector2 { X: x, Y: y })?;
        self.idle_clip_geo.SetSize(Vector2 { X: w, Y: h })?;
        self.idle_clip_geo.SetCornerRadius(Vector2 { X: r, Y: r })?;
        let t = IDLE_RIM_T / 2.0;
        self.idle_rim_geo.SetOffset(Vector2 { X: x + t, Y: y + t })?;
        self.idle_rim_geo.SetSize(Vector2 { X: (w - 2.0 * t).max(0.0), Y: (h - 2.0 * t).max(0.0) })?;
        self.idle_rim_geo.SetCornerRadius(Vector2 { X: (r - t).max(0.0), Y: (r - t).max(0.0) })?;
        for g in [&self.idle_fade, &self.idle_spec, &self.idle_vmask] {
            g.SetStartPoint(Vector2 { X: 0.0, Y: y })?;
            g.SetEndPoint(Vector2 { X: 0.0, Y: y + h })?;
        }
        for g in [&self.idle_hfade, &self.idle_hspec] {
            g.SetStartPoint(Vector2 { X: x, Y: 0.0 })?;
            g.SetEndPoint(Vector2 { X: x + w, Y: 0.0 })?;
        }
        self.paint_ends()?;
        let (tg, th) = (h * LENS_SHIFT, h * SPEC_SHIFT);
        for (b, d) in self.shifted.iter().zip([tg, -tg, th, -th]) {
            b.SetOffset(Vector2 { X: 0.0, Y: d })?;
        }
        self.restart()
    }

    /// Gradasi ujung kaca diam: profil tepi blur Gauss (sama dengan inti di mode gembungan).
    fn paint_ends(&self) -> Result<()> {
        let (_, _, w, h, _) = self.card.get();
        if w < 4.0 || h < 4.0 {
            return Ok(());
        }
        let comp = self.idle_fade.Compositor()?;
        let a = |v: f32| Color { A: (v * 255.0).round().clamp(0.0, 255.0) as u8, R: 255, G: 255, B: 255 };
        // Fungsi distribusi normal kumulatif di 0, .5, 1, 1.5, 2, 3 sigma.
        const PHI: [(f32, f32); 6] = [(0.0, 0.5), (0.5, 0.691), (1.0, 0.841), (1.5, 0.933), (2.0, 0.977), (3.0, 0.999)];
        let fill = |g: &CompositionLinearGradientBrush, sigma: f32, f: &dyn Fn(f32) -> f32| -> Result<()> {
            let st = g.ColorStops()?;
            st.Clear()?;
            let half = 0.5;
            let mut pts: Vec<(f32, f32)> = Vec::new();
            for (k, phi) in PHI {
                pts.push(((k * sigma / w).min(half), f(phi)));
            }
            for &(o, v) in pts.iter() {
                st.Append(&comp.CreateColorGradientStopWithOffsetAndColor(o, a(v))?)?;
            }
            for &(o, v) in pts.iter().rev() {
                st.Append(&comp.CreateColorGradientStopWithOffsetAndColor(1.0 - o, a(v))?)?;
            }
            Ok(())
        };
        let sa = self.spec_a.get();
        fill(&self.idle_hfade, h * 0.06, &|phi| phi)?;
        fill(&self.idle_hspec, h * 0.05, &|phi| sa * (1.0 - phi))?;
        Ok(())
    }

    fn restart(&self) -> Result<()> {
        for (o, prop, a) in self.anims.borrow().iter().chain(self.bell_anims.borrow().iter()) {
            o.StartAnimation(&HSTRING::from(*prop), a)?;
        }
        Ok(())
    }

    fn set_canvas(&self, w: f32, h: f32) -> Result<()> {
        let size = Vector2 { X: w, Y: h };
        // Permukaan topeng diberi ruang kosong di bawah jendela: kartu dock menempel di tepi bawah kanvas,
        // dan tanpa ruang ini penghalus (blur + ambang) tidak "melihat" tepi bawah kartu, sehingga sudut
        // bawah dan garis tepi bawah hilang saat hover (beda dengan tampilan diam).
        let padded = Vector2 { X: w, Y: h + MASK_PAD };
        for s in &self.surfaces {
            s.SetSourceSize(padded)?;
        }
        for r in &self.roots {
            r.SetSize(padded)?;
        }
        for v in &self.bump_vis {
            v.SetSize(size)?;
        }
        self.rim_sprite.SetSize(size)?;
        self.idle_vis.SetSize(size)?;
        self.idle_end.SetSize(size)?;
        for v in &self.smooth_vis {
            v.SetSize(padded)?;
        }
        Ok(())
    }
}

impl GlassPanel {
    pub fn new(comp: &Compositor, parent: &ContainerVisual, p: GlassParams) -> Result<GlassPanel> {
        let clip_geo = comp.CreateRoundedRectangleGeometry()?;
        clip_geo.SetCornerRadius(Vector2 { X: p.radius, Y: p.radius })?;
        let clip = comp.CreateGeometricClip()?;
        clip.SetGeometry(&clip_geo)?;
        let clip: CompositionClip = clip.cast()?;

        let glass = comp.CreateSpriteVisual()?;
        glass.SetClip(&clip)?;

        let tint = comp.CreateSpriteVisual()?;
        let tint_brush = comp.CreateColorBrushWithColor(p.tint)?;
        tint.SetBrush(&tint_brush)?;
        tint.SetClip(&clip)?;

        // Lapisan lensa: latar diperbesar di tepi atas/bawah, memudar ke tengah (meniru refraksi kaca cair).
        let lens = comp.CreateSpriteVisual()?;
        lens.SetClip(&clip)?;
        lens.SetOpacity(0.0)?;

        let spec = comp.CreateSpriteVisual()?;
        let sg = comp.CreateLinearGradientBrush()?;
        sg.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        sg.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
        let stops = sg.ColorStops()?;
        stops.Append(&comp.CreateColorGradientStopWithOffsetAndColor(0.0, Color { A: 70, R: 255, G: 255, B: 255 })?)?;
        stops.Append(&comp.CreateColorGradientStopWithOffsetAndColor(0.34, Color { A: 0, R: 255, G: 255, B: 255 })?)?;
        spec.SetBrush(&sg)?;
        let spec_brush = sg.clone();
        spec.SetClip(&clip)?;

        let rim_geo = comp.CreateRoundedRectangleGeometry()?;
        rim_geo.SetOffset(Vector2 { X: 0.5, Y: 0.5 })?;
        rim_geo.SetCornerRadius(Vector2 { X: (p.radius - 0.5).max(0.0), Y: (p.radius - 0.5).max(0.0) })?;
        let rim_shape = comp.CreateSpriteShapeWithGeometry(&rim_geo)?;
        let rim_brush = comp.CreateLinearGradientBrush()?;
        rim_shape.SetStrokeBrush(&rim_brush)?;
        rim_shape.SetStrokeThickness(1.5)?;
        let fringe_geo = comp.CreateRoundedRectangleGeometry()?;
        fringe_geo.SetOffset(Vector2 { X: FRINGE_INSET, Y: FRINGE_INSET })?;
        fringe_geo.SetCornerRadius(Vector2 { X: (p.radius - FRINGE_INSET).max(0.0), Y: (p.radius - FRINGE_INSET).max(0.0) })?;
        let fringe_shape = comp.CreateSpriteShapeWithGeometry(&fringe_geo)?;
        let fringe_brush = comp.CreateLinearGradientBrush()?;
        fringe_brush.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        fringe_brush.SetEndPoint(Vector2 { X: 1.0, Y: 0.0 })?;
        fringe_shape.SetStrokeBrush(&fringe_brush)?;
        fringe_shape.SetStrokeThickness(2.0)?;
        let glow_geo = comp.CreateRoundedRectangleGeometry()?;
        glow_geo.SetOffset(Vector2 { X: GLOW_INSET, Y: GLOW_INSET })?;
        glow_geo.SetCornerRadius(Vector2 { X: (p.radius - GLOW_INSET).max(0.0), Y: (p.radius - GLOW_INSET).max(0.0) })?;
        let glow_shape = comp.CreateSpriteShapeWithGeometry(&glow_geo)?;
        let glow_brush = comp.CreateLinearGradientBrush()?;
        glow_brush.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        glow_brush.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
        glow_shape.SetStrokeBrush(&glow_brush)?;
        glow_shape.SetStrokeThickness(0.0)?;
        let rim = comp.CreateShapeVisual()?;
        rim.Shapes()?.Append(&glow_shape)?;
        rim.Shapes()?.Append(&fringe_shape)?;
        rim.Shapes()?.Append(&rim_shape)?;

        let kids = parent.Children()?;
        kids.InsertAtTop(&lens)?;
        kids.InsertAtTop(&glass)?;
        kids.InsertAtTop(&tint)?;
        kids.InsertAtTop(&spec)?;
        kids.InsertAtTop(&rim)?;

        let panel = GlassPanel {
            comp: comp.clone(),
            p: Cell::new(p),
            tier: Cell::new(Tier::Solid),
            glass,
            tint,
            tint_brush,
            lens,
            lens_h: Cell::new(0.0),
            rim_brush,
            rim_shape,
            rim_wh: Cell::new(p.size),
            fringe_brush,
            fringe_geo,
            fringe_off: Cell::new(false),
            spec,
            spec_brush,
            glow_shape,
            glow_geo,
            glow_brush,
            rim,
            clip_geo,
            rim_geo,
            bump: RefCell::new(None),
            live: Cell::new(false),
        };
        panel.paint_rim(p.size.0, p.size.1)?;
        panel.set_tier(Tier::Full)?;
        panel.set_rect(0.0, 0.0, p.size.0, p.size.1)?;
        Ok(panel)
    }

    pub fn tier(&self) -> Tier {
        self.tier.get()
    }

    pub fn set_tier(&self, tier: Tier) -> Result<()> {
        if tier == self.tier.get() && self.glass.Brush().is_ok() {
            return Ok(());
        }
        self.apply_tier(tier)
    }

    pub fn set_params(&self, p: GlassParams) -> Result<()> {
        let mut cur = self.p.get();
        cur.blur_sigma = p.blur_sigma;
        cur.saturation = p.saturation;
        cur.tint = p.tint;
        cur.rim = p.rim;
        cur.solid = p.solid;
        cur.highlight = p.highlight;
        cur.liquify = p.liquify;
        self.p.set(cur);
        self.tint_brush.SetColor(p.tint)?;
        let (w, h) = self.rim_wh.get();
        self.paint_rim(w, h)?;
        self.apply_tier(self.tier.get())
    }

    fn paint_rim(&self, w: f32, h: f32) -> Result<()> {
        let p = self.p.get();
        self.rim_wh.set((w, h));
        self.paint_fringe(w)?;
        let stops = self.rim_brush.ColorStops()?;
        stops.Clear()?;
        let with = |k: f32| Color { A: (p.rim.A as f32 * k).round().clamp(0.0, 255.0) as u8, ..p.rim };
        self.paint_spec(h)?;
        if p.liquify {
            let lit = |a: u8| Color { A: a, R: 255, G: 255, B: 255 };
            self.rim_brush.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
            self.rim_brush.SetEndPoint(Vector2 { X: 1.0, Y: 1.0 })?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.0, lit(235))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.22, lit(120))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.5, lit(36))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.78, lit(90))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(1.0, lit(200))?)?;
            self.rim_shape.SetStrokeThickness(1.25)?;
            let _ = (LQ_RING, LQ_BOTTOM, w);
        } else if false {
            let h = h.max(4.0);
            let t = ((p.radius * 0.45 + 2.0) / h).clamp(0.02, 0.45);
            let b = (2.5 / h).clamp(0.01, 0.3);
            self.rim_brush.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
            self.rim_brush.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.0, p.rim)?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(t, with(LQ_RING))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor((1.0 - b).max(t), with(LQ_RING))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(1.0, with(LQ_BOTTOM))?)?;
            self.rim_shape.SetStrokeThickness(1.0)?;
        } else {
            self.rim_brush.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
            self.rim_brush.SetEndPoint(Vector2 { X: 1.0, Y: 1.0 })?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.0, p.rim)?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.5, with(RIM_MID))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(1.0, with(RIM_BOTTOM))?)?;
            self.rim_shape.SetStrokeThickness(1.5)?;
        }
        Ok(())
    }

    fn paint_spec(&self, h: f32) -> Result<()> {
        let p = self.p.get();
        let stops = self.spec_brush.ColorStops()?;
        stops.Clear()?;
        let lit = |a: u8| Color { A: a, R: 255, G: 255, B: 255 };
        let gs = self.glow_brush.ColorStops()?;
        gs.Clear()?;
        if p.liquify {
            let h = h.max(8.0);
            let edge = (p.radius.min(h * 0.5) / h).clamp(0.08, 0.5);
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.0, lit(62))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(edge * 0.55, lit(18))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(edge, lit(0))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(1.0 - edge, lit(0))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(1.0, lit(34))?)?;
            gs.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.0, lit(70))?)?;
            gs.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.45, lit(14))?)?;
            gs.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(1.0, lit(46))?)?;
            self.glow_shape.SetStrokeThickness(GLOW_W)?;
        } else {
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.0, lit(70))?)?;
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(0.34, lit(0))?)?;
            self.glow_shape.SetStrokeThickness(0.0)?;
        }
        Ok(())
    }

    fn paint_fringe(&self, w: f32) -> Result<()> {
        let stops = self.fringe_brush.ColorStops()?;
        stops.Clear()?;
        if !self.p.get().liquify || self.fringe_off.get() {
            return Ok(());
        }
        let f = (FRINGE_PX / w.max(1.0)).clamp(0.02, 0.45);
        let red = Color { A: FRINGE_A, R: 255, G: 64, B: 96 };
        let blue = Color { A: FRINGE_A, R: 64, G: 150, B: 255 };
        for (o, c) in [(0.0, red), (f, Color { A: 0, ..red }), (1.0 - f, Color { A: 0, ..blue }), (1.0, blue)] {
            stops.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(o, c)?)?;
        }
        Ok(())
    }

    /// Pasang/lepas lapisan lensa sesuai tinggi panel. Hanya aktif untuk kaca "liquify" dengan efek penuh.
    fn paint_lens(&self) -> Result<()> {
        let p = self.p.get();
        let h = self.lens_h.get();
        if let Some(b) = self.bump.borrow().as_ref() {
            if !self.live.get() {
                return self.paint_idle(b, p, h);
            }
            return self.paint_union(b, p, h);
        }
        if !p.liquify || self.tier.get() == Tier::Solid || h < 8.0 {
            self.lens.SetOpacity(0.0)?;
            return Ok(());
        }
        // Windows tidak mengizinkan latar (backdrop) diperbesar/dibengkokkan, jadi refraksi sejati tidak mungkin.
        // Yang bisa: tepi atas/bawah menampilkan latar yang bening & tajam, tengahnya buram (seperti liquidglass).
        let bump = self.bump.borrow();
        if let Some(b) = bump.as_ref() {
            let Ok(sharp) = backdrop_blur_brush(&self.comp, 0.5, 1.0) else { return Ok(()) };
            self.lens.SetBrush(&self.masked(&sharp.cast()?, &b.m_solid)?)?;
        } else {
            let src = self.comp.CreateBackdropBrush()?;
            self.lens.SetBrush(&src)?;
        }
        self.lens.SetOpacity(1.0)?;
        let (sigma, sat) = match self.tier.get() {
            Tier::Light => (p.blur_sigma * 0.4, p.saturation * 0.8),
            _ => (p.blur_sigma, p.saturation),
        };
        let Ok(blur) = backdrop_blur_brush(&self.comp, sigma, sat) else { return Ok(()) };
        let mask = match bump.as_ref() {
            Some(b) => b.fade_brush.clone(),
            None => self.comp.CreateLinearGradientBrush()?,
        };
        mask.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        mask.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
        let a = |v: u8| Color { A: v, R: 255, G: 255, B: 255 };
        let ms = mask.ColorStops()?;
        ms.Clear()?;
        for (o, v) in [(0.0, 0u8), (LENS_FADE * 0.45, 90), (LENS_FADE, 255), (1.0 - LENS_FADE, 255), (1.0 - LENS_FADE * 0.45, 90), (1.0, 0)] {
            ms.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(o, a(v))?)?;
        }
        if let Some(b) = bump.as_ref() {
            self.glass.SetBrush(&self.masked(&blur.cast()?, &b.m_fade)?)?;
            return Ok(());
        }
        let mb = self.comp.CreateMaskBrush()?;
        mb.SetSource(&blur)?;
        mb.SetMask(&mask)?;
        self.glass.SetBrush(&mb)?;
        Ok(())
    }

    /// Mode gembungan: kaca, lensa, dan kilau semuanya dihitung dari bentuk gabungan kartu + gembungan,
    /// jadi gembungan terlihat seperti bagian dock yang naik, bukan gelembung tempelan.
    fn paint_union(&self, b: &Bump, p: GlassParams, h: f32) -> Result<()> {
        let h = h.max(8.0);
        let key = self.paint_key(p, h);
        if let Some(c) = b.live_cache.borrow().as_ref().filter(|c| c.key == key) {
            return self.apply_painted(c);
        }
        let cb = |s: &CompositionSurfaceBrush| -> Result<CompositionBrush> { s.cast() };
        let ms = cb(&b.ms)?;
        let ok = |r: Result<windows::UI::Composition::CompositionEffectBrush>| r.ok().and_then(|e| e.cast::<CompositionBrush>().ok());
        // Semua lapisan memakai topeng halus bersama, jadi tepinya selalu pas dan blurnya tidak diulang.
        let mask = |src: CompositionBrush| -> Option<CompositionBrush> { self.masked(&src, &b.ms).ok().and_then(|m| m.cast().ok()) };
        let tint = mask(self.tint_brush.cast()?);
        let spec = ok(shared_spec_brush(&self.comp, if p.liquify { 0.27 } else { 0.24 }, h * 0.05, &ms, &cb(&b.shifted[2])?, &cb(&b.shifted[3])?));
        let (sigma, sat) = match self.tier.get() {
            Tier::Light => (p.blur_sigma * 0.4, p.saturation * 0.8),
            _ => (p.blur_sigma, p.saturation),
        };
        let (glass, lens) = if self.tier.get() == Tier::Solid {
            (mask(self.comp.CreateColorBrushWithColor(p.solid)?.cast()?), None)
        } else if !p.liquify {
            (backdrop_blur_brush(&self.comp, sigma, sat).ok().and_then(|e| mask(e.cast().ok()?)), None)
        } else {
            (
                ok(shared_glass_brush(&self.comp, sigma, sat, h * 0.06, &ms, &cb(&b.shifted[0])?, &cb(&b.shifted[1])?)),
                // Lensa = latar apa adanya (tanpa blur), cukup dipotong topeng.
                mask(self.comp.CreateBackdropBrush()?.cast()?),
            )
        };
        let c = Painted { key, glass, tint, lens, spec };
        self.apply_painted(&c)?;
        *b.live_cache.borrow_mut() = Some(c);
        Ok(())
    }

    /// Kunci cache kuas: efek hanya dibuat ulang kalau parameter yang memengaruhinya berubah.
    /// Membuat efek berarti menyusun shader baru, jadi tidak dilakukan setiap kursor masuk/keluar.
    fn paint_key(&self, p: GlassParams, h: f32) -> String {
        let c = |c: Color| u32::from_be_bytes([c.A, c.R, c.G, c.B]);
        format!("{:?}|{}|{:.2}|{:.2}|{:x}|{:x}|{:.0}", self.tier.get(), p.liquify, p.blur_sigma, p.saturation, c(p.tint), c(p.solid), h)
    }

    fn apply_painted(&self, c: &Painted) -> Result<()> {
        if let Some(g) = &c.glass {
            self.glass.SetBrush(g)?;
        }
        if let Some(t) = &c.tint {
            self.tint.SetBrush(t)?;
        }
        if let Some(sp) = &c.spec {
            self.spec.SetBrush(sp)?;
        }
        match &c.lens {
            Some(l) => {
                self.lens.SetBrush(l)?;
                self.lens.SetOpacity(1.0)?;
            }
            None => self.lens.SetOpacity(0.0)?,
        }
        Ok(())
    }

    /// Kaca diam: hanya buram latar + gradasi yang dipotong bentuk kartu. Tanpa permukaan visual dan tanpa
    /// rantai blur, jadi DWM tidak perlu menghitung ulang efek berat setiap kali layar di belakang dock berubah.
    fn paint_idle(&self, b: &Bump, p: GlassParams, h: f32) -> Result<()> {
        let key = self.paint_key(p, h);
        if let Some(c) = b.idle_cache.borrow().as_ref().filter(|c| c.key == key) {
            return self.apply_painted(c);
        }
        let a = |v: f32| Color { A: (v * 255.0).round().clamp(0.0, 255.0) as u8, R: 255, G: 255, B: 255 };
        let sa = if p.liquify { 0.27 } else { 0.24 };
        let st = b.idle_spec.ColorStops()?;
        st.Clear()?;
        let vm = b.idle_vmask.ColorStops()?;
        vm.Clear()?;
        for (o, v) in [(0.0, 1.0), (SPEC_SHIFT, 0.5), (SPEC_SHIFT * 2.0, 0.0), (1.0 - SPEC_SHIFT * 2.0, 0.0), (1.0 - SPEC_SHIFT, 0.5), (1.0, 1.0)] {
            st.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(o, a(sa * v))?)?;
            vm.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(o, a(1.0 - v))?)?;
        }
        b.spec_a.set(sa);
        b.paint_ends()?;
        let (sigma, sat) = match self.tier.get() {
            Tier::Light => (p.blur_sigma * 0.4, p.saturation * 0.8),
            _ => (p.blur_sigma, p.saturation),
        };
        let (glass, lens): (Option<CompositionBrush>, Option<CompositionBrush>) = if self.tier.get() == Tier::Solid {
            (Some(self.comp.CreateColorBrushWithColor(p.solid)?.cast()?), None)
        } else if !p.liquify {
            (backdrop_blur_brush(&self.comp, sigma, sat).ok().and_then(|e| e.cast().ok()), None)
        } else {
            let ft = b.idle_fade.ColorStops()?;
            ft.Clear()?;
            let l = LENS_SHIFT;
            for (o, v) in [(0.0, 0.0), (l * 0.5, 0.0), (l, 0.5), (l * 1.5, 1.0), (1.0 - l * 1.5, 1.0), (1.0 - l, 0.5), (1.0 - l * 0.5, 0.0), (1.0, 0.0)] {
                ft.Append(&self.comp.CreateColorGradientStopWithOffsetAndColor(o, a(v))?)?;
            }
            let glass = match backdrop_blur_brush(&self.comp, sigma, sat) {
                Ok(blur) => {
                    let mb = self.comp.CreateMaskBrush()?;
                    mb.SetSource(&blur)?;
                    mb.SetMask(&b.idle_fade)?;
                    let ends = self.comp.CreateMaskBrush()?;
                    ends.SetSource(&mb)?;
                    ends.SetMask(&b.idle_hfade)?;
                    Some(ends.cast()?)
                }
                Err(_) => None,
            };
            (glass, Some(self.comp.CreateBackdropBrush()?.cast()?))
        };
        let c = Painted { key, glass, tint: Some(self.tint_brush.cast()?), lens, spec: Some(b.idle_spec.cast()?) };
        self.apply_painted(&c)?;
        *b.idle_cache.borrow_mut() = Some(c);
        Ok(())
    }

    /// Nyalakan (hover) / matikan (diam) efek gembungan. Saat mati, permukaan topeng dilepas sehingga tidak dirender.
    pub fn set_live(&self, on: bool) -> Result<()> {
        if self.live.get() == on {
            return Ok(());
        }
        {
            let bump = self.bump.borrow();
            let Some(b) = bump.as_ref() else { return Ok(()) };
            self.live.set(on);
            for v in [&self.glass, &self.tint, &self.lens, &self.spec] {
                if on {
                    v.SetClip(None::<&CompositionClip>)?;
                } else {
                    v.SetClip(&b.idle_clip)?;
                }
            }
            b.rim_sprite.SetIsVisible(on)?;
            b.idle_vis.SetIsVisible(!on)?;
            b.idle_end.SetIsVisible(!on)?;
        }
        // Cukup tukar kuas yang sudah tersimpan; tidak perlu membuat efek baru.
        self.paint_lens()
    }

    fn apply_tier(&self, tier: Tier) -> Result<()> {
        let p = self.p.get();
        if self.bump.borrow().is_some() {
            // Mode gembungan: kuas kaca dibuat (dan disimpan) oleh paint_union / paint_idle.
            self.tint.SetOpacity(if tier == Tier::Solid { 0.0 } else { 1.0 })?;
            self.spec.SetOpacity(p.highlight * if tier == Tier::Solid { 0.5 } else { 1.0 })?;
            self.tier.set(tier);
            return self.paint_lens();
        }
        let effect = match tier {
            Tier::Full => Some(backdrop_blur_brush(&self.comp, p.blur_sigma, p.saturation)),
            Tier::Light => Some(backdrop_blur_brush(&self.comp, p.blur_sigma * 0.4, p.saturation * 0.8)),
            Tier::Solid => None,
        };
        let (brush, tier): (CompositionBrush, Tier) = match effect {
            Some(Ok(b)) => (b.cast()?, tier),
            _ => (self.comp.CreateColorBrushWithColor(p.solid)?.cast()?, Tier::Solid),
        };
        if let Some(b) = self.bump.borrow().as_ref().filter(|_| self.live.get()) {
            self.glass.SetBrush(&self.masked(&brush, &b.m_solid)?)?;
        } else {
            self.glass.SetBrush(&brush)?;
        }
        self.tint.SetOpacity(if tier == Tier::Solid { 0.0 } else { 1.0 })?;
        self.spec.SetOpacity(p.highlight * if tier == Tier::Solid { 0.5 } else { 1.0 })?;
        self.tier.set(tier);
        self.paint_lens()?;
        Ok(())
    }

    pub fn animate_rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, ratio: f32, period_ms: u32) -> Result<()> {
        use windows::Foundation::{PropertyValue, TimeSpan};
        let comp = &self.comp;
        let go = |obj: &CompositionObject, prop: &str, v: f32| -> Result<()> {
            let a = comp.CreateSpringScalarAnimation()?;
            a.SetDampingRatio(ratio)?;
            a.SetPeriod(TimeSpan { Duration: period_ms as i64 * 10_000 })?;
            a.SetFinalValue(&PropertyValue::CreateSingle(v)?.cast::<windows::Foundation::IReference<f32>>()?)?;
            obj.StartAnimation(&HSTRING::from(prop), &a)
        };
        for v in [&self.glass, &self.tint, &self.lens, &self.spec] {
            let o: CompositionObject = v.cast()?;
            go(&o, "Size.X", w)?;
            go(&o, "Size.Y", h)?;
            go(&o, "Offset.X", x)?;
            go(&o, "Offset.Y", y)?;
        }
        let o: CompositionObject = self.rim.cast()?;
        go(&o, "Size.X", w)?;
        go(&o, "Size.Y", h)?;
        go(&o, "Offset.X", x)?;
        go(&o, "Offset.Y", y)?;
        let g: CompositionObject = self.clip_geo.cast()?;
        go(&g, "Size.X", w)?;
        go(&g, "Size.Y", h)?;
        go(&g, "CornerRadius.X", radius)?;
        go(&g, "CornerRadius.Y", radius)?;
        let r: CompositionObject = self.rim_geo.cast()?;
        go(&r, "Size.X", w - 1.0)?;
        go(&r, "Size.Y", h - 1.0)?;
        go(&r, "CornerRadius.X", (radius - 0.5).max(0.0))?;
        go(&r, "CornerRadius.Y", (radius - 0.5).max(0.0))?;
        let f: CompositionObject = self.fringe_geo.cast()?;
        go(&f, "Size.X", w - 2.0 * FRINGE_INSET)?;
        go(&f, "Size.Y", h - 2.0 * FRINGE_INSET)?;
        go(&f, "CornerRadius.X", (radius - FRINGE_INSET).max(0.0))?;
        go(&f, "CornerRadius.Y", (radius - FRINGE_INSET).max(0.0))?;
        let gl: CompositionObject = self.glow_geo.cast()?;
        go(&gl, "Size.X", w - 2.0 * GLOW_INSET)?;
        go(&gl, "Size.Y", h - 2.0 * GLOW_INSET)?;
        go(&gl, "CornerRadius.X", (radius - GLOW_INSET).max(0.0))?;
        go(&gl, "CornerRadius.Y", (radius - GLOW_INSET).max(0.0))?;
        let mut p = self.p.get();
        p.radius = radius;
        self.p.set(p);
        if (self.lens_h.get() - h).abs() > 0.5 {
            self.lens_h.set(h);
            self.paint_lens()?;
        }
        self.paint_rim(w, h)
    }

    pub fn bind_x_width(
        &self,
        make: &dyn Fn(&str) -> Result<windows::UI::Composition::ExpressionAnimation>,
        x_expr: &str,
        w_expr: &str,
    ) -> Result<()> {
        let (x, w) = (make(x_expr)?, make(w_expr)?);
        let rim_w = make(&format!("({w_expr}) - 1"))?;
        let fringe_w = make(&format!("({w_expr}) - {}", 2.0 * FRINGE_INSET))?;
        let bumped = self.bump.borrow().is_some();
        if let Some(b) = self.bump.borrow().as_ref() {
            let mut list: Vec<(CompositionObject, &'static str, ExpressionAnimation)> = Vec::new();
            for v in &b.card_vis {
                list.push((v.cast()?, "Offset.X", x.clone()));
                list.push((v.cast()?, "Size.X", w.clone()));
            }
            for g in b.card_geos.iter() {
                list.push((g.cast()?, "Size.X", w.clone()));
            }
            for g in b.clip_geos.iter().chain(&b.edge_geos) {
                list.push((g.cast()?, "Offset.X", x.clone()));
                list.push((g.cast()?, "Size.X", w.clone()));
            }
            // Kaca diam juga ikut melebar saat ikon membesar (dipakai kalau gelembung dimatikan).
            list.push((b.idle_clip_geo.cast()?, "Offset.X", x.clone()));
            list.push((b.idle_clip_geo.cast()?, "Size.X", w.clone()));
            let t = IDLE_RIM_T / 2.0;
            list.push((b.idle_rim_geo.cast()?, "Offset.X", make(&format!("({x_expr}) + {t:.3}"))?));
            list.push((b.idle_rim_geo.cast()?, "Size.X", make(&format!("({w_expr}) - {:.3}", 2.0 * t))?));
            for g in [&b.idle_hfade, &b.idle_hspec] {
                list.push((g.cast()?, "StartPoint.X", x.clone()));
                list.push((g.cast()?, "EndPoint.X", make(&format!("({x_expr}) + ({w_expr})"))?));
            }
            *b.anims.borrow_mut() = list;
            b.restart()?;
        }
        for v in [&self.glass, &self.tint, &self.lens, &self.spec] {
            if bumped {
                continue;
            }
            let o: CompositionObject = v.cast()?;
            o.StartAnimation(&HSTRING::from("Offset.X"), &x)?;
            o.StartAnimation(&HSTRING::from("Size.X"), &w)?;
        }
        let o: CompositionObject = self.rim.cast()?;
        o.StartAnimation(&HSTRING::from("Offset.X"), &x)?;
        o.StartAnimation(&HSTRING::from("Size.X"), &w)?;
        let g: CompositionObject = self.clip_geo.cast()?;
        g.StartAnimation(&HSTRING::from("Size.X"), &w)?;
        let r: CompositionObject = self.rim_geo.cast()?;
        r.StartAnimation(&HSTRING::from("Size.X"), &rim_w)?;
        let f: CompositionObject = self.fringe_geo.cast()?;
        f.StartAnimation(&HSTRING::from("Size.X"), &fringe_w)?;
        let glow_w = make(&format!("({w_expr}) - {}", 2.0 * GLOW_INSET))?;
        let gl: CompositionObject = self.glow_geo.cast()?;
        gl.StartAnimation(&HSTRING::from("Size.X"), &glow_w)?;
        Ok(())
    }

    pub fn set_fringe(&self, on: bool) -> Result<()> {
        self.fringe_off.set(!on);
        let (w, _) = self.rim_wh.get();
        self.paint_fringe(w)
    }

    pub fn set_radius(&self, r: f32) -> Result<()> {
        self.clip_geo.SetCornerRadius(Vector2 { X: r, Y: r })?;
        if let Some(b) = self.bump.borrow().as_ref() {
            let c = b.card.get();
            b.set_card(c.0, c.1, c.2, c.3, r)?;
        }
        self.rim_geo.SetCornerRadius(Vector2 { X: (r - 0.5).max(0.0), Y: (r - 0.5).max(0.0) })?;
        self.fringe_geo.SetCornerRadius(Vector2 { X: (r - FRINGE_INSET).max(0.0), Y: (r - FRINGE_INSET).max(0.0) })?;
        self.glow_geo.SetCornerRadius(Vector2 { X: (r - GLOW_INSET).max(0.0), Y: (r - GLOW_INSET).max(0.0) })?;
        let mut p = self.p.get();
        if (p.radius - r).abs() > 0.5 {
            p.radius = r;
            self.p.set(p);
            let (w, h) = self.rim_wh.get();
            self.paint_rim(w, h)?;
        }
        Ok(())
    }

    pub fn set_rect(&self, x: f32, y: f32, w: f32, h: f32) -> Result<()> {
        let size = Vector2 { X: w, Y: h };
        let at = Vector3 { X: x, Y: y, Z: 0.0 };
        let bumped = self.bump.borrow().is_some();
        if let Some(b) = self.bump.borrow().as_ref() {
            b.set_card(x, y, w, h, self.p.get().radius)?;
        }
        for v in [&self.glass, &self.tint, &self.lens, &self.spec] {
            if bumped {
                break;
            }
            v.SetSize(size)?;
            v.SetOffset(at)?;
        }
        self.rim.SetSize(size)?;
        self.rim.SetOffset(at)?;
        self.clip_geo.SetSize(size)?;
        self.rim_geo.SetSize(Vector2 { X: (w - 1.0).max(0.0), Y: (h - 1.0).max(0.0) })?;
        self.fringe_geo.SetSize(Vector2 { X: (w - 2.0 * FRINGE_INSET).max(0.0), Y: (h - 2.0 * FRINGE_INSET).max(0.0) })?;
        self.glow_geo.SetSize(Vector2 { X: (w - 2.0 * GLOW_INSET).max(0.0), Y: (h - 2.0 * GLOW_INSET).max(0.0) })?;
        if (self.lens_h.get() - h).abs() > 0.5 {
            self.lens_h.set(h);
            self.paint_lens()?;
        }
        let (ow, oh) = self.rim_wh.get();
        if self.p.get().liquify && ((h - oh).abs() > 0.5 || (w - ow).abs() > 0.5) {
            self.paint_rim(w, h)?;
        }
        Ok(())
    }

    fn masked(&self, src: &CompositionBrush, mask: &CompositionSurfaceBrush) -> Result<CompositionMaskBrush> {
        let mb = self.comp.CreateMaskBrush()?;
        mb.SetSource(src)?;
        mb.SetMask(mask)?;
        Ok(mb)
    }

    /// Aktifkan gembungan kaca (dipakai dock). `w`,`h` = ukuran kanvas (jendela dock).
    pub fn enable_bump(&self, w: f32, h: f32) -> Result<()> {
        if self.bump.borrow().is_some() {
            return self.set_canvas(w, h);
        }
        let comp = &self.comp;
        let white = |a: u8| Color { A: a, R: 255, G: 255, B: 255 };
        let solid: CompositionBrush = comp.CreateColorBrushWithColor(white(255))?.cast()?;
        let fade_brush = comp.CreateLinearGradientBrush()?;
        fade_brush.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        fade_brush.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
        fade_brush.ColorStops()?.Append(&comp.CreateColorGradientStopWithOffsetAndColor(0.0, white(255))?)?;
        let size = Vector2 { X: w, Y: h };

        let mut roots = Vec::new();
        let mut smooth_vis: Vec<SpriteVisual> = Vec::new();
        let mut surfaces = Vec::new();
        let mut brushes: Vec<CompositionSurfaceBrush> = Vec::new();
        for _ in 0..6 {
            let root = comp.CreateContainerVisual()?;
            root.SetSize(size)?;
            let vs = comp.CreateVisualSurface()?;
            vs.SetSourceVisual(&root)?;
            vs.SetSourceSize(size)?;
            let sb = comp.CreateSurfaceBrushWithSurface(&vs)?;
            sb.SetStretch(CompositionStretch::None)?;
            sb.SetHorizontalAlignmentRatio(0.0)?;
            sb.SetVerticalAlignmentRatio(0.0)?;
            roots.push(root);
            surfaces.push(vs);
            brushes.push(sb);
        }
        // 0 = topeng padat, 1 = topeng pudar, 2 = isi kartu, 3 = isi gembungan, 4 = garis gembungan, 5 = garis kartu
        let mut card_vis = Vec::new();
        let mut card_geos = Vec::new();
        for (root, fill) in [(&roots[0], solid.clone()), (&roots[1], fade_brush.cast::<CompositionBrush>()?), (&roots[2], solid.clone())] {
            let g = comp.CreateRoundedRectangleGeometry()?;
            let shape = comp.CreateSpriteShapeWithGeometry(&g)?;
            shape.SetFillBrush(&fill)?;
            let v = comp.CreateShapeVisual()?;
            v.Shapes()?.Append(&shape)?;
            root.Children()?.InsertAtBottom(&v)?;
            card_vis.push(v);
            card_geos.push(g);
        }
        let mut bump_vis = Vec::new();
        let mut clip_geos = Vec::new();
        let mut bells = Vec::new();
        for (i, root) in [&roots[0], &roots[1], &roots[3], &roots[4]].into_iter().enumerate() {
            let v = comp.CreateShapeVisual()?;
            v.SetSize(size)?;
            let cg = comp.CreateRoundedRectangleGeometry()?;
            let clip = comp.CreateGeometricClip()?;
            clip.SetGeometry(&cg)?;
            v.SetClip(&clip)?;
            // Garis tepi digambar 2x tebal: separuh luarnya dibuang (hanya bagian di dalam gembungan yang dipakai).
            let parts: &[(f32, f32, u8)] = if i == 3 { &[(2.2, 3.5, 30), (0.0, 2.5, 200)] } else { &[(0.0, 0.0, 255)] };
            for &(dy, thick, a) in parts {
                for side in [-1.0f32, 1.0] {
                    let g = comp.CreatePathGeometry()?;
                    let shape = comp.CreateSpriteShapeWithGeometry(&g)?;
                    if thick > 0.0 {
                        shape.SetStrokeBrush(&comp.CreateColorBrushWithColor(white(a))?)?;
                        shape.SetStrokeThickness(thick)?;
                        shape.SetIsStrokeNonScaling(true)?;
                    } else {
                        shape.SetFillBrush(&solid)?;
                    }
                    shape.SetScale(Vector2 { X: 1.0, Y: 0.0 })?;
                    v.Shapes()?.Append(&shape)?;
                    let kind = if thick > 0.0 {
                        super::bell::Kind::Line
                    } else if i == 2 {
                        super::bell::Kind::Lens
                    } else {
                        super::bell::Kind::Fill
                    };
                    bells.push((shape, g, dy, side, kind));
                }
            }
            if i == 3 {
                v.SetOpacity(0.0)?;
            }
            root.Children()?.InsertAtTop(&v)?;
            bump_vis.push(v);
            clip_geos.push(cg);
        }

        // Garis lengkung potongan (ujung dock yang membengkak) ikut di permukaan garis gembungan.
        let mut edge_geos = Vec::new();
        {
            let g = comp.CreateRoundedRectangleGeometry()?;
            let shape = comp.CreateSpriteShapeWithGeometry(&g)?;
            shape.SetStrokeBrush(&comp.CreateColorBrushWithColor(white(200))?)?;
            shape.SetStrokeThickness(2.5)?;
            bump_vis[3].Shapes()?.Append(&shape)?;
            edge_geos.push(g);
        }
        // Topeng halus bersama: bentuk gabungan dihaluskan SEKALI (blur + ambang) ke permukaan sendiri, lalu
        // semua lapisan kaca memakainya sebagai topeng biasa. Tiap lapisan tidak perlu menghaluskan ulang.
        let raw = |src: &CompositionVisualSurface| -> Result<CompositionSurfaceBrush> {
            let sb = comp.CreateSurfaceBrushWithSurface(src)?;
            sb.SetStretch(CompositionStretch::None)?;
            sb.SetHorizontalAlignmentRatio(0.0)?;
            sb.SetVerticalAlignmentRatio(0.0)?;
            Ok(sb)
        };
        let mut smooth = Vec::new();
        for t in [0.5f32, 0.64] {
            let sprite = comp.CreateSpriteVisual()?;
            sprite.SetSize(size)?;
            sprite.SetBrush(&goo_brush(comp, &raw(&surfaces[0])?.cast()?, t)?)?;
            let root = comp.CreateContainerVisual()?;
            root.SetSize(size)?;
            root.Children()?.InsertAtTop(&sprite)?;
            let vs = comp.CreateVisualSurface()?;
            vs.SetSourceVisual(&root)?;
            vs.SetSourceSize(size)?;
            smooth.push(vs.clone());
            roots.push(root);
            surfaces.push(vs);
            smooth_vis.push(sprite);
        }
        let (s_out, s_in) = (smooth[0].clone(), smooth[1].clone());
        // Garis tepi = pita antara bentuk halus dan bentuk halus yang sedikit lebih kecil (tanpa blur lagi).
        let rim_brush = band_brush(comp, &raw(&s_out)?.cast()?, &raw(&s_in)?.cast()?, 0.55)?;
        let rim_sprite = comp.CreateSpriteVisual()?;
        rim_sprite.SetSize(size)?;
        rim_sprite.SetBrush(&rim_brush)?;
        if let Ok(parent) = self.rim.Parent() {
            let kids = parent.Children()?;
            kids.InsertAbove(&rim_sprite, &self.rim)?;
            kids.Remove(&self.rim)?;
        }
        roots[5].Children()?.InsertAtTop(&self.rim)?;

        let idle_clip_geo = comp.CreateRoundedRectangleGeometry()?;
        let ic = comp.CreateGeometricClip()?;
        ic.SetGeometry(&idle_clip_geo)?;
        let idle_clip: CompositionClip = ic.cast()?;
        let idle_rim_geo = comp.CreateRoundedRectangleGeometry()?;
        let idle_rim = comp.CreateSpriteShapeWithGeometry(&idle_rim_geo)?;
        idle_rim.SetStrokeBrush(&comp.CreateColorBrushWithColor(white(140))?)?;
        idle_rim.SetStrokeThickness(IDLE_RIM_T)?;
        let idle_vis = comp.CreateShapeVisual()?;
        idle_vis.SetSize(size)?;
        idle_vis.Shapes()?.Append(&idle_rim)?;
        if let Ok(parent) = rim_sprite.Parent() {
            parent.Children()?.InsertAbove(&idle_vis, &rim_sprite)?;
        }
        let abs_grad = || -> Result<CompositionLinearGradientBrush> {
            let g = comp.CreateLinearGradientBrush()?;
            g.SetMappingMode(CompositionMappingMode::Absolute)?;
            Ok(g)
        };
        let (idle_fade, idle_spec) = (abs_grad()?, abs_grad()?);
        let (idle_hfade, idle_hspec, idle_vmask) = (abs_grad()?, abs_grad()?, abs_grad()?);
        let idle_end = comp.CreateSpriteVisual()?;
        idle_end.SetSize(size)?;
        {
            let mb = comp.CreateMaskBrush()?;
            mb.SetSource(&idle_hspec)?;
            mb.SetMask(&idle_vmask)?;
            idle_end.SetBrush(&mb)?;
        }
        self.spec.Children()?.InsertAtTop(&idle_end)?;

        for v in [&self.glass, &self.tint, &self.lens, &self.spec] {
            let o: CompositionObject = v.cast()?;
            for prop in ["Offset.X", "Size.X", "Offset", "Size"] {
                let _ = o.StopAnimation(&HSTRING::from(prop));
            }
            v.SetClip(None::<&CompositionClip>)?;
            v.SetOffset(Vector3 { X: 0.0, Y: 0.0, Z: 0.0 })?;
            v.SetSize(size)?;
        }
        let shift = || -> Result<CompositionSurfaceBrush> {
            let sb = comp.CreateSurfaceBrushWithSurface(&s_out)?;
            sb.SetStretch(CompositionStretch::None)?;
            sb.SetHorizontalAlignmentRatio(0.0)?;
            sb.SetVerticalAlignmentRatio(0.0)?;
            Ok(sb)
        };
        let shifted = [shift()?, shift()?, shift()?, shift()?];
        let m_solid = brushes[0].clone();
        let m_fade = brushes[1].clone();
        let ms = raw(&s_out)?;
        self.tint.SetBrush(&self.masked(&self.tint_brush.cast()?, &m_solid)?)?;
        *self.bump.borrow_mut() = Some(Bump {
            surfaces,
            roots,
            card_vis,
            card_geos,
            bump_vis,
            clip_geos,
            bells,
            shifted,
            edge_geos,
            anims: RefCell::new(Vec::new()),
            bell_anims: RefCell::new(Vec::new()),
            fade_brush,
            m_solid,
            m_fade,
            ms,
            smooth_vis,
            rim_sprite,
            card: Cell::new((0.0, 0.0, 0.0, 0.0, self.p.get().radius)),
            idle_vis,
            idle_clip,
            idle_clip_geo,
            idle_rim_geo,
            idle_fade,
            idle_spec,
            idle_hfade,
            idle_hspec,
            idle_vmask,
            idle_end,
            spec_a: Cell::new(0.27),
            live_cache: RefCell::new(None),
            idle_cache: RefCell::new(None),
            shape: Cell::new((0.0, 1.0, 1.0)),
        });
        self.set_canvas(w, h)?;
        // Mulai dalam mode diam (ringan); dock menyalakan gembungan saat kursor masuk.
        self.live.set(true);
        self.set_live(false)
    }

    pub fn set_canvas(&self, w: f32, h: f32) -> Result<()> {
        let Some(b) = self.bump.borrow().as_ref().map(|b| b.surfaces.len()) else { return Ok(()) };
        let _ = b;
        let size = Vector2 { X: w, Y: h };
        for v in [&self.glass, &self.tint, &self.lens, &self.spec] {
            v.SetSize(size)?;
        }
        self.bump.borrow().as_ref().map(|b| b.set_canvas(w, h)).unwrap_or(Ok(()))
    }

    /// Hubungkan gembungan ke kursor: lonceng Gauss (seperti Lucent) yang pusatnya mengikuti `p.cx`
    /// (dibatasi di dalam kartu) dan tingginya `rise * p.k`. Lonceng menyatu mulus dengan tepi atas kartu.
    pub fn bind_bump(&self, make: &dyn Fn(&str) -> Result<ExpressionAnimation>, x_expr: &str, w_expr: &str, edge: f32, rise: f32, sigma: f32, depth: f32, reach: f32) -> Result<()> {
        let bump = self.bump.borrow();
        let Some(b) = bump.as_ref() else { return Ok(()) };
        b.shape.set((rise, sigma, depth));
        let (x, y, w, h, r) = b.card.get();
        b.set_card(x, y, w, h, r)?;
        if rise < 0.5 {
            return Ok(());
        }
        // Dekat ujung, lonceng melewati ujung kartu dan dipotong lengkung lonjong: ujung dock ikut membengkak naik.
        let _ = r;
        let c = format!("Clamp(p.cx, ({x_expr}) + {edge:.3}, ({x_expr}) + ({w_expr}) - {edge:.3})");
        let cx = make(&c)?;
        // Kursor di luar ujung (masih di dalam jendela): gembungan ikut mengempis sesuai jarak,
        // sama seperti ikon yang mengecil, jadi tidak tertahan naik di ujung.
        let (lo, hi) = match (x_expr.trim().parse::<f32>(), w_expr.trim().parse::<f32>()) {
            (Ok(rx), Ok(rw)) => (rx + edge, rx + rw - edge),
            _ => (x + edge, x + w - edge),
        };
        // Rumus sama dengan zoom ikon paling ujung (kosinus sejauh `reach`), jadi turunnya serempak.
        let fall = reach.max(1.0);
        let ke = format!("(p.k*0.5*(1+Cos(3.14159*Clamp(Max(Max({lo:.1}-p.cx,p.cx-{hi:.1}),0)/{fall:.1},0,1))))");
        let sy = make(&format!("Max(0.001, {ke})"))?;
        let mut list: Vec<(CompositionObject, &'static str, ExpressionAnimation)> = Vec::new();
        for (shape, g, _, side, kind) in &b.bells {
            g.SetPath(&super::bell::bell_path(rise, sigma, depth, *side, *kind)?)?;
            list.push((shape.cast()?, "Offset.X", cx.clone()));
            list.push((shape.cast()?, "Scale.Y", sy.clone()));
        }
        list.push((b.bump_vis[3].cast()?, "Opacity", make(&format!("Clamp({ke}*4, 0, 1)"))?));
        // Area potong di ujung ikut mengempis bersama gembungan (tinggi `top * k`), dan sudut atasnya lebih lebar
        // supaya ujung yang membengkak terlihat bulat. Saat k kecil bentuknya kembali persis seperti sudut kartu.
        let top = rise + 4.0;
        let q = format!("({top:.3}*Clamp({ke}, 0, 1))");
        let oy = make(&format!("{y:.3} - {q}"))?;
        let ry = make(&format!("{r:.3} + {q}"))?;
        let rx = make(&format!("{r:.3} + 0.9*{q}"))?;
        let _ = &oy;
        // Atas area potong turun bersama gembungan: lengkung ujung selalu tepat setinggi gembungan,
        // jadi tidak pernah ada potongan tegak lurus saat gembungan mengempis.
        for g in &b.clip_geos {
            list.push((g.cast()?, "Offset.Y", oy.clone()));
            list.push((g.cast()?, "CornerRadius.Y", ry.clone()));
            list.push((g.cast()?, "CornerRadius.X", rx.clone()));
        }
        // Saat zoom kembali ~0, gembungan disembunyikan sepenuhnya: sisa setipis rambut tidak tertinggal di sudut.
        let gate = make(&format!("{ke} > 0.015 ? 1 : 0"))?;
        for v in &b.bump_vis[0..3] {
            list.push((v.cast()?, "Opacity", gate.clone()));
        }
        *b.bell_anims.borrow_mut() = list;
        b.restart()?;
        Ok(())
    }
}

pub fn add_panel(comp: &Compositor, parent: &ContainerVisual, p: GlassParams) -> Result<()> {
    GlassPanel::new(comp, parent, p)?;
    Ok(())
}
