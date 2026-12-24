//! Borderless-window edge resizing for the custom titlebar.
//!
//! `main.rs` creates the root window with `.with_decorations(false)`, so
//! the OS no longer provides a resize frame. This module hit-tests the
//! outer 6 px of the egui viewport: hovering an edge/corner sets the
//! matching resize cursor, and a primary-button press sends
//! `ViewportCommand::BeginResize` with the matching `ResizeDirection`.
//! Maximized and fullscreen windows are not resizable (same as a native
//! decorated window).

use eframe::egui::{self, CursorIcon, Pos2, Rect, ResizeDirection, ViewportCommand};

/// Width of the grab zone along each window edge, in egui points.
pub(super) const RESIZE_EDGE: f32 = 6.0;

/// Maps a pointer position to a resize direction and its cursor icon.
/// Corners win over single edges. Pure, so the hit table is unit-testable.
pub(super) fn hit_test(rect: Rect, pos: Pos2, edge: f32) -> Option<(ResizeDirection, CursorIcon)> {
    if !rect.contains(pos) {
        return None;
    }
    let edge = edge.max(1.0);
    let near_left = pos.x - rect.left() <= edge;
    let near_right = rect.right() - pos.x <= edge;
    let near_top = pos.y - rect.top() <= edge;
    let near_bottom = rect.bottom() - pos.y <= edge;

    let direction = match (near_top, near_bottom, near_left, near_right) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, _, _, _) => ResizeDirection::North,
        (_, true, _, _) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        (_, _, _, true) => ResizeDirection::East,
        _ => return None,
    };
    let cursor = match direction {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    };
    Some((direction, cursor))
}

/// Current pointer hit against the root window's resize border, if any.
/// Returns `None` while maximized/fullscreen so the custom titlebar's
/// drag/maximize handling is untouched there.
pub(super) fn pointer_resize_hit(ctx: &egui::Context) -> Option<(ResizeDirection, CursorIcon)> {
    let (maximized, fullscreen, pos) = ctx.input(|input| {
        let viewport = input.viewport();
        (
            viewport.maximized.unwrap_or(false),
            viewport.fullscreen.unwrap_or(false),
            input.pointer.hover_pos(),
        )
    });
    if maximized || fullscreen {
        return None;
    }
    let pos = pos?;
    hit_test(ctx.content_rect(), pos, RESIZE_EDGE)
}

pub(super) fn pointer_resize_direction(ctx: &egui::Context) -> Option<ResizeDirection> {
    pointer_resize_hit(ctx).map(|(direction, _)| direction)
}

/// Applies the resize cursor and starts an OS resize drag on a primary
/// button press in the border zone. Called at the end of `update` so the
/// resize cursor wins over hover cursors of widgets painted underneath
/// the border strip.
pub(super) fn handle(ctx: &egui::Context) {
    let Some((direction, cursor)) = pointer_resize_hit(ctx) else {
        return;
    };
    let (pressed, any_down) =
        ctx.input(|input| (input.pointer.primary_pressed(), input.pointer.any_down()));
    // Do not fight a widget drag that merely passes over the edge while
    // the pointer is already held down elsewhere.
    if !any_down || pressed {
        ctx.set_cursor_icon(cursor);
    }
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    fn rect() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0))
    }

    #[test]
    fn edges_map_to_directions_and_cursors() {
        let r = rect();
        assert_eq!(
            hit_test(r, pos2(1.0, 300.0), RESIZE_EDGE),
            Some((ResizeDirection::West, CursorIcon::ResizeHorizontal))
        );
        assert_eq!(
            hit_test(r, pos2(999.0, 300.0), RESIZE_EDGE),
            Some((ResizeDirection::East, CursorIcon::ResizeHorizontal))
        );
        assert_eq!(
            hit_test(r, pos2(500.0, 1.0), RESIZE_EDGE),
            Some((ResizeDirection::North, CursorIcon::ResizeVertical))
        );
        assert_eq!(
            hit_test(r, pos2(500.0, 599.0), RESIZE_EDGE),
            Some((ResizeDirection::South, CursorIcon::ResizeVertical))
        );
    }

    #[test]
    fn corners_map_to_diagonals_with_matching_cursors() {
        let r = rect();
        assert_eq!(
            hit_test(r, pos2(2.0, 2.0), RESIZE_EDGE),
            Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe))
        );
        assert_eq!(
            hit_test(r, pos2(998.0, 598.0), RESIZE_EDGE),
            Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe))
        );
        assert_eq!(
            hit_test(r, pos2(998.0, 2.0), RESIZE_EDGE),
            Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw))
        );
        assert_eq!(
            hit_test(r, pos2(2.0, 598.0), RESIZE_EDGE),
            Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw))
        );
    }

    #[test]
    fn interior_and_outside_are_not_resize_zones() {
        let r = rect();
        assert_eq!(hit_test(r, pos2(500.0, 300.0), RESIZE_EDGE), None);
        assert_eq!(hit_test(r, pos2(20.0, 20.0), RESIZE_EDGE), None);
        assert_eq!(hit_test(r, pos2(-1.0, 300.0), RESIZE_EDGE), None);
        assert_eq!(hit_test(r, pos2(500.0, 601.0), RESIZE_EDGE), None);
    }
}
