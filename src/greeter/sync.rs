// SPDX-License-Identifier: MPL-2.0
//! Explicit wallpaper, color-scheme, and look synchronization from bwliss-shell.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use configure_system::look::{glass_alpha_for_blur, LookConfig};
use configure_system::prefs_schema::glass::snap_blur;
use glint::icons::IconAsset;
use glint::theme::ThemePalette;
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct SyncedGreeterLook {
    pub theme: ThemePalette,
    pub look: LookConfig,
    pub wallpaper_path: Option<PathBuf>,
    pub avatar_path: Option<PathBuf>,
    pub cursor_theme: Option<String>,
    pub cursor_size: Option<u32>,
    pub clock_24h: bool,
    pub blur_radius: f32,
    pub glass_alpha: f32,
}

impl Default for SyncedGreeterLook {
    fn default() -> Self {
        Self {
            theme: ThemePalette::default(),
            look: LookConfig::default(),
            wallpaper_path: None,
            avatar_path: None,
            cursor_theme: None,
            cursor_size: None,
            clock_24h: false,
            blur_radius: 26.0,
            glass_alpha: 0.62,
        }
    }
}

fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let packed = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([packed[1], packed[2], packed[3]])
}

fn apply_palette_json(theme: &mut ThemePalette, val: &Value) {
    let Some(obj) = val.as_object() else {
        return;
    };
    macro_rules! role {
        ($key:literal, $field:ident) => {
            if let Some(rgb) = obj.get($key).and_then(Value::as_str).and_then(parse_hex) {
                theme.$field = rgb;
            }
        };
    }
    role!("primary", primary);
    role!("on_primary", on_primary);
    role!("primary_container", primary_container);
    role!("on_primary_container", on_primary_container);
    role!("secondary", secondary);
    role!("on_secondary", on_secondary);
    role!("secondary_container", secondary_container);
    role!("on_secondary_container", on_secondary_container);
    role!("tertiary", tertiary);
    role!("on_tertiary", on_tertiary);
    role!("tertiary_container", tertiary_container);
    role!("on_tertiary_container", on_tertiary_container);
    role!("error", error);
    role!("on_error", on_error);
    role!("error_container", error_container);
    role!("on_error_container", on_error_container);
    role!("surface", surface);
    role!("on_surface", on_surface);
    role!("surface_variant", surface_variant);
    role!("on_surface_variant", on_surface_variant);
    role!("surface_container_lowest", surface_container_lowest);
    role!("surface_container_low", surface_container_low);
    role!("surface_container", surface_container);
    role!("surface_container_high", surface_container_high);
    role!("surface_container_highest", surface_container_highest);
    role!("outline", outline);
    role!("outline_variant", outline_variant);
    role!("inverse_surface", inverse_surface);
    role!("inverse_on_surface", inverse_on_surface);
    role!("scrim", scrim);
}

fn apply_prefs_json(state: &mut SyncedGreeterLook, val: &Value) {
    if let Some(v) = val.get("uiScale").and_then(Value::as_f64) {
        state.look.ui_scale = (v as f32).clamp(0.7, 1.8);
    }
    if let Some(v) = val.get("typeScale").and_then(Value::as_f64) {
        state.look.type_scale = (v as f32).clamp(0.75, 1.6);
    }
    if let Some(v) = val.get("motionScale").and_then(Value::as_f64) {
        state.look.motion_scale = (v as f32).clamp(0.0, 2.0);
    }
    if let Some(v) = val.get("cornerScale").and_then(Value::as_f64) {
        state.look.corner_scale = (v as f32).clamp(0.0, 1.5);
    }
    if let Some(v) = val.get("accentPunch").and_then(Value::as_f64) {
        state.look.accent_punch = (v as f32).clamp(0.5, 2.5);
    }
    if let Some(v) = val.get("surfaceDarkness").and_then(Value::as_f64) {
        state.look.surface_darkness = (v as f32).clamp(-1.0, 0.85);
    }
    if let Some(v) = val.get("surfaceTint").and_then(Value::as_f64) {
        state.look.surface_tint = (v as f32).clamp(-1.0, 1.0);
    }
    if let Some(v) = val.get("glassAmount").and_then(Value::as_f64) {
        let snapped = snap_blur(v as f32);
        state.look.blur = snapped;
        state.glass_alpha = glass_alpha_for_blur(snapped);
        state.blur_radius = (12.0 + snapped * 26.0).clamp(10.0, 42.0);
    }
    if let Some(v) = val.get("compositorBlurRadius").and_then(Value::as_f64) {
        let comp = (v as f32).clamp(0.0, 16.0);
        state.blur_radius = state.blur_radius.max(12.0 + comp * 5.0).clamp(10.0, 44.0);
    }
    if let Some(v) = val.get("clock24h").and_then(Value::as_bool) {
        state.clock_24h = v;
    }
    if let Some(s) = val
        .get("cursorTheme")
        .or_else(|| val.get("envCursorTheme"))
        .and_then(Value::as_str)
    {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            state.cursor_theme = Some(trimmed.to_owned());
        }
    }
    if let Some(v) = val.get("cursorSize").and_then(Value::as_f64) {
        let sz = v.round().clamp(12.0, 96.0) as u32;
        state.cursor_size = Some(sz);
    }
}

fn read_single_path(path: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(path).ok()?;
    let line = text.lines().next()?.trim();
    let candidate = PathBuf::from(line);
    (candidate.is_absolute() && candidate.is_file()).then_some(candidate)
}

fn user_home(username: &str) -> Option<PathBuf> {
    if let Some(env_home) = std::env::var_os("HOME") {
        let p = PathBuf::from(env_home);
        if username == std::env::var("USER").unwrap_or_default() && p.is_dir() {
            return Some(p);
        }
    }
    let candidate = PathBuf::from("/home").join(username);
    candidate.is_dir().then_some(candidate)
}

/// Load the user's explicit synced wallpaper, palette, and look settings.
pub fn load_synced_look(username: &str) -> SyncedGreeterLook {
    let mut out = SyncedGreeterLook::default();
    out.theme = ThemePalette::load();

    // 1. Check explicit system sync written by bwliss-shell / configure-system.
    let mut sync_candidates = vec![PathBuf::from("/var/lib/bwliss-greeter/sync.json")];
    if let Some(home) = user_home(username) {
        sync_candidates.push(home.join(".cache/bwliss/greeter-sync.json"));
    }
    for path in sync_candidates {
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(pal) = val.get("palette") {
                    apply_palette_json(&mut out.theme, pal);
                }
                apply_prefs_json(&mut out, &val);
                if let Some(wp) = val.get("wallpaper").and_then(Value::as_str) {
                    let wp_path = PathBuf::from(wp);
                    if wp_path.is_absolute() && wp_path.is_file() {
                        out.wallpaper_path = Some(wp_path);
                    }
                }
                if out.wallpaper_path.is_some() {
                    break;
                }
            }
        }
    }

    // 2. Directly read user's live shell caches so changes reflect immediately.
    if let Some(home) = user_home(username) {
        if let Ok(bytes) = fs::read(home.join(".cache/bwliss/matugen.json")) {
            if let Ok(pal) = serde_json::from_slice::<Value>(&bytes) {
                apply_palette_json(&mut out.theme, &pal);
            }
        }
        if let Ok(bytes) = fs::read(home.join(".config/bwliss/preferences.json")) {
            if let Ok(prefs) = serde_json::from_slice::<Value>(&bytes) {
                apply_prefs_json(&mut out, &prefs);
            }
        }
        if out.wallpaper_path.is_none() {
            out.wallpaper_path = read_single_path(&home.join(".cache/bwliss/current_wallpaper"))
                .or_else(|| read_single_path(&home.join(".cache/current_wallpaper")));
        }
    }

    // 3. Account avatar (AccountsService icon is world-readable for greetd, then ~/.face).
    let mut avatar_candidates = vec![PathBuf::from("/var/lib/AccountsService/icons").join(username)];
    if let Some(home) = user_home(username) {
        avatar_candidates.push(home.join(".face"));
        avatar_candidates.push(home.join(".face.icon"));
    }
    for cand in avatar_candidates {
        if cand.is_file() {
            out.avatar_path = Some(cand);
            break;
        }
    }

    // 4. System fallback wallpaper.
    if out.wallpaper_path.is_none() {
        for fallback in [
            std::env::var_os("BWLISS_GREETER_WALLPAPER").map(PathBuf::from),
            Some(PathBuf::from("/var/lib/bwliss-greeter/wallpaper")),
            Some(PathBuf::from("/usr/share/backgrounds/bwliss/default.jpg")),
            Some(PathBuf::from("/usr/share/backgrounds/bwliss/default.png")),
        ]
        .into_iter()
        .flatten()
        {
            if fallback.is_file() {
                out.wallpaper_path = Some(fallback);
                break;
            }
        }
    }

    // Apply shell contrast/punch/tint/darkness transforms identically to bwliss-shell.
    out.theme = out
        .theme
        .with_accent_punch(out.look.accent_punch)
        .with_surface_tint_and_darkness(out.look.surface_tint, out.look.surface_darkness);

    out
}

pub fn load_avatar_asset(path: &Path) -> Option<Arc<IconAsset>> {
    let bytes = fs::read(path).ok()?;
    let decoded = image::load_from_memory(&bytes).ok()?;
    let max_dim = 256u32;
    let scaled = if decoded.width() > max_dim || decoded.height() > max_dim {
        decoded.resize_to_fill(max_dim, max_dim, image::imageops::FilterType::Lanczos3)
    } else {
        decoded
    };
    let rgba = scaled.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mtime_ns = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(Arc::new(IconAsset {
        key: glint::icons::IconKey {
            path: path.to_path_buf(),
            size: w.max(h),
            mtime_ns,
            hash: 0xB715_5A7A,
        },
        width: w,
        height: h,
        pixels: Arc::from(rgba.into_raw()),
    }))
}

/// Fast separable horizontal+vertical box blur (O(W*H), independent of radius).
fn box_blur_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, radius: usize, horizontal: bool) {
    let r = radius.min(48);
    if r == 0 || w == 0 || h == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let window = (r * 2 + 1) as u32;
    if horizontal {
        for y in 0..h {
            let row = y * w * 4;
            let mut sum = [0u32; 3];
            for dx in -(r as isize)..=(r as isize) {
                let sx = dx.clamp(0, (w - 1) as isize) as usize;
                let idx = row + sx * 4;
                sum[0] += u32::from(src[idx]);
                sum[1] += u32::from(src[idx + 1]);
                sum[2] += u32::from(src[idx + 2]);
            }
            for x in 0..w {
                let out = row + x * 4;
                dst[out] = ((sum[0] + window / 2) / window) as u8;
                dst[out + 1] = ((sum[1] + window / 2) / window) as u8;
                dst[out + 2] = ((sum[2] + window / 2) / window) as u8;
                dst[out + 3] = 255;

                let old_x = (x as isize - r as isize).clamp(0, (w - 1) as isize) as usize;
                let new_x = (x as isize + r as isize + 1).clamp(0, (w - 1) as isize) as usize;
                let old_i = row + old_x * 4;
                let new_i = row + new_x * 4;
                sum[0] = sum[0] + u32::from(src[new_i]) - u32::from(src[old_i]);
                sum[1] = sum[1] + u32::from(src[new_i + 1]) - u32::from(src[old_i + 1]);
                sum[2] = sum[2] + u32::from(src[new_i + 2]) - u32::from(src[old_i + 2]);
            }
        }
    } else {
        for x in 0..w {
            let mut sum = [0u32; 3];
            for dy in -(r as isize)..=(r as isize) {
                let sy = dy.clamp(0, (h - 1) as isize) as usize;
                let idx = (sy * w + x) * 4;
                sum[0] += u32::from(src[idx]);
                sum[1] += u32::from(src[idx + 1]);
                sum[2] += u32::from(src[idx + 2]);
            }
            for y in 0..h {
                let out = (y * w + x) * 4;
                dst[out] = ((sum[0] + window / 2) / window) as u8;
                dst[out + 1] = ((sum[1] + window / 2) / window) as u8;
                dst[out + 2] = ((sum[2] + window / 2) / window) as u8;
                dst[out + 3] = 255;

                let old_y = (y as isize - r as isize).clamp(0, (h - 1) as isize) as usize;
                let new_y = (y as isize + r as isize + 1).clamp(0, (h - 1) as isize) as usize;
                let old_i = (old_y * w + x) * 4;
                let new_i = (new_y * w + x) * 4;
                sum[0] = sum[0] + u32::from(src[new_i]) - u32::from(src[old_i]);
                sum[1] = sum[1] + u32::from(src[new_i + 1]) - u32::from(src[old_i + 1]);
                sum[2] = sum[2] + u32::from(src[new_i + 2]) - u32::from(src[old_i + 2]);
            }
        }
    }
}

/// Triangular-PDF interleaved gradient noise in [-1.0, 1.0] to eliminate 8-bit gradient banding.
#[inline]
fn tpdf_dither(x: usize, y: usize) -> f32 {
    let ign = |px: f32, py: f32| -> f32 {
        (52.982_918 * (0.067_110_56 * px + 0.005_837_15 * py).fract()).fract()
    };
    let a = ign(x as f32, y as f32);
    let b = ign(x as f32 + 17.0, y as f32 + 31.0);
    (a + b) - 1.0
}

fn bake_vignette_and_dither(pixels: &mut [u8], w: usize, h: usize, tint: [u8; 3], tint_alpha: f32, vignette_strength: f32, exposure: f32) {
    let cx = (w.saturating_sub(1)) as f32 * 0.5;
    let cy = (h.saturating_sub(1)) as f32 * 0.5;
    let inv_cx = if cx > 0.0 { 1.0 / cx } else { 0.0 };
    let inv_cy = if cy > 0.0 { 1.0 / cy } else { 0.0 };
    let tr = f32::from(tint[0]);
    let tg = f32::from(tint[1]);
    let tb = f32::from(tint[2]);
    let keep = 1.0 - tint_alpha;

    for y in 0..h {
        let ny = (y as f32 - cy) * inv_cy;
        for x in 0..w {
            let nx = (x as f32 - cx) * inv_cx;
            let dist = ((nx * nx + ny * ny) * 0.5).sqrt();
            let t = ((dist - 0.14) / 0.86).clamp(0.0, 1.0);
            let smooth = t * t * (3.0 - 2.0 * t);
            let vig = (1.0 - smooth * vignette_strength) * exposure;
            let d = tpdf_dither(x, y) * 1.15;

            let i = (y * w + x) * 4;
            let r = (f32::from(pixels[i]) * keep + tr * tint_alpha) * vig + d;
            let g = (f32::from(pixels[i + 1]) * keep + tg * tint_alpha) * vig + d;
            let b = (f32::from(pixels[i + 2]) * keep + tb * tint_alpha) * vig + d;
            pixels[i] = r.round().clamp(0.0, 255.0) as u8;
            pixels[i + 1] = g.round().clamp(0.0, 255.0) as u8;
            pixels[i + 2] = b.round().clamp(0.0, 255.0) as u8;
            pixels[i + 3] = 255;
        }
    }
}

/// Build a smooth dithered fallback backdrop when no wallpaper is available.
pub fn build_vignette_asset(surface: [u8; 3], primary: [u8; 3]) -> Arc<IconAsset> {
    let w = 256usize;
    let h = 144usize;
    let mut pixels = vec![0u8; w * h * 4];
    for y in 0..h {
        let ty = y as f32 / (h - 1) as f32;
        for x in 0..w {
            let tx = x as f32 / (w - 1) as f32;
            let glow = (1.0 - ((tx - 0.3).powi(2) + (ty - 0.35).powi(2)).sqrt() * 1.35).clamp(0.0, 1.0);
            let glow = glow * glow * 0.22;
            let i = (y * w + x) * 4;
            pixels[i] = (f32::from(surface[0]) * (1.0 - glow) + f32::from(primary[0]) * glow).round().clamp(0.0, 255.0) as u8;
            pixels[i + 1] = (f32::from(surface[1]) * (1.0 - glow) + f32::from(primary[1]) * glow).round().clamp(0.0, 255.0) as u8;
            pixels[i + 2] = (f32::from(surface[2]) * (1.0 - glow) + f32::from(primary[2]) * glow).round().clamp(0.0, 255.0) as u8;
            pixels[i + 3] = 255;
        }
    }
    bake_vignette_and_dither(&mut pixels, w, h, surface, 0.0, 0.58, 0.96);
    Arc::new(IconAsset {
        key: glint::icons::IconKey {
            path: PathBuf::from("greeter-fallback-bg"),
            size: w as u32,
            mtime_ns: 0,
            hash: 0xB715_5002,
        },
        width: w as u32,
        height: h as u32,
        pixels: Arc::from(pixels),
    })
}

/// Decode (any resolution, including >4K), downscale, 3-pass Gaussian-approx blur, tint, vignette, and dither wallpaper ONCE on load.
pub fn load_wallpaper_asset(path: &Path, tint: [u8; 3], blur_radius: f32) -> Option<Arc<IconAsset>> {
    let bytes = fs::read(path).ok()?;
    let decoded_img = image::load_from_memory(&bytes)
        .map_err(|err| eprintln!("bwliss-greeter: image decode failed: {err}"))
        .ok()?;
    let max_dim = 960u32;
    let scaled = if decoded_img.width() > max_dim || decoded_img.height() > max_dim {
        decoded_img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
    } else {
        decoded_img
    };
    let rgba = scaled.to_rgba8();
    let (w_u32, h_u32) = rgba.dimensions();
    let w = w_u32 as usize;
    let h = h_u32 as usize;
    if w == 0 || h == 0 {
        return None;
    }
    let mut a = rgba.into_raw();
    let mut b = vec![0u8; a.len()];
    let r = (blur_radius * 0.41).round().clamp(4.0, 18.0) as usize;
    for _ in 0..3 {
        box_blur_pass(&a, &mut b, w, h, r, true);
        box_blur_pass(&b, &mut a, w, h, r, false);
    }
    bake_vignette_and_dither(&mut a, w, h, tint, 0.16, 0.64, 0.80);
    let mtime_ns = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(Arc::new(IconAsset {
        key: glint::icons::IconKey {
            path: path.to_path_buf(),
            size: w_u32,
            mtime_ns,
            hash: 0xB715_5003 ^ (r as u64),
        },
        width: w_u32,
        height: h_u32,
        pixels: Arc::from(a),
    }))
}
