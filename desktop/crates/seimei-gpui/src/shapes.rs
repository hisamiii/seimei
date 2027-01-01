//! Material 3 Expressive polygon badges, 7-shape morphing loader, wavy progress bar, and usage rings.
//! Polygon coordinates match web/style.css and web/loader.js verbatim.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Element, ElementId, Entity, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, ParentElement, PathBuilder, Pixels, Render, Styled, Task, Window,
    canvas, div, point, px,
};

use crate::assets::{Icon, icon};
use crate::motion::{
    ease_in_out_cubic, effective_reduced_motion, pulse_opacity, spring_fast_eval, spring_standard_eval,
};
use crate::theme::AlphaExt;

/// Converts integer hundredths to f32, bit-exact with 2-decimal literals.
const fn h(v: i32) -> f32 {
    (v as f32) / 100.0
}

/// Expands 10 base vertices (20 flat i32) to 40 via 4-fold rotational symmetry around (50, 50).
const fn x4(b: &[i32]) -> [(f32, f32); 40] {
    let mut o = [(0.0, 0.0); 40];
    let mut i = 0;
    while i < 10 {
        let x = b[i * 2];
        let y = b[i * 2 + 1];
        o[i] = (h(x), h(y));
        o[i + 10] = (h(10000 - y), h(x));
        o[i + 20] = (h(10000 - x), h(10000 - y));
        o[i + 30] = (h(y), h(10000 - x));
        i += 1;
    }
    o
}

/// Expands 20 base vertices (40 flat i32) to 40 via 2-fold (180 deg) rotational symmetry.
const fn x2(b: &[i32]) -> [(f32, f32); 40] {
    let mut o = [(0.0, 0.0); 40];
    let mut i = 0;
    while i < 20 {
        let x = b[i * 2];
        let y = b[i * 2 + 1];
        o[i] = (h(x), h(y));
        o[i + 20] = (h(10000 - x), h(10000 - y));
        i += 1;
    }
    o
}

/// Converts flat integer-hundredth vertex data to f32 pairs (for irregular shapes).
const fn cv<const N: usize>(b: &[i32]) -> [(f32, f32); N] {
    let mut o = [(0.0, 0.0); N];
    let mut i = 0;
    while i < N {
        o[i] = (h(b[i * 2]), h(b[i * 2 + 1]));
        i += 1;
    }
    o
}

/// Expands 13 base vertices (26 flat i32) to 48 via dihedral symmetry (loader shapes 0, 3, 5, 6).
const fn ld2(b: &[i32]) -> [(f32, f32); 48] {
    let mut o = [(0.0, 0.0); 48];
    let mut i = 0;
    while i < 13 {
        o[i] = (h(b[i * 2]), h(b[i * 2 + 1]));
        i += 1;
    }
    i = 1;
    while i < 12 {
        let x = b[i * 2];
        let y = b[i * 2 + 1];
        o[24 - i] = (h(x), h(10000 - y));
        o[24 + i] = (h(10000 - x), h(10000 - y));
        o[48 - i] = (h(10000 - x), h(y));
        i += 1;
    }
    o[24] = (h(b[0]), h(10000 - b[1]));
    o[36] = (h(10000 - b[24]), h(10000 - b[25]));
    o
}

/// Expands 25 base vertices (50 flat i32) to 48 via mirror symmetry across x = 50 (loader shape 2).
const fn lmx(b: &[i32]) -> [(f32, f32); 48] {
    let mut o = [(0.0, 0.0); 48];
    let mut i = 0;
    while i < 25 {
        o[i] = (h(b[i * 2]), h(b[i * 2 + 1]));
        i += 1;
    }
    i = 1;
    while i < 24 {
        o[48 - i] = (h(10000 - b[i * 2]), h(b[i * 2 + 1]));
        i += 1;
    }
    o
}

/// 40-vertex normalized (0..100) M3E polygons from web/style.css.
/// Base vertices are stored as flat integer hundredths; `x4`/`x2`/`cv` expand them at compile time.
const SHAPE_COOKIE4: [(f32, f32); 40] = x4(&[
    5058, 604, 5778, 471, 6658, 114, 7626, 9, 8539, 261, 9295, 816, 9805, 1604, 9995, 2537, 9826, 3501, 9487, 4349,
]);

const SHAPE_COOKIE6: [(f32, f32); 40] = x2(&[
    5065, 2, 5835, 143, 6524, 512, 7108, 994, 7759, 1306, 8475, 1615, 9066, 2126, 9475, 2793, 9659, 3553, 9603, 4333,
    9518, 5059, 9634, 5796, 9647, 6578, 9421, 7326, 8978, 7970, 8360, 8449, 7638, 8732, 7011, 9077, 6418, 9567, 5710,
    9898,
]);

const SHAPE_COOKIE9: [(f32, f32); 40] = cv(&[
    5065, 54, 5811, 278, 6452, 722, 7174, 867, 7956, 1041, 8537, 1555, 8809, 2308, 9108, 2974, 9678, 3548, 9983, 4277,
    9895, 5064, 9566, 5785, 9558, 6547, 9498, 7366, 9052, 8026, 8322, 8410, 7736, 8871, 7241, 9545, 6525, 9912, 5706,
    9871, 4938, 9716, 4156, 9909, 3344, 9877, 2660, 9448, 2182, 8774, 1552, 8359, 850, 7933, 464, 7237, 468, 6407, 399,
    5667, 62, 4935, 40, 4148, 410, 3442, 962, 2875, 1214, 2173, 1541, 1449, 2163, 985, 2962, 866, 3655, 668, 4306, 214,
]);

const SHAPE_COOKIE12: [(f32, f32); 40] = x4(&[
    5065, 2, 5792, 391, 6483, 630, 7320, 589, 7900, 1116, 8266, 1819, 9010, 2166, 9444, 2809, 9371, 3643, 9716, 4316,
]);

const SHAPE_CLOVER4: [(f32, f32); 40] = x4(&[
    5056, 699, 5818, 238, 6692, 16, 7597, 63, 8450, 380, 9170, 937, 9691, 1685, 9964, 2552, 9965, 3458, 9700, 4319,
]);

const SHAPE_CLOVER8: [(f32, f32); 40] = x4(&[
    5061, 341, 5853, 37, 6677, 59, 7423, 394, 7988, 998, 8338, 1748, 9112, 2094, 9680, 2692, 9971, 3457, 9943, 4283,
]);

const SHAPE_SUNNY: [(f32, f32); 40] = x4(&[
    5065, 3, 5786, 423, 6381, 930, 7023, 1155, 7823, 1219, 8580, 1513, 8792, 2320, 8855, 3099, 9149, 3712, 9670, 4323,
]);

const SHAPE_VERY_SUNNY: [(f32, f32); 40] = x4(&[
    5065, 3, 5775, 490, 6277, 1238, 6874, 1438, 7820, 1223, 8580, 1513, 8737, 2359, 8563, 3243, 8844, 3807, 9665, 4324,
]);

const SHAPE_SOFT_BURST: [(f32, f32); 40] = x2(&[
    5065, 5, 5736, 718, 6267, 1268, 7088, 1031, 7989, 997, 8112, 1968, 8218, 2725, 9023, 3016, 9771, 3519, 9300, 4377,
    8941, 5052, 9420, 5760, 9730, 6606, 8845, 7023, 8158, 7358, 8130, 8213, 7883, 9079, 6922, 8897, 6169, 8764, 5644,
    9439,
]);

const SHAPE_FLOWER: [(f32, f32); 40] = x4(&[
    5065, 1, 5765, 547, 6182, 1519, 6778, 1621, 7776, 1282, 8581, 1512, 8690, 2392, 8297, 3374, 8647, 3868, 9592, 4334,
]);

const SHAPE_PENTAGON: [(f32, f32); 40] = cv(&[
    5062, 298, 5776, 481, 6394, 894, 6953, 1289, 7489, 1667, 8030, 2049, 8603, 2453, 9245, 2906, 9802, 3509, 10000,
    4275, 9831, 5063, 9588, 5788, 9358, 6479, 9127, 7171, 8883, 7900, 8607, 8702, 8082, 9362, 7311, 9686, 6461, 9704,
    5682, 9704, 4938, 9704, 4192, 9704, 3403, 9704, 2549, 9658, 1809, 9273, 1339, 8566, 1075, 7774, 834, 7054, 604,
    6365, 372, 5671, 127, 4936, 7, 4142, 267, 3393, 868, 2826, 1496, 2383, 2062, 1984, 2600, 1604, 3138, 1225, 3704,
    825, 4337, 429,
]);

const SHAPE_GEM: [(f32, f32); 40] = cv(&[
    5065, 1, 5831, 167, 6499, 584, 7096, 1015, 7668, 1428, 8241, 1842, 8815, 2304, 9231, 2913, 9433, 3624, 9535, 4342,
    9637, 5061, 9744, 5815, 9847, 6645, 9697, 7471, 9239, 8165, 8537, 8631, 7802, 8965, 7110, 9279, 6425, 9589, 5709,
    9892, 4935, 9999, 4166, 9852, 3460, 9536, 2778, 9224, 2084, 8905, 1341, 8564, 671, 8059, 258, 7338, 160, 6503, 276,
    5685, 385, 4940, 489, 4225, 595, 3505, 829, 2806, 1274, 2218, 1857, 1773, 2429, 1363, 3003, 951, 3608, 518, 4293,
    125,
]);

const SHAPE_PUFFY_DIAMOND: [(f32, f32); 40] = x4(&[
    5065, 2, 5816, 249, 6373, 955, 6692, 1785, 7318, 1896, 7824, 2249, 8141, 2780, 8205, 3419, 9200, 3696, 9822, 4301,
]);

pub fn polygon_for(name: &str) -> &'static [(f32, f32)] {
    match name {
        "cookie4" => &SHAPE_COOKIE4,
        "cookie6" => &SHAPE_COOKIE6,
        "cookie9" => &SHAPE_COOKIE9,
        "cookie12" => &SHAPE_COOKIE12,
        "clover4" => &SHAPE_CLOVER4,
        "clover8" => &SHAPE_CLOVER8,
        "sunny" => &SHAPE_SUNNY,
        "very-sunny" => &SHAPE_VERY_SUNNY,
        "soft-burst" => &SHAPE_SOFT_BURST,
        "flower" => &SHAPE_FLOWER,
        "pentagon" => &SHAPE_PENTAGON,
        "gem" => &SHAPE_GEM,
        "puffy-diamond" => &SHAPE_PUFFY_DIAMOND,
        _ => &SHAPE_COOKIE9,
    }
}

/// Computes the breathing scale for a working badge at normalized cycle position `frac` in `[0, 1)`.
/// Produces 4 dips (`1.0 -> 0.92 -> 1.0`) per 9s full rotation, matching `@keyframes tile-work` in web/style.css.
pub fn working_badge_scale(frac: f32) -> f32 {
    let dip = (1.0 - (frac * 8.0 * std::f32::consts::PI).cos()) * 0.04;
    1.0 - dip
}

/// Computes the inner polygon pixel size for `morph_loader` matching web/loading.css (`48->38, 40->30, 32->24`).
pub fn morph_loader_inner_size(size: f32) -> f32 {
    if size >= 44.0 {
        38.0
    } else if size >= 36.0 {
        30.0
    } else if size > 24.0 {
        24.0
    } else {
        (size * 0.80).round().max(12.0)
    }
}

fn badge_frame(size: f32, canvas_el: impl IntoElement, glyph: Option<(Icon, f32)>, fg: Hsla) -> impl IntoElement {
    let mut box_el = div()
        .relative()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .child(div().absolute().inset_0().child(canvas_el));
    if let Some((ic, ic_size)) = glyph {
        box_el = box_el.child(div().relative().child(icon(ic, ic_size, fg)));
    }
    box_el
}

type PaintFn = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

struct PacedAnimView {
    paint_fn: Rc<RefCell<PaintFn>>,
    _ticker: Task<()>,
}

impl Render for PacedAnimView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let shared = self.paint_fn.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                (shared.borrow())(bounds, window, cx);
            },
        )
        .size_full()
    }
}

struct PacedAnimSlotState {
    entity: Entity<PacedAnimView>,
    paint_fn: Rc<RefCell<PaintFn>>,
}

/// Hosts a self-ticking `PacedAnimView` entity so ambient animations repaint in isolation without dirtying `SeimeiApp`.
struct PacedAnimElement {
    id: ElementId,
    active_ms: u64,
    inactive_ms: u64,
    paint_fn: PaintFn,
}

impl IntoElement for PacedAnimElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for PacedAnimElement {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let active_ms = self.active_ms;
        let inactive_ms = self.inactive_ms;
        let paint_fn = self.paint_fn.clone();
        let entity = window.with_element_state(global_id.unwrap(), |state: Option<PacedAnimSlotState>, window| {
            if let Some(slot) = state {
                *slot.paint_fn.borrow_mut() = paint_fn;
                let entity = slot.entity.clone();
                (entity, slot)
            } else {
                let shared = Rc::new(RefCell::new(paint_fn));
                let shared_view = shared.clone();
                let entity = cx.new(|cx| {
                    let weak = cx.entity().downgrade();
                    let ticker = window.spawn(cx, async move |cx| {
                        let mut is_active = true;
                        loop {
                            let delay = if is_active { active_ms } else { inactive_ms };
                            cx.background_executor().timer(Duration::from_millis(delay)).await;
                            let next = cx
                                .update(|window, cx| {
                                    let active = window.is_window_active();
                                    let alive = weak.update(cx, |_, cx| cx.notify()).is_ok();
                                    (active, alive)
                                })
                                .ok();
                            match next {
                                Some((active, true)) => is_active = active,
                                _ => break,
                            }
                        }
                    });
                    PacedAnimView { paint_fn: shared_view, _ticker: ticker }
                });
                (entity.clone(), PacedAnimSlotState { entity, paint_fn: shared })
            }
        });
        let mut inner = div().size_full().child(entity).into_any_element();
        let layout_id = inner.request_layout(window, cx);
        (layout_id, inner)
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        inner: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        inner.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        inner: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        inner.paint(window, cx);
    }
}

fn paced_anim_canvas(
    id: impl Into<ElementId>,
    active_ms: u64,
    inactive_ms: u64,
    paint_fn: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> PacedAnimElement {
    PacedAnimElement { id: id.into(), active_ms, inactive_ms, paint_fn: Rc::new(paint_fn) }
}

/// Renders an M3E polygon badge with an optional centered icon and optional working breathing spin.
#[allow(clippy::too_many_arguments)]
pub fn shaped_badge(
    shape_name: &'static str,
    size: f32,
    bg: Hsla,
    fg: Hsla,
    glyph: Option<(Icon, f32)>,
    spinning: bool,
    phase_ms: u32,
    freeze_motion: bool,
) -> impl IntoElement {
    let poly = polygon_for(shape_name);
    let frozen = effective_reduced_motion(freeze_motion);
    let canvas_el: AnyElement = if spinning && !frozen {
        // 9s slow rotation on a small badge moves <0.7px/frame at 15fps; 4fps while unfocused avoids idle GPU burn.
        paced_anim_canvas(
            ElementId::Name(gpui::SharedString::from(format!("spin-{shape_name}-{phase_ms}-{}", size as u32))),
            66,
            250,
            move |bounds, window, _cx| {
                let elapsed_ms = anim_clock_ms().wrapping_add(u64::from(phase_ms));
                let frac = (elapsed_ms % 9000) as f32 / 9000.0;
                paint_polygon(window, bounds, poly, bg, frac * TAU, working_badge_scale(frac));
            },
        )
        .into_any_element()
    } else {
        canvas(
            move |_bounds, _window, _cx| (),
            move |bounds: Bounds<Pixels>, _, window, _cx| {
                paint_polygon(window, bounds, poly, bg, 0.0, 1.0);
            },
        )
        .size_full()
        .into_any_element()
    };
    badge_frame(size, canvas_el, glyph, fg)
}

thread_local! {
    static ARRIVE_ANIM_STARTS: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
}

/// Renders an M3E polygon badge that springs in from 0.4 to 1.0 scale over 570ms (`@keyframes arrive`).
#[allow(clippy::too_many_arguments)]
pub fn shaped_badge_arrive(
    key: impl Into<String>,
    shape_name: &'static str,
    size: f32,
    bg: Hsla,
    fg: Hsla,
    glyph: Option<(Icon, f32)>,
    freeze_motion: bool,
) -> impl IntoElement {
    let poly = polygon_for(shape_name);
    let key = key.into();
    let frozen = effective_reduced_motion(freeze_motion);
    let canvas_el = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let scale = if frozen {
                1.0
            } else {
                let now = anim_clock_ms();
                let started = ARRIVE_ANIM_STARTS.with(|m| {
                    let mut map = m.borrow_mut();
                    if let Some(&s) = map.get(key.as_str()) {
                        return s;
                    }
                    if map.len() >= 64 {
                        map.retain(|_, &mut s| now.saturating_sub(s) < 60_000);
                        if map.len() >= 64 {
                            map.clear();
                        }
                    }
                    map.insert(key.clone(), now);
                    now
                });
                let elapsed = now.saturating_sub(started);
                let t = (elapsed as f32 / 570.0).clamp(0.0, 1.0);
                if t < 1.0 {
                    window.request_animation_frame();
                }
                0.4 + 0.6 * spring_standard_eval(t)
            };
            paint_polygon(window, bounds, poly, bg, 0.0, scale);
        },
    )
    .size_full();
    badge_frame(size, canvas_el, glyph, fg)
}

/// Renders the M3 7-shape morphing loader (from web/loader.js) using GPU vector paths.
/// Under reduced motion, rests on `cookie-9` (index 1) matching web/loading.css.
pub fn morph_loader(size: f32, bg: Hsla, fg: Hsla, freeze_motion: bool) -> impl IntoElement {
    let inner = morph_loader_inner_size(size);
    let frozen = effective_reduced_motion(freeze_motion);
    let shape_canvas: AnyElement = if frozen {
        canvas(
            move |_bounds, _window, _cx| (),
            move |bounds: Bounds<Pixels>, _, window, _cx| {
                paint_polygon(window, bounds, &LOADER_SHAPES[1], fg, 0.0, 1.0);
            },
        )
        .size_full()
        .into_any_element()
    } else {
        paced_anim_canvas(
            ElementId::Name(gpui::SharedString::from(format!("morph-loader-{}", size as u32))),
            33,
            125,
            move |bounds, window, _cx| {
                let t_ms = anim_clock_ms();
                let cycle = (t_ms % 4900) as f32 / 4900.0;
                let stage = cycle * 7.0;
                let idx = (stage.floor() as usize) % 7;
                let next = (idx + 1) % 7;
                let local = spring_standard_eval(stage.fract());
                let angle = cycle * TAU * 2.0;
                let a = &LOADER_SHAPES[idx];
                let b = &LOADER_SHAPES[next];
                let mut pts = [(0.0_f32, 0.0_f32); 48];
                for i in 0..48 {
                    pts[i] = (a[i].0 + (b[i].0 - a[i].0) * local, a[i].1 + (b[i].1 - a[i].1) * local);
                }
                paint_polygon(window, bounds, &pts, fg, angle, 1.0);
            },
        )
        .into_any_element()
    };

    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(div().size(px(inner)).child(shape_canvas))
}

/// Renders the animated wavy progress bar from web/style.css (.tr.k-run .prog).
pub fn wavy_progress(
    fraction: Option<f32>,
    active_color: Hsla,
    track_color: Hsla,
    freeze_motion: bool,
) -> impl IntoElement {
    let frozen = effective_reduced_motion(freeze_motion);
    let paint_wave = move |bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        if w <= 2.0 || h <= 2.0 {
            return;
        }
        let ox: f32 = bounds.origin.x.into();
        let oy: f32 = bounds.origin.y.into();
        let cy = oy + h * 0.5;
        let now_ms = if frozen { 0 } else { anim_clock_ms() };
        let phase = if frozen { 0.0 } else { (now_ms % 1200) as f32 / 1200.0 };

        let (wave_start, wave_end) = match fraction {
            Some(f) if f > 0.0 => (0.0, (w * f.clamp(0.0, 1.0)).max(8.0)),
            _ => {
                let raw = if frozen { 0.25 } else { (now_ms % 1800) as f32 / 1800.0 };
                let ind = ease_in_out_cubic(raw);
                let seg = w * 0.36;
                let start = (ind * (w + seg) - seg).clamp(0.0, w);
                let end = (ind * (w + seg)).clamp(0.0, w);
                (start, end)
            }
        };

        // Split the flat track around the active wave with 4px gaps so the track never runs behind the wave.
        let left_end = (wave_start - 4.0).min(w);
        if left_end > 2.0 {
            paint_rounded_segment(window, ox, cy, ox + left_end, cy, 4.0, track_color);
        }
        let right_start = (wave_end + 4.0).max(0.0);
        if w - right_start > 2.0 {
            paint_rounded_segment(window, ox + right_start, cy, ox + w, cy, 4.0, track_color);
        }

        // Sine wave active segment (40px wavelength, 3.0px amplitude, 4.0px stroke).
        if wave_end - wave_start > 2.0 {
            let mut wb = PathBuilder::stroke(px(4.0));
            let steps = (((wave_end - wave_start) / 2.5).ceil() as usize).max(8);
            let mut first_pt = (ox + wave_start, cy);
            let mut last_pt = (ox + wave_end, cy);
            for i in 0..=steps {
                let x = wave_start + (wave_end - wave_start) * (i as f32 / steps as f32);
                let y = cy + ((x / 40.0 - phase) * TAU).sin() * 3.0;
                let p = point(px(ox + x), px(y));
                if i == 0 {
                    first_pt = (ox + x, y);
                    wb.move_to(p);
                } else {
                    last_pt = (ox + x, y);
                    wb.line_to(p);
                }
            }
            if let Ok(path) = wb.build() {
                window.paint_path(path, active_color);
            }
            paint_round_cap(window, first_pt.0, first_pt.1, 2.0, active_color);
            paint_round_cap(window, last_pt.0, last_pt.1, 2.0, active_color);
        }
    };
    let inner: AnyElement = if frozen {
        canvas(|_, _, _| (), move |bounds, _, window, cx| paint_wave(bounds, window, cx)).size_full().into_any_element()
    } else {
        paced_anim_canvas("wavy-progress", 33, 125, paint_wave).into_any_element()
    };
    div().h(px(10.0)).w_full().child(inner)
}

struct RingAnimState {
    from: f32,
    target: f32,
    started_ms: u64,
}

thread_local! {
    static RING_ANIM_STATES: RefCell<HashMap<String, RingAnimState>> = RefCell::new(HashMap::new());
    static QUOTA_BAR_STATES: RefCell<HashMap<String, RingAnimState>> = RefCell::new(HashMap::new());
    static CHEVRON_ANIM_STATES: RefCell<HashMap<String, RingAnimState>> = RefCell::new(HashMap::new());
}

fn step_spring_state(
    table: &'static std::thread::LocalKey<RefCell<HashMap<String, RingAnimState>>>,
    key: &str,
    target: f32,
    duration_ms: f32,
    eval: fn(f32) -> f32,
    frozen: bool,
) -> (f32, bool) {
    if frozen {
        return (target, false);
    }
    let now = anim_clock_ms();
    let mut animating = false;
    let current = table.with(|m| {
        let mut map = m.borrow_mut();
        let entry = if let Some(e) = map.get_mut(key) {
            e
        } else {
            if map.len() >= 256 {
                map.retain(|_, v| now.saturating_sub(v.started_ms) < 60_000);
                if map.len() >= 256 {
                    map.clear();
                }
            }
            map.entry(key.to_string()).or_insert(RingAnimState { from: target, target, started_ms: now })
        };
        let elapsed = now.saturating_sub(entry.started_ms);
        let t = (elapsed as f32 / duration_ms).clamp(0.0, 1.0);
        let cur = entry.from + (entry.target - entry.from) * eval(t);
        if (entry.target - target).abs() > 0.002 {
            entry.from = cur;
            entry.target = target;
            entry.started_ms = now;
            animating = true;
            cur
        } else if t < 1.0 && (entry.target - entry.from).abs() > 0.002 {
            animating = true;
            cur
        } else {
            entry.from = target;
            target
        }
    });
    (current, animating)
}

/// M3 Expressive segmented quota bar that smoothly springs its fill width over 410ms (`#usage .ubar .ufill`).
pub fn usage_quota_bar(
    key: impl Into<String>,
    fraction: f32,
    active_color: Hsla,
    track_color: Hsla,
    freeze_motion: bool,
) -> impl IntoElement {
    let key = key.into();
    let target = fraction.clamp(0.0, 1.0);
    let frozen = effective_reduced_motion(freeze_motion);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            if w <= 2.0 || h <= 2.0 {
                return;
            }
            let (raw_frac, animating) =
                step_spring_state(&QUOTA_BAR_STATES, &key, target, 410.0, spring_standard_eval, frozen);
            if animating {
                window.request_animation_frame();
            }
            let frac = raw_frac.clamp(0.0, 1.0);
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();
            let cy = oy + h * 0.5;
            let r = h * 0.5;

            let pct = frac * 100.0;
            let fill_w = if pct > 0.05 { (w * frac).max(h).min(w) } else { 0.0 };
            if fill_w > 0.0 {
                paint_rounded_segment(window, ox + r, cy, ox + (fill_w - r).max(r), cy, h, active_color);
            }
            if pct < 99.5 {
                let track_start = if fill_w > 0.0 { (fill_w + 4.0).min(w) } else { 0.0 };
                if w - track_start >= h {
                    paint_rounded_segment(window, ox + track_start + r, cy, ox + w - r, cy, h, track_color);
                }
                if pct < 98.5 && w - track_start >= 10.0 {
                    paint_round_cap(window, ox + w - 5.0, cy, 2.0, active_color);
                }
            }
        },
    )
    .h(px(10.0))
    .w_full()
}

/// Rotating M3E chevron (`M6 9l6 6 6-6`) that springs between 0 and 180 degrees over 370ms.
pub fn animated_chevron(
    key: impl Into<String>,
    open: bool,
    size: f32,
    color: Hsla,
    freeze_motion: bool,
) -> impl IntoElement {
    let key = key.into();
    let target = if open { 1.0 } else { 0.0 };
    let frozen = effective_reduced_motion(freeze_motion);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let (raw, animating) =
                step_spring_state(&CHEVRON_ANIM_STATES, &key, target, 370.0, spring_fast_eval, frozen);
            if animating {
                window.request_animation_frame();
            }
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            let cx = ox + w * 0.5;
            let cy = oy + h * 0.5;
            let scale = w.min(h) / 24.0;
            let stroke = (2.0 * scale).max(1.25);
            let angle = raw * std::f32::consts::PI;
            let (sin_a, cos_a) = angle.sin_cos();

            let xform = |vx: f32, vy: f32| -> (f32, f32) {
                let lx = (vx - 12.0) * scale;
                let ly = (vy - 12.0) * scale;
                (cx + lx * cos_a - ly * sin_a, cy + lx * sin_a + ly * cos_a)
            };
            let p0 = xform(6.0, 9.0);
            let p1 = xform(12.0, 15.0);
            let p2 = xform(18.0, 9.0);

            let mut pb = PathBuilder::stroke(px(stroke));
            pb.move_to(point(px(p0.0), px(p0.1)));
            pb.line_to(point(px(p1.0), px(p1.1)));
            pb.line_to(point(px(p2.0), px(p2.1)));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
            let cap_r = stroke * 0.5;
            paint_round_cap(window, p0.0, p0.1, cap_r, color);
            paint_round_cap(window, p1.0, p1.1, cap_r, color);
            paint_round_cap(window, p2.0, p2.1, cap_r, color);
        },
    )
    .size(px(size))
    .flex_none()
}

/// Three staggered pulsing dots (`.field .live .wait i`) for live dictation waiting states.
pub fn pulsing_dots(color: Hsla, freeze_motion: bool) -> impl IntoElement {
    let frozen = effective_reduced_motion(freeze_motion);
    let paint_dots = move |bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
        let ox: f32 = bounds.origin.x.into();
        let oy: f32 = bounds.origin.y.into();
        let h: f32 = bounds.size.height.into();
        let cy = oy + h * 0.5;
        let now = anim_clock_ms();
        for i in 0..3_u64 {
            let alpha = if frozen {
                0.8
            } else {
                let frac = (now.wrapping_add(1200 - i * 200) % 1200) as f32 / 1200.0;
                pulse_opacity(frac)
            };
            paint_round_cap(window, ox + 2.5 + (i as f32) * 9.0, cy, 2.5, color.with_alpha(alpha));
        }
    };
    let inner: AnyElement = if frozen {
        canvas(|_, _, _| (), move |bounds, _, window, cx| paint_dots(bounds, window, cx)).size_full().into_any_element()
    } else {
        paced_anim_canvas("pulsing-dots", 50, 200, paint_dots).into_any_element()
    };
    div().w(px(23.0)).h(px(10.0)).flex_none().child(inner)
}

/// Circular progress ring that smoothly interpolates fill changes over 570ms M3E spring (unless reduced motion).
pub fn circular_ring_animated(
    key: impl Into<String>,
    size: f32,
    stroke: f32,
    fraction: f32,
    track: Hsla,
    fill: Hsla,
    freeze_motion: bool,
) -> impl IntoElement {
    let key = key.into();
    let target = fraction.clamp(0.0, 1.0);
    let frozen = effective_reduced_motion(freeze_motion);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let (raw_frac, animating) =
                step_spring_state(&RING_ANIM_STATES, &key, target, 570.0, spring_standard_eval, frozen);
            if animating {
                window.request_animation_frame();
            }
            paint_ring_bounds(window, bounds, stroke, raw_frac.clamp(0.0, 1.0), track, fill);
        },
    )
    .size(px(size))
    .flex_none()
}

fn paint_ring_bounds(
    window: &mut gpui::Window,
    bounds: Bounds<Pixels>,
    stroke: f32,
    fraction: f32,
    track: Hsla,
    fill: Hsla,
) {
    let cx: f32 = bounds.origin.x.into();
    let cy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let mid_x = cx + w * 0.5;
    let mid_y = cy + h * 0.5;
    let r = (w.min(h) * 0.5 - stroke * 0.65).max(2.0);

    paint_arc(window, mid_x, mid_y, r, stroke, 0.0, TAU, track, false);
    let clamped = fraction.clamp(0.0, 1.0);
    if clamped > 0.005 {
        let start = -std::f32::consts::FRAC_PI_2;
        paint_arc(window, mid_x, mid_y, r, stroke, start, start + clamped * TAU, fill, clamped < 0.995);
    }
}

fn paint_rounded_segment(window: &mut gpui::Window, x0: f32, y0: f32, x1: f32, y1: f32, stroke: f32, color: Hsla) {
    let mut pb = PathBuilder::stroke(px(stroke));
    pb.move_to(point(px(x0), px(y0)));
    pb.line_to(point(px(x1), px(y1)));
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
    paint_round_cap(window, x0, y0, stroke * 0.5, color);
    paint_round_cap(window, x1, y1, stroke * 0.5, color);
}

const CAP_UNIT: [(f32, f32); 12] = [
    (1.0, 0.0),
    (0.866_025_4, 0.5),
    (0.5, 0.866_025_4),
    (0.0, 1.0),
    (-0.5, 0.866_025_4),
    (-0.866_025_4, 0.5),
    (-1.0, 0.0),
    (-0.866_025_4, -0.5),
    (-0.5, -0.866_025_4),
    (0.0, -1.0),
    (0.5, -0.866_025_4),
    (0.866_025_4, -0.5),
];

fn paint_round_cap(window: &mut gpui::Window, cx: f32, cy: f32, r: f32, color: Hsla) {
    if r <= 0.25 {
        return;
    }
    let mut pb = PathBuilder::fill();
    for (i, &(ux, uy)) in CAP_UNIT.iter().enumerate() {
        let p = point(px(cx + r * ux), px(cy + r * uy));
        if i == 0 {
            pb.move_to(p);
        } else {
            pb.line_to(p);
        }
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_arc(
    window: &mut gpui::Window,
    cx: f32,
    cy: f32,
    r: f32,
    stroke: f32,
    start: f32,
    end: f32,
    color: Hsla,
    round_caps: bool,
) {
    let steps = (((end - start).abs() / TAU) * 40.0).ceil().clamp(4.0, 40.0) as usize;
    let mut pb = PathBuilder::stroke(px(stroke));
    for i in 0..=steps {
        let a = start + (end - start) * (i as f32 / steps as f32);
        let (sin_a, cos_a) = a.sin_cos();
        let p = point(px(cx + r * cos_a), px(cy + r * sin_a));
        if i == 0 {
            pb.move_to(p);
        } else {
            pb.line_to(p);
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
    if round_caps {
        let cap_r = stroke * 0.5;
        let (ss, sc) = start.sin_cos();
        let (es, ec) = end.sin_cos();
        paint_round_cap(window, cx + r * sc, cy + r * ss, cap_r, color);
        paint_round_cap(window, cx + r * ec, cy + r * es, cap_r, color);
    }
}

fn paint_polygon(
    window: &mut gpui::Window,
    bounds: Bounds<Pixels>,
    pts: &[(f32, f32)],
    color: Hsla,
    angle: f32,
    scale: f32,
) {
    if pts.is_empty() {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let mut pb = PathBuilder::fill();
    if angle == 0.0 && scale == 1.0 {
        let sx = w * 0.01;
        let sy = h * 0.01;
        for (i, &(nx, ny)) in pts.iter().enumerate() {
            let p = point(px(ox + nx * sx), px(oy + ny * sy));
            if i == 0 {
                pb.move_to(p);
            } else {
                pb.line_to(p);
            }
        }
    } else {
        let cx = ox + w * 0.5;
        let cy = oy + h * 0.5;
        let (sin_a, cos_a) = angle.sin_cos();
        let sw = w * scale;
        let sh = h * scale;
        for (i, &(nx, ny)) in pts.iter().enumerate() {
            let lx = (nx * 0.01 - 0.5) * sw;
            let ly = (ny * 0.01 - 0.5) * sh;
            let p = point(px(lx * cos_a - ly * sin_a + cx), px(lx * sin_a + ly * cos_a + cy));
            if i == 0 {
                pb.move_to(p);
            } else {
                pb.line_to(p);
            }
        }
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn anim_clock_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// 7 48-vertex M3 loader shapes verbatim from web/loader.js.
/// Base vertices are stored as flat integer hundredths; `ld2`/`lmx`/`cv` expand them at compile time.
const LOADER_SHAPES: [[(f32, f32); 48]; 7] = [
    ld2(&[
        5000, 1700, 5510, 1100, 6260, 280, 6820, 610, 6860, 1770, 7030, 2360, 7930, 2070, 8940, 1970, 8960, 2710, 8280,
        3640, 8300, 4120, 9330, 4430, 10000, 5000,
    ]),
    cv(&[
        5000, 550, 5650, 80, 6250, 330, 6620, 1080, 6950, 1620, 7580, 1640, 8420, 1580, 8930, 1980, 8850, 2770, 8640,
        3490, 8920, 3950, 9620, 4390, 10000, 5000, 9620, 5610, 8920, 6050, 8640, 6510, 8850, 7220, 8930, 8020, 8420,
        8420, 7580, 8360, 6950, 8380, 6620, 8920, 6250, 9670, 5650, 9920, 5000, 9450, 4490, 8910, 3950, 8920, 3220,
        9310, 2500, 9330, 2160, 8700, 2130, 7870, 1870, 7400, 1150, 7220, 420, 6900, 330, 6250, 800, 5550, 1100, 5000,
        800, 4450, 330, 3750, 420, 3100, 1150, 2770, 1870, 2600, 2130, 2130, 2160, 1300, 2500, 670, 3220, 690, 3950,
        1080, 4490, 1090,
    ]),
    lmx(&[
        5000, 0, 5620, 300, 6180, 590, 6700, 890, 7200, 1190, 7670, 1520, 8120, 1880, 8560, 2270, 9010, 2690, 9470,
        3150, 9720, 3740, 9620, 4390, 9510, 5000, 9390, 5580, 9230, 6130, 9050, 6680, 8840, 7220, 8600, 7760, 8320,
        8320, 8010, 8920, 7390, 9140, 6760, 9250, 6160, 9320, 5570, 9360, 5000, 9380,
    ]),
    ld2(&[
        5000, 1900, 5410, 1900, 5830, 1900, 6280, 1910, 6770, 1940, 7310, 1980, 7920, 2080, 8560, 2270, 9160, 2600,
        9630, 3080, 9900, 3690, 9990, 4340, 10000, 5000,
    ]),
    cv(&[
        5000, 0, 5630, 190, 6180, 610, 6680, 930, 7280, 1060, 7950, 1150, 8540, 1460, 8850, 2050, 8940, 2730, 9070,
        3320, 9390, 3820, 9810, 4370, 10000, 5000, 9810, 5630, 9390, 6180, 9070, 6680, 8940, 7270, 8850, 7950, 8540,
        8540, 7950, 8850, 7280, 8940, 6680, 9070, 6180, 9390, 5630, 9810, 5000, 10000, 4370, 9810, 3820, 9390, 3320,
        9070, 2730, 8940, 2050, 8850, 1460, 8540, 1150, 7950, 1060, 7280, 930, 6680, 610, 6180, 190, 5630, 0, 5000,
        190, 4370, 610, 3820, 930, 3320, 1060, 2720, 1150, 2050, 1460, 1460, 2050, 1150, 2720, 1060, 3320, 930, 3820,
        610, 4370, 190,
    ]),
    ld2(&[
        5000, 0, 5640, 130, 6210, 480, 6660, 980, 7010, 1510, 7310, 2000, 7620, 2380, 8000, 2690, 8490, 2990, 9020,
        3340, 9520, 3790, 9870, 4360, 10000, 5000,
    ]),
    ld2(&[
        5000, 1100, 5510, 1120, 6020, 1180, 6540, 1290, 7050, 1440, 7570, 1650, 8080, 1920, 8560, 2260, 9020, 2680,
        9420, 3170, 9730, 3730, 9930, 4350, 10000, 5000,
    ]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_badge_scale_dips_four_times_per_turn() {
        for peak in [0.0, 0.25, 0.5, 0.75] {
            assert!((working_badge_scale(peak) - 1.0).abs() < 1e-5, "peak at {peak}");
        }
        for dip in [0.125, 0.375, 0.625, 0.875] {
            assert!((working_badge_scale(dip) - 0.92).abs() < 1e-5, "dip at {dip}");
        }
    }

    #[test]
    fn morph_loader_inner_sizes_match_web_breakpoints() {
        assert_eq!(morph_loader_inner_size(48.0), 38.0);
        assert_eq!(morph_loader_inner_size(40.0), 30.0);
        assert_eq!(morph_loader_inner_size(32.0), 24.0);
        assert_eq!(morph_loader_inner_size(24.0), 19.0);
        assert_eq!(morph_loader_inner_size(22.0), 18.0);
    }
}
