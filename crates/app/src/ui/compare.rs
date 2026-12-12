//! Split-screen before/after comparison view.
//!
//! Both halves are painted through [`egui::Painter::with_clip_rect`] with
//! the exact same zoom/pan transform, so the compressed half and the
//! original stay pixel-registered at every magnification. Mouse wheel
//! zooms toward the cursor; dragging pans; a draggable divider sets the
//! split position.
//!
//! Interaction uses a single `Sense::click_and_drag()` area over the whole
//! viewport plus an explicit [`ActiveDrag`] state that locks on
//! `drag_started()` and clears on release, so a drag can never flip
//! between divider and pan halfway through.

use egui::{CornerRadius, CursorIcon, Pos2, Rect, Sense, Stroke, Vec2};

/// Width of the divider grab zone, in points. Wide enough to re-grab the
/// divider even when it has been dragged to an edge.
const DIVIDER_GRAB_WIDTH: f32 = 24.0;

/// Which drag the pointer is currently performing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveDrag {
    None,
    Divider,
    Pan,
}

/// Pan/zoom state for the comparison viewport.
#[derive(Debug, Clone)]
pub struct ViewTransform {
    /// Scale factor: displayed pixels per image pixel.
    pub zoom: f32,
    /// Image-space point shown at the viewport center.
    pub center: Vec2,
    /// Split position as a fraction of image width (0..=1). The compressed
    /// preview is shown left of the divider, original right.
    pub split: f32,
    /// Active locked drag mode; cleared on drag release.
    pub active_drag: ActiveDrag,
}

impl Default for ViewTransform {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            center: Vec2::ZERO,
            split: 0.5,
            active_drag: ActiveDrag::None,
        }
    }
}

impl ViewTransform {
    /// Fit the whole image inside `viewport` and center it.
    pub fn fit_to_view(&mut self, image_size: Vec2, viewport: Rect) {
        if image_size.x <= 0.0 || image_size.y <= 0.0 {
            return;
        }
        let zx = viewport.width() / image_size.x;
        let zy = viewport.height() / image_size.y;
        self.zoom = zx.min(zy).max(0.01);
        self.center = Vec2::new(image_size.x / 2.0, image_size.y / 2.0);
    }

    /// Show the image at 100% (1:1), keeping the current center.
    pub fn zoom_100(&mut self) {
        self.zoom = 1.0;
    }

    /// Top-left corner (screen coords) of the displayed image.
    fn image_origin(&self, viewport: Rect) -> Pos2 {
        let center_screen = viewport.center();
        Pos2::new(
            center_screen.x - self.center.x * self.zoom,
            center_screen.y - self.center.y * self.zoom,
        )
    }

    /// Displayed image rect in screen coords.
    pub fn image_rect(&self, image_size: Vec2, viewport: Rect) -> Rect {
        let origin = self.image_origin(viewport);
        Rect::from_min_size(origin, image_size * self.zoom)
    }

    /// Convert a screen point to image coordinates.
    pub fn screen_to_image(&self, viewport: Rect, point: Pos2) -> Vec2 {
        let origin = self.image_origin(viewport);
        Vec2::new(
            (point.x - origin.x) / self.zoom,
            (point.y - origin.y) / self.zoom,
        )
    }

    /// Zoom around `cursor` (screen coords), keeping the image point under
    /// the cursor fixed. `factor` > 1 zooms in.
    pub fn zoom_around(&mut self, viewport: Rect, cursor: Pos2, factor: f32) {
        let before = self.screen_to_image(viewport, cursor);
        self.zoom = (self.zoom * factor).clamp(0.02, 64.0);
        let after = self.screen_to_image(viewport, cursor);
        self.center += before - after;
    }

    /// Screen-space x of the divider line for the given image rect.
    fn divider_x(&self, img_rect: Rect) -> f32 {
        img_rect.min.x + img_rect.width() * self.split
    }

    /// Horizontal span (min_x..=max_x) that grabs the divider, clamped
    /// strictly inside the viewport. At split 0.0 the span is
    /// `[viewport.left(), viewport.left() + DIVIDER_GRAB_WIDTH]`; at 1.0 it
    /// is `[viewport.right() - DIVIDER_GRAB_WIDTH, viewport.right()]`.
    pub fn divider_grab_span(&self, img_rect: Rect, viewport: Rect) -> (f32, f32) {
        let half = DIVIDER_GRAB_WIDTH / 2.0;
        let raw_x = self.divider_x(img_rect);
        let center = raw_x.clamp(
            viewport.min.x + half,
            (viewport.max.x - half).max(viewport.min.x + half),
        );
        (center - half, center + half)
    }

    /// True when `pos` is inside the divider grab zone.
    pub fn is_over_divider(&self, img_rect: Rect, viewport: Rect, pos: Pos2) -> bool {
        let (min_x, max_x) = self.divider_grab_span(img_rect, viewport);
        pos.x >= min_x && pos.x <= max_x && viewport.contains(pos)
    }

    /// Handle pill rect: centered on the divider, clamped horizontally
    /// inside the viewport so it stays fully visible at split 0.0 and 1.0.
    fn handle_rect(&self, img_rect: Rect, viewport: Rect) -> Rect {
        const W: f32 = 36.0;
        const H: f32 = 24.0;
        let raw_x = self.divider_x(img_rect);
        let center_x = raw_x.clamp(
            viewport.min.x + W / 2.0,
            (viewport.max.x - W / 2.0).max(viewport.min.x + W / 2.0),
        );
        let center_y = img_rect.center().y.clamp(
            viewport.min.y + H / 2.0,
            (viewport.max.y - H / 2.0).max(viewport.min.y + H / 2.0),
        );
        Rect::from_center_size(Pos2::new(center_x, center_y), Vec2::new(W, H))
    }
}

/// Interaction + painting for the comparison widget. Returns whether the
/// view changed (drag/zoom/split), so the caller can repaint.
///
/// `original_id` / `preview_id` are the GPU textures for the undeformed
/// original and the compressed preview.
#[allow(clippy::too_many_arguments)]
pub fn show_compare(
    ui: &mut egui::Ui,
    transform: &mut ViewTransform,
    original_id: egui::TextureId,
    preview_id: Option<egui::TextureId>,
    image_size: Vec2,
    show_original_only: bool,
) -> bool {
    let available = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(available, Sense::click_and_drag());

    let painter = ui.painter().clone();
    let viewport = rect;
    let mut changed = false;
    let compare_active = !show_original_only && preview_id.is_some();

    // --- input handling -------------------------------------------------
    if response.hovered() {
        // Mouse-wheel zoom centered on the cursor.
        let zoom_delta: f32 = ui.input(|i| {
            i.events.iter().fold(0.0f32, |acc, event| match event {
                egui::Event::MouseWheel { delta, .. } => acc + delta.y,
                _ => acc,
            })
        });
        if zoom_delta != 0.0 {
            if let Some(pos) = response.hover_pos() {
                let factor = (1.0 + zoom_delta * 0.12).clamp(0.5, 2.0);
                transform.zoom_around(viewport, pos, factor);
                changed = true;
            }
        }
    }

    let img_rect = transform.image_rect(image_size, viewport);

    // Lock the drag mode on drag start. The divider grab zone is always
    // checked BEFORE falling back to pan, and whichever mode wins stays
    // locked until the drag is released.
    if response.drag_started() {
        if compare_active {
            if let Some(pos) = response.interact_pointer_pos() {
                if transform.is_over_divider(img_rect, viewport, pos) {
                    transform.active_drag = ActiveDrag::Divider;
                } else {
                    transform.active_drag = ActiveDrag::Pan;
                }
            } else {
                transform.active_drag = ActiveDrag::Pan;
            }
        } else {
            transform.active_drag = ActiveDrag::Pan;
        }
    }

    if response.dragged() {
        changed = true;
        match transform.active_drag {
            ActiveDrag::Divider => {
                if let Some(pos) = response.interact_pointer_pos() {
                    // The image rect cannot move while the divider is held
                    // (panning is locked out), so this stays registered.
                    if img_rect.width() > 0.0 {
                        transform.split =
                            ((pos.x - img_rect.min.x) / img_rect.width()).clamp(0.0, 1.0);
                    }
                }
            }
            ActiveDrag::Pan => {
                let delta = response.drag_delta();
                transform.center.x -= delta.x / transform.zoom;
                transform.center.y -= delta.y / transform.zoom;
            }
            ActiveDrag::None => {}
        }
    }

    if response.drag_stopped() {
        transform.active_drag = ActiveDrag::None;
    }

    // Cursor affordances: resize over the divider, grab/grabbing for pan.
    if transform.active_drag == ActiveDrag::Divider {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    } else if transform.active_drag == ActiveDrag::Pan {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if compare_active {
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
            if viewport.contains(pos) {
                if transform.is_over_divider(img_rect, viewport, pos) {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                } else {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                }
            }
        }
    }

    // --- painting --------------------------------------------------------
    painter.rect_filled(
        viewport,
        CornerRadius::ZERO,
        egui::Color32::from_rgb(24, 24, 28),
    );

    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let split_x = transform.divider_x(img_rect);
    let left_clip = Rect::from_min_max(img_rect.min, Pos2::new(split_x, img_rect.max.y));
    let right_clip = Rect::from_min_max(Pos2::new(split_x, img_rect.min.y), img_rect.max);

    if show_original_only || preview_id.is_none() {
        painter
            .with_clip_rect(viewport)
            .image(original_id, img_rect, uv, egui::Color32::WHITE);
    } else if let Some(preview_id) = preview_id {
        // Left: compressed preview.
        painter.with_clip_rect(left_clip.intersect(viewport)).image(
            preview_id,
            img_rect,
            uv,
            egui::Color32::WHITE,
        );
        // Right: original. Same rect + same transform => registered.
        painter
            .with_clip_rect(right_clip.intersect(viewport))
            .image(original_id, img_rect, uv, egui::Color32::WHITE);
    }

    // Divider line + pill handle (both clamped inside the viewport).
    if compare_active {
        let line_top = img_rect.min.y.max(viewport.min.y);
        let line_bottom = img_rect.max.y.min(viewport.max.y);
        painter.line_segment(
            [
                Pos2::new(split_x, line_top),
                Pos2::new(split_x, line_bottom),
            ],
            Stroke::new(2.0, egui::Color32::from_rgb(120, 200, 255)),
        );

        let handle = transform.handle_rect(img_rect, viewport);
        let handle_color = if transform.active_drag == ActiveDrag::Divider {
            egui::Color32::from_rgb(170, 225, 255)
        } else {
            egui::Color32::from_rgb(120, 200, 255)
        };
        painter.rect_filled(handle, CornerRadius::same(12), handle_color);
        painter.rect_stroke(
            handle,
            CornerRadius::same(12),
            Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(0, 0, 0, 90)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            handle.center(),
            egui::Align2::CENTER_CENTER,
            "<>",
            egui::FontId::proportional(12.0),
            egui::Color32::BLACK,
        );
    }

    // Labels.
    if compare_active {
        painter.text(
            Pos2::new(img_rect.min.x + 10.0, img_rect.min.y + 16.0),
            egui::Align2::LEFT_TOP,
            "Compressed",
            egui::FontId::proportional(13.0),
            egui::Color32::WHITE,
        );
        painter.text(
            Pos2::new(img_rect.max.x - 10.0, img_rect.min.y + 16.0),
            egui::Align2::RIGHT_TOP,
            "Original",
            egui::FontId::proportional(13.0),
            egui::Color32::WHITE,
        );
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewport() -> Rect {
        Rect::from_min_max(Pos2::new(100.0, 50.0), Pos2::new(900.0, 650.0))
    }

    fn image_rect() -> Rect {
        Rect::from_min_max(Pos2::new(200.0, 100.0), Pos2::new(800.0, 600.0))
    }

    #[test]
    fn grab_span_is_24px_and_inside_viewport_at_edges() {
        let vp = viewport();
        let img = image_rect();

        let mut t = ViewTransform::default();
        // Image rect exactly filling the viewport: at the extremes the
        // grab span must sit flush inside the viewport edges.
        let full = Rect::from_min_max(vp.min, vp.max);

        t.split = 0.0;
        let (min_x, max_x) = t.divider_grab_span(full, vp);
        assert_eq!(max_x - min_x, DIVIDER_GRAB_WIDTH);
        assert_eq!(min_x, vp.min.x);
        assert!(t.is_over_divider(full, vp, Pos2::new(vp.min.x + 1.0, 300.0)));

        t.split = 1.0;
        let (min_x, max_x) = t.divider_grab_span(full, vp);
        assert_eq!(max_x - min_x, DIVIDER_GRAB_WIDTH);
        assert_eq!(max_x, vp.max.x);
        assert!(t.is_over_divider(full, vp, Pos2::new(vp.max.x - 1.0, 300.0)));

        // Divider outside the viewport (panned past the edge): the span
        // stays clamped inside rather than following it off-screen.
        let offscreen = Rect::from_min_max(Pos2::new(-600.0, 100.0), Pos2::new(200.0, 600.0));
        t.split = 0.0;
        let (min_x, max_x) = t.divider_grab_span(offscreen, vp);
        assert_eq!(min_x, vp.min.x);
        assert_eq!(max_x - min_x, DIVIDER_GRAB_WIDTH);

        t.split = 0.5;
        let (min_x, max_x) = t.divider_grab_span(img, vp);
        assert_eq!(max_x - min_x, DIVIDER_GRAB_WIDTH);
        assert!(t.is_over_divider(img, vp, Pos2::new(500.0, 300.0)));
        assert!(!t.is_over_divider(img, vp, Pos2::new(300.0, 300.0)));
    }

    #[test]
    fn handle_stays_inside_viewport_at_edges() {
        let vp = viewport();
        let img = image_rect();
        let mut t = ViewTransform {
            split: 0.0,
            ..Default::default()
        };
        let handle = t.handle_rect(img, vp);
        assert!(handle.min.x >= vp.min.x && handle.max.x <= vp.max.x);

        t.split = 1.0;
        let handle = t.handle_rect(img, vp);
        assert!(handle.min.x >= vp.min.x && handle.max.x <= vp.max.x);
    }
}
