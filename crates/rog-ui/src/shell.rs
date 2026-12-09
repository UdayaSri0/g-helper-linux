use adw::prelude::*;
use gtk4 as gtk;

#[derive(Clone, Copy)]
pub struct NavigationItem {
    pub name: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
}

pub fn build_shell(
    stack: &adw::ViewStack,
    status_label: &gtk::Label,
    items: &[NavigationItem],
    app_icon_name: &str,
) -> adw::ToolbarView {
    let brand_mark = gtk::Image::from_icon_name(app_icon_name);
    brand_mark.set_pixel_size(30);
    brand_mark.add_css_class("brand-mark");

    let brand_text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let title = gtk::Label::new(Some("ROG Helper"));
    title.set_xalign(0.0);
    title.add_css_class("brand-title");
    let subtitle = gtk::Label::new(Some("Hardware Control Centre"));
    subtitle.set_xalign(0.0);
    subtitle.add_css_class("brand-subtitle");
    brand_text.append(&title);
    brand_text.append(&subtitle);

    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    brand.set_valign(gtk::Align::Center);
    brand.append(&brand_mark);
    brand.append(&brand_text);

    status_label.add_css_class("connection-status");
    status_label.set_text("Connecting…");

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&brand));
    header.pack_end(status_label);

    let shortcut_help = gtk::Button::builder()
        .icon_name("input-keyboard-symbolic")
        .tooltip_text("Keyboard Shortcuts")
        .action_name("win.keyboard-shortcuts")
        .build();
    shortcut_help.update_property(&[gtk::accessible::Property::Label("Keyboard Shortcuts")]);
    header.pack_end(&shortcut_help);

    let navigation = gtk::ListBox::new();
    navigation.add_css_class("navigation-list");
    navigation.set_selection_mode(gtk::SelectionMode::Single);
    navigation.set_activate_on_single_click(true);

    for item in items {
        let row = gtk::ListBoxRow::new();
        row.add_css_class("navigation-row");
        row.set_tooltip_text(Some(item.label));

        let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        content.set_margin_top(8);
        content.set_margin_bottom(8);
        content.set_margin_start(10);
        content.set_margin_end(10);

        let icon = gtk::Image::from_icon_name(item.icon);
        icon.set_pixel_size(17);
        icon.set_accessible_role(gtk::AccessibleRole::Img);
        let label = gtk::Label::new(Some(item.label));
        label.set_xalign(0.0);
        label.set_hexpand(true);

        content.append(&icon);
        content.append(&label);
        row.set_child(Some(&content));
        navigation.append(&row);
    }

    let names = items.iter().map(|item| item.name).collect::<Vec<_>>();
    let names_for_stack = names.clone();
    let stack_for_selection = stack.clone();
    navigation.connect_row_selected(move |_, row| {
        let Some(row) = row else {
            return;
        };
        if let Some(name) = names.get(row.index() as usize) {
            stack_for_selection.set_visible_child_name(name);
        }
    });
    if let Some(first) = navigation.row_at_index(0) {
        navigation.select_row(Some(&first));
    }
    let navigation_for_stack = navigation.clone();
    stack.connect_visible_child_name_notify(move |stack| {
        let Some(visible) = stack.visible_child_name() else {
            return;
        };
        if let Some(index) = names_for_stack
            .iter()
            .position(|name| *name == visible.as_str())
        {
            if let Some(row) = navigation_for_stack.row_at_index(index as i32) {
                navigation_for_stack.select_row(Some(&row));
            }
        }
    });

    let nav_header = gtk::Label::new(Some("CONTROL CENTRE"));
    nav_header.set_xalign(0.0);
    nav_header.add_css_class("navigation-caption");

    let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 12);
    sidebar.add_css_class("sidebar");
    sidebar.set_size_request(202, -1);
    sidebar.set_margin_top(14);
    sidebar.set_margin_bottom(14);
    sidebar.set_margin_start(10);
    sidebar.set_margin_end(10);
    sidebar.append(&nav_header);
    sidebar.append(&navigation);

    let separator = gtk::Separator::new(gtk::Orientation::Vertical);
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.set_vexpand(true);
    body.append(&sidebar);
    body.append(&separator);
    body.append(stack);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&body));
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_navigation_list(widget: &gtk::Widget) -> Option<gtk::ListBox> {
        if let Ok(list) = widget.clone().downcast::<gtk::ListBox>() {
            return Some(list);
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(list) = find_navigation_list(&current) {
                return Some(list);
            }
            child = current.next_sibling();
        }
        None
    }

    #[test]
    #[ignore = "requires a native GTK display"]
    fn view_stack_and_sidebar_selection_stay_synchronized() {
        gtk::init().expect("GTK display available");
        let stack = adw::ViewStack::new();
        stack.add_titled(
            &gtk::Label::new(Some("Dashboard")),
            Some("dashboard"),
            "Dashboard",
        );
        stack.add_titled(&gtk::Label::new(Some("CPU")), Some("cpu"), "CPU");
        let status = gtk::Label::new(None);
        let items = [
            NavigationItem {
                name: "dashboard",
                label: "Dashboard",
                icon: "computer-symbolic",
            },
            NavigationItem {
                name: "cpu",
                label: "CPU",
                icon: "cpu-symbolic",
            },
        ];
        let shell = build_shell(&stack, &status, &items, "computer-symbolic");
        let content = shell.content().expect("shell content");
        let navigation = find_navigation_list(&content).expect("sidebar list");

        stack.set_visible_child_name("cpu");
        assert_eq!(navigation.selected_row().unwrap().index(), 1);
        navigation.select_row(navigation.row_at_index(0).as_ref());
        assert_eq!(stack.visible_child_name().as_deref(), Some("dashboard"));
    }
}
