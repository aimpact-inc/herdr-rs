use nsh_base::{Terminal, TerminalApi};
use nsh_core::{Size, geometry::point, platform::Os, prelude::*};
use nsh_engine::EngineConfig;
use nsh_herdr_terminal::Surface;
use nsh_testing::{DragOptions, Headless};

#[derive(Clone, PartialEq, Props)]
struct FixtureProps {
    observe: bool,
    disable: bool,
}

#[component]
fn Fixture(props: FixtureProps) -> impl IntoElement {
    let screen = component_ref::<Terminal>();
    let terminal = Surface::new(props.observe);
    let terminal = if props.disable {
        terminal.copy_on_select(false)
    } else {
        terminal
    };
    view()
        .flex_1()
        .child(
            view()
                .test_id("write")
                .w(px(100.))
                .h(px(30.))
                .on_press(move || {
                    screen
                        .api::<TerminalApi>()
                        .unwrap()
                        .write_bytes("ABCD\x1b[32m中文  terminal END\x1b[0m".as_bytes());
                }),
        )
        .child(terminal.view(&screen, || "Shell".into(), || None, |_| {}, |_, _| {}))
}

#[test]
fn drag_copies_the_final_selection_only_and_can_be_disabled() {
    for (observe, disable) in [(false, false), (true, false), (false, true)] {
        let mut config = EngineConfig::new(nsh_testing::windowed_root_with::<Fixture>(move || {
            FixtureProps { observe, disable }
        }));
        config.viewport = Size::new(px(480.), px(260.));
        config.environment.os = Os::MacOs;
        let mut app = Headless::start(config).unwrap();
        app.set_clipboard(Some("before".into()));
        app.wait_for("id:write").unwrap();
        app.press("id:write").unwrap();
        app.wait_for("text:ABCD").unwrap();
        app.drag_and_hold("text:ABCD", point(px(240.), px(0.)), DragOptions::default())
            .unwrap();
        assert_eq!(app.screen().clipboard(), Some("before"));
        app.drop_held().unwrap();
        let copied = app.screen().clipboard().unwrap().to_owned();
        app.press_key("mod+c").unwrap();
        let selected = app.screen().clipboard().unwrap();
        assert!(selected.contains("中文  terminal"), "{selected:?}");
        assert_eq!(copied, if disable { "before" } else { selected });
        app.set_clipboard(Some("keep".into()));
        app.press("text:ABCD").unwrap();
        assert_eq!(app.screen().clipboard(), Some("keep"));
    }
}
