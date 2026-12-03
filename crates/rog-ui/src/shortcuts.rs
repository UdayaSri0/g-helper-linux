use std::sync::{Arc, Mutex};

use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;

use crate::TrayNavigationTarget::{self, *};
use crate::{fan_widgets::CURVE_EDITOR_CSS_CLASS, queue_tray_navigation_request, SharedUiState};

#[derive(Clone, Copy)]
enum Action {
    Navigate(TrayNavigationTarget),
    Close,
    Quit,
    Help,
}

const BINDINGS: [(&str, Action); 13] = [
    ("<Control>1", Action::Navigate(Dashboard)),
    ("<Control>2", Action::Navigate(Cpu)),
    ("<Control>3", Action::Navigate(Gpu)),
    ("<Control>4", Action::Navigate(Battery)),
    ("<Control>5", Action::Navigate(Memory)),
    ("<Control>6", Action::Navigate(Storage)),
    ("<Control>7", Action::Navigate(Cooling)),
    ("<Control>8", Action::Navigate(Lighting)),
    ("<Control>9", Action::Navigate(Diagnostics)),
    ("<Control>comma", Action::Navigate(Settings)),
    ("<Control>w", Action::Close),
    ("<Control>q", Action::Quit),
    ("F1", Action::Help),
];

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Navigate(target) => target.label(),
            Self::Close => "Close Window",
            Self::Quit => "Quit",
            Self::Help => "Keyboard Shortcuts",
        }
    }
}

pub fn install(window: &adw::ApplicationWindow, shared: &Arc<Mutex<SharedUiState>>) {
    let help = gtk::gio::SimpleAction::new("keyboard-shortcuts", None);
    let weak_window = window.downgrade();
    help.connect_activate(move |_, _| {
        if let Some(window) = weak_window.upgrade() {
            show_help(&window);
        }
    });
    window.add_action(&help);

    let controller = gtk::ShortcutController::new();
    controller.set_scope(gtk::ShortcutScope::Local);
    controller.set_propagation_phase(gtk::PropagationPhase::Bubble);
    for (accelerator, action) in BINDINGS {
        let trigger =
            gtk::ShortcutTrigger::parse_string(accelerator).expect("valid application shortcut");
        let shared = shared.clone();
        let callback = gtk::CallbackAction::new(move |widget, _| {
            let Some(window) = widget.downcast_ref::<adw::ApplicationWindow>() else {
                return glib::Propagation::Proceed;
            };
            if shortcuts_blocked(window) {
                return glib::Propagation::Proceed;
            }
            let handled = match action {
                Action::Navigate(target) => shared
                    .lock()
                    .is_ok_and(|mut state| queue_tray_navigation_request(&mut state, target.id())),
                Action::Close => {
                    window.close();
                    true
                }
                Action::Quit => {
                    if let Ok(mut state) = shared.lock() {
                        state.quit = true;
                    }
                    if let Some(app) = window.application() {
                        app.quit();
                    }
                    true
                }
                Action::Help => {
                    WidgetExt::activate_action(window, "win.keyboard-shortcuts", None).is_ok()
                }
            };
            handled.into()
        });
        controller.add_shortcut(gtk::Shortcut::new(Some(trigger), Some(callback)));
    }
    window.add_controller(controller);
}

fn shortcuts_blocked(window: &adw::ApplicationWindow) -> bool {
    let mut focus = GtkWindowExt::focus(window);
    while let Some(widget) = focus {
        if widget.is::<gtk::Editable>()
            || widget.is::<gtk::TextView>()
            || widget.is::<gtk::SpinButton>()
            || widget.has_css_class(CURVE_EDITOR_CSS_CLASS)
        {
            return true;
        }
        focus = widget.parent();
    }

    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
        .any(|dialog| dialog.is_modal() && dialog.is_visible())
}

fn show_help(parent: &adw::ApplicationWindow) {
    let group = adw::PreferencesGroup::new();
    for (accelerator, action) in BINDINGS {
        let row = adw::ActionRow::new();
        row.set_title(action.label());
        let label = gtk::ShortcutLabel::new(accelerator);
        label.set_valign(gtk::Align::Center);
        row.add_suffix(&label);
        group.add(&row);
    }
    let page = adw::PreferencesPage::new();
    page.add(&group);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));

    adw::Window::builder()
        .title(Action::Help.label())
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .default_width(440)
        .default_height(560)
        .content(&toolbar)
        .build()
        .present();
}

#[cfg(test)]
mod tests {
    use super::install;
    use crate::{
        fan_widgets::CurvePreview, queue_tray_navigation_request, take_tray_navigation_request,
        SharedUiState, TrayNavigationRequest,
    };
    use adw::prelude::*;
    use gtk::glib;
    use gtk4 as gtk;
    use std::sync::{Arc, Mutex};

    const EXPECTED: [(&str, &str, Option<&str>); 13] = [
        ("<Control>1", "Dashboard", Some("dashboard")),
        ("<Control>2", "CPU", Some("cpu")),
        ("<Control>3", "GPU", Some("gpu")),
        ("<Control>4", "Battery", Some("battery")),
        ("<Control>5", "Memory", Some("ram")),
        ("<Control>6", "Storage", Some("storage")),
        ("<Control>7", "Cooling", Some("fans")),
        ("<Control>8", "Lighting", Some("lighting")),
        ("<Control>9", "Diagnostics", Some("diagnostics")),
        ("<Control>comma", "Settings", Some("settings")),
        ("<Control>w", "Close Window", None),
        ("<Control>q", "Quit", None),
        ("F1", "Keyboard Shortcuts", None),
    ];

    fn descendants(widget: &impl IsA<gtk::Widget>) -> impl Iterator<Item = gtk::Widget> {
        let mut remaining = vec![widget.as_ref().clone()];
        std::iter::from_fn(move || {
            let widget = remaining.pop()?;
            let mut child = widget.last_child();
            while let Some(current) = child {
                child = current.prev_sibling();
                remaining.push(current);
            }
            Some(widget)
        })
    }

    #[test]
    #[ignore = "requires a native GTK display"]
    fn installed_shortcuts_dispatch_and_preserve_editor_keys() {
        adw::init().expect("GTK display available");
        let shared = Arc::new(Mutex::new(SharedUiState::default()));
        shared.lock().unwrap().settings.ui.close_behavior = rog_core::CloseBehavior::MinimizeToTray;
        let app = adw::Application::new(
            Some("io.github.roghelper.ShortcutsTest"),
            gtk::gio::ApplicationFlags::NON_UNIQUE,
        );
        app.register(None::<&gtk::gio::Cancellable>)
            .expect("register shortcut test application");
        let window = adw::ApplicationWindow::builder().application(&app).build();
        let curve = CurvePreview::new();
        let entry = gtk::Entry::new();
        let text_view = gtk::TextView::new();
        let spin = gtk::SpinButton::with_range(0.0, 10.0, 1.0);
        let controls = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for widget in [
            entry.upcast_ref::<gtk::Widget>(),
            text_view.upcast_ref(),
            spin.upcast_ref(),
            curve.widget().upcast_ref(),
        ] {
            controls.append(widget);
        }
        let stack = adw::ViewStack::new();
        stack.add_titled(&controls, Some("dashboard"), "Dashboard");
        let shell =
            crate::shell::build_shell(&stack, &gtk::Label::new(None), &[], "computer-symbolic");
        window.set_content(Some(&shell));
        install(&window, &shared);
        window.present();

        let controller = window
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .filter_map(|controller| controller.downcast::<gtk::ShortcutController>().ok())
            .find(|controller| controller.n_items() as usize == EXPECTED.len())
            .expect("window shortcut controller");
        assert_eq!(controller.scope(), gtk::ShortcutScope::Local);
        assert_eq!(
            controller.propagation_phase(),
            gtk::PropagationPhase::Bubble
        );
        let bindings = controller
            .iter::<glib::Object>()
            .map(|item| item.unwrap().downcast::<gtk::Shortcut>().unwrap())
            .collect::<Vec<_>>();
        let activate = |index: usize| {
            let binding = &bindings[index];
            binding.action().unwrap().activate(
                gtk::ShortcutActionFlags::EXCLUSIVE,
                &window,
                binding.arguments().as_ref(),
            )
        };
        gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        for (index, (accelerator, _, route)) in EXPECTED.iter().enumerate() {
            let actual = bindings[index].trigger().unwrap();
            let expected = gtk::ShortcutTrigger::parse_string(accelerator).unwrap();
            assert_eq!(actual.to_str(), expected.to_str());
            if let Some(route) = route {
                assert!(activate(index), "{accelerator}");
                let mut state = shared.lock().unwrap();
                assert!(state.show_window);
                assert!(matches!(
                    take_tray_navigation_request(&mut state),
                    Some(TrayNavigationRequest::Page(target)) if target.id() == *route
                ));
            }
        }

        for editor in [
            entry.upcast_ref::<gtk::Widget>(),
            text_view.upcast_ref(),
            spin.upcast_ref(),
            curve.widget().upcast_ref(),
        ] {
            assert!(editor.grab_focus());
            for index in 0..bindings.len() {
                assert!(!activate(index), "shortcut {index} while editor owns focus");
            }
        }

        curve.set_enabled(true);
        let keys = curve
            .widget()
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .find_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
            .expect("fan curve key controller");
        let before = curve.points()[0];
        assert!(keys.emit_by_name::<bool>(
            "key-pressed",
            &[&gtk::gdk::Key::Up, &0u32, &gtk::gdk::ModifierType::empty()],
        ));
        assert_eq!(curve.points()[0], (before.0, before.1 + 1));
        gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        assert!(activate(12));
        let help_window = || {
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|child| child.downcast::<gtk::Window>().ok())
                .find(|child| {
                    child.is_visible()
                        && child.transient_for().as_ref() == Some(window.upcast_ref())
                })
                .expect("help window")
        };
        let help = help_window();
        assert!(help.is_modal());
        let help_rows = descendants(&help)
            .filter_map(|widget| widget.downcast::<adw::ActionRow>().ok())
            .map(|row| {
                let shortcut = descendants(&row)
                    .find_map(|widget| widget.downcast::<gtk::ShortcutLabel>().ok())
                    .expect("help row accelerator");
                (shortcut.accelerator(), row.title())
            })
            .collect::<Vec<_>>();
        assert_eq!(help_rows.len(), EXPECTED.len());
        for ((actual_key, actual_title), (accelerator, title, _)) in help_rows.iter().zip(EXPECTED)
        {
            assert_eq!(actual_key.as_deref(), Some(accelerator));
            assert_eq!(actual_title, title);
        }
        assert!(!activate(1), "modal suppresses parent navigation");
        assert!(!activate(11), "modal suppresses explicit quit");
        help.destroy();

        let help_button = descendants(&window)
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.action_name().as_deref() == Some("win.keyboard-shortcuts"))
            .expect("header shortcut help button");
        help_button.emit_clicked();
        help_window().destroy();

        let close_shared = shared.clone();
        let close_app = app.clone();
        window.connect_close_request(move |window| {
            crate::handle_window_close(window, &close_shared, &close_app)
        });
        assert!(activate(10));
        assert!(
            window.is_visible(),
            "Ctrl+W must keep the window visible without a usable tray"
        );
        assert!(shared.lock().unwrap().pending_toast.is_some());
        assert!(!shared.lock().unwrap().quit);
        assert!(activate(11));
        assert!(shared.lock().unwrap().quit);
        assert!(
            window.is_visible(),
            "Ctrl+Q quits explicitly without routing through close-to-tray"
        );

        let mut state = shared.lock().unwrap();
        assert!(state.quit);
        assert!(!queue_tray_navigation_request(&mut state, "setup"));
        assert_eq!(take_tray_navigation_request(&mut state), None);
        assert!(state.pending_profile.is_none());
        assert!(state.pending_gpu_mode.is_none());
        assert!(state.pending_battery_limit.is_none());
        assert!(state.pending_cpu_actions.is_empty());
        assert!(state.pending_lighting.is_none());
        assert!(state.pending_fan_action.is_none());
        assert!(state.pending_display_apply.is_none());
        drop(state);
        window.destroy();
    }
}
