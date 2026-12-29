// SPDX-License-Identifier: MPL-2.0
//! Standalone Wayland greetd login screen running on KitWM.

use std::error::Error;
use std::process::Command;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use configure_system::look::LookConfig;
use glint::icons::IconAsset;
use glint::render::{RenderOutcome, Renderer, SurfaceTarget};
use glint::theme::ThemePalette;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler, BTN_LEFT},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface},
    Connection, Proxy, QueueHandle,
};

mod greeter;
use greeter::{discovery, ipc, shared, sync, ui};

use discovery::{discover_sessions, discover_users, read_caps_lock, save_last_user};
use ipc::{GreetdCommand, GreetdEvent, GreetdWorker};
use shared::GreeterPhase;
use sync::{build_vignette_asset, load_avatar_asset, load_synced_look, load_wallpaper_asset};
use ui::{build_greeter_layers, GreeterState, GreeterTarget};

const HELP: &str = "\
bwliss-greeter — animated greetd login screen for KitWM

usage:
  bwliss-greeter             connect to $GREETD_SOCK (falls back to preview)
  bwliss-greeter --preview   run in interactive preview mode without greetd
  bwliss-greeter --version   print the version
  bwliss-greeter --help      show this help
";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn raw_handles(
    conn: &Connection,
    surface: &wl_surface::WlSurface,
) -> (RawDisplayHandle, RawWindowHandle) {
    let display = conn.backend().display_ptr();
    let surface_ptr = surface.id().as_ptr();
    let display_handle = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
        NonNull::new(display.cast()).expect("non-null wl_display"),
    ));
    let window_handle = RawWindowHandle::Wayland(WaylandWindowHandle::new(
        NonNull::new(surface_ptr.cast()).expect("non-null wl_surface"),
    ));
    (display_handle, window_handle)
}

fn main() -> Result<(), Box<dyn Error>> {
    glint::motion::set_active_style(glint::motion::read_prefs_animation_style());
    run_cli()
}

pub fn run_cli() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut force_preview = false;
    let mut render_png: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(());
            }
            "--version" | "-V" => {
                println!("bwliss-greeter {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--preview" => force_preview = true,
            "--render-png" => {
                i += 1;
                let Some(path) = args.get(i) else {
                    return Err("--render-png requires an output path".into());
                };
                render_png = Some(path.clone());
            }
            other => return Err(format!("unknown argument `{other}` (try --help)").into()),
        }
        i += 1;
    }
    if let Some(out_path) = render_png {
        return render_snapshot_png(&out_path);
    }
    run_greeter(force_preview)
}

fn render_snapshot_png(out_path: &str) -> Result<(), Box<dyn Error>> {
    let mut renderer = Renderer::new_embedded()?;
    renderer.set_font_family("Allo Variable");
    let users = discover_users();
    let sessions = discover_sessions();
    let initial_user = users.first().map(|u| u.username.as_str()).unwrap_or("user");
    let synced = load_synced_look(initial_user);
    let wallpaper = synced
        .wallpaper_path
        .as_deref()
        .and_then(|p| load_wallpaper_asset(p, synced.theme.surface, synced.blur_radius));
    let avatar = synced.avatar_path.as_deref().and_then(load_avatar_asset);
    let fallback_bg = build_vignette_asset(synced.theme.surface, synced.theme.primary);
    let mut state = GreeterState::new(
        users,
        sessions,
        0,
        true,
        synced.clock_24h,
        synced.blur_radius,
        synced.glass_alpha,
    );
    state.bg_enter_spring.value = 1.0;
    state.shapes_enter_spring.value = 1.0;
    state.clock_enter_spring.value = 1.0;
    state.minute_enter_spring.value = 1.0;
    state.meta_enter_spring.value = 1.0;
    state.card_enter_spring.value = 1.0;
    state.avatar_enter_spring.value = 1.0;
    state.chrome_enter_spring.value = 1.0;
    state.power_enter_spring.value = 1.0;
    state.session_menu_open = true;
    state.session_menu_spring.value = 1.0;
    state.field.insert_text("secret123");
    state.field.sync_beads(0);
    state.field.reset_caret_blink(0);
    let out = build_greeter_layers(
        &state,
        &synced.theme,
        &synced.look,
        1280.0,
        720.0,
        1200,
        wallpaper,
        avatar.as_ref(),
        &fallback_bg,
    );
    let refs: Vec<&_> = out.layers.iter().collect();
    let frost_refs: Vec<(usize, f32, &[glint::render::BlurClip])> = out
        .frost_groups
        .iter()
        .map(|(i, r, c)| (*i, *r, c.as_slice()))
        .collect();
    let img = renderer.render_layers_with_frost_to_image(&refs, &frost_refs, 1280, 720)?;
    img.save_png(out_path)?;
    eprintln!("bwliss-greeter: rendered snapshot to {out_path}");
    Ok(())
}

pub fn run_greeter(force_preview: bool) -> Result<(), Box<dyn Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init::<GreeterApp>(&conn)?;
    let qh = event_queue.handle();

    let compositor = CompositorState::bind(&globals, &qh)?;
    let layer_shell = LayerShell::bind(&globals, &qh)?;
    let seat_state = SeatState::new(&globals, &qh);
    let output_state = OutputState::new(&globals, &qh);
    let registry_state = RegistryState::new(&globals);

    let mut renderer = Renderer::new_embedded()?;
    renderer.set_font_family("Allo Variable");

    let users = discover_users();
    let sessions = discover_sessions();
    let initial_user = users.first().map(|u| u.username.as_str()).unwrap_or("user");
    let synced = load_synced_look(initial_user);
    if let Some(theme_name) = synced.cursor_theme.as_deref() {
        std::env::set_var("XCURSOR_THEME", theme_name);
    }
    if let Some(sz) = synced.cursor_size {
        std::env::set_var("XCURSOR_SIZE", sz.to_string());
    }
    let wallpaper = synced
        .wallpaper_path
        .as_deref()
        .and_then(|p| load_wallpaper_asset(p, synced.theme.surface, synced.blur_radius));
    let avatar = synced.avatar_path.as_deref().and_then(load_avatar_asset);
    match (&synced.wallpaper_path, &wallpaper) {
        (Some(p), Some(w)) => eprintln!("bwliss-greeter: loaded wallpaper {} ({}x{})", p.display(), w.width, w.height),
        (Some(p), None) => eprintln!("bwliss-greeter: failed to decode wallpaper {}", p.display()),
        (None, _) => eprintln!("bwliss-greeter: no wallpaper path found, using dithered fallback"),
    }
    let vignette = build_vignette_asset(synced.theme.surface, synced.theme.primary);

    let start_ms = now_ms();
    let preview = force_preview || std::env::var_os("GREETD_SOCK").is_none();
    let mut state = GreeterState::new(
        users,
        sessions,
        start_ms,
        preview,
        synced.clock_24h,
        synced.blur_radius,
        synced.glass_alpha,
    );
    state.caps_lock = read_caps_lock();

    let worker = GreetdWorker::connect_or_preview(force_preview);
    let first_username = state.active_user().username;
    worker.send(GreetdCommand::CreateSession {
        username: first_username,
    });

    let wl_surface = compositor.create_surface(&qh);
    let layer = layer_shell.create_layer_surface(
        &qh,
        wl_surface,
        Layer::Overlay,
        Some("bwliss-greeter"),
        None,
    );
    layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
    layer.set_size(0, 0);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    layer.commit();

    let (display_handle, window_handle) = raw_handles(&conn, layer.wl_surface());
    let wgpu_surface = renderer.create_surface(display_handle, window_handle)?;
    let _ = renderer.ensure_adapter_for_surface(&wgpu_surface)?;
    let target = renderer.create_target(wgpu_surface, false, 1280, 720, 1.0)?;

    let mut event_loop: EventLoop<GreeterApp> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), event_queue)
        .insert(event_loop.handle())
        .map_err(|err| err.to_string())?;

    let now = Instant::now();
    let mut app = GreeterApp {
        conn,
        registry_state,
        seat_state,
        output_state,
        _compositor: compositor,
        _layer_shell: layer_shell,
        _layer: layer,
        target: Some(target),
        renderer,
        theme: synced.theme,
        look: synced.look,
        wallpaper,
        avatar,
        vignette,
        state,
        worker,
        keyboard: None,
        pointer: None,
        ctrl: false,
        shift: false,
        logical_w: 1280,
        logical_h: 720,
        scale: 1.0,
        configured: false,
        exiting: false,
        last_frame: now,
        caps_checked_at: now,
        session_pending_start: false,
    };

    while !app.exiting {
        app.poll_greetd();
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(app.last_frame)
            .as_secs_f32()
            .clamp(0.0, 0.05);
        app.last_frame = now;
        let ms = now_ms();
        app.state.tick(ms, dt);
        if now.saturating_duration_since(app.caps_checked_at) >= Duration::from_millis(250) {
            app.caps_checked_at = now;
            app.state.caps_lock = read_caps_lock();
        }

        if let Some(granted_at) = app.state.granted_at_ms {
            if app.state.leaving_at_ms.is_none() && ms.saturating_sub(granted_at) >= 560 {
                app.state.leaving_at_ms = Some(ms);
            }
        }
        if app.state.leaving_at_ms.is_some()
            && !app.session_pending_start
            && app.state.exit_progress(ms) >= 1.0
        {
            app.session_pending_start = true;
            let user = app.state.active_user().username;
            save_last_user(&user);
            let session = app.state.active_session().clone();
            app.worker.send(GreetdCommand::StartSession {
                cmd: session.exec,
                env: vec![
                    format!(
                        "XDG_SESSION_TYPE={}",
                        if session.wayland { "wayland" } else { "x11" }
                    ),
                    format!("XDG_CURRENT_DESKTOP={}", session.name),
                ],
            });
        }

        if app.configured {
            app.render(ms);
        }
        event_loop.dispatch(Some(Duration::from_millis(8)), &mut app)?;
    }

    Ok(())
}

struct GreeterApp {
    conn: Connection,
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    _compositor: CompositorState,
    _layer_shell: LayerShell,
    _layer: LayerSurface,
    target: Option<SurfaceTarget>,
    renderer: Renderer,
    theme: ThemePalette,
    look: LookConfig,
    wallpaper: Option<Arc<IconAsset>>,
    avatar: Option<Arc<IconAsset>>,
    vignette: Arc<IconAsset>,
    state: GreeterState,
    worker: GreetdWorker,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    ctrl: bool,
    shift: bool,
    logical_w: u32,
    logical_h: u32,
    scale: f64,
    configured: bool,
    exiting: bool,
    last_frame: Instant,
    caps_checked_at: Instant,
    session_pending_start: bool,
}

impl GreeterApp {
    fn poll_greetd(&mut self) {
        let ms = now_ms();
        while let Some(evt) = self.worker.poll() {
            match evt {
                GreetdEvent::SessionCreated => {}
                GreetdEvent::AuthPrompt { secret, message } => {
                    self.state.field.secret = secret;
                    let trimmed = message.trim().trim_end_matches(':').trim();
                    self.state.prompt = if trimmed.is_empty() {
                        "Password".to_owned()
                    } else {
                        trimmed.to_owned()
                    };
                    if self.state.phase == GreeterPhase::Checking {
                        self.state.phase = GreeterPhase::Prompting;
                    }
                }
                GreetdEvent::AuthInfo { message, is_error } => {
                    self.state.status_text = message;
                    if is_error {
                        self.state.phase = GreeterPhase::Error;
                    }
                }
                GreetdEvent::AuthSuccess => {
                    self.state.phase = GreeterPhase::Granted;
                    self.state.granted_at_ms = Some(ms);
                    self.state.session_menu_open = false;
                    self.state.status_text.clear();
                    self.state.avatar_pulse = 1.0;
                    self.state.avatar_spin_vel = 340.0;
                }
                GreetdEvent::AuthFailed { message } => {
                    self.state.phase = GreeterPhase::Failed;
                    self.state.status_text = message;
                    self.state.shake_started_ms = Some(ms);
                    self.state.field.clear();
                    self.state.field.reveal = false;
                    self.state.field.reset_caret_blink(ms);
                    self.state.avatar_pulse = 0.85;
                    let username = self.state.active_user().username;
                    self.worker.send(GreetdCommand::CreateSession { username });
                }
                GreetdEvent::Error { message } | GreetdEvent::Disconnected { message } => {
                    self.state.phase = GreeterPhase::Error;
                    self.state.status_text = message;
                    self.state.shake_started_ms = Some(ms);
                }
                GreetdEvent::SessionStarted => {
                    self.exiting = true;
                }
            }
        }
    }

    fn render(&mut self, ms: u64) {
        let out = build_greeter_layers(
            &self.state,
            &self.theme,
            &self.look,
            self.logical_w as f32,
            self.logical_h as f32,
            ms,
            self.wallpaper.clone(),
            self.avatar.as_ref(),
            &self.vignette,
        );
        self.state.last_layout = out.layout;
        let refs: Vec<&_> = out.layers.iter().collect();
        let frost_refs: Vec<(usize, f32, &[glint::render::BlurClip])> = out
            .frost_groups
            .iter()
            .map(|(i, r, c)| (*i, *r, c.as_slice()))
            .collect();
        if let Some(target) = self.target.as_mut() {
            if let Ok(RenderOutcome::Presented) =
                self.renderer.render_layers_with_frost(target, &refs, &frost_refs)
            {
                let _ = self.conn.flush();
            }
        }
    }

    fn submit_password(&mut self) {
        if !self.state.accepts_input() || self.state.field.is_empty() {
            return;
        }
        let response = self.state.field.text().to_owned();
        self.state.phase = GreeterPhase::Checking;
        self.state.status_text.clear();
        self.state.avatar_spin_vel = 150.0;
        self.worker.send(GreetdCommand::SubmitResponse {
            response: Some(response),
        });
    }

    fn switch_user(&mut self, idx: usize) {
        if idx >= self.state.users.len() || idx == self.state.selected_user {
            return;
        }
        let ms = now_ms();
        self.worker.send(GreetdCommand::CancelSession);
        self.state.select_user(idx, ms);
        let username = self.state.active_user().username;
        // Re-sync wallpaper, palette, and look prefs for the selected user.
        let synced = load_synced_look(&username);
        self.theme = synced.theme;
        self.look = synced.look;
        self.state.clock_24h = synced.clock_24h;
        self.state.blur_radius = synced.blur_radius;
        self.state.glass_alpha = synced.glass_alpha;
        self.wallpaper = synced
            .wallpaper_path
            .as_deref()
            .and_then(|p| load_wallpaper_asset(p, self.theme.surface, synced.blur_radius));
        self.avatar = synced.avatar_path.as_deref().and_then(load_avatar_asset);
        self.vignette = build_vignette_asset(self.theme.surface, self.theme.primary);
        self.worker.send(GreetdCommand::CreateSession { username });
    }
}

impl CompositorHandler for GreeterApp {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        self.scale = f64::from(new_factor.max(1));
        if let Some(target) = self.target.as_mut() {
            target.resize(self.renderer.device(), self.logical_w, self.logical_h, self.scale);
        }
    }
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for GreeterApp {
    fn output_state(&mut self) -> &mut OutputState { &mut self.output_state }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for GreeterApp {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exiting = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let (w, h) = configure.new_size;
        if w > 0 && h > 0 {
            self.logical_w = w;
            self.logical_h = h;
        }
        self.configured = true;
        if let Some(target) = self.target.as_mut() {
            target.resize(self.renderer.device(), self.logical_w, self.logical_h, self.scale);
        }
    }
}

impl SeatHandler for GreeterApp {
    fn seat_state(&mut self) -> &mut SeatState { &mut self.seat_state }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            if let Ok(kb) = self.seat_state.get_keyboard(qh, &seat, None) {
                self.keyboard = Some(kb);
            }
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            if let Ok(ptr) = self.seat_state.get_pointer(qh, &seat) {
                self.pointer = Some(ptr);
            }
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard {
            if let Some(kb) = self.keyboard.take() {
                kb.release();
            }
        }
        if cap == Capability::Pointer {
            if let Some(ptr) = self.pointer.take() {
                ptr.release();
            }
        }
    }
}

impl KeyboardHandler for GreeterApp {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}
    fn repeat_key(&mut self, conn: &Connection, qh: &QueueHandle<Self>, kb: &wl_keyboard::WlKeyboard, serial: u32, event: KeyEvent) {
        self.press_key(conn, qh, kb, serial, event);
    }

    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        let ms = now_ms();
        match event.keysym {
            Keysym::Escape => {
                if self.state.session_menu_open {
                    self.state.session_menu_open = false;
                } else if self.state.power_pending.take().is_some() {
                } else if self.state.preview {
                    self.exiting = true;
                } else {
                    self.state.field.clear();
                }
                return;
            }
            Keysym::Tab => {
                if self.state.users.len() > 1 {
                    let next = (self.state.selected_user + 1) % self.state.users.len();
                    self.switch_user(next);
                }
                return;
            }
            Keysym::Return | Keysym::KP_Enter => {
                self.submit_password();
                return;
            }
            Keysym::BackSpace => {
                if self.state.accepts_input() {
                    if self.ctrl {
                        self.state.field.delete_word_left();
                    } else {
                        self.state.field.backspace();
                    }
                    self.state.kick_typing();
                    self.state.field.reset_caret_blink(ms);
                }
                return;
            }
            Keysym::Delete => {
                if self.state.accepts_input() {
                    self.state.field.delete();
                    self.state.field.reset_caret_blink(ms);
                }
                return;
            }
            Keysym::Left => {
                if self.ctrl {
                    self.state.field.move_word_left(self.shift);
                } else {
                    self.state.field.move_left(self.shift);
                }
                self.state.field.reset_caret_blink(ms);
                return;
            }
            Keysym::Right => {
                if self.ctrl {
                    self.state.field.move_word_right(self.shift);
                } else {
                    self.state.field.move_right(self.shift);
                }
                self.state.field.reset_caret_blink(ms);
                return;
            }
            Keysym::Home => {
                self.state.field.move_home(self.shift);
                return;
            }
            Keysym::End => {
                self.state.field.move_end(self.shift);
                return;
            }
            Keysym::a | Keysym::A if self.ctrl => {
                self.state.field.select_all();
                return;
            }
            _ => {}
        }
        if !self.ctrl && self.state.accepts_input() {
            if let Some(text) = event.utf8.as_deref() {
                if self.state.field.insert_text(text) {
                    if self.state.bad() {
                        self.state.phase = GreeterPhase::Prompting;
                        self.state.status_text.clear();
                    }
                    self.state.kick_typing();
                    self.state.field.reset_caret_blink(ms);
                }
            }
        }
    }

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, modifiers: Modifiers, _: RawModifiers, _: u32) {
        self.ctrl = modifiers.ctrl;
        self.shift = modifiers.shift;
    }
}

impl PointerHandler for GreeterApp {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        let ms = now_ms();
        let hw = (self.logical_w as f32 * 0.5).max(1.0);
        let hh = (self.logical_h as f32 * 0.5).max(1.0);
        for ev in events {
            let (x, y) = (ev.position.0 as f32, ev.position.1 as f32);
            let target = self.state.last_layout.hit(x, y);
            match ev.kind {
                PointerEventKind::Motion { .. } | PointerEventKind::Enter { .. } => {
                    self.state.hover = Some(target);
                    self.state.pointer_x = ((x - hw) / hw).clamp(-1.0, 1.0);
                    self.state.pointer_y = ((y - hh) / hh).clamp(-1.0, 1.0);
                }
                PointerEventKind::Leave { .. } => {
                    self.state.hover = None;
                    self.state.pointer_x = 0.0;
                    self.state.pointer_y = 0.0;
                }
                PointerEventKind::Press { button: BTN_LEFT, .. } => match target {
                    GreeterTarget::Submit => self.submit_password(),
                    GreeterTarget::ToggleReveal => {
                        self.state.field.reveal = !self.state.field.reveal;
                    }
                    GreeterTarget::User(idx) => self.switch_user(idx),
                    GreeterTarget::SessionPill => {
                        self.state.session_menu_open = !self.state.session_menu_open;
                    }
                    GreeterTarget::SessionItem(idx) => {
                        self.state.selected_session = idx;
                        self.state.session_menu_open = false;
                    }
                    GreeterTarget::Power(action) => {
                        self.state.power_pending = Some(action);
                        self.state.power_pending_ms = ms;
                    }
                    GreeterTarget::PowerConfirm => {
                        if let Some(action) = self.state.power_pending.take() {
                            if !self.state.preview {
                                let argv = action.command();
                                let _ = Command::new(argv[0]).args(&argv[1..]).spawn();
                            }
                        }
                    }
                    _ => {
                        self.state.session_menu_open = false;
                        self.state.power_pending = None;
                    }
                },
                _ => {}
            }
        }
    }
}

delegate_registry!(GreeterApp);

impl ProvidesRegistryState for GreeterApp {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(GreeterApp);
