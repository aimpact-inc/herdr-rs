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
    inner: VtEmulator,
    answer: Rc<dyn Fn(Vec<u8>)>,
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
    }
    fn resize(&mut self, size: TerminalSize) {
        if self.grid.get().is_none() {
            self.inner.resize(size);
        }
    }
    fn line_count(&self) -> usize {
        self.inner.line_count()
    }
    fn line(&self, index: usize) -> TerminalLine {
        self.inner.line(index)
    }
    fn screen_size(&self) -> Option<TerminalSize> {
        self.applied.get_untracked()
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
}
impl Surface {
    pub fn new(observe: bool) -> Self {
        Self {
            grid: Rc::new(std::cell::Cell::new(None)),
            applied: signal(None),
            observe,
        }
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
    pub fn view(
        &self,
        screen: &ComponentRef<Terminal>,
        label: impl Fn() -> SharedString + 'static,
        palette: impl Fn() -> Option<TerminalPalette> + 'static,
        send: impl Fn(Input) + 'static,
        layout: impl Fn(u16, u16) + 'static,
    ) -> impl IntoElement + 'static {
        let send = Rc::new(send);
        let observe = self.observe;
        let reply = send.clone();
        let applied = self.applied;
        let grid = self.grid.clone();
        provide_context(TerminalEmulatorFactory::new(move |size, scrollback| {
            let reply = reply.clone();
            Box::new(Emulator {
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
            .flex_1()
    }
}
