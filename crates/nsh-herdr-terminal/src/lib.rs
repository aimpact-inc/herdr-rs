//! Native NSH terminal with separate human input and emulator replies.
use std::rc::Rc;

use nsh_base::{
    Terminal, TerminalApi, TerminalCursor, TerminalEmulator, TerminalEmulatorEvent,
    TerminalEmulatorFactory, TerminalEvent, TerminalLine, TerminalModes, TerminalSize, VtEmulator,
    terminal,
};
use nsh_core::prelude::*;

/// NSH's emulator, whose answers to the program leave by a way of their own: the component would
/// hand them over as something the user typed.
struct Emulator {
    grid: Rc<std::cell::Cell<Option<TerminalSize>>>,
    applied: Signal<Option<TerminalSize>>,
    local_rows: u16,
    visible: std::cell::Cell<Option<u16>>,
    inner: VtEmulator,
    answer: Rc<dyn Fn(Vec<u8>)>,
}

// NSH bottom-aligns the list. Remove only unused screen rows from its projection.
// Keep the complete grid for VT addressing, subsequent paints and scrollback.
fn displayed_rows(vt: &VtEmulator, rows: u16, local: u16) -> u16 {
    let floor = local
        .max(vt.cursor_position().row.saturating_add(1))
        .min(rows);
    let first = vt.line_count() - usize::from(rows);
    (floor..rows)
        .rev()
        .find(|i| !vt.line(first + usize::from(*i)).runs.is_empty())
        .map_or(floor, |i| i + 1)
}
impl Emulator {
    fn visible_rows(&self, rows: u16) -> u16 {
        if let Some(n) = self.visible.get() {
            return n;
        }
        let n = displayed_rows(&self.inner, rows, self.local_rows);
        self.visible.set(Some(n));
        n
    }
}

impl TerminalEmulator for Emulator {
    fn feed(&mut self, bytes: &[u8]) {
        // A replacement paint must use the remote grid even after a local layout pass.
        if let Some(size) = self.grid.get()
            && self.applied.get_untracked() != Some(size)
        {
            self.inner.resize(size);
            self.applied.set(Some(size));
        }
        self.inner.feed(bytes);
        self.visible.set(None);
    }
    fn resize(&mut self, size: TerminalSize) {
        self.local_rows = size.rows;
        self.visible.set(None);
        if self.grid.get().is_none() {
            self.inner.resize(size);
        }
    }
    fn line_count(&self) -> usize {
        let count = self.inner.line_count();
        let Some(grid) = self.applied.get_untracked() else {
            return count;
        };
        count - usize::from(grid.rows - self.visible_rows(grid.rows))
    }
    fn line(&self, index: usize) -> TerminalLine {
        self.inner.line(index)
    }
    fn screen_size(&self) -> Option<TerminalSize> {
        self.applied
            .get_untracked()
            .map(|s| TerminalSize::new(s.cols, self.visible_rows(s.rows)))
    }
    fn cursor(&self) -> Option<TerminalCursor> {
        self.inner.cursor()
    }
    fn cursor_position(&self) -> TerminalCursor {
        self.inner.cursor_position()
    }
    fn modes(&self) -> TerminalModes {
        self.inner.modes()
    }
    fn take_events(&mut self) -> Vec<TerminalEmulatorEvent> {
        let mut events = self.inner.take_events();
        events.retain_mut(|event| match event {
            TerminalEmulatorEvent::Reply(bytes) => {
                (self.answer)(std::mem::take(bytes));
                false
            }
            _ => true,
        });
        events
    }
}

use herdr_client::{Input, Output};
use nsh_base::TerminalPalette;

/// Create one per NSH component scope, then mount its view in the same scope.
#[derive(Clone)]
pub struct Surface {
    grid: Rc<std::cell::Cell<Option<TerminalSize>>>,
    applied: Signal<Option<TerminalSize>>,
    observe: bool,
    copy_on_select: bool,
}
impl Surface {
    pub fn new(observe: bool) -> Self {
        Self {
            grid: Rc::new(std::cell::Cell::new(None)),
            applied: signal(None),
            observe,
            copy_on_select: true,
        }
    }
    /// Copy the final mouse selection on release. Enabled by default in both modes.
    pub fn copy_on_select(mut self, enabled: bool) -> Self {
        self.copy_on_select = enabled;
        self
    }

    pub fn applied(&self) -> Option<TerminalSize> {
        self.applied.get()
    }
    /// Grid changes are applied inside feed, before the replacement paint.
    pub fn render(&self, api: &TerminalApi, output: Output) -> usize {
        match output {
            Output::Grid(c, r) => {
                self.grid.set(Some(TerminalSize::new(c, r)));
                0
            }
            Output::Bytes(batch) => batch.consume(|bytes| api.write_bytes(bytes)),
        }
    }
    /// The selectable root. Hosts can add pane actions with `View::context_menu`
    /// without wrapping it in another selection owner.
    pub fn view(
        &self,
        screen: &ComponentRef<Terminal>,
        label: impl Fn() -> SharedString + 'static,
        palette: impl Fn() -> Option<TerminalPalette> + 'static,
        send: impl Fn(Input) + 'static,
        layout: impl Fn(u16, u16) + 'static,
    ) -> View {
        let send = Rc::new(send);
        let observe = self.observe;
        let reply = send.clone();
        let applied = self.applied;
        let grid = self.grid.clone();
        provide_context(TerminalEmulatorFactory::new(move |size, scrollback| {
            let reply = reply.clone();
            Box::new(Emulator {
                local_rows: size.rows,
                visible: std::cell::Cell::new(None),
                inner: VtEmulator::new(size, scrollback),
                grid: grid.clone(),
                applied,
                answer: Rc::new(move |b| {
                    if !observe {
                        reply(Input::Automatic(b))
                    }
                }),
            })
        }));
        let area = view().flex_1().min_h(px(0.0));
        let area = if self.copy_on_select {
            // NSH reports selection to the outermost selectable view. On a pressable
            // terminal, a double-click selects on mouse down without a drag cycle.
            let dragging = std::cell::Cell::new(false);
            let selected = std::cell::Cell::new(false);
            let pending = Rc::new(std::cell::Cell::new(None));
            let word = pending.clone();
            area.selectable(true)
                .on_text_selection_change(move |event: &TextSelectionEvent| {
                    let was_dragging = dragging.replace(event.dragging);
                    let was_selected = selected.replace(!event.text.is_empty());
                    if event.dragging || event.text.is_empty() {
                        word.take();
                    } else if was_dragging {
                        drop(set_clipboard_text(event.text.clone()));
                    } else if !was_selected {
                        word.set(Some(event.text.clone()));
                    }
                })
                .on_mouse_up(move |event: &MouseEvent| {
                    if event.button == Some(MouseButton::Left)
                        && let Some(text) = pending.take()
                    {
                        drop(set_clipboard_text(text));
                    }
                })
        } else {
            area
        };
        area.child(
            terminal()
                .component_ref(screen)
                .test_id("terminal")
                .accessibility_label(move || Some(label()))
                .palette(palette)
                .read_only(observe)
                .on_data(move |typed: &SharedString| {
                    if !observe {
                        send(Input::Typed(typed.as_bytes().to_vec()))
                    }
                })
                .on_resize(move |event: &TerminalEvent| {
                    if let TerminalEvent::Resize(c, r) = event {
                        layout(*c as u16, *r as u16)
                    }
                })
                .flex_1(),
        )
    }
}

#[test]
fn parked_grid_keeps_the_prompt_and_later_addressed_rows() {
    let mut vt = VtEmulator::new(TerminalSize::new(200, 120), 100);
    vt.feed("中文 prompt".as_bytes());
    assert_eq!(displayed_rows(&vt, 120, 24), 24);
    vt.feed(b"\x1b[120;1Hbottom\x1b[1;1H");
    assert_eq!(displayed_rows(&vt, 120, 24), 120);
    vt.feed(b"\x1b[2J\x1b[54;1H");
    assert_eq!(displayed_rows(&vt, 120, 24), 54);
}
