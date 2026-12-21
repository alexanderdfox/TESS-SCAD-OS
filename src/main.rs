#![no_std]
#![no_main]
#![feature(explicit_tail_calls)]
#![allow(incomplete_features)]

mod csg;
mod font;
mod math;
mod render;
mod scad;
mod slicer;

use core::ffi::c_void;
use core::ptr;
use r_efi::efi;
use r_efi::protocols::{graphics_output, simple_text_input, simple_text_input_ex};

use csg::SceneMesh;
use font::{GLYPH_H, GLYPH_W};
use math::clamp_f64;
use render::{
    editor_pane_width, render_frame, ArrowMode, Camera, EditorState, FrameBuf, LeftPaneMode,
    PaneFocus, RenderMode, BOT_BAR_H, EDITOR_CAP, TOP_BAR_H,
};
use scad::{eval_scad, EvalResult, ScadRuntime, PRESETS};
use slicer::{slice_mesh, SlicerConfig, SlicerData};

mod pointer {
    use core::ffi::c_void;
    use r_efi::efi::{Event, Guid, Status};

    pub const GUID: Guid = Guid::from_fields(
        0x31878c87,
        0x0b75,
        0x11d5,
        0x9a,
        0x4f,
        &[0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d],
    );

    #[repr(C)]
    pub struct State {
        pub relative_movement_x: i32,
        pub relative_movement_y: i32,
        pub relative_movement_z: i32,
        pub left_button: bool,
        pub right_button: bool,
    }

    #[repr(C)]
    pub struct Protocol {
        pub reset: extern "efiapi" fn(*mut Protocol, bool) -> Status,
        pub get_state: extern "efiapi" fn(*mut Protocol, *mut State) -> Status,
        pub wait_for_input: Event,
        pub mode: *mut c_void,
    }
}

struct KernelState {
    tick: u32,
    focus: PaneFocus,
    left_mode: LeftPaneMode,
    preset_idx: usize,
    show_help: bool,
    slice_mode: bool,
    slice_dirty: bool,
    preview_layer: usize,
    layer_cap: usize,
    gcode_scroll: usize,
    gcode_max_lines: usize,
    slicer_cfg: SlicerConfig,
    cam: Camera,
    editor: EditorState,
    eval_revision: u32,
    last_eval: EvalResult,
    mouse_x: f64,
    mouse_y: f64,
    show_mouse: bool,
    prev_left: bool,
}

fn load_preset(ed: &mut EditorState, preset_idx: usize) {
    let code = PRESETS[preset_idx % PRESETS.len()].code;
    let n = code.len().min(EDITOR_CAP);
    ed.buf[..n].copy_from_slice(&code[..n]);
    ed.len = n;
    ed.cursor = 0;
    ed.scroll_row = 0;
    ed.scroll_col = 0;
    ed.revision = ed.revision.wrapping_add(1);
}

fn editor_insert_byte(ed: &mut EditorState, b: u8) {
    if ed.cursor > ed.len {
        ed.cursor = ed.len;
    }
    if ed.overwrite && ed.cursor < ed.len && b != b'\n' {
        ed.buf[ed.cursor] = b;
        ed.cursor += 1;
        ed.revision = ed.revision.wrapping_add(1);
        return;
    }
    if ed.len >= EDITOR_CAP {
        return;
    }
    let mut i = ed.len;
    while i > ed.cursor {
        ed.buf[i] = ed.buf[i - 1];
        i -= 1;
    }
    ed.buf[ed.cursor] = b;
    ed.len += 1;
    ed.cursor += 1;
    ed.revision = ed.revision.wrapping_add(1);
}

fn editor_backspace(ed: &mut EditorState) {
    if ed.cursor == 0 || ed.len == 0 {
        return;
    }
    let mut i = ed.cursor - 1;
    while i + 1 < ed.len {
        ed.buf[i] = ed.buf[i + 1];
        i += 1;
    }
    ed.len -= 1;
    ed.cursor -= 1;
    ed.revision = ed.revision.wrapping_add(1);
}

fn editor_delete(ed: &mut EditorState) {
    if ed.cursor >= ed.len {
        return;
    }
    let mut i = ed.cursor;
    while i + 1 < ed.len {
        ed.buf[i] = ed.buf[i + 1];
        i += 1;
    }
    ed.len -= 1;
    ed.revision = ed.revision.wrapping_add(1);
}

fn editor_line_bounds(ed: &EditorState, pos: usize) -> (usize, usize) {
    let mut start = 0;
    let mut i = 0;
    while i < pos && i < ed.len {
        if ed.buf[i] == b'\n' {
            start = i + 1;
        }
        i += 1;
    }
    let mut end = start;
    while end < ed.len && ed.buf[end] != b'\n' {
        end += 1;
    }
    (start, end)
}

fn editor_move_vertical(ed: &mut EditorState, dir: isize) {
    let (cur_start, cur_end) = editor_line_bounds(ed, ed.cursor);
    let col = ed.cursor - cur_start;
    if dir < 0 {
        if cur_start == 0 {
            return;
        }
        let prev_end = cur_start - 1;
        let (prev_start, _) = editor_line_bounds(ed, prev_end);
        let prev_len = prev_end - prev_start;
        ed.cursor = prev_start + col.min(prev_len);
    } else if dir > 0 {
        if cur_end >= ed.len {
            return;
        }
        let next_start = cur_end + 1;
        let (_, next_end) = editor_line_bounds(ed, next_start);
        let next_len = next_end - next_start;
        ed.cursor = next_start + col.min(next_len);
    }
}

fn editor_insert_newline_autoindent(ed: &mut EditorState) {
    let (line_start, _) = editor_line_bounds(ed, ed.cursor);
    let mut spaces = 0usize;
    while line_start + spaces < ed.cursor && ed.buf[line_start + spaces] == b' ' && spaces < 16 {
        spaces += 1;
    }
    editor_insert_byte(ed, b'\n');
    for _ in 0..spaces {
        editor_insert_byte(ed, b' ');
    }
}

fn editor_ensure_cursor_visible(ed: &mut EditorState, fb_w: usize, fb_h: usize) {
    let pane_w = editor_pane_width(fb_w);
    let pane_h = fb_h.saturating_sub(TOP_BAR_H + BOT_BAR_H);
    let cols = ((pane_w.saturating_sub(48)) / GLYPH_W).max(1);
    let rows = ((pane_h.saturating_sub(16)) / GLYPH_H).max(1);

    let mut row = 0usize;
    let mut col = 0usize;
    for i in 0..ed.cursor.min(ed.len) {
        if ed.buf[i] == b'\n' {
            row += 1;
            col = 0;
        } else {
            col += 1;
        }
    }

    if row < ed.scroll_row {
        ed.scroll_row = row;
    } else if row >= ed.scroll_row + rows {
        ed.scroll_row = row + 1 - rows;
    }

    if col < ed.scroll_col {
        ed.scroll_col = col;
    } else if col >= ed.scroll_col + cols {
        ed.scroll_col = col + 1 - cols;
    }
}

fn handle_viewport_key(
    state: &mut KernelState,
    scan: u16,
    ch: u16,
    shift: bool,
    ctrl: bool,
) {
    // Arrow keys
    if ch == 0 {
        match scan {
            0x0001 => {
                // Up
                if ctrl {
                    state.cam.zoom_factor(0.88);
                } else if shift || state.cam.arrow_mode == ArrowMode::Move {
                    state.cam.pan_screen(0.0, 1.5);
                } else {
                    state.cam.pitch = clamp_f64(state.cam.pitch + 6.0, -89.0, 89.0);
                }
            }
            0x0002 => {
                // Down
                if ctrl {
                    state.cam.zoom_factor(1.14);
                } else if shift || state.cam.arrow_mode == ArrowMode::Move {
                    state.cam.pan_screen(0.0, -1.5);
                } else {
                    state.cam.pitch = clamp_f64(state.cam.pitch - 6.0, -89.0, 89.0);
                }
            }
            0x0003 => {
                // Right
                if ctrl {
                    state.cam.roll += 6.0;
                } else if shift || state.cam.arrow_mode == ArrowMode::Move {
                    state.cam.pan_screen(1.5, 0.0);
                } else {
                    state.cam.yaw += 7.0;
                }
            }
            0x0004 => {
                // Left
                if ctrl {
                    state.cam.roll -= 6.0;
                } else if shift || state.cam.arrow_mode == ArrowMode::Move {
                    state.cam.pan_screen(-1.5, 0.0);
                } else {
                    state.cam.yaw -= 7.0;
                }
            }
            0x0005 => state.cam.reset_pose(), // Home
            0x0009 => state.cam.zoom_factor(0.85), // Page Up
            0x000A => state.cam.zoom_factor(1.18), // Page Down
            _ => {}
        }
        return;
    }

    match ch as u8 {
        b'+' | b'=' => state.cam.zoom_factor(0.88),
        b'-' | b'_' => state.cam.zoom_factor(1.14),
        b'w' | b'W' => state.cam.pan_screen(0.0, 1.5),
        b's' | b'S' => state.cam.pan_screen(0.0, -1.5),
        b'a' | b'A' => state.cam.pan_screen(-1.5, 0.0),
        b'd' | b'D' => state.cam.pan_screen(1.5, 0.0),
        b'q' | b'Q' => state.cam.target.z += state.cam.dist * 0.04,
        b'e' | b'E' => state.cam.target.z -= state.cam.dist * 0.04,
        b'i' | b'I' => state.cam.pitch = clamp_f64(state.cam.pitch + 6.0, -89.0, 89.0),
        b'k' | b'K' => state.cam.pitch = clamp_f64(state.cam.pitch - 6.0, -89.0, 89.0),
        b'j' | b'J' => state.cam.yaw -= 7.0,
        b'l' | b'L' => state.cam.yaw += 7.0,
        b'm' | b'M' => {
            state.cam.arrow_mode = match state.cam.arrow_mode {
                ArrowMode::Orbit => ArrowMode::Move,
                ArrowMode::Move => ArrowMode::Orbit,
            };
        }
        b'r' | b'R' | b'0' => state.cam.reset_pose(),
        b'1' => {
            state.cam.yaw = -90.0;
            state.cam.pitch = 0.0;
            state.cam.roll = 0.0;
        }
        b'2' => {
            state.cam.yaw = 90.0;
            state.cam.pitch = 0.0;
            state.cam.roll = 0.0;
        }
        b'3' => {
            state.cam.yaw = 180.0;
            state.cam.pitch = 0.0;
            state.cam.roll = 0.0;
        }
        b'4' => {
            state.cam.yaw = 0.0;
            state.cam.pitch = 0.0;
            state.cam.roll = 0.0;
        }
        b'5' => {
            state.cam.yaw = -90.0;
            state.cam.pitch = 89.0;
            state.cam.roll = 0.0;
        }
        b'6' => {
            state.cam.yaw = -90.0;
            state.cam.pitch = -89.0;
            state.cam.roll = 0.0;
        }
        b'7' => {
            state.cam.yaw = -38.0;
            state.cam.pitch = 26.0;
            state.cam.roll = 0.0;
        }
        b'p' | b'P' => state.cam.ortho = !state.cam.ortho,
        b'x' | b'X' => state.cam.show_axes = !state.cam.show_axes,
        b'g' | b'G' => state.cam.show_grid = !state.cam.show_grid,
        b'z' | b'Z' => {
            state.cam.render_mode = match state.cam.render_mode {
                RenderMode::SolidEdges => RenderMode::Solid,
                RenderMode::Solid => RenderMode::Wireframe,
                RenderMode::Wireframe => RenderMode::SolidEdges,
            };
        }
        b'c' | b'C' => state.cam.dark_theme = !state.cam.dark_theme,
        b' ' | b't' | b'T' => state.cam.auto_spin = !state.cam.auto_spin,
        b'[' => {
            if state.slice_mode && state.preview_layer > 1 {
                state.preview_layer -= 1;
            }
        }
        b']' => {
            if state.slice_mode && state.preview_layer < state.layer_cap {
                state.preview_layer += 1;
            }
        }
        b',' => {
            if state.slice_mode {
                state.preview_layer = state.preview_layer.saturating_sub(5).max(1);
            }
        }
        b'.' => {
            if state.slice_mode {
                state.preview_layer = (state.preview_layer + 5).min(state.layer_cap.max(1));
            }
        }
        b'\\' => {
            if state.slice_mode {
                state.preview_layer = state.layer_cap.max(1);
            }
        }
        b'h' | b'H' => {
            if state.slice_mode {
                state.slicer_cfg.layer_height = if state.slicer_cfg.layer_height < 0.75 {
                    1.0
                } else if state.slicer_cfg.layer_height < 1.25 {
                    1.5
                } else if state.slicer_cfg.layer_height < 1.75 {
                    2.0
                } else {
                    0.5
                };
                state.slice_dirty = true;
            }
        }
        b'n' | b'N' => {
            if state.slice_mode {
                state.slicer_cfg.infill_pct = match state.slicer_cfg.infill_pct {
                    15 => 25,
                    25 => 40,
                    40 => 60,
                    _ => 15,
                };
                state.slice_dirty = true;
            }
        }
        b'v' | b'V' => {
            if state.slice_mode {
                state.slicer_cfg.show_travel = !state.slicer_cfg.show_travel;
            }
        }
        b'\r' | b'\n' => state.focus = PaneFocus::Editor,
        _ => {}
    }
}

fn handle_editor_key(
    state: &mut KernelState,
    scan: u16,
    ch: u16,
    shift: bool,
    ctrl: bool,
    alt: bool,
    fb_w: usize,
    fb_h: usize,
) {
    // Allow rotating/zooming 3D viewport via Alt+Arrows / Ctrl+Arrows even while editing!
    if (alt || ctrl) && ch == 0 && (1..=4).contains(&scan) {
        handle_viewport_key(state, scan, ch, shift, false);
        return;
    }
    if ctrl && (ch == b'=' as u16 || ch == b'+' as u16 || ch == b'-' as u16) {
        handle_viewport_key(state, scan, ch, shift, false);
        return;
    }

    // If Left Pane is showing G-Code output, scroll G-Code lines instead of editing SCAD source
    if state.left_mode == LeftPaneMode::GcodeViewer {
        if ch == 0 {
            let max_s = state.gcode_max_lines.saturating_sub(10);
            match scan {
                0x0001 => state.gcode_scroll = state.gcode_scroll.saturating_sub(1),
                0x0002 => state.gcode_scroll = (state.gcode_scroll + 1).min(max_s),
                0x0005 => state.gcode_scroll = 0,
                0x0006 => state.gcode_scroll = max_s,
                0x0009 => state.gcode_scroll = state.gcode_scroll.saturating_sub(16),
                0x000A => state.gcode_scroll = (state.gcode_scroll + 16).min(max_s),
                _ => {}
            }
        }
        return;
    }

    if ch != 0 {
        match ch {
            0x000D | 0x000A => editor_insert_newline_autoindent(&mut state.editor),
            0x0008 => editor_backspace(&mut state.editor),
            c if (0x20..=0x7E).contains(&c) => {
                editor_insert_byte(&mut state.editor, c as u8);
            }
            _ => {}
        }
    } else {
        match scan {
            0x0001 => editor_move_vertical(&mut state.editor, -1),
            0x0002 => editor_move_vertical(&mut state.editor, 1),
            0x0003 => {
                if state.editor.cursor < state.editor.len {
                    state.editor.cursor += 1;
                }
            }
            0x0004 => {
                if state.editor.cursor > 0 {
                    state.editor.cursor -= 1;
                }
            }
            0x0005 => {
                // Home
                let (start, _) = editor_line_bounds(&state.editor, state.editor.cursor);
                state.editor.cursor = start;
            }
            0x0006 => {
                // End
                let (_, end) = editor_line_bounds(&state.editor, state.editor.cursor);
                state.editor.cursor = end;
            }
            0x0007 => state.editor.overwrite = !state.editor.overwrite, // Insert
            0x0008 => editor_delete(&mut state.editor),                // Delete
            0x0009 => {
                // PageUp
                for _ in 0..8 {
                    editor_move_vertical(&mut state.editor, -1);
                }
            }
            0x000A => {
                // PageDown
                for _ in 0..8 {
                    editor_move_vertical(&mut state.editor, 1);
                }
            }
            _ => {}
        }
    }
    editor_ensure_cursor_visible(&mut state.editor, fb_w, fb_h);
}

fn poll_keyboard(
    con_in: *mut simple_text_input::Protocol,
    con_in_ex: Option<*mut simple_text_input_ex::Protocol>,
    state: &mut KernelState,
    fb_w: usize,
    fb_h: usize,
) {
    loop {
        let scan;
        let ch;
        let mut shift = false;
        let mut ctrl = false;
        let mut alt = false;

        if let Some(ex) = con_in_ex {
            let mut kd = simple_text_input_ex::KeyData::default();
            let status = unsafe { ((*ex).read_key_stroke_ex)(ex, &mut kd) };
            if status != efi::Status::SUCCESS {
                break;
            }
            scan = kd.key.scan_code;
            ch = kd.key.unicode_char;
            if (kd.key_state.key_shift_state & simple_text_input_ex::SHIFT_STATE_VALID) != 0 {
                let s = kd.key_state.key_shift_state;
                shift = (s & (simple_text_input_ex::LEFT_SHIFT_PRESSED | simple_text_input_ex::RIGHT_SHIFT_PRESSED)) != 0;
                ctrl = (s & (simple_text_input_ex::LEFT_CONTROL_PRESSED | simple_text_input_ex::RIGHT_CONTROL_PRESSED)) != 0;
                alt = (s & (simple_text_input_ex::LEFT_ALT_PRESSED | simple_text_input_ex::RIGHT_ALT_PRESSED)) != 0;
            }
        } else if !con_in.is_null() {
            let mut key = simple_text_input::InputKey::default();
            let status = unsafe { ((*con_in).read_key_stroke)(con_in, &mut key) };
            if status != efi::Status::SUCCESS {
                break;
            }
            scan = key.scan_code;
            ch = key.unicode_char;
        } else {
            break;
        }

        // Global shortcuts
        if ch == 0 && scan == 0x000B {
            // F1: Help
            state.show_help = !state.show_help;
            continue;
        }
        if ch == 0 && (scan == 0x000C || scan == 0x0013) {
            // F2 or F9: Cycle Preset
            state.preset_idx = (state.preset_idx + 1) % PRESETS.len();
            load_preset(&mut state.editor, state.preset_idx);
            state.cam.reset_pose();
            state.eval_revision = u32::MAX;
            continue;
        }
        if ch == 0 && scan == 0x000E {
            // F4: Toggle G-Code Slicer Mode
            state.slice_mode = !state.slice_mode;
            if state.slice_mode {
                state.slice_dirty = true;
            } else if state.left_mode == LeftPaneMode::GcodeViewer {
                state.left_mode = LeftPaneMode::ScadEditor;
            }
            continue;
        }
        if ch == 0 && scan == 0x0011 {
            // F7: Toggle Left Pane (SCAD Editor <-> G-Code Viewer)
            state.left_mode = match state.left_mode {
                LeftPaneMode::ScadEditor => {
                    if !state.slice_mode {
                        state.slice_mode = true;
                        state.slice_dirty = true;
                    }
                    LeftPaneMode::GcodeViewer
                }
                LeftPaneMode::GcodeViewer => LeftPaneMode::ScadEditor,
            };
            continue;
        }
        if ch == 0 && scan == 0x000F {
            // F5: Recompile
            state.eval_revision = u32::MAX;
            continue;
        }
        if ch == 0x0009 || (ch == 0 && scan == 0x0010) {
            // Tab or F6: Toggle focus
            state.focus = match state.focus {
                PaneFocus::Viewport => PaneFocus::Editor,
                PaneFocus::Editor => PaneFocus::Viewport,
            };
            continue;
        }
        if ch == 0x001B || (ch == 0 && scan == 0x0017) {
            // Esc: Close help or switch to Viewport
            if state.show_help {
                state.show_help = false;
            } else {
                state.focus = PaneFocus::Viewport;
            }
            continue;
        }

        match state.focus {
            PaneFocus::Viewport => handle_viewport_key(state, scan, ch, shift, ctrl),
            PaneFocus::Editor => handle_editor_key(state, scan, ch, shift, ctrl, alt, fb_w, fb_h),
        }
    }
}

fn poll_mouse(
    mouse: Option<*mut pointer::Protocol>,
    state: &mut KernelState,
    fb_w: usize,
    fb_h: usize,
) {
    let Some(mouse_proto) = mouse else {
        return;
    };
    let mut mstate = pointer::State {
        relative_movement_x: 0,
        relative_movement_y: 0,
        relative_movement_z: 0,
        left_button: false,
        right_button: false,
    };
    let status = unsafe { ((*mouse_proto).get_state)(mouse_proto, &mut mstate) };
    if status != efi::Status::SUCCESS {
        return;
    }

    let dx = mstate.relative_movement_x;
    let dy = mstate.relative_movement_y;
    let dz = mstate.relative_movement_z;

    if dx != 0 || dy != 0 {
        state.show_mouse = true;
        state.mouse_x = clamp_f64(state.mouse_x + (dx as f64) * 0.5, 0.0, (fb_w - 1) as f64);
        state.mouse_y = clamp_f64(state.mouse_y + (dy as f64) * 0.5, 0.0, (fb_h - 1) as f64);
    }

    let mx = state.mouse_x as usize;
    let my = state.mouse_y as usize;
    let pane_w = editor_pane_width(fb_w);

    // Click to focus pane or top-bar buttons
    if mstate.left_button && !state.prev_left {
        if my < TOP_BAR_H {
            if mx >= 118 && mx < 264 {
                state.preset_idx = (state.preset_idx + 1) % PRESETS.len();
                load_preset(&mut state.editor, state.preset_idx);
                state.cam.reset_pose();
                state.eval_revision = u32::MAX;
            } else if mx >= 270 && mx < 348 {
                state.focus = match state.focus {
                    PaneFocus::Viewport => PaneFocus::Editor,
                    PaneFocus::Editor => PaneFocus::Viewport,
                };
            } else if mx >= 354 && mx < 430 {
                state.eval_revision = u32::MAX;
            } else if mx >= 436 && mx < 514 {
                state.slice_mode = !state.slice_mode;
                if state.slice_mode {
                    state.slice_dirty = true;
                } else if state.left_mode == LeftPaneMode::GcodeViewer {
                    state.left_mode = LeftPaneMode::ScadEditor;
                }
            } else if mx >= 520 && mx < 598 {
                state.left_mode = match state.left_mode {
                    LeftPaneMode::ScadEditor => {
                        if !state.slice_mode {
                            state.slice_mode = true;
                            state.slice_dirty = true;
                        }
                        LeftPaneMode::GcodeViewer
                    }
                    LeftPaneMode::GcodeViewer => LeftPaneMode::ScadEditor,
                };
            } else if mx >= fb_w.saturating_sub(76) {
                state.show_help = !state.show_help;
            }
        } else if mx < pane_w {
            state.focus = PaneFocus::Editor;
        } else {
            state.focus = PaneFocus::Viewport;
        }
    }

    if mx >= pane_w && my >= TOP_BAR_H {
        if mstate.left_button && (dx != 0 || dy != 0) {
            state.cam.yaw += (dx as f64) * 0.35;
            state.cam.pitch = clamp_f64(state.cam.pitch + (dy as f64) * 0.35, -89.0, 89.0);
        }
        if mstate.right_button && (dx != 0 || dy != 0) {
            state.cam.pan_screen(-(dx as f64) * 0.12, (dy as f64) * 0.12);
        }
        if dz != 0 {
            let step = if dz > 0 { 0.88 } else { 1.14 };
            state.cam.zoom_factor(step);
        }
    }

    state.prev_left = mstate.left_button;
}

unsafe fn locate_pointer(bs: *mut efi::BootServices) -> Option<*mut pointer::Protocol> {
    let mut guid = pointer::GUID;
    let mut ptr_out: *mut c_void = ptr::null_mut();
    let status = ((*bs).locate_protocol)(&mut guid, ptr::null_mut(), &mut ptr_out);
    if status == efi::Status::SUCCESS && !ptr_out.is_null() {
        Some(ptr_out as *mut pointer::Protocol)
    } else {
        None
    }
}

unsafe fn locate_text_in_ex(
    bs: *mut efi::BootServices,
    st: *mut efi::SystemTable,
) -> Option<*mut simple_text_input_ex::Protocol> {
    let mut guid = simple_text_input_ex::PROTOCOL_GUID;
    let mut ptr_out: *mut c_void = ptr::null_mut();
    let status = ((*bs).handle_protocol)((*st).console_in_handle, &mut guid, &mut ptr_out);
    if status == efi::Status::SUCCESS && !ptr_out.is_null() {
        return Some(ptr_out as *mut simple_text_input_ex::Protocol);
    }
    let status2 = ((*bs).locate_protocol)(&mut guid, ptr::null_mut(), &mut ptr_out);
    if status2 == efi::Status::SUCCESS && !ptr_out.is_null() {
        Some(ptr_out as *mut simple_text_input_ex::Protocol)
    } else {
        None
    }
}

unsafe fn alloc_zeroed(bs: *mut efi::BootServices, size: usize) -> *mut u8 {
    let mut ptr_out: *mut c_void = ptr::null_mut();
    let status = ((*bs).allocate_pool)(efi::LOADER_DATA, size, &mut ptr_out);
    if status != efi::Status::SUCCESS || ptr_out.is_null() {
        loop {}
    }
    ptr::write_bytes(ptr_out as *mut u8, 0, size);
    ptr_out as *mut u8
}

fn os_boot_rec(
    boot_services: *mut efi::BootServices,
    con_in: *mut simple_text_input::Protocol,
    con_in_ex: Option<*mut simple_text_input_ex::Protocol>,
    mouse: Option<*mut pointer::Protocol>,
    fb: *mut FrameBuf,
    mesh: *mut SceneMesh,
    rt: *mut ScadRuntime,
    slicer: *mut SlicerData,
    mut state: KernelState,
) -> ! {
    unsafe {
        let fb_ref = &mut *fb;
        let mesh_ref = &mut *mesh;
        let rt_ref = &mut *rt;
        let slicer_ref = &mut *slicer;

        poll_keyboard(con_in, con_in_ex, &mut state, fb_ref.width, fb_ref.height);
        poll_mouse(mouse, &mut state, fb_ref.width, fb_ref.height);

        if state.cam.auto_spin {
            state.cam.yaw += 1.2;
            state.cam.t_anim = (state.cam.t_anim + 0.008) % 1.0;
            state.eval_revision = u32::MAX; // Re-evaluate $t animation
        }

        if state.eval_revision != state.editor.revision {
            state.last_eval = eval_scad(
                rt_ref,
                &state.editor.buf[..state.editor.len],
                state.cam.t_anim,
                mesh_ref,
            );
            state.eval_revision = state.editor.revision;
            if state.slice_mode {
                state.slice_dirty = true;
            }
        }

        if state.slice_mode && state.slice_dirty {
            slice_mesh(mesh_ref, &state.slicer_cfg, slicer_ref);
            state.layer_cap = slicer_ref.layer_count;
            state.gcode_max_lines = slicer_ref.gcode_lines;
            state.preview_layer = slicer_ref.layer_count.max(1);
            if state.gcode_scroll >= state.gcode_max_lines {
                state.gcode_scroll = 0;
            }
            state.slice_dirty = false;
        }

        render_frame(
            fb_ref,
            mesh_ref,
            slicer_ref,
            &state.slicer_cfg,
            state.slice_mode,
            state.preview_layer,
            state.left_mode,
            state.gcode_scroll,
            &state.cam,
            &state.editor,
            &state.last_eval,
            state.focus,
            state.preset_idx,
            state.show_help,
            state.mouse_x as usize,
            state.mouse_y as usize,
            state.show_mouse,
            state.tick,
        );

        ((*boot_services).stall)(16_000);
    }

    state.tick = state.tick.wrapping_add(1);
    become os_boot_rec(boot_services, con_in, con_in_ex, mouse, fb, mesh, rt, slicer, state)
}

#[export_name = "efi_main"]
pub extern "efiapi" fn efi_main(
    _image_handle: efi::Handle,
    system_table: *mut efi::SystemTable,
) -> efi::Status {
    unsafe {
        let bs = (*system_table).boot_services;
        let _ = ((*bs).set_watchdog_timer)(0, 0, 0, ptr::null_mut());

        let con_in = (*system_table).con_in as *mut simple_text_input::Protocol;
        let con_in_ex = locate_text_in_ex(bs, system_table);

        let mut gop_guid = graphics_output::PROTOCOL_GUID;
        let mut gop_ptr: *mut c_void = ptr::null_mut();
        let status = ((*bs).locate_protocol)(&mut gop_guid, ptr::null_mut(), &mut gop_ptr);
        if status != efi::Status::SUCCESS || gop_ptr.is_null() {
            return efi::Status::LOAD_ERROR;
        }

        let gop = gop_ptr as *mut graphics_output::Protocol;

        // Try selecting a clean 1024x768 or 1280x720/800 mode if available, otherwise keep current.
        let max_mode = (*(*gop).mode).max_mode;
        let mut best_mode: Option<u32> = None;
        let mut best_area = 0u32;
        for m in 0..max_mode {
            let mut info_size = 0usize;
            let mut minfo: *mut graphics_output::ModeInformation = ptr::null_mut();
            if ((*gop).query_mode)(gop, m, &mut info_size, &mut minfo) == efi::Status::SUCCESS
                && !minfo.is_null()
            {
                let w = (*minfo).horizontal_resolution;
                let h = (*minfo).vertical_resolution;
                let fmt = (*minfo).pixel_format;
                let fmt_ok = fmt == graphics_output::PIXEL_BLUE_GREEN_RED_RESERVED_8_BIT_PER_COLOR
                    || fmt == graphics_output::PIXEL_RED_GREEN_BLUE_RESERVED_8_BIT_PER_COLOR;
                if fmt_ok && w >= 800 && w <= 1280 && h >= 600 && h <= 800 {
                    let area = w * h;
                    if area > best_area {
                        best_area = area;
                        best_mode = Some(m);
                    }
                }
            }
        }
        if let Some(m) = best_mode {
            if m != (*(*gop).mode).mode {
                let _ = ((*gop).set_mode)(gop, m);
            }
        }

        let mode = (*gop).mode;
        let info = (*mode).info;
        let width = (*info).horizontal_resolution as usize;
        let height = (*info).vertical_resolution as usize;
        let stride = (*info).pixels_per_scan_line as usize;
        let is_rgbx =
            (*info).pixel_format == graphics_output::PIXEL_RED_GREEN_BLUE_RESERVED_8_BIT_PER_COLOR;

        let px_bytes = width * height * core::mem::size_of::<u32>();
        let z_bytes = width * height * core::mem::size_of::<f32>();

        let fb_mem = alloc_zeroed(bs, core::mem::size_of::<FrameBuf>()) as *mut FrameBuf;
        ptr::write(
            fb_mem,
            FrameBuf {
                vram: (*mode).frame_buffer_base as *mut u32,
                pixels: alloc_zeroed(bs, px_bytes) as *mut u32,
                zbuf: alloc_zeroed(bs, z_bytes) as *mut f32,
                width,
                height,
                stride,
                is_rgbx,
            },
        );

        let mesh_mem = alloc_zeroed(bs, core::mem::size_of::<SceneMesh>()) as *mut SceneMesh;
        let rt_mem = alloc_zeroed(bs, core::mem::size_of::<ScadRuntime>()) as *mut ScadRuntime;
        let slicer_mem = alloc_zeroed(bs, core::mem::size_of::<SlicerData>()) as *mut SlicerData;

        let mouse = locate_pointer(bs);
        if let Some(mouse_proto) = mouse {
            let _ = ((*mouse_proto).reset)(mouse_proto, false);
        }

        let mut editor = EditorState {
            buf: [0; EDITOR_CAP],
            len: 0,
            cursor: 0,
            scroll_row: 0,
            scroll_col: 0,
            overwrite: false,
            revision: 1,
        };
        load_preset(&mut editor, 0);

        os_boot_rec(
            bs,
            con_in,
            con_in_ex,
            mouse,
            fb_mem,
            mesh_mem,
            rt_mem,
            slicer_mem,
            KernelState {
                tick: 0,
                focus: PaneFocus::Viewport,
                left_mode: LeftPaneMode::ScadEditor,
                preset_idx: 0,
                show_help: false,
                slice_mode: false,
                slice_dirty: false,
                preview_layer: 1,
                layer_cap: 1,
                gcode_scroll: 0,
                gcode_max_lines: 0,
                slicer_cfg: SlicerConfig::default_cfg(),
                cam: Camera::default_view(),
                editor,
                eval_revision: 0,
                last_eval: EvalResult::ok(),
                mouse_x: (width as f64) * 0.65,
                mouse_y: (height as f64) * 0.5,
                show_mouse: false,
                prev_left: false,
            },
        );
    }
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}
