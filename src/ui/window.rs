use adw::prelude::*;
use gtk::prelude::*;

use super::pages;

mod pages {
    use adw::prelude::*;

    pub fn overview() -> adw::StatusPage {
        status_page(
            "system-run-symbolic",
            "Worker connection not available yet",
            "The new interface is being established. The read-only GNOME Boxes inventory will appear here when the worker connection is implemented.",
        )
    }

    pub fn machines() -> adw::StatusPage {
        status_page(
            "computer-symbolic",
            "Machine inventory is not connected",
            "Verified GNOME Boxes machines and their attached QCOW2 disks will be listed here. No filesystem-wide image scan is used as a substitute.",
        )
    }

    pub fn jobs() -> adw::StatusPage {
        status_page(
            "view-list-bullet-symbolic",
            "Job history is not connected",
            "Operations and their authoritative state will appear here once the independent worker and persistent job store are available.",
        )
    }

    pub fn logs() -> adw::StatusPage {
        status_page(
            "utilities-terminal-symbolic",
            "Persistent logs are not connected",
            "Structured worker events, filters and diagnostic export will be added with the logging service.",
        )
    }

    pub fn preferences() -> adw::StatusPage {
        status_page(
            "preferences-system-symbolic",
            "Preferences are not available yet",
            "Only settings with implemented and tested behavior will be exposed here.",
        )
    }

    fn status_page(icon: &str, title: &str, description: &str) -> adw::StatusPage {
        adw::StatusPage::builder()
            .icon_name(icon)
            .title(title)
            .description(description)
            .build()
    }
}

pub fn present(application: &adw::Application) {
    let stack = gtk::Stack::builder()
        .hexpand(true)
        .vexpand(true)
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();

    stack.add_titled(&pages::overview(), Some("overview"), "Overview");
    stack.add_titled(&pages::machines(), Some("machines"), "Machines");
    stack.add_titled(&pages::jobs(), Some("jobs"), "Jobs");
    stack.add_titled(&pages::logs(), Some("logs"), "Logs");
    stack.add_titled(&pages::preferences(), Some("preferences"), "Preferences");

    let content_toolbar = adw::ToolbarView::new();
    content_toolbar.add_top_bar(&adw::HeaderBar::new());
    content_toolbar.set_content(Some(&stack));

    let content_page = adw::NavigationPage::builder()
        .title("Overview")
        .child(&content_toolbar)
        .build();

    let navigation_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    navigation_list.add_css_class("navigation-sidebar");
    navigation_list.set_activate_on_single_click(true);

    let entries = [
        ("overview", "Overview", "go-home-symbolic"),
        ("machines", "Machines", "computer-symbolic"),
        ("jobs", "Jobs", "view-list-bullet-symbolic"),
        ("logs", "Logs", "utilities-terminal-symbolic"),
        ("preferences", "Preferences", "preferences-system-symbolic"),
    ];

    let mut overview_row = None;
    for (index, (page_id, title, icon_name)) in entries.iter().enumerate() {
        let row = gtk::ListBoxRow::new();
        let row_content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row_content.set_margin_top(8);
        row_content.set_margin_bottom(8);
        row_content.set_margin_start(12);
        row_content.set_margin_end(12);

        let icon = gtk::Image::from_icon_name(icon_name);
        icon.set_pixel_size(18);
        let label = gtk::Label::new(Some(title));
        label.set_xalign(0.0);
        label.set_hexpand(true);

        row_content.append(&icon);
        row_content.append(&label);
        row.set_child(Some(&row_content));
        navigation_list.append(&row);

        if index == 0 {
            overview_row = Some(row);
        }

        let _ = page_id;
    }

    let sidebar_content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sidebar_content.append(&navigation_list);

    let sidebar_toolbar = adw::ToolbarView::new();
    sidebar_toolbar.add_top_bar(&adw::HeaderBar::new());
    sidebar_toolbar.set_content(Some(&sidebar_content));

    let sidebar_page = adw::NavigationPage::builder()
        .title("Boxes Image Optimizer")
        .child(&sidebar_toolbar)
        .build();

    let split_view = adw::NavigationSplitView::builder()
        .sidebar(&sidebar_page)
        .content(&content_page)
        .min_sidebar_width(200.0)
        .max_sidebar_width(280.0)
        .sidebar_width_fraction(0.24)
        .build();

    let stack_for_navigation = stack.clone();
    let content_page_for_navigation = content_page.clone();
    let split_view_for_navigation = split_view.clone();
    navigation_list.connect_row_selected(move |_, row| {
        let Some(row) = row else {
            return;
        };

        let (page_id, title) = match row.index() {
            0 => ("overview", "Overview"),
            1 => ("machines", "Machines"),
            2 => ("jobs", "Jobs"),
            3 => ("logs", "Logs"),
            4 => ("preferences", "Preferences"),
            _ => return,
        };

        stack_for_navigation.set_visible_child_name(page_id);
        content_page_for_navigation.set_title(title);
        split_view_for_navigation.set_show_content(true);
    });

    if let Some(row) = overview_row {
        navigation_list.select_row(Some(&row));
    }

    let window = adw::ApplicationWindow::builder()
        .application(application)
        .default_width(1120)
        .default_height(760)
        .content(&split_view)
        .build();

    let narrow_layout = adw::Breakpoint::new(
        adw::BreakpointCondition::parse("max-width: 760sp")
            .expect("the narrow-layout breakpoint condition is valid"),
    );
    narrow_layout.add_setter(&split_view, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(narrow_layout);

    window.present();
}
