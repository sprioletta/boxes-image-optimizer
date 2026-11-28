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
        let text = gtk::Label::builder().label(label).halign(gtk::Align::Start).build();
        row_box.append(&icon);
        row_box.append(&text);
        row.set_child(Some(&row_box));
        nav_list.append(&row);

        let page = make_page(label, match name {
            "dashboard" => "Welcome. Scan for virtual disk images to begin your analysis.",
            "images" => "Your discovered disk images will appear here. Discovery is not implemented yet.",
            "tasks" => "Optimization tasks and progress will be displayed here.",
            _ => "Completed operations and reports will be recorded here.",
        });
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

fn make_page(title: &str, description: &str) -> gtk::Widget {
    let status = adw::StatusPage::builder()
        .title(title)
        .description(description)
        .icon_name("drive-harddisk-symbolic")
        .build();
    status.upcast()
}
