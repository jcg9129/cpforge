//! Hit targets are recorded while drawing, including the widget's final offset.
//! Input never calculates a layout or guesses which rows were visible.
use std::cell::RefCell;

use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::Rect,
};

use super::state::{Effect, Screen, State};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Sequence,
    TaskControl,
    TaskOverlay,
    TaskOverlayAccept,
    TaskOverlayCancel,
    Confirmation,
    Picker,
    PickerFilter,
    PickerAccept,
    PickerCancel,
    PickerSwitch,
    Menu,
    ContestRow,
    Footer(super::actions::Action),
    BoundFooter,
    Workspace,
    Tests,
    Live,
    History,
    Comparison,
    Stress,
    StressField,
    Timeline,
    Palette,
    Detail,
    Preview,
    Output,
    Result,
    Guided,
    Chunk,
    Tab,
    PreviewTab,
    Help,
    Logs,
    Submission,
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub area: Rect,
    pub target: Target,
    pub index: Option<usize>,
    pub scroll_limit: Option<usize>,
}

#[derive(Debug, Default)]
pub struct Hits(RefCell<Vec<Hit>>);
impl Hits {
    #[cfg(test)]
    pub fn snapshot(&self) -> Vec<Hit> {
        self.0.borrow().clone()
    }
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }
    pub fn add(&self, area: Rect, target: Target, index: Option<usize>) {
        if area.width > 0 && area.height > 0 {
            self.0.borrow_mut().push(Hit {
                area,
                target,
                index,
                scroll_limit: None,
            });
        }
    }
    pub fn scroll(&self, area: Rect, target: Target, limit: usize) {
        if area.width > 0 && area.height > 0 {
            self.0.borrow_mut().push(Hit {
                area,
                target,
                index: None,
                scroll_limit: Some(limit),
            });
        }
    }
    pub fn rows(&self, area: Rect, target: Target, indices: impl IntoIterator<Item = usize>) {
        for (y, index) in indices
            .into_iter()
            .take(usize::from(area.height))
            .enumerate()
        {
            self.add(
                Rect::new(area.x, area.y + y as u16, area.width, 1),
                target,
                Some(index),
            );
        }
    }
    pub(super) fn at(&self, x: u16, y: u16) -> Option<Hit> {
        self.0
            .borrow()
            .iter()
            .rev()
            .find(|hit| {
                x >= hit.area.x && x < hit.area.right() && y >= hit.area.y && y < hit.area.bottom()
            })
            .copied()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Split {
    pub area: Rect,
    pub border: Rect,
}

#[derive(Debug, Default)]
pub struct Mouse {
    pub hits: Hits,
    pub screen: Option<Screen>,
    pub split: Option<Split>,
    pub dragging: Option<Split>,
    pub percent: Option<u16>,
    pub focus: Option<Target>,
    pub preview: bool,
    pub preview_scroll: usize,
    pub help_scroll: usize,
    pub logs_scroll: usize,
    pub submission_scroll: usize,
}
impl Mouse {
    pub fn begin(&mut self, screen: Screen) {
        if self.screen != Some(screen) {
            self.dragging = None;
            self.focus = None;
        }
        self.hits.clear();
        self.screen = Some(screen);
        self.split = None;
    }
    pub fn panes(&mut self, area: Rect, left: Rect, right: Rect) {
        if area.width >= 100 && left.y == right.y {
            self.split = Some(Split {
                area,
                border: Rect::new(right.x, area.y, 1, area.height),
            });
        }
    }
}

pub fn inner(area: Rect) -> Rect {
    Rect::new(
        area.x.saturating_add(1),
        area.y.saturating_add(1),
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    )
}

pub fn update(state: &mut State, event: MouseEvent) -> Vec<Effect> {
    if super::confirmation::shown(state) {
        return super::confirmation::mouse(state, event);
    }
    if state.bindings.popup_visible() {
        if event.kind == MouseEventKind::Down(MouseButton::Left) {
            let target = state
                .mouse
                .hits
                .at(event.column, event.row)
                .filter(|hit| hit.target == Target::Sequence)
                .and_then(|hit| hit.index)
                .and_then(|i| state.bindings.continuations().get(i).cloned());
            state.bindings.clear_pending();
            state.dirty = true;
            if let Some((_, _, target)) = target {
                return super::state::apply_targets(state, vec![target]);
            }
        }
        return Vec::new();
    }
    if matches!(event.kind, MouseEventKind::Up(MouseButton::Left)) {
        state.mouse.dragging = None;
        return Vec::new();
    }
    if state.mouse.screen != Some(state.screen) {
        return Vec::new();
    }
    if state.picker.is_some() {
        return super::picker::choices::mouse(state, event);
    }
    if state.menu.is_some() {
        if let Some(hit) = state.mouse.hits.at(event.column, event.row)
            && hit.target == Target::Menu
        {
            let menu = state.menu.as_mut().unwrap();
            match event.kind {
                MouseEventKind::ScrollDown => menu.move_selection(true),
                MouseEventKind::ScrollUp => menu.move_selection(false),
                MouseEventKind::Moved | MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(index) = hit.index {
                        menu.selected = index;
                        if event.kind == MouseEventKind::Down(MouseButton::Left)
                            && let Some(entry) = menu.visible().get(index).copied()
                        {
                            return super::menu::run(state, entry);
                        }
                    }
                }
                _ => {}
            }
            state.dirty = true;
        }
        return Vec::new();
    }
    if state.flows.task.is_some() && state.screen == Screen::Guided {
        return super::task_forms::mouse(state, event);
    }
    if let Some(hit) = state.mouse.hits.at(event.column, event.row)
        && let Target::Footer(action) = hit.target
        && event.kind == MouseEventKind::Down(MouseButton::Left)
    {
        return super::menu::dispatch(state, action);
    }
    if let Some(hit) = state.mouse.hits.at(event.column, event.row)
        && hit.target == Target::BoundFooter
        && event.kind == MouseEventKind::Down(MouseButton::Left)
        && let Some(binding) = hit.index.and_then(|index| {
            state
                .bindings
                .effective(super::state::binding_context(state))
                .get(index)
                .cloned()
        })
    {
        return super::state::apply_targets(state, vec![binding.target]);
    }
    if state.help || state.palette.open || state.submission.is_some() || state.logs {
        state.mouse.dragging = None;
    }
    // A pending yes/no confirmation applies to the selection it was asked
    // about; pointer input must not move that selection underneath it.
    if state.flows.archive.is_some() {
        state.mouse.dragging = None;
        if event.kind == MouseEventKind::Down(MouseButton::Right) {
            super::menu::open(state, false);
        }
        return Vec::new();
    }
    if matches!(event.kind, MouseEventKind::Drag(MouseButton::Left)) {
        if let Some(split) = state.mouse.dragging {
            let width = split.area.width.max(1);
            let column = event.column.saturating_sub(split.area.x).saturating_add(1);
            state.mouse.percent =
                Some(((u32::from(column) * 100 / u32::from(width)) as u16).clamp(25, 75));
            state.dirty = true;
        }
        return Vec::new();
    }
    // Modal content owns the pointer just as it owns keyboard input.
    if !state.help && !state.palette.open && state.submission.is_none() && !state.logs {
        if let Some(split) = state.mouse.split {
            if event.kind == MouseEventKind::Down(MouseButton::Left)
                && event.column == split.border.x
                && event.row >= split.border.y
                && event.row < split.border.bottom()
            {
                state.mouse.dragging = Some(split);
                return Vec::new();
            }
        }
    }
    if !state.help
        && !state.palette.open
        && !state.logs
        && event.kind == MouseEventKind::Down(MouseButton::Left)
        && let Some(url) = state.links.at(event.column, event.row)
    {
        return match super::browser::validate(&url) {
            Ok(()) => vec![Effect::OpenUrl(url)],
            Err(reason) => {
                state.note = format!("could not open browser: {reason}");
                state.dirty = true;
                Vec::new()
            }
        };
    }
    let Some(hit) = state.mouse.hits.at(event.column, event.row) else {
        return Vec::new();
    };
    let modal = if state.palette.open {
        Some(Target::Palette)
    } else if state.help {
        Some(Target::Help)
    } else if state.submission.is_some() {
        Some(Target::Submission)
    } else if state.logs {
        Some(Target::Logs)
    } else {
        None
    };
    if modal.is_some_and(|target| hit.target != target) {
        return Vec::new();
    }
    if event.kind == MouseEventKind::Moved
        && hit.target == Target::Palette
        && state.palette.pending.is_none()
        && let Some(index) = hit.index
    {
        state.palette.selected = index;
        state.dirty = true;
        return Vec::new();
    }
    let down = event.kind == MouseEventKind::ScrollDown;
    if matches!(
        event.kind,
        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
    ) {
        focus(state, hit.target);
        return wheel(state, hit, down);
    }
    let right_click = event.kind == MouseEventKind::Down(MouseButton::Right);
    if event.kind != MouseEventKind::Down(MouseButton::Left) && !right_click {
        return Vec::new();
    }
    focus(state, hit.target);
    if let Some(index) = hit.index {
        match hit.target {
            Target::Workspace => state.selected = index,
            Target::Tests | Target::Live => {
                if state.test_selected != index {
                    state.detail_scroll = 0;
                    state.detail_horizontal = 0;
                    state.detail_reveal = true;
                }
                state.test_selected = index;
            }
            Target::History => {
                state.history.selected = index;
                if let Some(note) = super::history::selection_note(&state.history) {
                    state.note = note;
                }
            }
            Target::Comparison => {
                if let Some(pair) = &mut state.history.compared {
                    pair.comparison.selected = index;
                }
            }
            Target::Stress => state.stress.selected = index,
            Target::StressField => {
                if let Some(form) = &mut state.stress.form {
                    form.selected = index;
                }
            }
            Target::Timeline => {
                state.timeline.selected = index;
                state.timeline.chunk_scroll = 0;
            }
            Target::Palette => state.palette.selected = index,
            Target::Tab => {
                state.tab = index;
                state.detail_scroll = 0;
                state.detail_horizontal = 0;
                state.detail_reveal = true;
            }
            Target::PreviewTab => state.mouse.preview = index == 1,
            _ => {}
        }
    }
    state.dirty = true;
    if right_click {
        super::menu::open(state, false);
        Vec::new()
    } else if hit.target == Target::Palette
        && hit.index.is_some()
        && state.palette.pending.is_none()
    {
        super::palette::apply(state, super::actions::Action::Complete).unwrap_or_default()
    } else if hit.target == Target::Workspace {
        if matches!(
            state.rows().get(state.selected),
            Some(super::state::WorkspaceRow::Contest(_))
        ) {
            super::state::apply(state, super::actions::Action::Open)
        } else {
            state.preview()
        }
    } else {
        Vec::new()
    }
}

fn focus(state: &mut State, target: Target) {
    if target != Target::Help {
        state.mouse.focus = Some(target);
    }
    match target {
        Target::Workspace | Target::Preview => state.filtering = false,
        Target::Tests | Target::Live => state.detail_focused = false,
        Target::Detail | Target::Tab => state.detail_focused = true,
        Target::Stress => state.stress.detail_focus = false,
        Target::Output if state.screen == Screen::Stress => state.stress.detail_focus = true,
        _ => {}
    }
    state.dirty = true;
}

fn offset(value: &mut usize, down: bool, limit: Option<usize>) {
    let maximum = limit.unwrap_or(usize::MAX);
    let current = (*value).min(maximum);
    *value = if down {
        current.saturating_add(1).min(maximum)
    } else {
        current.saturating_sub(1)
    };
}
fn wheel(state: &mut State, hit: Hit, down: bool) -> Vec<Effect> {
    let limit = hit.scroll_limit;
    match hit.target {
        Target::Detail | Target::Tab => state.scroll_detail(down, 1),
        Target::Preview => offset(&mut state.mouse.preview_scroll, down, limit),
        Target::Chunk => offset(&mut state.timeline.chunk_scroll, down, limit),
        Target::Output if state.screen == Screen::Stress => {
            if state.stress.detail.is_some() {
                offset(&mut state.stress.detail_scroll, down, limit);
            } else {
                offset(&mut state.stress.pane_scroll, down, limit);
            }
        }
        Target::Result => offset(&mut state.palette.scroll, down, limit),
        Target::Palette if state.palette.pending.is_some() => {
            offset(&mut state.palette.scroll, down, limit)
        }
        Target::Guided => {
            if let Some(form) = &mut state.flows.form {
                offset(&mut form.scroll, down, limit);
            } else {
                offset(&mut state.flows.scroll, down, limit);
            }
        }
        Target::Help => offset(&mut state.mouse.help_scroll, down, limit),
        Target::Logs => offset(&mut state.mouse.logs_scroll, !down, limit),
        Target::Submission => offset(&mut state.mouse.submission_scroll, down, limit),
        Target::Output | Target::PreviewTab => {}
        _ => {
            let code = if down { KeyCode::Down } else { KeyCode::Up };
            return super::state::key_update(state, KeyEvent::new(code, KeyModifiers::NONE));
        }
    }
    Vec::new()
}
