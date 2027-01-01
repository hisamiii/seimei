//! Minimal HCT/CAM16 color science for Material 3 SchemeTonalSpot (2021 spec).
//! Produces byte-identical output to material-color-utilities 0.4.0 (web/mcu.js).

use std::f64::consts::PI;

const SCALED_DISCOUNT_FROM_LINRGB: [[f64; 3]; 3] = [
    [0.001200833568784504, 0.002389694492170889, 0.0002795742885861124],
    [0.0005891086651375999, 0.0029785502573438758, 0.0003270666104008398],
    [0.00010146692491640572, 0.0005364214359186694, 0.0032979401770712076],
];
const LINRGB_FROM_SCALED_DISCOUNT: [[f64; 3]; 3] = [
    [1373.2198709594231, -1100.4251190754821, -7.278681089101213],
    [-271.815969077903, 559.6580465940733, -32.46047482791194],
    [1.9622899599665666, -57.173814538844006, 308.7233197812385],
];
const Y_FROM_LINRGB: [f64; 3] = [0.2126, 0.7152, 0.0722];

// CAM16 viewing conditions for sRGB D65 (precomputed defaults, surround=2.0).
const VC_AW: f64 = 29.980997194447333;
const VC_NBB: f64 = 1.0169191804458755;
const VC_C: f64 = 0.69;
const VC_NC: f64 = 1.0;
const VC_RGB_D: [f64; 3] = [1.02117770275752, 0.9863077294280124, 0.9339605082802299];
const VC_FL: f64 = 0.3884814537800353;
const VC_Z: f64 = 1.909169568483652;
const VC_T_INNER: f64 = 1.1319226830134397; // 1 / (1.64 - 0.29^N)^0.73

fn signum(num: f64) -> f64 {
    if num == 0.0 { 0.0 } else { num.signum() }
}
fn lerp(start: f64, stop: f64, amount: f64) -> f64 {
    (1.0 - amount) * start + amount * stop
}
fn matrix_multiply(row: [f64; 3], m: [[f64; 3]; 3]) -> [f64; 3] {
    [
        row[0] * m[0][0] + row[1] * m[0][1] + row[2] * m[0][2],
        row[0] * m[1][0] + row[1] * m[1][1] + row[2] * m[1][2],
        row[0] * m[2][0] + row[1] * m[2][1] + row[2] * m[2][2],
    ]
}

pub fn argb_from_rgb(r: u8, g: u8, b: u8) -> u32 {
    (0xffu32 << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}
pub fn rgb_from_argb(argb: u32) -> (u8, u8, u8) {
    (((argb >> 16) & 255) as u8, ((argb >> 8) & 255) as u8, (argb & 255) as u8)
}
pub fn argb_from_hex(hex: &str) -> Option<u32> {
    let h = hex.trim().trim_start_matches('#');
    if !h.is_ascii() {
        return None;
    }
    let (offset, step) = match h.len() {
        3 => (0, 1),
        6 => (0, 2),
        8 => (2, 2),
        _ => return None,
    };
    let mut channels = [0u8; 3];
    for (i, c) in channels.iter_mut().enumerate() {
        let s = &h[offset + i * step..offset + i * step + step];
        *c = u8::from_str_radix(s, 16).ok()?;
        if step == 1 {
            *c *= 17;
        }
    }
    Some(argb_from_rgb(channels[0], channels[1], channels[2]))
}

fn linearized(channel: u8) -> f64 {
    let n = channel as f64 / 255.0;
    if n <= 0.040449936 { n / 12.92 * 100.0 } else { ((n + 0.055) / 1.055).powf(2.4) * 100.0 }
}
fn delinearized(channel: f64) -> u8 {
    let n = channel / 100.0;
    let d = if n <= 0.0031308 { n * 12.92 } else { 1.055 * n.powf(1.0 / 2.4) - 0.055 };
    (d * 255.0).round().clamp(0.0, 255.0) as u8
}
fn true_delinearized(component: f64) -> f64 {
    let n = component / 100.0;
    let d = if n <= 0.0031308 { n * 12.92 } else { 1.055 * n.powf(1.0 / 2.4) - 0.055 };
    d * 255.0
}
fn argb_from_linrgb(linrgb: [f64; 3]) -> u32 {
    argb_from_rgb(delinearized(linrgb[0]), delinearized(linrgb[1]), delinearized(linrgb[2]))
}
fn lab_invf(ft: f64) -> f64 {
    let (e, kappa) = (0.008856451679035631, 24389.0 / 27.0);
    let ft3 = ft * ft * ft;
    if ft3 > e { ft3 } else { (116.0 * ft - 16.0) / kappa }
}
fn lab_f(t: f64) -> f64 {
    let (e, kappa) = (0.008856451679035631, 24389.0 / 27.0);
    if t > e { t.powf(1.0 / 3.0) } else { (kappa * t + 16.0) / 116.0 }
}
fn y_from_lstar(lstar: f64) -> f64 {
    100.0 * lab_invf((lstar + 16.0) / 116.0)
}
fn lstar_from_y(y: f64) -> f64 {
    lab_f(y / 100.0) * 116.0 - 16.0
}
fn argb_from_lstar(lstar: f64) -> u32 {
    let c = delinearized(y_from_lstar(lstar));
    argb_from_rgb(c, c, c)
}

/// Linearized value at the midpoint between 8-bit channel values `i` and `i+1`.
/// Replaces the 255-entry CRITICAL_PLANES lookup table.
fn critical_plane(i: i32) -> f64 {
    let target = (i as f64 + 0.5) / 255.0;
    if target <= 0.040449936 { target / 12.92 * 100.0 } else { ((target + 0.055) / 1.055).powf(2.4) * 100.0 }
}

fn cam16_hue_from_int(argb: u32) -> f64 {
    let (r, g, b) = rgb_from_argb(argb);
    let (rl, gl, bl) = (linearized(r), linearized(g), linearized(b));
    let x = 0.41233895 * rl + 0.35762064 * gl + 0.18051042 * bl;
    let y = 0.2126 * rl + 0.7152 * gl + 0.0722 * bl;
    let z = 0.01932141 * rl + 0.11916382 * gl + 0.95034478 * bl;
    let r_c = 0.401288 * x + 0.650173 * y - 0.051461 * z;
    let g_c = -0.250268 * x + 1.204414 * y + 0.045854 * z;
    let b_c = -0.002079 * x + 0.048952 * y + 0.953127 * z;
    let (r_d, g_d, b_d) = (VC_RGB_D[0] * r_c, VC_RGB_D[1] * g_c, VC_RGB_D[2] * b_c);
    let (r_af, g_af, b_af) = (
        (VC_FL * r_d.abs() / 100.0).powf(0.42),
        (VC_FL * g_d.abs() / 100.0).powf(0.42),
        (VC_FL * b_d.abs() / 100.0).powf(0.42),
    );
    let r_a = signum(r_d) * 400.0 * r_af / (r_af + 27.13);
    let g_a = signum(g_d) * 400.0 * g_af / (g_af + 27.13);
    let b_a = signum(b_d) * 400.0 * b_af / (b_af + 27.13);
    let a = (11.0 * r_a - 12.0 * g_a + b_a) / 11.0;
    let bb = (r_a + g_a - 2.0 * b_a) / 9.0;
    (bb.atan2(a) * 180.0 / PI).rem_euclid(360.0)
}

fn chromatic_adaptation(component: f64) -> f64 {
    let af = component.abs().powf(0.42);
    signum(component) * 400.0 * af / (af + 27.13)
}
fn inverse_chromatic_adaptation(adapted: f64) -> f64 {
    let abs = adapted.abs();
    signum(adapted) * (27.13 * abs / (400.0 - abs)).max(0.0).powf(1.0 / 0.42)
}
fn hue_of(linrgb: [f64; 3]) -> f64 {
    let sd = matrix_multiply(linrgb, SCALED_DISCOUNT_FROM_LINRGB);
    let (r_a, g_a, b_a) = (chromatic_adaptation(sd[0]), chromatic_adaptation(sd[1]), chromatic_adaptation(sd[2]));
    let a = (11.0 * r_a - 12.0 * g_a + b_a) / 11.0;
    let b = (r_a + g_a - 2.0 * b_a) / 9.0;
    b.atan2(a)
}
fn are_in_cyclic_order(a: f64, b: f64, c: f64) -> bool {
    let san = |angle: f64| (angle + PI * 8.0) % (PI * 2.0);
    san(b - a) < san(c - a)
}

fn nth_vertex(y: f64, n: usize) -> [f64; 3] {
    let (k_r, k_g, k_b) = (Y_FROM_LINRGB[0], Y_FROM_LINRGB[1], Y_FROM_LINRGB[2]);
    let coord_a = if n % 4 <= 1 { 0.0 } else { 100.0 };
    let coord_b = if n.is_multiple_of(2) { 0.0 } else { 100.0 };
    let result = if n < 4 {
        [(y - coord_a * k_g - coord_b * k_b) / k_r, coord_a, coord_b]
    } else if n < 8 {
        [coord_b, (y - coord_b * k_r - coord_a * k_b) / k_g, coord_a]
    } else {
        [coord_a, coord_b, (y - coord_a * k_r - coord_b * k_g) / k_b]
    };
    if result.iter().all(|&v| (0.0..=100.0).contains(&v)) { result } else { [-1.0; 3] }
}

fn bisect_to_segment(y: f64, target_hue: f64) -> ([f64; 3], [f64; 3]) {
    let (mut left, mut right) = ([-1.0; 3], [-1.0; 3]);
    let (mut left_hue, mut right_hue) = (0.0, 0.0);
    let (mut initialized, mut uncut) = (false, true);
    for n in 0..12 {
        let mid = nth_vertex(y, n);
        if mid[0] < 0.0 {
            continue;
        }
        let mid_hue = hue_of(mid);
        if !initialized {
            (left, right, left_hue, right_hue, initialized) = (mid, mid, mid_hue, mid_hue, true);
            continue;
        }
        if uncut || are_in_cyclic_order(left_hue, mid_hue, right_hue) {
            uncut = false;
            if are_in_cyclic_order(left_hue, target_hue, mid_hue) {
                (right, right_hue) = (mid, mid_hue);
            } else {
                (left, left_hue) = (mid, mid_hue);
            }
        }
    }
    (left, right)
}

fn bisect_to_limit(y: f64, target_hue: f64) -> [f64; 3] {
    let (mut left, mut right) = bisect_to_segment(y, target_hue);
    let mut left_hue = hue_of(left);
    for axis in 0..3 {
        if left[axis] == right[axis] {
            continue;
        }
        let (dl, dr) = (true_delinearized(left[axis]), true_delinearized(right[axis]));
        let (mut l_plane, mut r_plane) = if left[axis] < right[axis] {
            ((dl - 0.5).floor() as i32, (dr - 0.5).ceil() as i32)
        } else {
            ((dl - 0.5).ceil() as i32, (dr - 0.5).floor() as i32)
        };
        for _ in 0..8 {
            if (r_plane - l_plane).abs() <= 1 {
                break;
            }
            let m_plane = ((l_plane + r_plane) as f64 / 2.0).floor() as i32;
            let t = (critical_plane(m_plane) - left[axis]) / (right[axis] - left[axis]);
            let mid = [
                left[0] + (right[0] - left[0]) * t,
                left[1] + (right[1] - left[1]) * t,
                left[2] + (right[2] - left[2]) * t,
            ];
            let mid_hue = hue_of(mid);
            if are_in_cyclic_order(left_hue, target_hue, mid_hue) {
                (right, r_plane) = (mid, m_plane);
            } else {
                (left, left_hue, l_plane) = (mid, mid_hue, m_plane);
            }
        }
    }
    [(left[0] + right[0]) / 2.0, (left[1] + right[1]) / 2.0, (left[2] + right[2]) / 2.0]
}

fn find_result_by_j(hue_radians: f64, chroma: f64, y: f64) -> u32 {
    let mut j = y.sqrt() * 11.0;
    let p1 = 0.25 * ((hue_radians + 2.0).cos() + 3.8) * (50000.0 / 13.0) * VC_NC * VC_NBB;
    let (h_sin, h_cos) = (hue_radians.sin(), hue_radians.cos());
    for iteration in 0..5 {
        let j_norm = j / 100.0;
        let alpha = if chroma == 0.0 || j == 0.0 { 0.0 } else { chroma / j_norm.sqrt() };
        let t = (alpha * VC_T_INNER).powf(1.0 / 0.9);
        let p2 = VC_AW * j_norm.powf(1.0 / VC_C / VC_Z) / VC_NBB;
        let gamma = 23.0 * (p2 + 0.305) * t / (23.0 * p1 + 11.0 * t * h_cos + 108.0 * t * h_sin);
        let (a, b) = (gamma * h_cos, gamma * h_sin);
        let linrgb = matrix_multiply(
            [
                inverse_chromatic_adaptation((460.0 * p2 + 451.0 * a + 288.0 * b) / 1403.0),
                inverse_chromatic_adaptation((460.0 * p2 - 891.0 * a - 261.0 * b) / 1403.0),
                inverse_chromatic_adaptation((460.0 * p2 - 220.0 * a - 6300.0 * b) / 1403.0),
            ],
            LINRGB_FROM_SCALED_DISCOUNT,
        );
        if linrgb.iter().any(|&v| v < 0.0) {
            return 0;
        }
        let fn_j = Y_FROM_LINRGB[0] * linrgb[0] + Y_FROM_LINRGB[1] * linrgb[1] + Y_FROM_LINRGB[2] * linrgb[2];
        if fn_j <= 0.0 {
            return 0;
        }
        if iteration == 4 || (fn_j - y).abs() < 0.002 {
            if linrgb.iter().any(|&v| v > 100.01) {
                return 0;
            }
            return argb_from_linrgb(linrgb);
        }
        j -= (fn_j - y) * j / (2.0 * fn_j);
    }
    0
}

fn solve_to_int(hue_degrees: f64, chroma: f64, lstar: f64) -> u32 {
    if chroma < 0.0001 || !(0.0001..=99.9999).contains(&lstar) {
        return argb_from_lstar(lstar);
    }
    let hue_radians = hue_degrees.rem_euclid(360.0) / 180.0 * PI;
    let y = y_from_lstar(lstar);
    let exact = find_result_by_j(hue_radians, chroma, y);
    if exact != 0 { exact } else { argb_from_linrgb(bisect_to_limit(y, hue_radians)) }
}

#[derive(Clone, Copy, Debug)]
pub struct Hct {
    pub hue: f64,
}
impl Hct {
    pub fn from_int(argb: u32) -> Self {
        Self { hue: cam16_hue_from_int(argb) }
    }
}

#[derive(Clone, Copy, Debug)]
struct TonalPalette {
    hue: f64,
    chroma: f64,
}
impl TonalPalette {
    fn tone(self, tone: f64) -> u32 {
        if tone == 99.0 && (105.0..125.0).contains(&self.hue) {
            let (r1, g1, b1) = rgb_from_argb(self.tone(98.0));
            let (r2, g2, b2) = rgb_from_argb(self.tone(100.0));
            let avg = |a: u8, b: u8| ((a as f64 + b as f64) / 2.0).round() as u8;
            return argb_from_rgb(avg(r1, r2), avg(g1, g2), avg(b1, b2));
        }
        solve_to_int(self.hue, self.chroma, tone)
    }
}

#[derive(Clone, Copy, Debug)]
struct ContrastCurve {
    low: f64,
    normal: f64,
    medium: f64,
    high: f64,
}
impl ContrastCurve {
    const fn new(low: f64, normal: f64, medium: f64, high: f64) -> Self {
        Self { low, normal, medium, high }
    }
    fn get(self, cl: f64) -> f64 {
        if cl <= -1.0 {
            self.low
        } else if cl < 0.0 {
            lerp(self.low, self.normal, cl + 1.0)
        } else if cl < 0.5 {
            lerp(self.normal, self.medium, cl / 0.5)
        } else if cl < 1.0 {
            lerp(self.medium, self.high, (cl - 0.5) / 0.5)
        } else {
            self.high
        }
    }
}

fn ratio_of_ys(y1: f64, y2: f64) -> f64 {
    let (lighter, darker) = if y1 > y2 { (y1, y2) } else { (y2, y1) };
    (lighter + 5.0) / (darker + 5.0)
}
fn ratio_of_tones(t1: f64, t2: f64) -> f64 {
    ratio_of_ys(y_from_lstar(t1.clamp(0.0, 100.0)), y_from_lstar(t2.clamp(0.0, 100.0)))
}

/// Returns the tone at `ratio` contrast from `tone`, searching lighter (`true`) or darker (`false`).
/// Returns -1.0 when the target is out of [0, 100].
fn contrast_side(tone: f64, ratio: f64, search_lighter: bool) -> f64 {
    if !(0.0..=100.0).contains(&tone) {
        return -1.0;
    }
    let base_y = y_from_lstar(tone);
    let target_y = if search_lighter { ratio * (base_y + 5.0) - 5.0 } else { (base_y + 5.0) / ratio - 5.0 };
    let real_contrast = ratio_of_ys(target_y, base_y);
    if real_contrast < ratio && (real_contrast - ratio).abs() > 0.04 {
        return -1.0;
    }
    let ret = if search_lighter { lstar_from_y(target_y) + 0.4 } else { lstar_from_y(target_y) - 0.4 };
    if (0.0..=100.0).contains(&ret) { ret } else { -1.0 }
}

fn foreground_tone(bg_tone: f64, ratio: f64) -> f64 {
    let lighter_tone = match contrast_side(bg_tone, ratio, true) {
        l if l < 0.0 => 100.0,
        l => l,
    };
    let darker_tone = match contrast_side(bg_tone, ratio, false) {
        d if d < 0.0 => 0.0,
        d => d,
    };
    let (lighter_ratio, darker_ratio) = (ratio_of_tones(lighter_tone, bg_tone), ratio_of_tones(darker_tone, bg_tone));
    if bg_tone.round() < 60.0 {
        let negligible = (lighter_ratio - darker_ratio).abs() < 0.1 && lighter_ratio < ratio && darker_ratio < ratio;
        if lighter_ratio >= ratio || lighter_ratio >= darker_ratio || negligible { lighter_tone } else { darker_tone }
    } else if darker_ratio >= ratio || darker_ratio >= lighter_ratio {
        darker_tone
    } else {
        lighter_tone
    }
}

fn resolve_single_tone(initial_tone: f64, bg_tone: f64, curve: ContrastCurve, contrast_level: f64) -> f64 {
    let desired = curve.get(contrast_level);
    if ratio_of_tones(bg_tone, initial_tone) < desired || contrast_level < 0.0 {
        foreground_tone(bg_tone, desired)
    } else {
        initial_tone
    }
}

fn resolve_nearer_pair(
    is_dark: bool,
    contrast_level: f64,
    bg_tone: f64,
    nearer: (f64, ContrastCurve),
    farther: (f64, ContrastCurve),
    delta: f64,
) -> (f64, f64) {
    let decrease = contrast_level < 0.0;
    let expansion_dir = if is_dark { 1.0 } else { -1.0 };
    let (mut n_tone, mut f_tone) = (nearer.0, farther.0);
    let (n_contrast, f_contrast) = (nearer.1.get(contrast_level), farther.1.get(contrast_level));
    if ratio_of_tones(bg_tone, n_tone) < n_contrast || decrease {
        n_tone = foreground_tone(bg_tone, n_contrast);
    }
    if ratio_of_tones(bg_tone, f_tone) < f_contrast || decrease {
        f_tone = foreground_tone(bg_tone, f_contrast);
    }
    if (f_tone - n_tone) * expansion_dir < delta {
        f_tone = (n_tone + delta * expansion_dir).clamp(0.0, 100.0);
        if (f_tone - n_tone) * expansion_dir < delta {
            n_tone = (f_tone - delta * expansion_dir).clamp(0.0, 100.0);
        }
    }
    if (50.0..60.0).contains(&n_tone) {
        if expansion_dir > 0.0 {
            n_tone = 60.0;
            f_tone = f_tone.max(n_tone + delta * expansion_dir);
        } else {
            n_tone = 49.0;
            f_tone = f_tone.min(n_tone + delta * expansion_dir);
        }
    } else if (50.0..60.0).contains(&f_tone) {
        f_tone = if expansion_dir > 0.0 { 60.0 } else { 49.0 };
    }
    (n_tone, f_tone)
}

/// Material 3 SchemeTonalSpot (2021 spec, matching `new SchemeTonalSpot(Hct.fromInt(seed), isDark, 0)` in web/mcu.js).
#[derive(Clone, Copy, Debug)]
pub struct SchemeTonalSpot {
    is_dark: bool,
    contrast_level: f64,
    highest_surface: f64,
    accent_pair: (f64, f64),
    primary_palette: TonalPalette,
    secondary_palette: TonalPalette,
    neutral_palette: TonalPalette,
    neutral_variant_palette: TonalPalette,
    error_palette: TonalPalette,
}

impl SchemeTonalSpot {
    pub fn new(source: Hct, is_dark: bool, contrast_level: f64) -> Self {
        let highest_surface = if is_dark {
            ContrastCurve::new(24.0, 24.0, 29.0, 34.0).get(contrast_level)
        } else {
            ContrastCurve::new(87.0, 87.0, 80.0, 75.0).get(contrast_level)
        };
        let accent_pair = resolve_nearer_pair(
            is_dark,
            contrast_level,
            highest_surface,
            (if is_dark { 30.0 } else { 90.0 }, ContrastCurve::new(1.0, 1.0, 3.0, 4.5)),
            (if is_dark { 80.0 } else { 40.0 }, ContrastCurve::new(3.0, 4.5, 7.0, 7.0)),
            10.0,
        );
        let palette = |chroma: f64| TonalPalette { hue: source.hue, chroma };
        Self {
            is_dark,
            contrast_level,
            highest_surface,
            accent_pair,
            primary_palette: palette(36.0),
            secondary_palette: palette(16.0),
            neutral_palette: palette(6.0),
            neutral_variant_palette: palette(8.0),
            error_palette: TonalPalette { hue: 25.0, chroma: 84.0 },
        }
    }

    fn resolve(&self, initial_dark: f64, initial_light: f64, bg_tone: f64, curve: ContrastCurve) -> f64 {
        resolve_single_tone(
            if self.is_dark { initial_dark } else { initial_light },
            bg_tone,
            curve,
            self.contrast_level,
        )
    }

    fn surface_tone(&self, dark_curve: ContrastCurve, light_curve: ContrastCurve) -> u32 {
        let curve = if self.is_dark { dark_curve } else { light_curve };
        self.neutral_palette.tone(curve.get(self.contrast_level))
    }

    pub fn surface(&self) -> u32 {
        self.neutral_palette.tone(if self.is_dark { 6.0 } else { 98.0 })
    }
    pub fn surface_container_lowest(&self) -> u32 {
        if self.is_dark {
            self.surface_tone(ContrastCurve::new(4.0, 4.0, 2.0, 0.0), ContrastCurve::new(100.0, 100.0, 100.0, 100.0))
        } else {
            self.neutral_palette.tone(100.0)
        }
    }
    pub fn surface_container(&self) -> u32 {
        self.surface_tone(ContrastCurve::new(12.0, 12.0, 16.0, 20.0), ContrastCurve::new(94.0, 94.0, 92.0, 90.0))
    }
    pub fn surface_container_high(&self) -> u32 {
        self.surface_tone(ContrastCurve::new(17.0, 17.0, 21.0, 25.0), ContrastCurve::new(92.0, 92.0, 88.0, 85.0))
    }
    pub fn surface_container_highest(&self) -> u32 {
        self.surface_tone(ContrastCurve::new(22.0, 22.0, 26.0, 30.0), ContrastCurve::new(90.0, 90.0, 84.0, 80.0))
    }
    pub fn on_surface(&self) -> u32 {
        let t = self.resolve(90.0, 10.0, self.highest_surface, ContrastCurve::new(4.5, 7.0, 11.0, 21.0));
        self.neutral_palette.tone(t)
    }
    pub fn on_surface_variant(&self) -> u32 {
        let t = self.resolve(80.0, 30.0, self.highest_surface, ContrastCurve::new(3.0, 4.5, 7.0, 11.0));
        self.neutral_variant_palette.tone(t)
    }
    pub fn outline(&self) -> u32 {
        let t = self.resolve(60.0, 50.0, self.highest_surface, ContrastCurve::new(1.5, 3.0, 4.5, 7.0));
        self.neutral_variant_palette.tone(t)
    }
    pub fn primary(&self) -> u32 {
        self.primary_palette.tone(self.accent_pair.1)
    }
    pub fn on_primary(&self) -> u32 {
        let t = self.resolve(20.0, 100.0, self.accent_pair.1, ContrastCurve::new(4.5, 7.0, 11.0, 21.0));
        self.primary_palette.tone(t)
    }
    pub fn primary_container(&self) -> u32 {
        self.primary_palette.tone(self.accent_pair.0)
    }
    pub fn on_primary_container(&self) -> u32 {
        let t = self.resolve(90.0, 30.0, self.accent_pair.0, ContrastCurve::new(3.0, 4.5, 7.0, 11.0));
        self.primary_palette.tone(t)
    }
    pub fn inverse_primary(&self) -> u32 {
        let bg = if self.is_dark { 90.0 } else { 20.0 };
        let t = self.resolve(40.0, 80.0, bg, ContrastCurve::new(3.0, 4.5, 7.0, 7.0));
        self.primary_palette.tone(t)
    }
    pub fn secondary_container(&self) -> u32 {
        self.secondary_palette.tone(self.accent_pair.0)
    }
    pub fn on_secondary_container(&self) -> u32 {
        let t = self.resolve(90.0, 30.0, self.accent_pair.0, ContrastCurve::new(3.0, 4.5, 7.0, 11.0));
        self.secondary_palette.tone(t)
    }
    pub fn error(&self) -> u32 {
        self.error_palette.tone(self.accent_pair.1)
    }
    pub fn on_error(&self) -> u32 {
        let t = self.resolve(20.0, 100.0, self.accent_pair.1, ContrastCurve::new(4.5, 7.0, 11.0, 21.0));
        self.error_palette.tone(t)
    }
    pub fn error_container(&self) -> u32 {
        self.error_palette.tone(self.accent_pair.0)
    }
    pub fn on_error_container(&self) -> u32 {
        let t = self.resolve(90.0, 30.0, self.accent_pair.0, ContrastCurve::new(3.0, 4.5, 7.0, 11.0));
        self.error_palette.tone(t)
    }
}
