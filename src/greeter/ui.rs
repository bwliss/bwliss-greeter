// SPDX-License-Identifier: MPL-2.0
//! Lively animated greetd login scene with frosted glass blur, vignetted wallpaper, and springs.

use std::f32::consts::PI;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use configure_system::look::LookConfig;
use glint::auth_field::{
    draw_auth_field, draw_glyph, elide_to_width, AuthFieldColors, AuthFieldSpec, AuthFieldSubmit,
    LockField,
};
use glint::auth_widgets::{
    draw_ambient_shapes, draw_auth_avatar, draw_auth_session_pill, draw_auth_status_chip,
    draw_auth_user_chip, AmbientShapeConfig, AuthAvatarSpec, AuthSessionPillSpec,
    AuthStatusChipSpec, AuthUserChipSpec,
};
use glint::icons::IconAsset;
use glint::render::{
    line_height, text_vcenter, with_alpha, BlurClip, FontFamily, Rect, Rgba, Scene, TextAnchor,
};
use glint::shapes::MaterialShape;
use glint::theme::ThemePalette;

use super::discovery::SessionEntry;
use super::shared::{auth_field_metrics, clock_parts, measure_text, GreeterPhase, GreeterUser};

const POWER_ACTIONS: [GreeterPowerAction; 3] = [
    GreeterPowerAction::Suspend,
    GreeterPowerAction::Reboot,
    GreeterPowerAction::Shutdown,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GreeterPowerAction {
    Suspend,
    Reboot,
    Shutdown,
}

impl GreeterPowerAction {
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Suspend => "bedtime",
            Self::Reboot => "restart_alt",
            Self::Shutdown => "power_settings_new",
        }
    }

    pub const fn command(self) -> &'static [&'static str] {
        match self {
            Self::Suspend => &["systemctl", "suspend", "--no-wall"],
            Self::Reboot => &["systemctl", "reboot", "--no-wall"],
            Self::Shutdown => &["systemctl", "poweroff", "--no-wall"],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GreeterTarget {
    Backdrop,
    Card,
    Field,
    Submit,
    ToggleReveal,
    User(usize),
    SessionPill,
    SessionItem(usize),
    Power(GreeterPowerAction),
    PowerConfirm,
}

#[derive(Clone, Debug, Default)]
pub struct GreeterLayout {
    pub card: Rect,
    pub field: Rect,
    pub eye: Option<Rect>,
    pub submit: Option<Rect>,
    pub user_chips: Vec<(usize, Rect)>,
    pub session_pill: Rect,
    pub session_items: Vec<(usize, Rect)>,
    pub power_buttons: Vec<(GreeterPowerAction, Rect)>,
    pub power_confirm: Option<Rect>,
}

impl GreeterLayout {
    pub fn hit(&self, x: f32, y: f32) -> GreeterTarget {
        if let Some(confirm) = self.power_confirm {
            if confirm.contains(x, y) {
                return GreeterTarget::PowerConfirm;
            }
        }
        for &(action, rect) in &self.power_buttons {
            if rect.contains(x, y) {
                return GreeterTarget::Power(action);
            }
        }
        for &(idx, rect) in &self.session_items {
            if rect.contains(x, y) {
                return GreeterTarget::SessionItem(idx);
            }
        }
        if self.session_pill.contains(x, y) {
            return GreeterTarget::SessionPill;
        }
        for &(idx, rect) in &self.user_chips {
            if rect.contains(x, y) {
                return GreeterTarget::User(idx);
            }
        }
        if let Some(eye) = self.eye {
            if eye.contains(x, y) {
                return GreeterTarget::ToggleReveal;
            }
        }
        if let Some(submit) = self.submit {
            if submit.contains(x, y) {
                return GreeterTarget::Submit;
            }
        }
        if self.field.contains(x, y) {
            return GreeterTarget::Field;
        }
        if self.card.contains(x, y) {
            return GreeterTarget::Card;
        }
        GreeterTarget::Backdrop
    }
}

/// Simple critically/under-damped spring scalar for snappy UI motion.
#[derive(Clone, Copy, Debug)]
pub struct DynSpring {
    pub value: f32,
    pub velocity: f32,
}

impl DynSpring {
    pub fn new(value: f32) -> Self {
        Self { value, velocity: 0.0 }
    }

    pub fn step(&mut self, target: f32, stiffness: f32, damping: f32, dt: f32) {
        let dt = dt.clamp(0.0, 0.032);
        let style = glint::motion::active_style();
        let (stiffness, damping) = match style {
            glint::motion::AnimationStyle::Dynamic => (stiffness, damping),
            glint::motion::AnimationStyle::Regular => {
                let k = stiffness * 2.1;
                (k, 2.0 * k.sqrt())
            }
            glint::motion::AnimationStyle::Fluent => {
                let k = stiffness * 1.15;
                (k, 2.0 * 0.96 * k.sqrt())
            }
            glint::motion::AnimationStyle::Fluid => (stiffness, 2.0 * 0.82 * stiffness.sqrt()),
        };
        let force = (target - self.value) * stiffness;
        self.velocity += (force - self.velocity * damping) * dt;
        self.value += self.velocity * dt;
        if (target - self.value).abs() < 0.002 && self.velocity.abs() < 0.01 {
            self.value = target;
            self.velocity = 0.0;
        }
    }
}

pub struct GreeterState {
    pub users: Vec<GreeterUser>,
    pub selected_user: usize,
    pub sessions: Vec<SessionEntry>,
    pub selected_session: usize,
    pub session_menu_open: bool,
    pub session_menu_spring: DynSpring,
    pub power_morph_spring: DynSpring,
    pub user_pill_spring: DynSpring,
    pub bg_enter_spring: DynSpring,
    pub shapes_enter_spring: DynSpring,
    pub card_enter_spring: DynSpring,
    pub avatar_enter_spring: DynSpring,
    pub clock_enter_spring: DynSpring,
    pub minute_enter_spring: DynSpring,
    pub meta_enter_spring: DynSpring,
    pub chrome_enter_spring: DynSpring,
    pub power_enter_spring: DynSpring,
    pub field: LockField,
    pub phase: GreeterPhase,
    pub prompt: String,
    pub status_text: String,
    pub caps_lock: bool,
    pub hover: Option<GreeterTarget>,
    pub started_ms: u64,
    pub granted_at_ms: Option<u64>,
    pub leaving_at_ms: Option<u64>,
    pub shake_started_ms: Option<u64>,
    pub power_pending: Option<GreeterPowerAction>,
    pub power_pending_ms: u64,
    pub avatar_angle: f32,
    pub avatar_spin_vel: f32,
    pub avatar_pulse: f32,
    pub pointer_x: f32,
    pub pointer_y: f32,
    pub parallax_x: DynSpring,
    pub parallax_y: DynSpring,
    pub hover_session: DynSpring,
    pub preview: bool,
    pub clock_24h: bool,
    pub blur_radius: f32,
    pub glass_alpha: f32,
    pub utc_offset_secs: i32,
    pub last_layout: GreeterLayout,
}

impl GreeterState {
    pub fn new(
        users: Vec<GreeterUser>,
        sessions: Vec<SessionEntry>,
        now_ms: u64,
        preview: bool,
        clock_24h: bool,
        blur_radius: f32,
        glass_alpha: f32,
    ) -> Self {
        let mut field = LockField::default();
        field.reset_caret_blink(now_ms);
        Self {
            users,
            selected_user: 0,
            sessions,
            selected_session: 0,
            session_menu_open: false,
            session_menu_spring: DynSpring::new(0.0),
            power_morph_spring: DynSpring::new(0.0),
            user_pill_spring: DynSpring::new(0.0),
            bg_enter_spring: DynSpring::new(0.0),
            shapes_enter_spring: DynSpring::new(0.0),
            card_enter_spring: DynSpring::new(0.0),
            avatar_enter_spring: DynSpring::new(0.0),
            clock_enter_spring: DynSpring::new(0.0),
            minute_enter_spring: DynSpring::new(0.0),
            meta_enter_spring: DynSpring::new(0.0),
            chrome_enter_spring: DynSpring::new(0.0),
            power_enter_spring: DynSpring::new(0.0),
            field,
            phase: GreeterPhase::Prompting,
            prompt: "Password".to_owned(),
            status_text: if preview {
                "Type \"wrong\" to test shake".to_owned()
            } else {
                String::new()
            },
            caps_lock: false,
            hover: None,
            started_ms: now_ms,
            granted_at_ms: None,
            leaving_at_ms: None,
            shake_started_ms: None,
            power_pending: None,
            power_pending_ms: 0,
            avatar_angle: 0.0,
            avatar_spin_vel: 155.0,
            avatar_pulse: 0.72,
            pointer_x: 0.0,
            pointer_y: 0.0,
            parallax_x: DynSpring::new(0.0),
            parallax_y: DynSpring::new(0.0),
            hover_session: DynSpring::new(0.0),
            preview,
            clock_24h,
            blur_radius,
            glass_alpha,
            utc_offset_secs: local_utc_offset_secs(),
            last_layout: GreeterLayout::default(),
        }
    }

    pub fn active_user(&self) -> GreeterUser {
        self.users
            .get(self.selected_user)
            .cloned()
            .unwrap_or_else(|| GreeterUser::from_username("user"))
    }

    pub fn active_session(&self) -> &SessionEntry {
        &self.sessions[self.selected_session.min(self.sessions.len().saturating_sub(1))]
    }

    pub fn busy(&self) -> bool {
        self.phase == GreeterPhase::Checking
    }

    pub fn granted(&self) -> bool {
        self.phase == GreeterPhase::Granted
    }

    pub fn bad(&self) -> bool {
        matches!(self.phase, GreeterPhase::Failed | GreeterPhase::Error)
    }

    pub fn accepts_input(&self) -> bool {
        !self.busy() && !self.granted() && self.leaving_at_ms.is_none()
    }

    pub fn kick_typing(&mut self) {
        self.avatar_spin_vel = (self.avatar_spin_vel + 28.0).min(115.0);
        self.avatar_pulse = (self.avatar_pulse + 0.28).min(0.85);
    }

    pub fn select_user(&mut self, index: usize, now_ms: u64) {
        if index >= self.users.len() || index == self.selected_user || !self.accepts_input() {
            return;
        }
        self.selected_user = index;
        self.field.clear();
        self.field.reveal = false;
        self.field.reset_caret_blink(now_ms);
        self.phase = GreeterPhase::Prompting;
        self.status_text.clear();
        self.avatar_pulse = 1.0;
        self.avatar_spin_vel = 130.0;
        self.power_pending = None;
    }

    pub fn tick(&mut self, now_ms: u64, dt: f32) {
        self.field.sync_beads(now_ms);
        self.field.tick_caret(now_ms);

        let elapsed = now_ms.saturating_sub(self.started_ms) as f32 / 1000.0;
        self.bg_enter_spring.step(1.0, 95.0, 15.0, dt);
        self.shapes_enter_spring.step(1.0, 115.0, 14.5, dt);
        self.clock_enter_spring.step(1.0, 155.0, 15.5, dt);
        if elapsed >= 0.055 {
            self.minute_enter_spring.step(1.0, 165.0, 16.0, dt);
        }
        if elapsed >= 0.075 {
            self.card_enter_spring.step(1.0, 205.0, 15.5, dt);
        }
        if elapsed >= 0.115 {
            self.meta_enter_spring.step(1.0, 175.0, 16.5, dt);
            self.avatar_enter_spring.step(1.0, 235.0, 14.5, dt);
        }
        if elapsed >= 0.145 {
            self.chrome_enter_spring.step(1.0, 210.0, 16.5, dt);
        }
        if elapsed >= 0.195 {
            self.power_enter_spring.step(1.0, 210.0, 16.5, dt);
        }

        let menu_target = if self.session_menu_open { 1.0 } else { 0.0 };
        self.session_menu_spring.step(menu_target, 320.0, 23.0, dt);

        let power_target = if self.power_pending.is_some() { 1.0 } else { 0.0 };
        self.power_morph_spring.step(power_target, 280.0, 21.0, dt);

        self.user_pill_spring.step(self.selected_user as f32, 260.0, 22.0, dt);

        self.parallax_x.step(self.pointer_x, 55.0, 12.0, dt);
        self.parallax_y.step(self.pointer_y, 55.0, 12.0, dt);

        let sess_hover = if matches!(self.hover, Some(GreeterTarget::SessionPill)) {
            1.0
        } else {
            0.0
        };
        self.hover_session.step(sess_hover, 300.0, 22.0, dt);

        let base_rot = if self.granted() {
            210.0
        } else if self.busy() {
            110.0
        } else {
            10.0
        };
        self.avatar_spin_vel *= (-dt.max(0.0) * 4.2).exp();
        self.avatar_angle = (self.avatar_angle + dt.max(0.0) * (base_rot + self.avatar_spin_vel)) % 360.0;
        self.avatar_pulse = (self.avatar_pulse - dt.max(0.0) * 3.4).max(0.0);

        if self.power_pending.is_some() && now_ms.saturating_sub(self.power_pending_ms) > 4000 {
            self.power_pending = None;
        }
    }

    pub fn exit_progress(&self, now_ms: u64) -> f32 {
        let Some(since) = self.leaving_at_ms else {
            return 0.0;
        };
        let dur = (620.0 * glint::motion::active_style().duration_scale()).max(1.0);
        (now_ms.saturating_sub(since) as f32 / dur).clamp(0.0, 1.0)
    }

    pub fn granted_progress(&self, now_ms: u64) -> f32 {
        let Some(since) = self.granted_at_ms else {
            return 0.0;
        };
        let dur = (900.0 * glint::motion::active_style().duration_scale()).max(1.0);
        (now_ms.saturating_sub(since) as f32 / dur).clamp(0.0, 1.0)
    }
}

fn seg_ease_in(u: f32, start: f32, end: f32) -> f32 {
    let t = ((u - start) / (end - start).max(0.001)).clamp(0.0, 1.0);
    glint::motion::active_style().emphasized_accel_curve(t)
}

fn seg_ease_out(u: f32, start: f32, end: f32) -> f32 {
    let t = ((u - start) / (end - start).max(0.001)).clamp(0.0, 1.0);
    glint::motion::active_style().decel_curve(t)
}

fn seg_smooth(u: f32, start: f32, end: f32) -> f32 {
    let t = ((u - start) / (end - start).max(0.001)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn rgba(rgb: [u8; 3], alpha: f32) -> Rgba {
    [
        f32::from(rgb[0]) / 255.0,
        f32::from(rgb[1]) / 255.0,
        f32::from(rgb[2]) / 255.0,
        alpha.clamp(0.0, 1.0),
    ]
}

fn shake_offset(now_ms: u64, started_ms: Option<u64>) -> f32 {
    let Some(start) = started_ms else {
        return 0.0;
    };
    let elapsed = now_ms.saturating_sub(start) as f32 / 1000.0;
    if elapsed >= 0.48 {
        return 0.0;
    }
    let damp = (1.0 - elapsed / 0.48).powi(2);
    (elapsed * PI * 2.0 * 7.8).sin() * 15.0 * damp
}

fn local_utc_offset_secs() -> i32 {
    let mut t: libc::time_t = 0;
    unsafe {
        libc::time(&mut t);
        let mut tm = std::mem::zeroed::<libc::tm>();
        libc::localtime_r(&t, &mut tm);
        tm.tm_gmtoff as i32
    }
}

pub struct GreeterRenderOutput {
    pub layers: Vec<Scene>,
    pub frost_groups: Vec<(usize, f32, Vec<BlurClip>)>,
    pub layout: GreeterLayout,
}

/// Build the layered greeter scene with true opaque clipped frost passes behind every panel.
/// Material shapes stay crisp and unblurred outside every translucent surface.
pub fn build_greeter_layers(
    state: &GreeterState,
    theme: &ThemePalette,
    look: &LookConfig,
    width: f32,
    height: f32,
    now_ms: u64,
    wallpaper: Option<Arc<IconAsset>>,
    avatar: Option<&Arc<IconAsset>>,
    fallback_bg: &Arc<IconAsset>,
) -> GreeterRenderOutput {
    let mut bg = Scene::new(rgba(theme.surface, 1.0));
    let mut shapes_layer = Scene::new([0.0; 4]);
    let mut fg_storage = Scene::new([0.0; 4]);
    let mut menu_layer = Scene::new([0.0; 4]);
    let mut layers: Vec<Scene> = Vec::with_capacity(4);
    let mut base_frost_clips: Vec<BlurClip> = Vec::with_capacity(3);
    let mut frost_groups: Vec<(usize, f32, Vec<BlurClip>)> = Vec::with_capacity(2);
    let mut layout = GreeterLayout::default();

    let t_secs = now_ms.saturating_sub(state.started_ms) as f32 / 1000.0;
    let enter_bg = state.bg_enter_spring.value;
    let enter_shapes = state.shapes_enter_spring.value;
    let enter_clock = state.clock_enter_spring.value;
    let enter_minute = state.minute_enter_spring.value;
    let enter_meta = state.meta_enter_spring.value;
    let enter_card = state.card_enter_spring.value;
    let enter_avatar = state.avatar_enter_spring.value;
    let enter_chrome = state.chrome_enter_spring.value;
    let enter_power = state.power_enter_spring.value;

    let alpha_bg = enter_bg.clamp(0.0, 1.0);
    let alpha_shapes = enter_shapes.clamp(0.0, 1.0);
    let alpha_clock = enter_clock.clamp(0.0, 1.0);
    let alpha_minute = enter_minute.clamp(0.0, 1.0);
    let alpha_meta = enter_meta.clamp(0.0, 1.0);
    let alpha_card = enter_card.clamp(0.0, 1.0);
    let alpha_chrome = enter_chrome.clamp(0.0, 1.0);
    let alpha_power = enter_power.clamp(0.0, 1.0);

    let granted_u = state.granted_progress(now_ms);
    let exit_u = state.exit_progress(now_ms);
    let exit_chrome = seg_ease_in(exit_u, 0.0, 0.40);
    let exit_hour = seg_ease_in(exit_u, 0.06, 0.56);
    let exit_minute = seg_ease_in(exit_u, 0.11, 0.62);
    let exit_meta = seg_ease_in(exit_u, 0.14, 0.64);
    let exit_card = seg_ease_in(exit_u, 0.16, 0.78);
    let exit_shapes = seg_ease_out(exit_u, 0.12, 0.90);
    let exit_bg_zoom = seg_smooth(exit_u, 0.20, 1.0);
    let exit_curtain = seg_smooth(exit_u, 0.52, 1.0);
    let scene_alpha = (1.0 - exit_card).clamp(0.0, 1.0);

    let px = state.parallax_x.value;
    let py = state.parallax_y.value;

    // Layer 0: Pre-baked blurred + vignetted + dithered wallpaper with settle-in zoom and unlock push-through.
    let bg_asset = wallpaper.unwrap_or_else(|| Arc::clone(fallback_bg));
    let enter_zoom = (1.0 - enter_bg).max(0.0) * 0.08;
    let overscan = 1.06 + enter_zoom + exit_bg_zoom * 0.12;
    let dw = width * overscan;
    let dh = height * overscan;
    let dx = ((width - dw) * 0.5 - px * 14.0).round();
    let dy = ((height - dh) * 0.5 - py * 10.0).round();
    bg.image_rounded(dx, dy, dw, dh, 0.0, bg_asset, 1.0);
    bg.cover_crop_last_image();
    let enter_veil = (1.0 - alpha_bg).powi(2);
    if enter_veil > 0.002 {
        bg.round_rect(0.0, 0.0, width, height, 0.0, [0.0, 0.0, 0.0, enter_veil * 0.92]);
    }
    layers.push(bg);

    // Layer 1: Crisp, UNBLURRED Material 3 Expressive shapes blooming in on start and parting radially on unlock.
    let shapes_scale = 0.72 + enter_shapes * 0.28 + exit_shapes * 0.20;
    let shapes_spread = -(1.0 - enter_shapes).max(0.0) * 0.14 + exit_shapes * 0.34;
    let shapes_twist = -(1.0 - enter_shapes).max(0.0) * 24.0 + exit_shapes * 22.0;
    draw_ambient_shapes(
        &mut shapes_layer,
        width,
        height,
        theme,
        AmbientShapeConfig {
            time_secs: t_secs + granted_u * 0.65,
            alpha: (0.42 * alpha_shapes * (1.0 - exit_shapes)).clamp(0.0, 1.0),
            focus_dim: if state.granted() { 0.28 } else { 0.0 },
            scale: shapes_scale,
            spread: shapes_spread,
            rot_offset_deg: shapes_twist,
        },
    );
    layers.push(shapes_layer);

    let glass_blur = state.blur_radius.clamp(0.0, 44.0);
    let glass_fill_alpha = state.glass_alpha.clamp(0.14, 0.96);
    let fg = &mut fg_storage;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let clock = clock_parts(now_secs, state.utc_offset_secs, state.clock_24h);
    let user = state.active_user();

    let compact = width < 820.0;
    let margin = look.dp(if compact { 24.0 } else { 44.0 });

    // Top-right session switcher pill (frosted glass).
    let session = state.active_session();
    let sess_fs = look.fs(13.0).max(10.0);
    let sess_icon = look.dp(18.0);
    let sess_pad = look.dp(16.0);
    let sess_h = look.dp(42.0);
    let sess_label_w = measure_text(&session.name, sess_fs);
    let sess_w = (sess_pad * 2.0 + sess_icon * 2.0 + 18.0 + sess_label_w).max(look.dp(146.0));
    let sess_rect = Rect {
        x: (width - margin - sess_w + (1.0 - enter_chrome) * look.dp(18.0) + exit_chrome * look.dp(12.0)).round(),
        y: (margin - (1.0 - enter_chrome) * look.dp(26.0) - exit_chrome * look.dp(24.0) - state.hover_session.value * look.dp(1.5)).round(),
        w: sess_w.round(),
        h: sess_h.round(),
    };
    let chrome_alpha = (alpha_chrome * (1.0 - exit_chrome)).clamp(0.0, 1.0);
    layout.session_pill = sess_rect;
    let sess_r = look.pill(sess_h);
    if chrome_alpha > 0.01 {
        base_frost_clips.push(BlurClip {
            rect: [sess_rect.x, sess_rect.y, sess_rect.w, sess_rect.h],
            radius: sess_r,
            feather: 0.5,
        });
        draw_auth_session_pill(
            fg,
            theme,
            &AuthSessionPillSpec {
                rect: sess_rect,
                radius: sess_r,
                fill_alpha: glass_fill_alpha * chrome_alpha,
                icon: session.icon(),
                label: &session.name,
                open: state.session_menu_open,
                hover_t: state.hover_session.value.clamp(0.0, 1.0),
                font_size: sess_fs,
                icon_size: sess_icon,
                pad_x: sess_pad,
            },
        );
    }

    // Defer session dropdown menu to a top layer above the auth card with its own frost pass.
    let mut pending_menu: Option<(f32, f32, f32, f32, f32, f32)> = None;
    let mt = state.session_menu_spring.value;
    if mt > 0.01 && !state.sessions.is_empty() {
        let mt_alpha = mt.clamp(0.0, 1.0) * scene_alpha;
        let row_h = look.dp(40.0);
        let pad = look.dp(6.0);
        let widest = state
            .sessions
            .iter()
            .map(|s| measure_text(&s.name, sess_fs))
            .fold(0.0f32, f32::max);
        let menu_w = (widest + look.dp(68.0)).max(sess_w).max(look.dp(228.0)).min(width - margin * 2.0);
        let menu_h = pad * 2.0 + row_h * state.sessions.len() as f32;
        let menu_x = (sess_rect.right() - menu_w).round();
        let menu_y = (sess_rect.bottom() + look.dp(8.0) - (1.0 - mt) * look.dp(14.0)).round();
        let menu_r = look.rad(20.0);
        pending_menu = Some((menu_x, menu_y, menu_w, menu_h, menu_r, mt_alpha));
    }

    // Left hero clock & greeting with staggered entrance and leftward departure.
    let unit = (height * 0.21).clamp(98.0, 192.0);
    let clock_x = ((if compact { width * 0.5 } else { margin + look.dp(14.0) }) + px * 5.0).round();
    let clock_top = ((if compact {
        margin + look.dp(42.0)
    } else {
        (height - unit * 1.95) * 0.5 - look.dp(14.0)
    }) + py * 4.0)
        .round();
    let anchor = if compact { TextAnchor::Center } else { TextAnchor::Start };
    let hour_alpha = (alpha_clock * (1.0 - exit_hour)).clamp(0.0, 1.0);
    let min_alpha = (alpha_minute * (1.0 - exit_minute)).clamp(0.0, 1.0);
    let meta_alpha = (alpha_meta * (1.0 - exit_meta)).clamp(0.0, 1.0);
    fg.text_anchored(
        (clock_x - (1.0 - enter_clock) * look.dp(16.0) - exit_hour * look.dp(44.0)).round(),
        text_vcenter((clock_top + unit * 0.42 - (1.0 - enter_clock) * look.dp(34.0) - exit_hour * look.dp(10.0)).round(), unit),
        &clock.hour,
        unit,
        560,
        rgba(theme.on_surface, 0.94 * hour_alpha),
        FontFamily::Display,
        anchor,
    );
    fg.text_anchored(
        (clock_x - (1.0 - enter_minute) * look.dp(10.0) - exit_minute * look.dp(30.0)).round(),
        text_vcenter((clock_top + unit * 1.24 + (1.0 - enter_minute) * look.dp(28.0) - exit_minute * look.dp(6.0)).round(), unit),
        &clock.minute,
        unit,
        560,
        rgba(theme.primary, min_alpha),
        FontFamily::Display,
        anchor,
    );
    let date_fs = look.fs(22.0).max(14.0);
    let greet_fs = look.fs(15.0).max(11.0);
    let meta_y = (clock_top + unit * 1.72 + (1.0 - enter_meta) * look.dp(18.0)).round();
    let meta_x = (clock_x - exit_meta * look.dp(22.0)).round();
    fg.text_anchored(
        meta_x,
        meta_y,
        &clock.date,
        date_fs,
        520,
        rgba(theme.on_surface, 0.92 * meta_alpha),
        FontFamily::Sans,
        anchor,
    );
    fg.text_anchored(
        meta_x,
        meta_y + line_height(date_fs) + look.dp(4.0),
        format!("{}, {}", clock.greeting, user.first_name()),
        greet_fs,
        420,
        rgba(theme.on_surface_variant, 0.86 * meta_alpha),
        FontFamily::Sans,
        anchor,
    );

    let card_scale = (0.92 + enter_card * 0.08 + exit_card * 0.08).clamp(0.85, 1.15);
    let base_card_w = look.dp(380.0).min(width - margin * 2.0);
    let base_pad = look.dp(26.0);
    let base_avatar = look.dp(90.0);
    let field_h = look.dp(56.0);
    let name_fs = look.fs(22.0).max(15.0);
    let user_fs = look.fs(12.5).max(9.5);
    let status_fs = look.fs(12.0).max(9.5);
    let good = state.granted();
    let show_status = !state.status_text.is_empty() || state.busy() || good || state.caps_lock;
    let status_h = if show_status { look.dp(22.0) } else { 0.0 };
    let has_multi_users = state.users.len() > 1;
    let chips_h = if has_multi_users { look.dp(42.0) } else { 0.0 };
    let base_card_h = base_pad * 2.0
        + base_avatar
        + look.dp(16.0)
        + line_height(name_fs)
        + look.dp(4.0)
        + line_height(user_fs)
        + look.dp(20.0)
        + field_h
        + if show_status { look.dp(14.0) + status_h } else { 0.0 }
        + if has_multi_users { look.dp(16.0) + chips_h } else { 0.0 };
    let base_card_x = ((if compact {
        (width - base_card_w) * 0.5
    } else {
        (width - margin - base_card_w).max(clock_x + unit * 1.45)
    }) + px * 8.0)
        .round();
    let base_card_y = ((height - base_card_h) * 0.5
        + if compact { look.dp(100.0) } else { 0.0 }
        + (1.0 - enter_card) * look.dp(48.0)
        - exit_card * look.dp(18.0)
        + py * 6.0)
        .round();
    let card_w = (base_card_w * card_scale).round();
    let card_h = (base_card_h * card_scale).round();
    let card_x = (base_card_x + (base_card_w - card_w) * 0.5).round();
    let card_y = (base_card_y + (base_card_h - card_h) * 0.5).round();
    let pad = base_pad;
    let avatar_size = base_avatar * (0.72 + enter_avatar * 0.28 + if good { seg_ease_out(granted_u, 0.0, 0.55) * 0.11 } else { 0.0 });
    let card_rect = Rect { x: card_x, y: card_y, w: card_w, h: card_h };
    layout.card = card_rect;

    let card_radius = look.rad(28.0);
    let card_alpha = (alpha_card * scene_alpha).clamp(0.0, 1.0);
    if card_alpha > 0.01 {
        base_frost_clips.push(BlurClip {
            rect: [card_rect.x, card_rect.y, card_rect.w, card_rect.h],
            radius: card_radius,
            feather: 0.6,
        });
        fg.outlined_round_rect(
            card_rect.x,
            card_rect.y,
            card_rect.w,
            card_rect.h,
            card_radius,
            1.0,
            rgba(theme.surface_container, glass_fill_alpha * card_alpha),
            rgba(theme.on_surface, 0.14 * card_alpha),
        );
    }

    let bad = state.bad();
    let ring_color = if good {
        rgba(theme.tertiary, card_alpha)
    } else if bad {
        rgba(theme.error, card_alpha)
    } else {
        rgba(theme.primary, 0.78 * card_alpha)
    };
    let avatar_cx = card_rect.cx().round();
    let avatar_cy = (base_card_y + pad + base_avatar * 0.5).round();
    if good {
        // Two staggered expanding Material ripple rings radiating out from the avatar on unlock.
        for (delay, span, stroke_w, color_rgb, peak_a) in [
            (0.00f32, 0.62f32, 2.5f32, theme.tertiary, 0.68f32),
            (0.11f32, 0.76f32, 1.8f32, theme.primary, 0.45f32),
        ] {
            let p = seg_ease_out(granted_u, delay, delay + span);
            if p > 0.001 && p < 0.999 {
                let ring_d = base_avatar * (1.05 + p * 1.95);
                let ring_a = (1.0 - p).powf(1.45) * peak_a * (1.0 - exit_card * 0.65);
                fg.outlined_round_rect(
                    avatar_cx - ring_d * 0.5,
                    avatar_cy - ring_d * 0.5,
                    ring_d,
                    ring_d,
                    ring_d * 0.5,
                    stroke_w,
                    [0.0; 4],
                    rgba(color_rgb, ring_a),
                );
            }
        }
        let burst_p = seg_ease_out(granted_u, 0.0, 0.60);
        if burst_p > 0.001 && burst_p < 0.999 {
            let burst_s = base_avatar * (1.10 + burst_p * 1.45);
            let burst_a = (1.0 - burst_p).powi(2) * 0.24;
            fg.material_shape_rotated(
                avatar_cx - burst_s * 0.5,
                avatar_cy - burst_s * 0.5,
                burst_s,
                burst_s,
                MaterialShape::Cookie12Sided,
                state.avatar_angle * 0.65 + burst_p * 32.0,
                rgba(theme.tertiary, burst_a),
            );
        }
    }
    let breathe = 0.03 * (t_secs * 1.9).sin();
    draw_auth_avatar(
        fg,
        &AuthAvatarSpec {
            cx: avatar_cx,
            cy: avatar_cy,
            size: avatar_size,
            initials: &user.initials,
            image: avatar,
            font_size: look.fs(28.0).max(18.0),
            rotation_deg: state.avatar_angle,
            ring_alpha: (if good || bad || state.busy() { 0.92 } else { 0.55 } + breathe) * card_alpha,
            ring_color,
            fill_color: rgba(theme.primary_container, card_alpha),
            text_color: rgba(theme.on_primary_container, card_alpha),
            shape: MaterialShape::Cookie12Sided,
            pulse: state.avatar_pulse,
        },
    );

    let mut cy = (base_card_y + pad + base_avatar + look.dp(16.0) + (1.0 - enter_meta) * look.dp(10.0)).round();
    fg.text_anchored(
        card_rect.cx(),
        cy,
        elide_to_width(&user.display_name, base_card_w - pad * 2.0, name_fs),
        name_fs,
        560,
        rgba(theme.on_surface, card_alpha),
        FontFamily::Sans,
        TextAnchor::Center,
    );
    cy += line_height(name_fs) + look.dp(4.0);
    fg.text_anchored(
        card_rect.cx(),
        cy,
        format!("@{}", user.username),
        user_fs,
        450,
        rgba(theme.on_surface_variant, 0.80 * card_alpha),
        FontFamily::Sans,
        TextAnchor::Center,
    );
    cy += line_height(user_fs) + look.dp(20.0);

    let shake_x = shake_offset(now_ms, state.shake_started_ms);
    let pill = Rect {
        x: (base_card_x + pad + shake_x).round(),
        y: cy.round(),
        w: (base_card_w - pad * 2.0).round(),
        h: field_h.round(),
    };
    let eye_visible = state.field.secret && !state.field.is_empty() && !state.busy() && state.accepts_input();
    let colors = AuthFieldColors {
        accent: rgba(theme.primary, card_alpha),
        on_accent: rgba(theme.on_primary, card_alpha),
        success: rgba(theme.tertiary, card_alpha),
        on_success: rgba(theme.on_tertiary, card_alpha),
        error: rgba(theme.error, card_alpha),
        text: rgba(theme.on_surface, card_alpha),
        subtext: rgba(theme.on_surface_variant, card_alpha),
        surface_highest: rgba(theme.surface_container_highest, 0.72 * card_alpha),
        outline: rgba(theme.outline, 0.55 * card_alpha),
    };
    let spec = AuthFieldSpec {
        field: &state.field,
        now_ms,
        placeholder: if state.prompt.is_empty() { "Password" } else { &state.prompt },
        leading_glyph: if good { "lock_open" } else { "lock" },
        focused: true,
        good,
        bad,
        busy: state.busy(),
        show_placeholder: !state.busy(),
        eye: eye_visible.then_some(state.field.reveal),
        submit: Some(AuthFieldSubmit {
            can_submit: !state.field.is_empty() && state.accepts_input(),
        }),
        metrics: auth_field_metrics(look),
        measure: &measure_text,
        good_since_ms: state.granted_at_ms,
        success_text: "Welcome back",
    };
    let field_layout = draw_auth_field(fg, pill, &spec, &colors, theme);
    layout.field = field_layout.pill;
    layout.eye = field_layout.eye;
    layout.submit = field_layout.submit;

    cy += field_h + look.dp(14.0);
    let mut status_right = card_rect.right() - pad;
    if state.caps_lock {
        let chip_w = look.dp(82.0);
        let chip_h = look.dp(22.0);
        let chip = Rect { x: status_right - chip_w, y: cy, w: chip_w, h: chip_h };
        draw_auth_status_chip(
            fg,
            &AuthStatusChipSpec {
                rect: chip,
                icon: Some("keyboard_capslock"),
                label: "Caps",
                fill: rgba(theme.tertiary, 0.20 * card_alpha),
                ink: rgba(theme.tertiary, card_alpha),
                font_size: look.fs(11.0).max(8.5),
                icon_size: look.dp(14.0),
                pad_x: look.dp(9.0),
            },
        );
        status_right = chip.x - look.dp(8.0);
    }
    if !state.status_text.is_empty() || state.busy() || good {
        let msg = if good {
            "Starting session…"
        } else if state.busy() {
            "Signing in…"
        } else {
            &state.status_text
        };
        let color = if bad {
            rgba(theme.error, card_alpha)
        } else if good {
            rgba(theme.tertiary, card_alpha)
        } else {
            rgba(theme.on_surface_variant, 0.85 * card_alpha)
        };
        fg.text(
            card_rect.x + pad,
            text_vcenter(cy + look.dp(11.0), status_fs),
            elide_to_width(msg, (status_right - (card_rect.x + pad)).max(1.0), status_fs),
            status_fs,
            if bad { 540 } else { 440 },
            color,
            FontFamily::Sans,
        );
    }

    if has_multi_users {
        cy += look.dp(22.0) + look.dp(18.0);
        let chip_fs = look.fs(12.5).max(9.5);
        let chip_pad = look.dp(10.0);
        let chip_av = look.dp(24.0);
        let gap = look.dp(8.0);
        let widths: Vec<f32> = state
            .users
            .iter()
            .map(|u| (chip_pad * 2.0 + chip_av + 8.0 + measure_text(&u.username, chip_fs)).min(base_card_w - pad * 2.0))
            .collect();
        let total: f32 = widths.iter().sum::<f32>() + gap * (widths.len().saturating_sub(1)) as f32;
        let mut ux = card_rect.cx() - total * 0.5;
        for (idx, (u, w)) in state.users.iter().zip(widths.iter()).enumerate() {
            let rect = Rect { x: ux, y: cy, w: *w, h: chips_h };
            draw_auth_user_chip(
                fg,
                theme,
                &AuthUserChipSpec {
                    rect,
                    initials: &u.initials,
                    label: &u.username,
                    selected: idx == state.selected_user,
                    hover_t: if state.hover == Some(GreeterTarget::User(idx)) { 1.0 } else { 0.0 },
                    font_size: chip_fs,
                    avatar_size: chip_av,
                    pad_x: chip_pad,
                },
            );
            layout.user_chips.push((idx, rect));
            ux += *w + gap;
        }
    }

    // Bottom-right frosted glass power bar with spring width morph into Confirm?
    let bar_h = look.dp(56.0);
    let btn_d = look.dp(44.0);
    let gap = look.dp(4.0);
    let bar_pad = look.dp(10.0);
    let bar_y = (height - margin - bar_h + (1.0 - enter_power) * look.dp(26.0) + exit_chrome * look.dp(28.0)).round();
    let normal_w = bar_pad * 2.0 + POWER_ACTIONS.len() as f32 * btn_d + (POWER_ACTIONS.len() - 1) as f32 * gap;
    let label = "Confirm?";
    let lfs = look.fs(13.5).max(10.0);
    let confirm_pill_w = measure_text(label, lfs) + look.dp(34.0);
    let confirm_bar_w = confirm_pill_w + bar_pad * 2.0;
    let pm = state.power_morph_spring.value;
    let bar_w = (normal_w + (confirm_bar_w - normal_w) * pm).max(bar_h).round();
    let bar_x = (width - margin - bar_w).round();
    let power_alpha = (alpha_power * (1.0 - exit_chrome)).clamp(0.0, 1.0);

    let bar_r = look.pill(bar_h);
    if power_alpha > 0.01 {
        base_frost_clips.push(BlurClip {
            rect: [bar_x, bar_y, bar_w, bar_h],
            radius: bar_r,
            feather: 0.5,
        });
        fg.outlined_round_rect(
            bar_x,
            bar_y,
            bar_w,
            bar_h,
            bar_r,
            1.0,
            rgba(theme.surface_container, glass_fill_alpha * power_alpha),
            rgba(theme.on_surface, 0.14 * power_alpha),
        );
    }
    if pm > 0.35 {
        let a = ((pm - 0.35) / 0.65).clamp(0.0, 1.0) * power_alpha;
        let pending = state.power_pending.unwrap_or(GreeterPowerAction::Shutdown);
        let pill = Rect {
            x: bar_x + bar_pad,
            y: bar_y + (bar_h - btn_d) * 0.5,
            w: (bar_w - bar_pad * 2.0).max(btn_d),
            h: btn_d,
        };
        let fill = if pending == GreeterPowerAction::Shutdown {
            rgba(theme.error, a)
        } else {
            rgba(theme.primary, a)
        };
        let ink = if pending == GreeterPowerAction::Shutdown {
            rgba(theme.on_error, a)
        } else {
            rgba(theme.on_primary, a)
        };
        fg.round_rect(pill.x, pill.y, pill.w, pill.h, pill.h * 0.5, fill);
        fg.text_anchored(
            pill.cx(),
            text_vcenter(pill.cy(), lfs),
            label,
            lfs,
            600,
            ink,
            FontFamily::Sans,
            TextAnchor::Center,
        );
        if state.power_pending.is_some() {
            layout.power_confirm = Some(pill);
        }
    } else {
        let a = (1.0 - pm / 0.35).clamp(0.0, 1.0) * power_alpha;
        for (i, action) in POWER_ACTIONS.iter().enumerate() {
            let rect = Rect {
                x: bar_x + bar_pad + i as f32 * (btn_d + gap),
                y: bar_y + (bar_h - btn_d) * 0.5,
                w: btn_d,
                h: btn_d,
            };
            let hovered = state.hover == Some(GreeterTarget::Power(*action));
            if hovered {
                fg.round_rect(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    rect.h * 0.5,
                    with_alpha(rgba(theme.on_surface, 1.0), 0.14 * a),
                );
            }
            let ic = if *action == GreeterPowerAction::Shutdown {
                rgba(theme.error, 0.92 * a)
            } else {
                rgba(theme.on_surface_variant, a)
            };
            draw_glyph(fg, rect.cx(), rect.cy(), action.icon(), look.dp(20.0), ic);
            layout.power_buttons.push((*action, rect));
        }
    }

    // Smooth surface curtain in its own top layer so it also covers the avatar image on unlock.
    frost_groups.push((2, glass_blur, base_frost_clips));
    layers.push(fg_storage);

    // Top layer (index 3): session dropdown menu with its own TRUE frost pass blurring wallpaper + shapes + card.
    if let Some((menu_x, menu_y, menu_w, menu_h, menu_r, mt_alpha)) = pending_menu {
        frost_groups.push((
            3,
            glass_blur * 1.15,
            vec![BlurClip {
                rect: [menu_x, menu_y, menu_w, menu_h],
                radius: menu_r,
                feather: 0.5,
            }],
        ));
        let row_h = look.dp(40.0);
        let pad = look.dp(6.0);
        menu_layer.outlined_round_rect(
            menu_x,
            menu_y,
            menu_w,
            menu_h,
            menu_r,
            1.0,
            rgba(theme.surface_container, glass_fill_alpha * mt_alpha),
            rgba(theme.on_surface, 0.16 * mt_alpha),
        );
        for (idx, item) in state.sessions.iter().enumerate() {
            let row = Rect {
                x: menu_x + pad,
                y: menu_y + pad + idx as f32 * row_h,
                w: menu_w - pad * 2.0,
                h: row_h,
            };
            let selected = idx == state.selected_session;
            let hovered = state.hover == Some(GreeterTarget::SessionItem(idx));
            if selected || hovered {
                menu_layer.round_rect(
                    row.x,
                    row.y,
                    row.w,
                    row.h,
                    look.rad(13.0),
                    if selected {
                        rgba(theme.primary_container, 0.92 * mt_alpha)
                    } else {
                        rgba(theme.on_surface, 0.10 * mt_alpha)
                    },
                );
            }
            let ic = if selected {
                rgba(theme.on_primary_container, mt_alpha)
            } else {
                rgba(theme.on_surface_variant, mt_alpha)
            };
            draw_glyph(&mut menu_layer, row.x + look.dp(18.0), row.cy(), item.icon(), look.dp(18.0), ic);
            menu_layer.text(
                row.x + look.dp(36.0),
                text_vcenter(row.cy(), sess_fs),
                elide_to_width(&item.name, row.w - look.dp(48.0), sess_fs),
                sess_fs,
                if selected { 600 } else { 500 },
                if selected {
                    rgba(theme.on_primary_container, mt_alpha)
                } else {
                    rgba(theme.on_surface, mt_alpha)
                },
                FontFamily::Sans,
            );
            if state.session_menu_open {
                layout.session_items.push((idx, row));
            }
        }
        layers.push(menu_layer);
    }

    if exit_curtain > 0.002 {
        let mut curtain = Scene::new([0.0; 4]);
        curtain.round_rect(0.0, 0.0, width, height, 0.0, [0.0, 0.0, 0.0, exit_curtain]);
        layers.push(curtain);
    }

    GreeterRenderOutput {
        layers,
        frost_groups,
        layout,
    }
}
