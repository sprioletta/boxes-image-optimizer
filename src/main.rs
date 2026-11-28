use adw::prelude::*;

fn main() {
    let application = adw::Application::builder()
        .application_id("io.github.sprioletta.BoxesImageOptimizer")
        .build();
    application.connect_activate(build_ui);
    application.run();
}

fn build_ui(application: &adw::Application) {
    let window = adw::ApplicationWindow::builder()
        .application(application)
        .title("Boxes Image Optimizer")
        .default_width(1120)
        .default_height(760)
        .build();

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "Boxes Image Optimizer",
        "Virtual disk image management",
    )));

    let nav_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();
    nav_list.set_size_request(220, -1);

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(180)
        .hexpand(true)
        .vexpand(true)
        .build();

    let pages = [
        ("dashboard", "Dashboard", "view-grid-symbolic"),
        ("images", "Images", "drive-harddisk-symbolic"),
        ("tasks", "Tasks", "view-list-symbolic"),
        ("history", "History", "document-open-recent-symbolic"),
    ];

    for (name, label, icon_name) in pages {
        let row = gtk::ListBoxRow::new();
        let row_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        let icon = gtk::Image::from_icon_name(icon_name);
        let text = gtk::Label::builder()
            .label(label)
            .halign(gtk::Align::Start)
            .build();
        row_box.append(&icon);
        row_box.append(&text);
        row.set_child(Some(&row_box));
        nav_list.append(&row);

        let page = match name {
            "dashboard" => make_dashboard_page(),
            "images" => make_page(
                label,
                "Discovered virtual disk images will appear here. Discovery is not implemented yet.",
            ),
            "tasks" => make_page(
                label,
                "Optimization tasks and progress will be displayed here.",
            ),
            _ => make_page(
                label,
                "Completed operations and reports will be recorded here.",
            ),
        };
        stack.add_named(&page, Some(name));
    }

    nav_list.connect_row_selected({
        let stack = stack.clone();
        move |_, row| {
            if let Some(row) = row {
                match row.index() {
                    0 => stack.set_visible_child_name("dashboard"),
                    1 => stack.set_visible_child_name("images"),
                    2 => stack.set_visible_child_name("tasks"),
                    3 => stack.set_visible_child_name("history"),
                    _ => {}
                }
            }
        }
    });

    let first_row = nav_list.row_at_index(0);
    nav_list.select_row(first_row.as_ref());

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .build();
    body.append(&nav_list);

    let separator = gtk::Separator::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    body.append(&separator);
    body.append(&stack);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&body));
    window.set_content(Some(&toolbar));
    window.present();
}

fn make_dashboard_page() -> gtk::Widget {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(32)
        .margin_bottom(32)
        .margin_start(32)
        .margin_end(32)
        .build();

    let heading = gtk::Label::builder()
        .label("Overview")
        .halign(gtk::Align::Start)
        .css_classes(["title-1"])
        .build();
    let subtitle = gtk::Label::builder()
        .label("A clear view of your virtual disk image inventory.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    content.append(&heading);
    content.append(&subtitle);

    let metrics = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .homogeneous(true)
        .build();
    metrics.append(&make_metric_card(
        "Images discovered",
        "0",
        "No scan performed",
    ));
    metrics.append(&make_metric_card(
        "Storage analyzed",
        "—",
        "Awaiting discovery",
    ));
    metrics.append(&make_metric_card(
        "Potential savings",
        "—",
        "Available after analysis",
    ));
    content.append(&metrics);

    let section_title = gtk::Label::builder()
        .label("Get started")
        .halign(gtk::Align::Start)
        .css_classes(["title-2"])
        .build();
    content.append(&section_title);

    let getting_started = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    let start_title = gtk::Label::builder()
        .label("Discover virtual disk images")
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();
    let start_description = gtk::Label::builder()
        .label(
            "The discovery engine is the next development milestone. It will initially inspect supported locations without changing any files.",
        )
        .halign(gtk::Align::Start)
        .wrap(true)
        .build();
    let discovery_button = gtk::Button::with_label("Discovery not available yet");
    discovery_button.set_sensitive(false);
    discovery_button.set_halign(gtk::Align::Start);
    getting_started.append(&start_title);
    getting_started.append(&start_description);
    getting_started.append(&discovery_button);

    let getting_started_frame = gtk::Frame::new(None);
    getting_started_frame.add_css_class("card");
    getting_started_frame.set_child(Some(&getting_started));
    content.append(&getting_started_frame);

    let safety_note = gtk::Label::builder()
        .label("Safety first: this version does not scan, modify, or optimize disk image files.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    content.append(&safety_note);

    content.upcast()
}

fn make_metric_card(title: &str, value: &str, detail: &str) -> gtk::Widget {
    let card_content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let title_label = gtk::Label::builder()
        .label(title)
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let value_label = gtk::Label::builder()
        .label(value)
        .halign(gtk::Align::Start)
        .css_classes(["title-1"])
        .build();
    let detail_label = gtk::Label::builder()
        .label(detail)
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    card_content.append(&title_label);
    card_content.append(&value_label);
    card_content.append(&detail_label);

    let frame = gtk::Frame::new(None);
    frame.add_css_class("card");
    frame.set_child(Some(&card_content));
    frame.upcast()
}

fn make_page(title: &str, description: &str) -> gtk::Widget {
    let status = adw::StatusPage::builder()
        .title(title)
        .description(description)
        .icon_name("drive-harddisk-symbolic")
        .build();
    status.upcast()
}
