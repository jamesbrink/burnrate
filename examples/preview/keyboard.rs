//! Dashboard commands. Let egui dispatch navigation and activation to the
//! focused control, including standard text-editing keys and native modal focus.
use super::*;

fn page_shortcut(input: &mut InputState, page: usize) -> Option<usize> {
    let command_shift = Modifiers::COMMAND | Modifiers::SHIFT;
    if input.consume_key(command_shift, Key::OpenBracket)
        || input.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab)
    {
        return Some((page + 4) % 5);
    }
    if input.consume_key(command_shift, Key::CloseBracket)
        || input.consume_key(Modifiers::CTRL, Key::Tab)
    {
        return Some((page + 1) % 5);
    }
    [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5]
        .iter()
        .position(|&key| input.consume_key(Modifiers::COMMAND, key))
}

impl Preview {
    pub fn shortcuts(&mut self, ui: &Ui) {
        if self.detail.is_some() || self.manage.editing() {
            return;
        }
        if self.help && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.help = false;
            return;
        }
        if ui.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND, Key::Slash) || i.consume_key(Modifiers::NONE, Key::F1)
        }) {
            self.help = !self.help;
        }
        if self.help {
            return;
        }
        if let Some(page) = ui.input_mut(|i| page_shortcut(i, self.page)) {
            self.page = page;
            ui.memory_mut(|m| m.request_focus(ui.make_persistent_id(("page", page))));
        }
        if self.page != 0 && ui.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            self.page = 3;
        }
        if self.pending.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
            self.reload(ui.ctx());
        }
        // Give the first directional press an anchor even on a fresh launch.
        if ui.memory(|m| m.focused().is_none())
            && ui.input(|i| {
                !i.modifiers.any()
                    && [
                        Key::ArrowUp,
                        Key::ArrowDown,
                        Key::ArrowLeft,
                        Key::ArrowRight,
                    ]
                    .iter()
                    .any(|&k| i.key_pressed(k))
            })
        {
            ui.memory_mut(|m| m.request_focus(ui.make_persistent_id(("page", self.page))));
        }
    }

    pub fn shortcut_guide(&mut self, ui: &Ui) {
        let c = palette();
        let guide = Modal::new(Id::unique("keyboard-shortcuts"))
            .frame(
                Frame::NONE
                    .fill(c.panel)
                    .stroke(Stroke::new(1., c.rule))
                    .corner_radius(16)
                    .inner_margin(24),
            )
            .backdrop_color(Color32::from_black_alpha(145))
            .show(ui.ctx(), |ui| {
                ui.set_width(454.);
                let (head, _) = ui.allocate_exact_size(vec2(454., 46.), Sense::hover());
                let p = ui.painter();
                bold(
                    p,
                    head.left(),
                    head.center().y,
                    "Keyboard shortcuts",
                    21.,
                    c.text,
                );
                let close = click(
                    ui,
                    area(head.right() - 32., head.top() + 7., 32., 32.),
                    "close-help",
                );
                close.widget_info(|| {
                    WidgetInfo::labeled(Role::Button, true, "Close shortcut guide")
                });
                glyph(p, close.rect.center(), 6, c.soft);
                for (action, keys) in [
                    ("Switch sections", "⌘1 – ⌘5"),
                    ("Next or previous section", "Ctrl Tab  /  Ctrl Shift Tab"),
                    ("Move focus", "Tab  /  Shift Tab  /  Arrows"),
                    ("Activate a control", "Return  /  Space"),
                    ("Back in Insights", "⌘[  /  Esc"),
                    ("Move selected dates on the timeline", "←  /  →"),
                    ("Adjust end date on the timeline", "Shift ←  /  Shift →"),
                    ("Find accounts", "⌘F"),
                    ("Add account", "⌘N"),
                    ("Settings", "⌘,"),
                    ("Reload snapshot and local history", "⌘R"),
                    ("Close dashboard to menu bar", "⌘W  /  ⌘Q"),
                    ("Show or hide shortcuts", "⌘/  /  F1"),
                ] {
                    let (r, _) = ui.allocate_exact_size(vec2(454., 32.), Sense::hover());
                    let p = ui.painter();
                    line(p, r.left_top(), r.right_top(), c.rule);
                    label(p, r.left(), r.center().y, action, 14., c.text);
                    let keys = if cfg!(target_os = "macos") {
                        keys.to_string()
                    } else {
                        keys.replace('⌘', "Ctrl ")
                    };
                    right(p, r.right(), r.center().y, keys, 14., c.soft);
                }
                close.clicked()
            });
        if guide.inner || guide.should_close() {
            self.help = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_traversal_and_activation() {
        let ctx = Context::default();
        fonts(&ctx);
        let mut app = Preview::default();
        let mut frame = |key: Key, modifiers: Modifiers| {
            let mut out = ctx.run_ui(
                RawInput {
                    events: vec![Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ui| {
                    app.shortcuts(ui);
                    app.header(ui, area(0., 0., 1260., 70.));
                },
            );
            out.textures_delta.clear();
            (app.page, app.help)
        };
        assert_eq!(frame(Key::Num3, Modifiers::COMMAND).0, 2);
        frame(Key::Tab, Modifiers::NONE);
        assert_eq!(frame(Key::Enter, Modifiers::NONE).0, 3);
        frame(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(frame(Key::Space, Modifiers::NONE).0, 4);
        assert_eq!(frame(Key::Tab, Modifiers::CTRL).0, 0);
        assert_eq!(frame(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT).0, 4);
        assert!(frame(Key::Slash, Modifiers::COMMAND).1);
        assert_eq!(frame(Key::Num1, Modifiers::COMMAND).0, 4);
        assert!(!frame(Key::Escape, Modifiers::NONE).1);
    }
}
