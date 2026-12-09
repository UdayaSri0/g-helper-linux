use futures_util::StreamExt;
use rog_core::CloseBehavior;
use zbus::{fdo::DBusProxy, Connection};

const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";

#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher"
)]
trait StatusNotifierWatcher {
    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> zbus::Result<Vec<String>>;

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> zbus::Result<bool>;

    #[zbus(signal)]
    fn status_notifier_item_registered(&self, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    fn status_notifier_item_unregistered(&self, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    fn status_notifier_host_registered(&self) -> zbus::Result<()>;

    #[zbus(signal)]
    fn status_notifier_host_unregistered(&self) -> zbus::Result<()>;
}

pub(crate) async fn monitor<F>(item_name_prefix: String, publish: F) -> zbus::Result<()>
where
    F: Fn(TrayAvailability) + Send + Sync + 'static,
{
    monitor_on_connection(Connection::session().await?, item_name_prefix, publish).await
}

async fn monitor_on_connection<F>(
    connection: Connection,
    item_name_prefix: String,
    publish: F,
) -> zbus::Result<()>
where
    F: Fn(TrayAvailability) + Send + Sync + 'static,
{
    let dbus = DBusProxy::new(&connection).await?;
    let watcher = StatusNotifierWatcherProxy::builder(&connection)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    let watcher_bus_name = zbus::names::BusName::try_from(WATCHER_NAME)
        .expect("StatusNotifierWatcher is a valid D-Bus name");
    let mut owner_changes = dbus.receive_name_owner_changed().await?;
    let mut item_registered = watcher.receive_status_notifier_item_registered().await?;
    let mut item_unregistered = watcher.receive_status_notifier_item_unregistered().await?;
    let mut host_registered = watcher.receive_status_notifier_host_registered().await?;
    let mut host_unregistered = watcher.receive_status_notifier_host_unregistered().await?;

    let reconcile = || async {
        let availability = if !dbus
            .name_has_owner(watcher_bus_name.clone())
            .await
            .unwrap_or(false)
        {
            TrayAvailability::WatcherUnavailable
        } else {
            match (
                watcher.is_status_notifier_host_registered().await,
                watcher.registered_status_notifier_items().await,
            ) {
                (Ok(false), _) => TrayAvailability::HostUnavailable,
                (Ok(true), Ok(items))
                    if items
                        .iter()
                        .any(|item| item_matches(item, &item_name_prefix)) =>
                {
                    TrayAvailability::Registered
                }
                (Ok(true), Ok(_)) => TrayAvailability::RegistrationPending,
                _ => TrayAvailability::RegistrationFailed,
            }
        };
        publish(availability);
    };

    reconcile().await;
    loop {
        tokio::select! {
            signal = owner_changes.next() => {
                let Some(signal) = signal else {
                    publish(TrayAvailability::WatcherUnavailable);
                    return Ok(());
                };
                if signal.args().is_ok_and(|args| args.name.as_str() == WATCHER_NAME) {
                    reconcile().await;
                }
            }
            signal = item_registered.next() => {
                if signal.is_none() {
                    publish(TrayAvailability::WatcherUnavailable);
                    return Ok(());
                }
                reconcile().await;
            }
            signal = item_unregistered.next() => {
                if signal.is_none() {
                    publish(TrayAvailability::WatcherUnavailable);
                    return Ok(());
                }
                reconcile().await;
            }
            signal = host_registered.next() => {
                if signal.is_none() {
                    publish(TrayAvailability::WatcherUnavailable);
                    return Ok(());
                }
                reconcile().await;
            }
            signal = host_unregistered.next() => {
                if signal.is_none() {
                    publish(TrayAvailability::WatcherUnavailable);
                    return Ok(());
                }
                publish(TrayAvailability::HostDisconnected);
            }
        }
    }
}

fn item_matches(item: &str, prefix: &str) -> bool {
    item.split('/')
        .next()
        .unwrap_or(item)
        .strip_prefix(prefix)
        .is_some_and(|instance| {
            !instance.is_empty() && instance.bytes().all(|b| b.is_ascii_digit())
        })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum TrayAvailability {
    #[default]
    Unknown,
    WatcherUnavailable,
    HostUnavailable,
    HostDisconnected,
    RegistrationPending,
    RegistrationFailed,
    Registered,
}

impl TrayAvailability {
    pub(crate) fn is_usable(self) -> bool {
        self == Self::Registered
    }
}

pub(crate) fn should_hide_on_close(
    behavior: CloseBehavior,
    availability: TrayAvailability,
) -> bool {
    behavior == CloseBehavior::MinimizeToTray && availability.is_usable()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowEffect {
    None,
    Hide,
    Restore,
    Quit,
}

#[derive(Debug)]
pub(crate) struct TrayWindowLifecycle {
    availability: TrayAvailability,
    start_minimized_pending: bool,
    interacted: bool,
    hidden_for_tray: bool,
}

impl TrayWindowLifecycle {
    pub(crate) fn new(start_minimized: bool) -> Self {
        Self {
            availability: TrayAvailability::Unknown,
            start_minimized_pending: start_minimized,
            interacted: false,
            hidden_for_tray: false,
        }
    }

    pub(crate) fn availability(&self) -> TrayAvailability {
        self.availability
    }

    pub(crate) fn start_minimized_pending(&self) -> bool {
        self.start_minimized_pending && !self.interacted
    }

    pub(crate) fn set_availability(&mut self, availability: TrayAvailability) -> WindowEffect {
        if self.availability == TrayAvailability::RegistrationFailed
            && availability == TrayAvailability::RegistrationPending
        {
            return WindowEffect::None;
        }
        self.availability = availability;
        if availability.is_usable() {
            if self.start_minimized_pending && !self.interacted {
                self.start_minimized_pending = false;
                self.hidden_for_tray = true;
                return WindowEffect::Hide;
            }
        } else if self.hidden_for_tray {
            self.hidden_for_tray = false;
            return WindowEffect::Restore;
        }
        WindowEffect::None
    }

    pub(crate) fn close(&mut self, behavior: CloseBehavior) -> WindowEffect {
        self.interacted = true;
        self.start_minimized_pending = false;
        if should_hide_on_close(behavior, self.availability) {
            self.hidden_for_tray = true;
            WindowEffect::Hide
        } else if behavior == CloseBehavior::MinimizeToTray {
            WindowEffect::None
        } else {
            WindowEffect::Quit
        }
    }

    pub(crate) fn user_interacted(&mut self) {
        self.interacted = true;
        self.start_minimized_pending = false;
    }

    pub(crate) fn window_shown(&mut self) {
        self.hidden_for_tray = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::prelude::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct PrivateBus(Child);

    impl PrivateBus {
        fn start() -> (Self, String) {
            let mut child = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("dbus-daemon is required for the private watcher fixture");
            let mut address = String::new();
            BufReader::new(child.stdout.take().expect("dbus address pipe"))
                .read_line(&mut address)
                .expect("read private bus address");
            (Self(child), address.trim().to_string())
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[derive(Default)]
    struct MockWatcherState {
        host_registered: bool,
        items: Vec<String>,
    }

    struct MockWatcher(Arc<Mutex<MockWatcherState>>);

    type MockMenuLayout = (
        i32,
        std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
        Vec<zbus::zvariant::OwnedValue>,
    );

    fn menu_item_id(layout: &MockMenuLayout, label: &str) -> Option<i32> {
        if layout
            .1
            .get("label")
            .and_then(|label| String::try_from(label.clone()).ok())
            .as_deref()
            == Some(label)
        {
            return Some(layout.0);
        }
        layout.2.iter().find_map(|child| {
            let structure = zbus::zvariant::Structure::try_from(child.clone()).ok()?;
            let child = MockMenuLayout::try_from(structure).ok()?;
            menu_item_id(&child, label)
        })
    }

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl MockWatcher {
        fn register_status_notifier_item(&self, service: &str) -> zbus::fdo::Result<()> {
            self.0.lock().unwrap().items.push(service.to_string());
            Ok(())
        }

        #[zbus(property)]
        fn registered_status_notifier_items(&self) -> Vec<String> {
            self.0.lock().unwrap().items.clone()
        }

        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            self.0.lock().unwrap().host_registered
        }
    }

    #[test]
    fn unknown_tray_never_allows_close_to_hide_the_window() {
        let mut lifecycle = TrayWindowLifecycle::new(false);
        assert_eq!(
            lifecycle.close(CloseBehavior::MinimizeToTray),
            WindowEffect::None
        );
    }

    #[test]
    fn start_minimized_waits_for_a_registered_item_and_user_input_cancels_it() {
        let mut lifecycle = TrayWindowLifecycle::new(true);
        assert_eq!(
            lifecycle.set_availability(TrayAvailability::HostUnavailable),
            WindowEffect::None
        );
        lifecycle.user_interacted();
        assert_eq!(
            lifecycle.set_availability(TrayAvailability::Registered),
            WindowEffect::None
        );
    }

    #[test]
    fn host_loss_restores_hidden_window_once_and_reconnect_does_not_hide_it() {
        let mut lifecycle = TrayWindowLifecycle::new(true);
        assert_eq!(
            lifecycle.set_availability(TrayAvailability::Registered),
            WindowEffect::Hide
        );
        assert_eq!(
            lifecycle.set_availability(TrayAvailability::HostDisconnected),
            WindowEffect::Restore
        );
        assert_eq!(
            lifecycle.set_availability(TrayAvailability::WatcherUnavailable),
            WindowEffect::None
        );
        assert_eq!(
            lifecycle.set_availability(TrayAvailability::Registered),
            WindowEffect::None
        );
    }

    #[test]
    fn explicit_exit_policy_is_not_hidden_by_tray_state() {
        let mut lifecycle = TrayWindowLifecycle::new(false);
        assert_eq!(
            lifecycle.close(CloseBehavior::ExitApplication),
            WindowEffect::Quit
        );
    }

    #[test]
    fn ksni_registration_failure_keeps_saved_minimize_preference_but_never_hides() {
        use ksni::Tray;

        let shared = Arc::new(Mutex::new(crate::SharedUiState::default()));
        shared.lock().unwrap().settings.ui.close_behavior = CloseBehavior::MinimizeToTray;
        let tray = crate::RogTray {
            shared: shared.clone(),
            summary: "test".into(),
        };
        assert!(tray.watcher_offline(ksni::OfflineReason::Error(ksni::Error::WontShow)));

        let mut state = shared.lock().unwrap();
        assert_eq!(
            state.tray_window.availability(),
            TrayAvailability::RegistrationFailed
        );
        let behavior = state.settings.ui.close_behavior;
        assert_eq!(state.tray_window.close(behavior), WindowEffect::None);
        assert_eq!(
            state
                .tray_window
                .set_availability(TrayAvailability::RegistrationPending),
            WindowEffect::None
        );
        assert_eq!(
            state.tray_window.availability(),
            TrayAvailability::RegistrationFailed,
            "a reconciliation racing the ksni rejection must not mask it"
        );
        assert_eq!(
            state
                .tray_window
                .set_availability(TrayAvailability::Registered),
            WindowEffect::None
        );
        assert_eq!(
            state.tray_window.availability(),
            TrayAvailability::Registered
        );
        assert_eq!(
            state.settings.ui.close_behavior,
            CloseBehavior::MinimizeToTray
        );
    }

    #[test]
    fn unavailable_start_minimized_reports_visible_fallback_until_registration() {
        let shared = Arc::new(Mutex::new(crate::SharedUiState::default()));
        shared.lock().unwrap().tray_window = TrayWindowLifecycle::new(true);

        crate::apply_tray_availability(&shared, TrayAvailability::HostUnavailable);
        {
            let state = shared.lock().unwrap();
            assert!(!state.hide_window);
            assert!(state.pending_toast.is_some());
        }

        crate::apply_tray_availability(&shared, TrayAvailability::Registered);
        let state = shared.lock().unwrap();
        assert!(state.hide_window);
        assert!(state.pending_toast.is_none());
    }

    #[test]
    fn item_identity_accepts_ksni_names_and_optional_paths() {
        let prefix = "org.kde.StatusNotifierItem-123-";
        assert!(item_matches("org.kde.StatusNotifierItem-123-1", prefix));
        assert!(item_matches(
            "org.kde.StatusNotifierItem-123-2/StatusNotifierItem",
            prefix
        ));
        assert!(!item_matches("org.kde.StatusNotifierItem-124-1", prefix));
        assert!(!item_matches(
            "org.kde.StatusNotifierItem-123-other",
            prefix
        ));
    }

    #[tokio::test]
    async fn mock_watcher_tracks_late_registration_host_loss_and_restart() {
        let (_private_bus, address) = PrivateBus::start();
        let watcher_connection = zbus::connection::Builder::address(address.as_str())
            .expect("valid private bus address")
            .build()
            .await
            .expect("watcher connection");
        let monitor_connection = zbus::connection::Builder::address(address.as_str())
            .expect("valid private bus address")
            .build()
            .await
            .expect("monitor connection");
        let state = Arc::new(Mutex::new(MockWatcherState::default()));
        watcher_connection
            .object_server()
            .at("/StatusNotifierWatcher", MockWatcher(state.clone()))
            .await
            .expect("register mock watcher object");
        let (availability_tx, mut availability_rx) =
            tokio::sync::watch::channel(TrayAvailability::Unknown);
        let monitor_task = tokio::spawn(monitor_on_connection(
            monitor_connection,
            "org.kde.StatusNotifierItem-123-".to_string(),
            move |availability| {
                availability_tx.send_replace(availability);
            },
        ));

        wait_for_state(&mut availability_rx, TrayAvailability::WatcherUnavailable).await;
        watcher_connection
            .request_name(WATCHER_NAME)
            .await
            .expect("own mock watcher name");
        wait_for_state(&mut availability_rx, TrayAvailability::HostUnavailable).await;

        state.lock().unwrap().host_registered = true;
        emit_watcher_signal(&watcher_connection, "StatusNotifierHostRegistered").await;
        wait_for_state(&mut availability_rx, TrayAvailability::RegistrationPending).await;

        state
            .lock()
            .unwrap()
            .items
            .push("org.kde.StatusNotifierItem-123-1/StatusNotifierItem".to_string());
        emit_watcher_signal(&watcher_connection, "StatusNotifierItemRegistered").await;
        wait_for_state(&mut availability_rx, TrayAvailability::Registered).await;

        state.lock().unwrap().host_registered = false;
        emit_watcher_signal(&watcher_connection, "StatusNotifierHostUnregistered").await;
        wait_for_state(&mut availability_rx, TrayAvailability::HostDisconnected).await;

        state.lock().unwrap().host_registered = true;
        emit_watcher_signal(&watcher_connection, "StatusNotifierHostRegistered").await;
        wait_for_state(&mut availability_rx, TrayAvailability::Registered).await;
        watcher_connection
            .release_name(WATCHER_NAME)
            .await
            .expect("release mock watcher name");
        wait_for_state(&mut availability_rx, TrayAvailability::WatcherUnavailable).await;
        watcher_connection
            .request_name(WATCHER_NAME)
            .await
            .expect("restart mock watcher name");
        wait_for_state(&mut availability_rx, TrayAvailability::Registered).await;

        monitor_task.abort();
    }

    #[tokio::test]
    async fn watcher_reconciliation_does_not_mask_ksni_registration_failure() {
        use ksni::Tray;

        let (_private_bus, address) = PrivateBus::start();
        let watcher_connection = zbus::connection::Builder::address(address.as_str())
            .expect("valid private bus address")
            .build()
            .await
            .expect("watcher connection");
        let monitor_connection = zbus::connection::Builder::address(address.as_str())
            .expect("valid private bus address")
            .build()
            .await
            .expect("monitor connection");
        let state = Arc::new(Mutex::new(MockWatcherState {
            host_registered: true,
            ..MockWatcherState::default()
        }));
        watcher_connection
            .object_server()
            .at("/StatusNotifierWatcher", MockWatcher(state.clone()))
            .await
            .expect("register mock watcher object");

        let shared = Arc::new(Mutex::new(crate::SharedUiState::default()));
        let (availability_tx, mut availability_rx) =
            tokio::sync::watch::channel(TrayAvailability::Unknown);
        let publish_shared = shared.clone();
        let monitor_task = tokio::spawn(monitor_on_connection(
            monitor_connection,
            "org.kde.StatusNotifierItem-123-".to_string(),
            move |availability| {
                crate::apply_tray_availability(&publish_shared, availability);
                availability_tx.send_replace(
                    publish_shared
                        .lock()
                        .expect("tray state lock")
                        .tray_window
                        .availability(),
                );
            },
        ));

        watcher_connection
            .request_name(WATCHER_NAME)
            .await
            .expect("own mock watcher name");
        wait_for_state(&mut availability_rx, TrayAvailability::RegistrationPending).await;

        let tray = crate::RogTray {
            shared: shared.clone(),
            summary: "test".into(),
        };
        assert!(tray.watcher_offline(ksni::OfflineReason::Error(ksni::Error::WontShow)));
        assert_eq!(
            shared.lock().unwrap().tray_window.availability(),
            TrayAvailability::RegistrationFailed
        );

        emit_watcher_signal(&watcher_connection, "StatusNotifierHostRegistered").await;
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(
            shared.lock().unwrap().tray_window.availability(),
            TrayAvailability::RegistrationFailed,
            "a monitor reconciliation with no registered item must preserve ksni's rejection"
        );

        state
            .lock()
            .unwrap()
            .items
            .push("org.kde.StatusNotifierItem-123-1/StatusNotifierItem".to_string());
        emit_watcher_signal(&watcher_connection, "StatusNotifierItemRegistered").await;
        wait_for_state(&mut availability_rx, TrayAvailability::Registered).await;
        monitor_task.abort();
    }

    #[tokio::test]
    #[ignore = "run inside dbus-run-session in the native acceptance workflow"]
    async fn ksni_registers_the_production_item_and_activation_requests_window_restore() {
        use ksni::TrayMethods;

        let connection = Connection::session().await.expect("private session bus");
        let state = Arc::new(Mutex::new(MockWatcherState {
            host_registered: true,
            items: Vec::new(),
        }));
        connection
            .object_server()
            .at("/StatusNotifierWatcher", MockWatcher(state.clone()))
            .await
            .expect("register mock watcher object");
        connection
            .request_name(WATCHER_NAME)
            .await
            .expect("own mock watcher name");

        let shared = Arc::new(Mutex::new(crate::SharedUiState::default()));
        let tray = crate::RogTray {
            shared: shared.clone(),
            summary: "test".into(),
        };
        let handle = tray
            .assume_sni_available(false)
            .spawn()
            .await
            .expect("register candidate tray item with the mock watcher");
        let item_name = state
            .lock()
            .unwrap()
            .items
            .first()
            .cloned()
            .expect("ksni registration reached the watcher");
        assert!(item_name.starts_with(&format!(
            "org.kde.StatusNotifierItem-{}-",
            std::process::id()
        )));

        let item = zbus::Proxy::new(
            &connection,
            item_name.as_str(),
            "/StatusNotifierItem",
            "org.kde.StatusNotifierItem",
        )
        .await
        .expect("registered item proxy");
        let _: () = item
            .call("Activate", &(0_i32, 0_i32))
            .await
            .expect("invoke the real ksni activation method");
        assert!(shared.lock().unwrap().show_window);

        let menu = zbus::Proxy::new(
            &connection,
            item_name.as_str(),
            "/MenuBar",
            "com.canonical.dbusmenu",
        )
        .await
        .expect("registered dbusmenu proxy");
        let (_revision, layout): (u32, MockMenuLayout) = menu
            .call("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .await
            .expect("read production tray menu layout");
        let diagnostics_id = menu_item_id(&layout, "Diagnostics")
            .expect("Diagnostics navigation entry is in the production tray menu");
        let _: () = menu
            .call(
                "Event",
                &(
                    diagnostics_id,
                    "clicked",
                    zbus::zvariant::OwnedValue::from(0_u32),
                    0_u32,
                ),
            )
            .await
            .expect("activate Diagnostics through the dbusmenu protocol");
        assert!(matches!(
            crate::take_tray_navigation_request(&mut shared.lock().unwrap()),
            Some(crate::TrayNavigationRequest::Page(
                crate::TrayNavigationTarget::Diagnostics
            ))
        ));
        handle.shutdown().await;
    }

    #[test]
    fn production_tray_menu_activation_restores_navigates_and_quits_without_hardware_work() {
        use ksni::{menu::MenuItem, Tray};

        let shared = Arc::new(Mutex::new(crate::SharedUiState::default()));
        let mut tray = crate::RogTray {
            shared: shared.clone(),
            summary: "test".into(),
        };
        let menu = tray.menu();

        let open = menu
            .iter()
            .find_map(|item| match item {
                MenuItem::Standard(item) if item.label == "Open Main Window" => {
                    Some(&item.activate)
                }
                _ => None,
            })
            .expect("open window menu action");
        open(&mut tray);
        assert!(shared.lock().unwrap().show_window);

        let navigation = menu
            .iter()
            .find_map(|item| match item {
                MenuItem::SubMenu(item) if item.label == "Navigate" => Some(&item.submenu),
                _ => None,
            })
            .expect("navigation menu");
        let diagnostics = navigation
            .iter()
            .find_map(|item| match item {
                MenuItem::Standard(item) if item.label == "Diagnostics" => Some(&item.activate),
                _ => None,
            })
            .expect("diagnostics navigation action");
        diagnostics(&mut tray);
        assert!(matches!(
            crate::take_tray_navigation_request(&mut shared.lock().unwrap()),
            Some(crate::TrayNavigationRequest::Page(
                crate::TrayNavigationTarget::Diagnostics
            ))
        ));

        let about = menu
            .iter()
            .find_map(|item| match item {
                MenuItem::Standard(item) if item.label == "About" => Some(&item.activate),
                _ => None,
            })
            .expect("About menu action");
        about(&mut tray);
        assert!(matches!(
            crate::take_tray_navigation_request(&mut shared.lock().unwrap()),
            Some(crate::TrayNavigationRequest::About)
        ));

        let quit = menu
            .iter()
            .find_map(|item| match item {
                MenuItem::Standard(item) if item.label == "Quit" => Some(&item.activate),
                _ => None,
            })
            .expect("Quit menu action");
        quit(&mut tray);
        assert!(shared.lock().unwrap().quit);
        assert!(shared.lock().unwrap().pending_cpu_actions.is_empty());
        assert!(shared.lock().unwrap().pending_lighting.is_none());
        assert!(shared.lock().unwrap().pending_fan_action.is_none());
    }

    #[test]
    #[ignore = "run under Xvfb in the native acceptance workflow"]
    fn gtk_window_fallback_and_hidden_window_recovery() {
        gtk4::init().expect("GTK display required");
        let window = gtk4::Window::new();
        let mut lifecycle = TrayWindowLifecycle::new(true);
        crate::apply_window_effect(&window, WindowEffect::Restore);
        while gtk4::glib::MainContext::default().iteration(false) {}
        assert!(window.is_visible());

        assert_eq!(
            lifecycle.close(CloseBehavior::MinimizeToTray),
            WindowEffect::None
        );
        assert!(
            window.is_visible(),
            "unknown tray state must leave the window visible"
        );

        assert_eq!(
            lifecycle.set_availability(TrayAvailability::Registered),
            WindowEffect::None,
            "user interaction cancels pending start-minimized behavior"
        );

        let mut start_minimized = TrayWindowLifecycle::new(true);
        let hide = start_minimized.set_availability(TrayAvailability::Registered);
        assert_eq!(hide, WindowEffect::Hide);
        crate::apply_window_effect(&window, hide);
        while gtk4::glib::MainContext::default().iteration(false) {}
        assert!(!window.is_visible());

        let restore = start_minimized.set_availability(TrayAvailability::HostDisconnected);
        assert_eq!(restore, WindowEffect::Restore);
        crate::apply_window_effect(&window, restore);
        while gtk4::glib::MainContext::default().iteration(false) {}
        assert!(window.is_visible());
        window.close();
    }

    async fn wait_for_state(
        receiver: &mut tokio::sync::watch::Receiver<TrayAvailability>,
        expected: TrayAvailability,
    ) {
        if *receiver.borrow() == expected {
            return;
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                receiver
                    .changed()
                    .await
                    .expect("availability monitor remains active");
                if *receiver.borrow() == expected {
                    return;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for tray state {expected:?}"));
    }

    async fn emit_watcher_signal(connection: &Connection, signal: &str) {
        connection
            .emit_signal(
                None::<&str>,
                "/StatusNotifierWatcher",
                WATCHER_NAME,
                signal,
                &(),
            )
            .await
            .expect("emit mock watcher lifecycle signal");
    }
}
