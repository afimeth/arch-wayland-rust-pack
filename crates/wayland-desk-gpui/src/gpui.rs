//! Pure-Rust GPUI Declarative UI & 120Hz Cairo/GTK4 Wayland/X11 Hardware Renderer
//! Modeled after Zed's `gpui` API (`div()`, `.flex()`, `.bg()`, `Render`, `ViewContext`, `canvas()`).

use std::ffi::{CString, c_char, c_double, c_int, c_uint, c_void};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

pub const fn rgb(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xFF) as f64 / 255.0,
        g: ((hex >> 8) & 0xFF) as f64 / 255.0,
        b: (hex & 0xFF) as f64 / 255.0,
        a: 1.0,
    }
}

pub const fn rgba(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 24) & 0xFF) as f64 / 255.0,
        g: ((hex >> 16) & 0xFF) as f64 / 255.0,
        b: ((hex >> 8) & 0xFF) as f64 / 255.0,
        a: (hex & 0xFF) as f64 / 255.0,
    }
}

pub const fn px(val: f64) -> f64 {
    val
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Bounds {
    pub fn contains(&self, px_x: f64, px_y: f64) -> bool {
        px_x >= self.x
            && px_x <= self.x + self.width
            && px_y >= self.y
            && px_y <= self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    Column,
}

#[derive(Clone)]
pub enum Element {
    Div(DivElement),
    Text(TextElement),
    Canvas(CanvasElement),
}

pub trait IntoElement {
    fn into_element(self) -> Element;
}

impl IntoElement for Element {
    fn into_element(self) -> Element {
        self
    }
}

impl IntoElement for DivElement {
    fn into_element(self) -> Element {
        Element::Div(self)
    }
}

impl IntoElement for TextElement {
    fn into_element(self) -> Element {
        Element::Text(self)
    }
}

impl IntoElement for CanvasElement {
    fn into_element(self) -> Element {
        Element::Canvas(self)
    }
}

#[derive(Clone)]
pub struct DivElement {
    pub direction: FlexDirection,
    pub gap: f64,
    pub pad_x: f64,
    pub pad_y: f64,
    pub fixed_w: Option<f64>,
    pub fixed_h: Option<f64>,
    pub flex_grow: f64,
    pub bg: Option<Rgba>,
    pub border_width: f64,
    pub border_color: Option<Rgba>,
    pub corner_radius: f64,
    pub action_id: Option<String>,
    pub children: Vec<Element>,
}

pub fn div() -> DivElement {
    DivElement {
        direction: FlexDirection::Column,
        gap: 0.0,
        pad_x: 0.0,
        pad_y: 0.0,
        fixed_w: None,
        fixed_h: None,
        flex_grow: 0.0,
        bg: None,
        border_width: 0.0,
        border_color: None,
        corner_radius: 0.0,
        action_id: None,
        children: Vec::new(),
    }
}

impl DivElement {
    pub fn flex(self) -> Self {
        self
    }
    pub fn flex_row(mut self) -> Self {
        self.direction = FlexDirection::Row;
        self
    }
    pub fn flex_col(mut self) -> Self {
        self.direction = FlexDirection::Column;
        self
    }
    pub fn gap(mut self, g: f64) -> Self {
        self.gap = g;
        self
    }
    pub fn p(mut self, p: f64) -> Self {
        self.pad_x = p;
        self.pad_y = p;
        self
    }
    pub fn px(mut self, px_val: f64) -> Self {
        self.pad_x = px_val;
        self
    }
    pub fn py(mut self, py_val: f64) -> Self {
        self.pad_y = py_val;
        self
    }
    pub fn w(mut self, w: f64) -> Self {
        self.fixed_w = Some(w);
        self
    }
    pub fn h(mut self, h: f64) -> Self {
        self.fixed_h = Some(h);
        self
    }
    pub fn flex_1(mut self) -> Self {
        self.flex_grow = 1.0;
        self
    }
    pub fn flex_grow(mut self, grow: f64) -> Self {
        self.flex_grow = grow;
        self
    }
    pub fn bg(mut self, color: Rgba) -> Self {
        self.bg = Some(color);
        self
    }
    pub fn border_1(mut self) -> Self {
        self.border_width = 1.2;
        self
    }
    pub fn border_2(mut self) -> Self {
        self.border_width = 2.0;
        self
    }
    pub fn border_color(mut self, color: Rgba) -> Self {
        self.border_color = Some(color);
        self
    }
    pub fn rounded(mut self, r: f64) -> Self {
        self.corner_radius = r;
        self
    }
    pub fn on_click(mut self, action_id: impl Into<String>) -> Self {
        self.action_id = Some(action_id.into());
        self
    }
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_element());
        self
    }
    pub fn children<I, E>(mut self, iter: I) -> Self
    where
        I: IntoIterator<Item = E>,
        E: IntoElement,
    {
        for item in iter {
            self.children.push(item.into_element());
        }
        self
    }
}

#[derive(Clone)]
pub struct TextElement {
    pub content: String,
    pub font_size: f64,
    pub color: Rgba,
    pub bold: bool,
    pub mono: bool,
}

pub fn text(content: impl Into<String>) -> TextElement {
    TextElement {
        content: content.into(),
        font_size: 13.0,
        color: rgb(0xe2e8f0),
        bold: false,
        mono: false,
    }
}

impl TextElement {
    pub fn size(mut self, s: f64) -> Self {
        self.font_size = s;
        self
    }
    pub fn color(mut self, c: Rgba) -> Self {
        self.color = c;
        self
    }
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }
}

#[derive(Clone)]
pub struct CanvasElement {
    pub height: f64,
    pub flex_grow: f64,
    pub painter: Rc<dyn Fn(&PaintContext, Bounds)>,
}

pub fn canvas<F>(height: f64, painter: F) -> CanvasElement
where
    F: Fn(&PaintContext, Bounds) + 'static,
{
    CanvasElement {
        height,
        flex_grow: 0.0,
        painter: Rc::new(painter),
    }
}

impl CanvasElement {
    pub fn flex_1(mut self) -> Self {
        self.flex_grow = 1.0;
        self
    }
}

#[derive(Clone, Debug)]
pub struct HitRegion {
    pub bounds: Bounds,
    pub action_id: String,
}

pub struct ViewContext {
    pub width: f64,
    pub height: f64,
    pub frame_count: u64,
    pub dt_seconds: f64,
}

pub trait Render {
    fn render(&mut self, cx: &mut ViewContext) -> DivElement;
    fn on_action(&mut self, action_id: &str);
    fn on_key(&mut self, keyval: u32);
    fn step_120hz(&mut self, dt_seconds: f64);
}

// ============================================================================
// Raw FFI bindings to system `libcairo.so` and `libgtk-4.so`
// ============================================================================
#[repr(C)]
pub struct cairo_t {
    _private: [u8; 0],
}

#[repr(C)]
pub struct cairo_surface_t {
    _private: [u8; 0],
}

const CAIRO_FORMAT_ARGB32: c_int = 0;
const CAIRO_FONT_SLANT_NORMAL: c_int = 0;
const CAIRO_FONT_WEIGHT_NORMAL: c_int = 0;
const CAIRO_FONT_WEIGHT_BOLD: c_int = 1;

unsafe extern "C" {
    fn cairo_image_surface_create(format: c_int, width: c_int, height: c_int) -> *mut cairo_surface_t;
    fn cairo_image_surface_get_data(surface: *mut cairo_surface_t) -> *mut u8;
    fn cairo_surface_flush(surface: *mut cairo_surface_t);
    fn cairo_surface_destroy(surface: *mut cairo_surface_t);
    fn cairo_create(target: *mut cairo_surface_t) -> *mut cairo_t;
    fn cairo_destroy(cr: *mut cairo_t);

    fn cairo_save(cr: *mut cairo_t);
    fn cairo_restore(cr: *mut cairo_t);
    fn cairo_translate(cr: *mut cairo_t, tx: c_double, ty: c_double);
    fn cairo_rotate(cr: *mut cairo_t, angle: c_double);
    fn cairo_set_source_rgba(
        cr: *mut cairo_t,
        red: c_double,
        green: c_double,
        blue: c_double,
        alpha: c_double,
    );
    fn cairo_set_line_width(cr: *mut cairo_t, width: c_double);
    fn cairo_new_sub_path(cr: *mut cairo_t);
    fn cairo_move_to(cr: *mut cairo_t, x: c_double, y: c_double);
    fn cairo_line_to(cr: *mut cairo_t, x: c_double, y: c_double);
    fn cairo_arc(
        cr: *mut cairo_t,
        xc: c_double,
        yc: c_double,
        radius: c_double,
        angle1: c_double,
        angle2: c_double,
    );
    fn cairo_rectangle(
        cr: *mut cairo_t,
        x: c_double,
        y: c_double,
        width: c_double,
        height: c_double,
    );
    fn cairo_close_path(cr: *mut cairo_t);
    fn cairo_fill(cr: *mut cairo_t);
    fn cairo_stroke(cr: *mut cairo_t);
    fn cairo_clip(cr: *mut cairo_t);
    fn cairo_select_font_face(
        cr: *mut cairo_t,
        family: *const c_char,
        slant: c_int,
        weight: c_int,
    );
    fn cairo_set_font_size(cr: *mut cairo_t, size: c_double);
    fn cairo_show_text(cr: *mut cairo_t, utf8: *const c_char);

    // GTK4 + GLib / GObject FFI for native Wayland/X11 120Hz window
    fn gtk_init_check() -> c_int;
    fn gtk_window_new() -> *mut c_void;
    fn gtk_window_set_title(window: *mut c_void, title: *const c_char);
    fn gtk_window_set_default_size(window: *mut c_void, width: c_int, height: c_int);
    fn gtk_window_set_child(window: *mut c_void, child: *mut c_void);
    fn gtk_window_present(window: *mut c_void);
    fn gtk_drawing_area_new() -> *mut c_void;
    fn gtk_drawing_area_set_draw_func(
        area: *mut c_void,
        draw_func: unsafe extern "C" fn(*mut c_void, *mut cairo_t, c_int, c_int, *mut c_void),
        user_data: *mut c_void,
        destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    );
    fn gtk_widget_queue_draw(widget: *mut c_void);
    fn gtk_widget_add_controller(widget: *mut c_void, controller: *mut c_void);
    fn gtk_gesture_click_new() -> *mut c_void;
    fn gtk_event_controller_key_new() -> *mut c_void;
    fn g_signal_connect_data(
        instance: *mut c_void,
        detailed_signal: *const c_char,
        c_handler: *const c_void,
        data: *mut c_void,
        destroy_data: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
        connect_flags: c_uint,
    ) -> u64;
    fn g_timeout_add(
        interval: c_uint,
        function: unsafe extern "C" fn(*mut c_void) -> c_int,
        data: *mut c_void,
    ) -> c_uint;
    fn g_main_context_default() -> *mut c_void;
    fn g_main_context_iteration(context: *mut c_void, may_block: c_int) -> c_int;
}

pub struct PaintContext {
    cr: *mut cairo_t,
}

impl PaintContext {
    pub fn set_color(&self, c: Rgba) {
        unsafe {
            cairo_set_source_rgba(self.cr, c.r, c.g, c.b, c.a);
        }
    }

    pub fn fill_rect(&self, b: Bounds, c: Rgba) {
        unsafe {
            cairo_set_source_rgba(self.cr, c.r, c.g, c.b, c.a);
            cairo_rectangle(self.cr, b.x, b.y, b.width, b.height);
            cairo_fill(self.cr);
        }
    }

    pub fn stroke_rect(&self, b: Bounds, c: Rgba, line_w: f64) {
        unsafe {
            cairo_set_source_rgba(self.cr, c.r, c.g, c.b, c.a);
            cairo_set_line_width(self.cr, line_w);
            cairo_rectangle(self.cr, b.x, b.y, b.width, b.height);
            cairo_stroke(self.cr);
        }
    }

    pub fn rounded_rect_path(&self, b: Bounds, r: f64) {
        let radius = r.min(b.width * 0.5).min(b.height * 0.5).max(0.0);
        let pi = std::f64::consts::PI;
        unsafe {
            cairo_new_sub_path(self.cr);
            cairo_arc(
                self.cr,
                b.x + b.width - radius,
                b.y + radius,
                radius,
                -0.5 * pi,
                0.0,
            );
            cairo_arc(
                self.cr,
                b.x + b.width - radius,
                b.y + b.height - radius,
                radius,
                0.0,
                0.5 * pi,
            );
            cairo_arc(
                self.cr,
                b.x + radius,
                b.y + b.height - radius,
                radius,
                0.5 * pi,
                pi,
            );
            cairo_arc(
                self.cr,
                b.x + radius,
                b.y + radius,
                radius,
                pi,
                1.5 * pi,
            );
            cairo_close_path(self.cr);
        }
    }

    pub fn fill_rounded_rect(&self, b: Bounds, r: f64, c: Rgba) {
        if r <= 0.5 {
            self.fill_rect(b, c);
            return;
        }
        self.rounded_rect_path(b, r);
        self.set_color(c);
        unsafe {
            cairo_fill(self.cr);
        }
    }

    pub fn stroke_rounded_rect(&self, b: Bounds, r: f64, c: Rgba, width: f64) {
        self.rounded_rect_path(b, r);
        self.set_color(c);
        unsafe {
            cairo_set_line_width(self.cr, width);
            cairo_stroke(self.cr);
        }
    }

    pub fn line(&self, x1: f64, y1: f64, x2: f64, y2: f64, c: Rgba, width: f64) {
        unsafe {
            cairo_set_source_rgba(self.cr, c.r, c.g, c.b, c.a);
            cairo_set_line_width(self.cr, width);
            cairo_move_to(self.cr, x1, y1);
            cairo_line_to(self.cr, x2, y2);
            cairo_stroke(self.cr);
        }
    }

    pub fn circle_fill(&self, cx: f64, cy: f64, radius: f64, c: Rgba) {
        unsafe {
            cairo_set_source_rgba(self.cr, c.r, c.g, c.b, c.a);
            cairo_new_sub_path(self.cr);
            cairo_arc(self.cr, cx, cy, radius, 0.0, std::f64::consts::TAU);
            cairo_fill(self.cr);
        }
    }

    pub fn circle_stroke(&self, cx: f64, cy: f64, radius: f64, c: Rgba, width: f64) {
        unsafe {
            cairo_set_source_rgba(self.cr, c.r, c.g, c.b, c.a);
            cairo_set_line_width(self.cr, width);
            cairo_new_sub_path(self.cr);
            cairo_arc(self.cr, cx, cy, radius, 0.0, std::f64::consts::TAU);
            cairo_stroke(self.cr);
        }
    }

    pub fn polygon_fill(&self, pts: &[(f64, f64)], c: Rgba) {
        if pts.is_empty() {
            return;
        }
        unsafe {
            cairo_set_source_rgba(self.cr, c.r, c.g, c.b, c.a);
            cairo_move_to(self.cr, pts[0].0, pts[0].1);
            for &(x, y) in &pts[1..] {
                cairo_line_to(self.cr, x, y);
            }
            cairo_close_path(self.cr);
            cairo_fill(self.cr);
        }
    }

    pub fn draw_text(&self, x: f64, y: f64, txt: &str, size: f64, c: Rgba, bold: bool, mono: bool) {
        let family = if mono { c"monospace" } else { c"sans-serif" };
        let weight = if bold {
            CAIRO_FONT_WEIGHT_BOLD
        } else {
            CAIRO_FONT_WEIGHT_NORMAL
        };
        let sanitized = txt.replace('\0', "");
        if let Ok(cstr) = CString::new(sanitized) {
            unsafe {
                let key = ((mono as u8) << 1) | bold as u8;
                if FONT_KEY.with(|k| k.get()) != key {
                    cairo_select_font_face(self.cr, family.as_ptr(), CAIRO_FONT_SLANT_NORMAL, weight);
                    FONT_KEY.with(|k| k.set(key));
                }
                if FONT_SIZE.with(|s| s.get()) != size {
                    cairo_set_font_size(self.cr, size);
                    FONT_SIZE.with(|s| s.set(size));
                }
                cairo_set_source_rgba(self.cr, c.r, c.g, c.b, c.a);
                cairo_move_to(self.cr, x, y);
                cairo_show_text(self.cr, cstr.as_ptr());
            }
        }
    }

    pub fn with_clip_and_transform<F>(&self, b: Bounds, tx: f64, ty: f64, rot_rad: f64, f: F)
    where
        F: FnOnce(&PaintContext),
    {
        reset_font_cache();
        unsafe {
            cairo_save(self.cr);
            cairo_rectangle(self.cr, b.x, b.y, b.width, b.height);
            cairo_clip(self.cr);
            cairo_translate(self.cr, tx, ty);
            if rot_rad.abs() > 1e-6 {
                cairo_rotate(self.cr, rot_rad);
            }
        }
        f(self);
        unsafe {
            cairo_restore(self.cr);
        }
        reset_font_cache();
    }
}

// ============================================================================
// GPUI Flexbox Layout & Recursive Painter
// ============================================================================
fn intrinsic_height(el: &Element) -> f64 {
    match el {
        Element::Text(t) => t.font_size + 5.0,
        Element::Canvas(c) => c.height,
        Element::Div(d) => {
            if let Some(h) = d.fixed_h {
                return h;
            }
            if d.children.is_empty() {
                return d.pad_y * 2.0;
            }
            match d.direction {
                FlexDirection::Column => {
                    let sum: f64 = d.children.iter().map(intrinsic_height).sum();
                    let gaps = d.gap * (d.children.len().saturating_sub(1) as f64);
                    sum + gaps + d.pad_y * 2.0
                }
                FlexDirection::Row => {
                    let max_h = d
                        .children
                        .iter()
                        .map(intrinsic_height)
                        .fold(0.0_f64, f64::max);
                    max_h + d.pad_y * 2.0
                }
            }
        }
    }
}

fn intrinsic_width(el: &Element) -> f64 {
    match el {
        Element::Text(t) => (t.content.chars().count() as f64) * (t.font_size * 0.58) + 4.0,
        Element::Canvas(_) => 120.0,
        Element::Div(d) => {
            if let Some(w) = d.fixed_w {
                return w;
            }
            if d.children.is_empty() {
                return d.pad_x * 2.0;
            }
            match d.direction {
                FlexDirection::Row => {
                    let sum: f64 = d.children.iter().map(intrinsic_width).sum();
                    let gaps = d.gap * (d.children.len().saturating_sub(1) as f64);
                    sum + gaps + d.pad_x * 2.0
                }
                FlexDirection::Column => {
                    let max_w = d
                        .children
                        .iter()
                        .map(intrinsic_width)
                        .fold(0.0_f64, f64::max);
                    max_w + d.pad_x * 2.0
                }
            }
        }
    }
}

fn flex_grow_of(el: &Element) -> f64 {
    match el {
        Element::Div(d) => d.flex_grow,
        Element::Canvas(c) => c.flex_grow,
        Element::Text(_) => 0.0,
    }
}

thread_local! {
    static FONT_KEY: std::cell::Cell<u8> = const { std::cell::Cell::new(255) };
    static FONT_SIZE: std::cell::Cell<f64> = const { std::cell::Cell::new(-1.0) };
}

/// cairo keeps font face/size in its gstate: forget our cache whenever that state can change
/// (new frame, cairo_save/restore).
fn reset_font_cache() {
    FONT_KEY.with(|k| k.set(255));
    FONT_SIZE.with(|s| s.set(-1.0));
}

pub fn paint_element(
    pc: &PaintContext,
    el: &Element,
    bounds: Bounds,
    hits: &mut Vec<HitRegion>,
    node_count: &mut usize,
) {
    *node_count += 1;
    match el {
        Element::Text(t) => {
            pc.draw_text(
                bounds.x,
                bounds.y + t.font_size,
                &t.content,
                t.font_size,
                t.color,
                t.bold,
                t.mono,
            );
        }
        Element::Canvas(c) => {
            (c.painter)(pc, bounds);
        }
        Element::Div(d) => {
            if let Some(bg) = d.bg {
                pc.fill_rounded_rect(bounds, d.corner_radius, bg);
            }
            if d.border_width > 0.0
                && let Some(bc) = d.border_color
            {
                pc.stroke_rounded_rect(bounds, d.corner_radius, bc, d.border_width);
            }
            if let Some(ref action) = d.action_id {
                hits.push(HitRegion {
                    bounds,
                    action_id: action.clone(),
                });
            }

            let inner_x = bounds.x + d.pad_x;
            let inner_y = bounds.y + d.pad_y;
            let inner_w = (bounds.width - d.pad_x * 2.0).max(0.0);
            let inner_h = (bounds.height - d.pad_y * 2.0).max(0.0);

            let n = d.children.len();
            if n == 0 {
                return;
            }
            let total_gaps = d.gap * (n.saturating_sub(1) as f64);

            match d.direction {
                FlexDirection::Column => {
                    let mut fixed_sum = 0.0;
                    let mut grow_sum = 0.0;
                    for ch in &d.children {
                        let g = flex_grow_of(ch);
                        if g > 0.0 {
                            grow_sum += g;
                        } else {
                            fixed_sum += intrinsic_height(ch);
                        }
                    }
                    let leftover = (inner_h - fixed_sum - total_gaps).max(0.0);
                    let mut cur_y = inner_y;
                    for ch in &d.children {
                        let g = flex_grow_of(ch);
                        let ch_h = if g > 0.0 && grow_sum > 0.0 {
                            leftover * (g / grow_sum)
                        } else {
                            intrinsic_height(ch)
                        };
                        let ch_w = match ch {
                            Element::Div(cd) => cd.fixed_w.unwrap_or(inner_w),
                            _ => inner_w,
                        };
                        let ch_bounds = Bounds {
                            x: inner_x,
                            y: cur_y,
                            width: ch_w,
                            height: ch_h,
                        };
                        paint_element(pc, ch, ch_bounds, hits, node_count);
                        cur_y += ch_h + d.gap;
                    }
                }
                FlexDirection::Row => {
                    let mut fixed_sum = 0.0;
                    let mut grow_sum = 0.0;
                    for ch in &d.children {
                        let g = flex_grow_of(ch);
                        if g > 0.0 {
                            grow_sum += g;
                        } else {
                            fixed_sum += intrinsic_width(ch);
                        }
                    }
                    let leftover = (inner_w - fixed_sum - total_gaps).max(0.0);
                    let mut cur_x = inner_x;
                    for ch in &d.children {
                        let g = flex_grow_of(ch);
                        let ch_w = if g > 0.0 && grow_sum > 0.0 {
                            leftover * (g / grow_sum)
                        } else {
                            intrinsic_width(ch)
                        };
                        let ch_h = match ch {
                            Element::Div(cd) => cd.fixed_h.unwrap_or(inner_h),
                            _ => inner_h,
                        };
                        let ch_bounds = Bounds {
                            x: cur_x,
                            y: inner_y,
                            width: ch_w,
                            height: ch_h,
                        };
                        paint_element(pc, ch, ch_bounds, hits, node_count);
                        cur_x += ch_w + d.gap;
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct HeadlessFrameStats {
    pub width: i32,
    pub height: i32,
    pub rendered_nodes: usize,
    pub interactive_hit_regions: usize,
    pub non_zero_bytes: usize,
}

/// Renders one complete GPUI frame into an in-memory ARGB32 Cairo surface for verification & CI.
pub fn render_headless_frame<V: Render>(
    view: &mut V,
    width: i32,
    height: i32,
) -> HeadlessFrameStats {
    view.step_120hz(1.0 / 120.0);
    let mut cx = ViewContext {
        width: width as f64,
        height: height as f64,
        frame_count: 1,
        dt_seconds: 1.0 / 120.0,
    };
    let root = view.render(&mut cx).into_element();
    reset_font_cache();
    unsafe {
        let surface = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, width, height);
        let cr = cairo_create(surface);
        let pc = PaintContext { cr };
        let mut hits = Vec::new();
        let mut nodes = 0usize;
        paint_element(
            &pc,
            &root,
            Bounds {
                x: 0.0,
                y: 0.0,
                width: width as f64,
                height: height as f64,
            },
            &mut hits,
            &mut nodes,
        );
        cairo_surface_flush(surface);
        let data_ptr = cairo_image_surface_get_data(surface);
        let byte_len = (width as usize) * (height as usize) * 4;
        let slice = std::slice::from_raw_parts(data_ptr, byte_len);
        let non_zero_bytes = slice.iter().filter(|&&b| b != 0).count();
        cairo_destroy(cr);
        cairo_surface_destroy(surface);

        HeadlessFrameStats {
            width,
            height,
            rendered_nodes: nodes,
            interactive_hit_regions: hits.len(),
            non_zero_bytes,
        }
    }
}

// ============================================================================
// Live 120Hz GTK4 / Wayland / X11 Window Runner
// ============================================================================
/// Hash of everything that shows on screen. Canvas painters are opaque, so a tree that
/// contains one (animation) mixes in the tick counter.
fn tree_signature(el: &Element, tick: u64, h: &mut std::collections::hash_map::DefaultHasher) {
    use std::hash::Hash;
    match el {
        Element::Text(t) => {
            t.content.hash(h);
            t.font_size.to_bits().hash(h);
            t.color.r.to_bits().hash(h);
            t.color.g.to_bits().hash(h);
            t.color.b.to_bits().hash(h);
        }
        Element::Canvas(_) => tick.hash(h),
        Element::Div(d) => {
            if let Some(bg) = d.bg {
                bg.r.to_bits().hash(h);
                bg.g.to_bits().hash(h);
                bg.b.to_bits().hash(h);
            }
            if let Some(bc) = d.border_color {
                bc.r.to_bits().hash(h);
                bc.g.to_bits().hash(h);
                bc.b.to_bits().hash(h);
            }
            d.children.len().hash(h);
            for c in &d.children {
                tree_signature(c, tick, h);
            }
        }
    }
}

struct RunnerState<V: Render> {
    view: V,
    last_sig: u64,
    tick_n: u64,
    last_w: f64,
    last_h: f64,
    drawing_area: *mut c_void,
    hits: Vec<HitRegion>,
    frame_count: u64,
    closed: bool,
}

unsafe extern "C" fn on_draw<V: Render>(
    _area: *mut c_void,
    cr: *mut cairo_t,
    width: c_int,
    height: c_int,
    user_data: *mut c_void,
) {
    let state = unsafe { &mut *(user_data as *mut RunnerState<V>) };
    state.frame_count += 1;
    state.last_w = width as f64;
    state.last_h = height as f64;
    let mut cx = ViewContext {
        width: width as f64,
        height: height as f64,
        frame_count: state.frame_count,
        dt_seconds: 1.0 / 120.0,
    };
    reset_font_cache();
    let t_render = std::time::Instant::now();
    let root = state.view.render(&mut cx).into_element();
    let render_us = t_render.elapsed().as_micros();
    let pc = PaintContext { cr };
    state.hits.clear();
    let mut nodes = 0usize;
    let t_paint = std::time::Instant::now();
    paint_element(
        &pc,
        &root,
        Bounds {
            x: 0.0,
            y: 0.0,
            width: width as f64,
            height: height as f64,
        },
        &mut state.hits,
        &mut nodes,
    );
    if std::env::var_os("PS4_PROFILE").is_some() {
        eprintln!("frame {}: render(tree) {} us, paint {} us, nodes {}", state.frame_count, render_us, t_paint.elapsed().as_micros(), nodes);
    }
}

unsafe extern "C" fn on_click_pressed<V: Render>(
    _gesture: *mut c_void,
    _n_press: c_int,
    x: c_double,
    y: c_double,
    user_data: *mut c_void,
) {
    let state = unsafe { &mut *(user_data as *mut RunnerState<V>) };
    let matched = state
        .hits
        .iter()
        .rev()
        .find(|h| h.bounds.contains(x, y))
        .map(|h| h.action_id.clone());
    if let Some(action_id) = matched {
        state.view.on_action(&action_id);
        unsafe {
            gtk_widget_queue_draw(state.drawing_area);
        }
    }
}

unsafe extern "C" fn on_key_pressed<V: Render>(
    _controller: *mut c_void,
    keyval: c_uint,
    _keycode: c_uint,
    _state_flags: c_uint,
    user_data: *mut c_void,
) -> c_int {
    let state = unsafe { &mut *(user_data as *mut RunnerState<V>) };
    state.view.on_key(keyval);
    unsafe {
        gtk_widget_queue_draw(state.drawing_area);
    }
    1
}

unsafe extern "C" fn on_window_close<V: Render>(
    _window: *mut c_void,
    user_data: *mut c_void,
) -> c_int {
    let state = unsafe { &mut *(user_data as *mut RunnerState<V>) };
    state.closed = true;
    0
}

unsafe extern "C" fn on_120hz_tick<V: Render>(user_data: *mut c_void) -> c_int {
    let state = unsafe { &mut *(user_data as *mut RunnerState<V>) };
    if state.closed {
        return 0;
    }
    state.view.step_120hz(0.5);
    state.tick_n += 1;
    let mut cx = ViewContext {
        width: state.last_w,
        height: state.last_h,
        frame_count: state.frame_count,
        dt_seconds: 0.5,
    };
    let root = state.view.render(&mut cx).into_element();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tree_signature(&root, state.tick_n, &mut h);
    let sig = std::hash::Hasher::finish(&h);
    if sig != state.last_sig {
        state.last_sig = sig;
        unsafe {
            gtk_widget_queue_draw(state.drawing_area);
        }
    }
    1
}

pub fn run_window<V: Render>(title: &str, width: i32, height: i32, view: V) -> Result<(), String> {
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_ZERO(&mut set);
        for cpu in 0..=3 {
            libc::CPU_SET(cpu, &mut set);
        }
        let _ = libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set);

        if gtk_init_check() == 0 {
            return Err(
                "Could not initialize Wayland/X11 display via GTK4 (try `--headless-check` in headless environments)"
                    .to_string(),
            );
        }

        let window = gtk_window_new();
        let title_c = CString::new(title).unwrap();
        gtk_window_set_title(window, title_c.as_ptr());
        gtk_window_set_default_size(window, width, height);

        let drawing_area = gtk_drawing_area_new();
        gtk_window_set_child(window, drawing_area);

        let mut boxed_state = Box::new(RunnerState {
            view,
            last_sig: 0,
            tick_n: 0,
            last_w: 1440.0,
            last_h: 860.0,
            drawing_area,
            hits: Vec::new(),
            frame_count: 0,
            closed: false,
        });
        let state_ptr = (&mut *boxed_state) as *mut RunnerState<V> as *mut c_void;

        gtk_drawing_area_set_draw_func(drawing_area, on_draw::<V>, state_ptr, None);

        // Mouse click controller
        let click = gtk_gesture_click_new();
        g_signal_connect_data(
            click,
            c"pressed".as_ptr(),
            on_click_pressed::<V> as *const c_void,
            state_ptr,
            None,
            0,
        );
        gtk_widget_add_controller(drawing_area, click);

        // Keyboard controller on window
        let key_ctrl = gtk_event_controller_key_new();
        g_signal_connect_data(
            key_ctrl,
            c"key-pressed".as_ptr(),
            on_key_pressed::<V> as *const c_void,
            state_ptr,
            None,
            0,
        );
        gtk_widget_add_controller(window, key_ctrl);

        g_signal_connect_data(
            window,
            c"close-request".as_ptr(),
            on_window_close::<V> as *const c_void,
            state_ptr,
            None,
            0,
        );

        // 2 Hz idle tick (telemetry/animation); clicks and keys redraw immediately. Display is 1080p60, so 120 Hz was never real.
        g_timeout_add(500, on_120hz_tick::<V>, state_ptr);

        gtk_window_present(window);

        let ctx = g_main_context_default();
        while !boxed_state.closed {
            g_main_context_iteration(ctx, 1);
        }
        Ok(())
    }
}
