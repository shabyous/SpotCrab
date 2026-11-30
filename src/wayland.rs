//! Wayland frontend: a wlr-layer-shell overlay surface, software rendered.

use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use resvg::tiny_skia::Pixmap;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{self, EventLoop, LoopHandle},
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{cursor_shape::CursorShapeManager, PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::{registry_queue_init, GlobalList},
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::wp::{
    cursor_shape::v1::client::{wp_cursor_shape_device_v1::Shape, wp_cursor_shape_device_v1::WpCursorShapeDeviceV1},
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
};

use crate::icons::Icons;
use crate::keys::Mods;
use crate::modes::{Platform, WindowInfo};
use crate::render::{Hits, Renderer};
use crate::text::{FontSpec, Text};
use crate::theme::Theme;
use crate::ui::{Outcome, Ui};

struct Toplevel {
    handle: ZwlrForeignToplevelHandleV1,
    title: String,
    app_id: String,
    activated: bool,
    minimized: bool,
    fullscreen: bool,
    ready: bool,
    closed: bool,
}

struct WlPlatform<'a> {
    tops: &'a [Toplevel],
    supported: bool,
}

impl Platform for WlPlatform<'_> {
    fn windows(&mut self) -> Vec<WindowInfo> {
        self.tops
            .iter()
            .filter(|t| t.ready && !t.closed)
            .map(|t| WindowInfo {
                id: t.handle.id().protocol_id() as u64,
                title: t.title.clone(),
                app_id: t.app_id.clone(),
                activated: t.activated,
            })
            .collect()
    }
    fn supports_windows(&self) -> bool {
        self.supported
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Loc {
    Center,
    NorthWest,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
}

fn parse_location(s: &str) -> Loc {
    match s.trim().to_ascii_lowercase().replace(['-', ' ', '_'], "").as_str() {
        "1" | "northwest" => Loc::NorthWest,
        "2" | "north" => Loc::North,
        "3" | "northeast" => Loc::NorthEast,
        "4" | "east" => Loc::East,
        "5" | "southeast" => Loc::SouthEast,
        "6" | "south" => Loc::South,
        "7" | "southwest" => Loc::SouthWest,
        "8" | "west" => Loc::West,
        _ => Loc::Center,
    }
}

pub struct App {
    registry: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    layer_shell: LayerShell,
    layer: Option<LayerSurface>,
    pool: Option<SlotPool>,
    viewporter: Option<WpViewporter>,
    viewport: Option<WpViewport>,
    frac_mgr: Option<WpFractionalScaleManagerV1>,
    frac: Option<WpFractionalScaleV1>,
    cursor_mgr: Option<CursorShapeManager>,
    cursor_dev: Option<WpCursorShapeDeviceV1>,
    toplevel_mgr: Option<ZwlrForeignToplevelManagerV1>,
    toplevels: Vec<Toplevel>,
    seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    loop_handle: LoopHandle<'static, App>,
    mods: Mods,

    pub ui: Ui,
    theme: Theme,
    text: Text,
    icons: Icons,
    base_font: FontSpec,

    configured: bool,
    size: (u32, u32),
    requested: (u32, u32),
    scale120: Option<u32>,
    int_scale: i32,
    dirty: bool,
    frame_pending: bool,
    pub exit: Option<i32>,
    hits: Hits,
    last_click: Option<(Instant, usize)>,
    pointer_pos: (f64, f64),
    output_size: (f32, f32),
    target_output: Option<wl_output::WlOutput>,
    loc: Loc,
    offset: (i32, i32),
    fullscreen: bool,
    focus_after_close: Option<u64>,
    first_frame_done: bool,
}

impl App {
    fn scale(&self) -> f32 {
        match self.scale120 {
            Some(s) => s as f32 / 120.0,
            None => self.int_scale.max(1) as f32,
        }
    }

    fn renderer(&mut self, scale: f32) -> Renderer<'_> {
        Renderer {
            theme: &self.theme,
            text: &mut self.text,
            icons: &mut self.icons,
            ui: &mut self.ui,
            scale,
            base_font: self.base_font.clone(),
            output: self.output_size,
        }
    }

    fn output_logical_size(&self, out: Option<&wl_output::WlOutput>) -> Option<(f32, f32)> {
        let o = match out {
            Some(o) => o.clone(),
            None => self.output_state.outputs().next()?,
        };
        let info = self.output_state.info(&o)?;
        if let Some((w, h)) = info.logical_size {
            return Some((w as f32, h as f32));
        }
        let m = info.modes.iter().find(|m| m.current)?;
        let s = info.scale_factor.max(1) as f32;
        Some((m.dimensions.0 as f32 / s, m.dimensions.1 as f32 / s))
    }

    /// Logical size the surface should have for the current content.
    fn desired_size(&mut self) -> (u32, u32) {
        if self.fullscreen {
            return (0, 0);
        }
        let s = self.scale();
        let mut r = self.renderer(s);
        let (_tree, w, h) = r.compute(None, None);
        ((w / s).round().max(1.0) as u32, (h / s).ceil().max(1.0) as u32)
    }

    fn apply_geometry(&mut self, w: u32, h: u32) {
        let Some(layer) = &self.layer else { return };
        if self.fullscreen {
            layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
            layer.set_size(0, 0);
            return;
        }
        let (xo, yo) = self.offset;
        let (ow, oh) = self.output_size;
        let (anchor, margin) = match self.loc {
            Loc::Center if xo == 0 && yo == 0 => (Anchor::empty(), (0, 0, 0, 0)),
            Loc::Center => {
                let left = ((ow - w as f32) / 2.0) as i32 + xo;
                let top = ((oh - h as f32) / 2.0) as i32 + yo;
                (Anchor::TOP | Anchor::LEFT, (top, 0, 0, left))
            }
            Loc::NorthWest => (Anchor::TOP | Anchor::LEFT, (yo, 0, 0, xo)),
            Loc::North => (Anchor::TOP, (yo, 0, 0, xo)),
            Loc::NorthEast => (Anchor::TOP | Anchor::RIGHT, (yo, -xo, 0, 0)),
            Loc::East => (Anchor::RIGHT, (yo, -xo, 0, 0)),
            Loc::SouthEast => (Anchor::BOTTOM | Anchor::RIGHT, (0, -xo, -yo, 0)),
            Loc::South => (Anchor::BOTTOM, (0, 0, -yo, xo)),
            Loc::SouthWest => (Anchor::BOTTOM | Anchor::LEFT, (0, 0, -yo, xo)),
            Loc::West => (Anchor::LEFT, (yo, 0, 0, xo)),
        };
        layer.set_anchor(anchor);
        layer.set_margin(margin.0, margin.1, margin.2, margin.3);
        layer.set_size(w, h);
        self.requested = (w, h);
    }

    fn request_redraw(&mut self) {
        self.dirty = true;
    }

    fn draw(&mut self, qh: &QueueHandle<App>) {
        if !self.configured || self.layer.is_none() || self.exit.is_some() {
            return;
        }
        // Resize first if the content wants a different size.
        if !self.fullscreen {
            let want = self.desired_size();
            if want != self.size && want != self.requested {
                self.apply_geometry(want.0, want.1);
                if let Some(l) = &self.layer {
                    l.commit();
                }
                return; // wait for configure
            }
        }
        let s = self.scale();
        let (lw, lh) = self.size;
        let (pw, ph) = ((lw as f32 * s).round().max(1.0) as u32, (lh as f32 * s).round().max(1.0) as u32);
        let mut pix = match Pixmap::new(pw, ph) {
            Some(p) => p,
            None => return,
        };
        let hits = {
            let mut r = self.renderer(s);
            let (tree, _, _) = r.compute(Some(lw as f32), Some(lh as f32));
            r.paint(&mut pix, &tree)
        };
        self.hits = hits;

        let layer = self.layer.as_ref().unwrap();
        let surface = layer.wl_surface().clone();
        let stride = pw as i32 * 4;
        let pool = self.pool.get_or_insert_with(|| SlotPool::new((pw * ph * 4) as usize, &self.shm).expect("shm pool"));
        let Ok((buffer, canvas)) = pool.create_buffer(pw as i32, ph as i32, stride, wl_shm::Format::Argb8888) else {
            return;
        };
        // tiny-skia: premultiplied RGBA -> wl_shm ARGB8888 (little endian BGRA)
        for (dst, src) in canvas.chunks_exact_mut(4).zip(pix.data().chunks_exact(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        if let Some(vp) = &self.viewport {
            if self.scale120.is_some() {
                surface.set_buffer_scale(1);
                vp.set_destination(lw as i32, lh as i32);
            } else {
                vp.set_destination(-1, -1);
                surface.set_buffer_scale(self.int_scale.max(1));
            }
        } else {
            surface.set_buffer_scale(self.int_scale.max(1));
        }
        surface.damage_buffer(0, 0, pw as i32, ph as i32);
        surface.frame(qh, FrameCallbackData(surface.clone()));
        if buffer.attach_to(&surface).is_err() {
            return;
        }
        layer.commit();
        self.frame_pending = true;
        self.dirty = false;
        if !self.first_frame_done {
            self.first_frame_done = true;
            if std::env::var_os("SPOTCRAB_TIMING").is_some() {
                if let Some(t) = crate::START.get() {
                    eprintln!(
                        "spotcrab: first frame after {:.1} ms ({}x{} px, scale {:.2})",
                        t.elapsed().as_secs_f64() * 1000.0,
                        pw,
                        ph,
                        s
                    );
                }
            }
        }
    }

    pub fn maybe_draw(&mut self, qh: &QueueHandle<App>) {
        if self.dirty && !self.frame_pending && self.exit.is_none() {
            self.draw(qh);
        }
    }

    fn handle_outcome(&mut self, o: Outcome) {
        match o {
            Outcome::Continue => {}
            Outcome::Exit(c) => self.exit = Some(c),
            Outcome::FocusWindow(id) => {
                self.focus_after_close = Some(id);
                self.exit = Some(0);
            }
            Outcome::CloseWindow(id) => {
                if let Some(t) = self.toplevels.iter().find(|t| t.handle.id().protocol_id() as u64 == id) {
                    t.handle.close();
                }
            }
            Outcome::Paste { primary } => {
                let mut cmd = std::process::Command::new("wl-paste");
                cmd.arg("--no-newline");
                if primary {
                    cmd.arg("--primary");
                }
                if let Ok(out) = cmd.stderr(std::process::Stdio::null()).output() {
                    if out.status.success() {
                        let t = String::from_utf8_lossy(&out.stdout).replace(['\n', '\r'], " ");
                        self.ui.insert_text(&t);
                    }
                }
            }
        }
        self.request_redraw();
    }

    fn handle_key(&mut self, ev: KeyEvent) {
        if self.exit.is_some() {
            return;
        }
        let act = self.ui.bindings.lookup(ev.keysym, self.mods);
        let plat_tops = std::mem::take(&mut self.toplevels);
        let supported = self.toplevel_mgr.is_some();
        let outcome = {
            let mut p = WlPlatform { tops: &plat_tops, supported };
            match act {
                Some(a) => self.ui.handle(a, &mut p),
                None => {
                    let text_ok = !self.mods.ctrl && !self.mods.alt && !self.mods.logo;
                    match ev.utf8.as_deref() {
                        Some(t) if text_ok && !t.is_empty() && !t.chars().all(char::is_control) => {
                            self.ui.insert_text(t);
                            self.ui.maybe_auto_select(&mut p)
                        }
                        _ => Outcome::Continue,
                    }
                }
            }
        };
        self.toplevels = plat_tops;
        self.handle_outcome(outcome);
    }

    fn click(&mut self, x: f64, y: f64, button: u32) {
        let s = self.scale() as f64;
        let (px, py) = ((x * s) as f32, (y * s) as f32);
        if button == 0x110 {
            if let Some(&(i, _)) = self.hits.buttons.iter().find(|(_, r)| r.contains(px, py)) {
                let tops = std::mem::take(&mut self.toplevels);
                let mut p = WlPlatform { tops: &tops, supported: self.toplevel_mgr.is_some() };
                self.ui.activate_mode(i, &mut p);
                self.toplevels = tops;
                self.request_redraw();
                return;
            }
            if let Some(&(vis, _)) = self.hits.elements.iter().find(|(_, r)| r.contains(px, py)) {
                let now = Instant::now();
                let double = matches!(self.last_click, Some((t, v)) if v == vis && now.duration_since(t) < Duration::from_millis(400));
                if self.ui.select_visible(vis) {
                    if double {
                        let tops = std::mem::take(&mut self.toplevels);
                        let mut p = WlPlatform { tops: &tops, supported: self.toplevel_mgr.is_some() };
                        let o = self.ui.accept(false, false, None, &mut p);
                        self.toplevels = tops;
                        self.last_click = None;
                        self.handle_outcome(o);
                        return;
                    }
                    self.last_click = Some((now, vis));
                }
                self.request_redraw();
            }
        } else if button == 0x111 {
            // right click: cancel like rofi's me-cancel? keep it simple: nothing
        } else if button == 0x112 {
            // middle click: accept the row under the cursor
            if let Some(&(vis, _)) = self.hits.elements.iter().find(|(_, r)| r.contains(px, py)) {
                if self.ui.select_visible(vis) {
                    let tops = std::mem::take(&mut self.toplevels);
                    let mut p = WlPlatform { tops: &tops, supported: self.toplevel_mgr.is_some() };
                    let o = self.ui.accept(false, false, None, &mut p);
                    self.toplevels = tops;
                    self.handle_outcome(o);
                }
            }
        }
    }

    fn hover(&mut self, x: f64, y: f64) {
        if !self.ui.cfg.bool("hover-select") {
            return;
        }
        let s = self.scale() as f64;
        let (px, py) = ((x * s) as f32, (y * s) as f32);
        if let Some(&(vis, _)) = self.hits.elements.iter().find(|(_, r)| r.contains(px, py)) {
            if self.ui.offset + vis != self.ui.selected && self.ui.select_visible(vis) {
                self.request_redraw();
            }
        }
    }
}

pub struct Setup {
    pub ui: Ui,
    pub theme: Theme,
    pub base_font: FontSpec,
    pub icon_theme: Option<String>,
}

/// Connect, show the window and run until the user is done. Returns the exit code.
pub fn run(setup: Setup) -> Result<i32> {
    let conn =
        Connection::connect_to_env().context("cannot connect to a Wayland compositor (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut event_queue) = registry_queue_init::<App>(&conn).context("wayland registry")?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<'static, App> = EventLoop::try_new().context("event loop")?;
    let loop_handle = event_loop.handle();

    let compositor = CompositorState::bind(&globals, &qh).map_err(|_| anyhow!("wl_compositor not available"))?;
    let layer_shell = LayerShell::bind(&globals, &qh)
        .map_err(|_| anyhow!("the compositor does not support wlr-layer-shell (needed for an overlay window)"))?;
    let shm = Shm::bind(&globals, &qh).map_err(|_| anyhow!("wl_shm not available"))?;

    let (icon_tx, icon_rx) = calloop::channel::channel();
    let guess_scale = 1;
    let icons = Icons::new(setup.icon_theme.clone(), guess_scale, move |r| {
        let _ = icon_tx.send(r);
    });

    let theme = setup.theme;
    let mut app = App {
        registry: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        shm,
        layer_shell,
        layer: None,
        pool: None,
        viewporter: bind_opt::<_, ()>(&globals, &qh, 1),
        viewport: None,
        frac_mgr: bind_opt::<_, ()>(&globals, &qh, 1),
        frac: None,
        cursor_mgr: CursorShapeManager::bind(&globals, &qh).ok(),
        cursor_dev: None,
        toplevel_mgr: None,
        toplevels: Vec::new(),
        seat: None,
        keyboard: None,
        pointer: None,
        loop_handle: loop_handle.clone(),
        mods: Mods::default(),
        ui: setup.ui,
        text: Text::new(),
        icons,
        base_font: setup.base_font,
        configured: false,
        size: (0, 0),
        requested: (0, 0),
        scale120: None,
        int_scale: 1,
        dirty: true,
        frame_pending: false,
        exit: None,
        hits: Hits::default(),
        last_click: None,
        pointer_pos: (0.0, 0.0),
        output_size: (1920.0, 1080.0),
        target_output: None,
        loc: Loc::Center,
        offset: (0, 0),
        fullscreen: false,
        focus_after_close: None,
        first_frame_done: false,
        theme,
    };

    // Window list support (needed before the window mode is initialised).
    let wants_windows = app.ui.modes.iter().any(|m| m.name() == "window" || m.name() == "combi");
    if wants_windows {
        app.toplevel_mgr = globals.bind::<ZwlrForeignToplevelManagerV1, _, _>(&qh, 1..=3, ()).ok();
    }
    // Outputs, seats and toplevels.
    event_queue.roundtrip(&mut app).context("roundtrip")?;
    event_queue.roundtrip(&mut app).context("roundtrip")?;

    // Pick the output.
    if let Some(m) = app.ui.cfg.opt("monitor").map(|s| s.to_string()) {
        let outs: Vec<_> = app.output_state.outputs().collect();
        let by_name =
            outs.iter().find(|o| app.output_state.info(o).and_then(|i| i.name).as_deref() == Some(m.as_str()));
        let by_idx = m.parse::<usize>().ok().and_then(|i| outs.get(i));
        app.target_output = by_name.or(by_idx).cloned();
    }
    if let Some((w, h)) = app.output_logical_size(app.target_output.clone().as_ref()) {
        app.output_size = (w, h);
    }
    if let Some(o) = app.target_output.clone().or_else(|| app.output_state.outputs().next()) {
        if let Some(info) = app.output_state.info(&o) {
            app.int_scale = info.scale_factor.max(1);
        }
    }

    // Location / offsets from config or theme.
    let loc_str = app
        .ui
        .cfg
        .opt("location")
        .map(|s| s.to_string())
        .or_else(|| app.theme.string("window", None, "location"))
        .unwrap_or_else(|| "center".into());
    app.loc = parse_location(&loc_str);
    // Offsets: -xoffset/-yoffset (pixels) win over the theme's x-offset/y-offset,
    // whose percentages are relative to the output width/height respectively.
    let em = app.base_font.size_px();
    let off = |cfg_key: &str, prop: &str, base: f32, app: &App| -> i32 {
        app.ui
            .cfg
            .int(cfg_key)
            .map(|v| v as i32)
            .or_else(|| {
                app.theme
                    .dist("window", None, prop)
                    .map(|d| d.resolve(crate::theme::DistCtx { em, percent_base: base }).round() as i32)
            })
            .unwrap_or(0)
    };
    app.offset =
        (off("xoffset", "x-offset", app.output_size.0, &app), off("yoffset", "y-offset", app.output_size.1, &app));
    app.fullscreen = app.theme.bool("window", None, "fullscreen").unwrap_or(false);

    // Initialise the first mode (needs the window list).
    {
        let tops = std::mem::take(&mut app.toplevels);
        let mut p = WlPlatform { tops: &tops, supported: app.toplevel_mgr.is_some() };
        let cur = app.ui.current;
        app.ui.activate_mode(cur, &mut p);
        app.toplevels = tops;
    }

    // Create the layer surface.
    let surface = app.compositor.create_surface(&qh);
    let layer_kind = match app.ui.cfg.get("layer") {
        "top" => Layer::Top,
        "bottom" => Layer::Bottom,
        _ => Layer::Overlay,
    };
    let ns = app.ui.cfg.get("layer-namespace").to_string();
    let layer =
        app.layer_shell.create_layer_surface(&qh, surface.clone(), layer_kind, Some(ns), app.target_output.as_ref());
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    layer.set_exclusive_zone(-1);
    if let Some(fm) = &app.frac_mgr {
        app.frac = Some(fm.get_fractional_scale(&surface, &qh, ()));
    }
    if let Some(vp) = &app.viewporter {
        app.viewport = Some(vp.get_viewport(&surface, &qh, ()));
    }
    app.layer = Some(layer);
    let (w, h) = app.desired_size();
    app.apply_geometry(w, h);
    app.layer.as_ref().unwrap().commit();

    WaylandSource::new(conn.clone(), event_queue).insert(loop_handle.clone()).map_err(|e| anyhow!("{e}"))?;
    loop_handle
        .insert_source(icon_rx, |ev, _, app: &mut App| {
            if let calloop::channel::Event::Msg(r) = ev {
                app.icons.insert(r);
                app.request_redraw();
            }
        })
        .map_err(|e| anyhow!("{e}"))?;

    while app.exit.is_none() {
        event_loop.dispatch(Some(Duration::from_millis(250)), &mut app).context("event loop")?;
        app.maybe_draw(&qh);
        // Frame callbacks can be lost when the surface is hidden; do not stall forever.
        let _ = conn.flush();
    }

    // Tear down the overlay before focusing anything so focus is not stolen back.
    app.layer = None;
    app.viewport = None;
    app.frac = None;
    let _ = conn.flush();
    if let Some(id) = app.focus_after_close {
        if let (Some(t), Some(seat)) =
            (app.toplevels.iter().find(|t| t.handle.id().protocol_id() as u64 == id), &app.seat)
        {
            t.handle.activate(seat);
        }
    }
    let _ = conn.roundtrip();
    Ok(app.exit.unwrap_or(1))
}

fn bind_opt<I, U>(globals: &GlobalList, qh: &QueueHandle<App>, max: u32) -> Option<I>
where
    I: Proxy + 'static,
    U: Default + Send + Sync + 'static,
    App: Dispatch<I, U>,
{
    globals.bind::<I, App, U>(qh, 1..=max, U::default()).ok()
}

// ---- protocol handlers ------------------------------------------------------

impl CompositorHandler for App {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, factor: i32) {
        if self.int_scale != factor {
            self.int_scale = factor;
            self.request_redraw();
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.frame_pending = false;
        self.maybe_draw(qh);
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if let Some((w, h)) = self.output_logical_size(Some(output)) {
            if (w, h) != self.output_size {
                self.output_size = (w, h);
                if let Some(info) = self.output_state.info(output) {
                    if self.scale120.is_none() {
                        self.int_scale = info.scale_factor.max(1);
                    }
                }
                self.request_redraw();
            }
        }
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exit = Some(1);
    }
    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &LayerSurface,
        cfg: LayerSurfaceConfigure,
        _: u32,
    ) {
        let (mut w, mut h) = cfg.new_size;
        if w == 0 {
            w = self.requested.0.max(1);
        }
        if h == 0 {
            h = self.requested.1.max(1);
        }
        if self.fullscreen {
            self.output_size = (w as f32, h as f32);
        }
        self.size = (w, h);
        self.configured = true;
        self.frame_pending = false;
        self.dirty = true;
        self.draw(qh);
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if self.seat.is_none() {
            self.seat = Some(seat);
        }
    }
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if self.seat.is_none() {
            self.seat = Some(seat.clone());
        }
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            let lh = self.loop_handle.clone();
            self.keyboard = self
                .seat_state
                .get_keyboard_with_repeat(qh, &seat, None, lh, Box::new(|app: &mut App, _, ev| app.handle_key(ev)))
                .ok();
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            if let Ok(p) = self.seat_state.get_pointer(qh, &seat) {
                if let Some(m) = &self.cursor_mgr {
                    self.cursor_dev = Some(m.get_shape_device(&p, qh));
                }
                self.pointer = Some(p);
            }
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Keyboard {
            if let Some(k) = self.keyboard.take() {
                k.release();
            }
        }
        if cap == Capability::Pointer {
            if let Some(p) = self.pointer.take() {
                p.release();
            }
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }
    fn press_key(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, ev: KeyEvent) {
        self.handle_key(ev);
        self.maybe_draw(qh);
    }
    fn repeat_key(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        ev: KeyEvent,
    ) {
        self.handle_key(ev);
        self.maybe_draw(qh);
    }
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        m: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.mods = Mods { ctrl: m.ctrl, alt: m.alt, shift: m.shift, logo: m.logo };
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for ev in events {
            if self.layer.as_ref().map(|l| l.wl_surface() != &ev.surface).unwrap_or(true) {
                continue;
            }
            self.pointer_pos = ev.position;
            match ev.kind {
                PointerEventKind::Enter { serial } => {
                    if let Some(d) = &self.cursor_dev {
                        d.set_shape(serial, Shape::Default);
                    }
                }
                PointerEventKind::Motion { .. } => self.hover(ev.position.0, ev.position.1),
                PointerEventKind::Press { button, .. } => self.click(ev.position.0, ev.position.1, button),
                PointerEventKind::Axis { vertical, .. } => {
                    let steps = if vertical.value120 != 0 {
                        vertical.value120 as f64 / 120.0
                    } else if vertical.discrete != 0 {
                        vertical.discrete as f64
                    } else {
                        vertical.absolute / 15.0
                    };
                    let n = steps.round() as isize;
                    if n != 0 {
                        self.ui.scroll(n);
                        self.request_redraw();
                    }
                }
                _ => {}
            }
        }
        self.maybe_draw(qh);
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);

wayland_client::delegate_noop!(App: ignore WpViewporter);
wayland_client::delegate_noop!(App: ignore WpViewport);
wayland_client::delegate_noop!(App: ignore WpFractionalScaleManagerV1);

impl Dispatch<WpFractionalScaleV1, ()> for App {
    fn event(
        app: &mut App,
        _: &WpFractionalScaleV1,
        ev: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = ev {
            if app.scale120 != Some(scale) {
                app.scale120 = Some(scale);
                app.request_redraw();
            }
        }
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for App {
    fn event(
        app: &mut App,
        _: &ZwlrForeignToplevelManagerV1,
        ev: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        match ev {
            zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } => app.toplevels.push(Toplevel {
                handle: toplevel,
                title: String::new(),
                app_id: String::new(),
                activated: false,
                minimized: false,
                fullscreen: false,
                ready: false,
                closed: false,
            }),
            zwlr_foreign_toplevel_manager_v1::Event::Finished => {}
            _ => {}
        }
    }

    wayland_client::event_created_child!(App, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for App {
    fn event(
        app: &mut App,
        h: &ZwlrForeignToplevelHandleV1,
        ev: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        let mut changed = false;
        if let Some(t) = app.toplevels.iter_mut().find(|t| &t.handle == h) {
            use zwlr_foreign_toplevel_handle_v1::Event as E;
            match ev {
                E::Title { title } => t.title = title,
                E::AppId { app_id } => t.app_id = app_id,
                E::State { state } => {
                    let states: Vec<u32> =
                        state.chunks_exact(4).map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect();
                    t.minimized = states.contains(&1);
                    t.activated = states.contains(&2);
                    t.fullscreen = states.contains(&3);
                }
                E::Done => {
                    t.ready = true;
                    changed = true;
                }
                E::Closed => {
                    t.closed = true;
                    changed = true;
                }
                _ => {}
            }
        }
        if changed && app.configured && app.ui.mode().name() == "window" {
            app.toplevels.retain(|t| !t.closed);
            let tops = std::mem::take(&mut app.toplevels);
            let mut p = WlPlatform { tops: &tops, supported: true };
            app.ui.reinit_current(&mut p);
            app.toplevels = tops;
            app.request_redraw();
        }
    }
}
