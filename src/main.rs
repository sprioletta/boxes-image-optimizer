use adw::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use boxes_image_optimizer::core::discovery::{DEFAULT_MAX_DEPTH, DiscoveryReport, discover_images};

fn main() {
    let application = adw::Application::builder()
        .application_id("io.github.sprioletta.BoxesImageOptimizer")
        .build();
    application.connect_activate(build_ui);
    application.run();
}

struct DiscoveryUi {
    scan_button: gtk::Button,
    dashboard_scan_button: gtk::Button,
    status_label: gtk::Label,
    results_list: gtk::ListBox,
    dashboard_count: gtk::Label,
    dashboard_storage: gtk::Label,
    images_count: gtk::Label,
    custom_roots: Rc<RefCell<Vec<PathBuf>>>,
    location_entry: gtk::Entry,
    locations_label: gtk::Label,
    locations_status: gtk::Label,
    add_location_button: gtk::Button,
    remove_location_button: gtk::Button,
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

    let dashboard_scan_button = gtk::Button::with_label("Analyze images");
    dashboard_scan_button.add_css_class("suggested-action");
    dashboard_scan_button.set_halign(gtk::Align::Start);

    let (dashboard, dashboard_count, dashboard_storage) =
        make_dashboard_page(&dashboard_scan_button);
    stack.add_named(&dashboard, Some("dashboard"));

    let (
        images,
        scan_button,
        status_label,
        results_list,
        images_count,
        location_entry,
        locations_label,
        locations_status,
        add_location_button,
        remove_location_button,
    ) = make_images_page();
    stack.add_named(&images, Some("images"));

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

        if name == "tasks" || name == "history" {
            let page = make_page(
                label,
                if name == "tasks" {
                    "Optimization tasks and progress will be displayed here."
                } else {
                    "Completed operations and reports will be recorded here."
                },
            );
            stack.add_named(&page, Some(name));
        }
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

    let discovery_ui = DiscoveryUi {
        scan_button,
        dashboard_scan_button,
        status_label,
        results_list,
        dashboard_count,
        dashboard_storage,
        images_count,
        custom_roots: Rc::new(RefCell::new(load_custom_discovery_roots())),
        location_entry,
        locations_label,
        locations_status,
        add_location_button,
        remove_location_button,
    };
    connect_discovery(&discovery_ui);

    window.present();
}

fn make_dashboard_page(scan_button: &gtk::Button) -> (gtk::Widget, gtk::Label, gtk::Label) {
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

    let (count_card, count_value) = make_metric_card("Images discovered", "0", "No scan performed");
    let (storage_card, storage_value) =
        make_metric_card("Image file size", "—", "Total size of discovered files");
    let (savings_card, _) = make_metric_card("Potential savings", "—", "Available after analysis");
    metrics.append(&count_card);
    metrics.append(&storage_card);
    metrics.append(&savings_card);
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
            "Inspect standard GNOME Boxes folders and your additional configured folders with qemu-img. The scan runs in the background and never changes image files.",
        )
        .halign(gtk::Align::Start)
        .wrap(true)
        .build();
    getting_started.append(&start_title);
    getting_started.append(&start_description);
    getting_started.append(scan_button);
    let getting_started_frame = gtk::Frame::new(None);
    getting_started_frame.add_css_class("card");
    getting_started_frame.set_child(Some(&getting_started));
    content.append(&getting_started_frame);

    let safety_note = gtk::Label::builder()
        .label("Safety first: qemu-img inspects image metadata in read-only mode. No image files are modified.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    content.append(&safety_note);

    (content.upcast(), count_value, storage_value)
}

fn make_metric_card(title: &str, value: &str, detail: &str) -> (gtk::Widget, gtk::Label) {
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
    (frame.upcast(), value_label)
}

fn make_images_page() -> (
    gtk::Widget,
    gtk::Button,
    gtk::Label,
    gtk::ListBox,
    gtk::Label,
    gtk::Entry,
    gtk::Label,
    gtk::Label,
    gtk::Button,
    gtk::Button,
) {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(16)
        .margin_top(28)
        .margin_bottom(28)
        .margin_start(28)
        .margin_end(28)
        .build();

    let heading = gtk::Label::builder()
        .label("Virtual disk images")
        .halign(gtk::Align::Start)
        .css_classes(["title-1"])
        .build();
    let description = gtk::Label::builder()
        .label("Identify virtual disk formats from file contents in standard GNOME Boxes locations and any custom folders you add.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    let toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .build();
    let scan_button = gtk::Button::with_label("Analyze images");
    scan_button.add_css_class("suggested-action");
    let images_count = gtk::Label::builder()
        .label("0 images")
        .halign(gtk::Align::End)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();
    toolbar.append(&scan_button);
    toolbar.append(&images_count);

    let status_label = gtk::Label::builder()
        .label("No scan performed. Select Analyze images to begin.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    let locations_heading = gtk::Label::builder()
        .label("Additional scan folders")
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();
    let locations_description = gtk::Label::builder()
        .label("Optionally include other folders containing virtual disk images. Default GNOME Boxes folders remain included.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let location_entry = gtk::Entry::builder()
        .placeholder_text("/path/to/virtual-machines")
        .hexpand(true)
        .build();
    let add_location_button = gtk::Button::with_label("Add folder");
    let remove_location_button = gtk::Button::with_label("Remove typed folder");
    let location_controls = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    location_controls.append(&location_entry);
    location_controls.append(&add_location_button);
    location_controls.append(&remove_location_button);
    let locations_label = gtk::Label::builder()
        .label("Loading custom folders…")
        .halign(gtk::Align::Start)
        .wrap(true)
        .selectable(true)
        .css_classes(["dim-label"])
        .build();
    let locations_status = gtk::Label::builder()
        .label("")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    let results_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .child(&results_list)
        .build();

    content.append(&heading);
    content.append(&description);
    content.append(&toolbar);
    content.append(&status_label);
    content.append(&locations_heading);
    content.append(&locations_description);
    content.append(&location_controls);
    content.append(&locations_label);
    content.append(&locations_status);
    content.append(&scrolled);

    (
        content.upcast(),
        scan_button,
        status_label,
        results_list,
        images_count,
        location_entry,
        locations_label,
        locations_status,
        add_location_button,
        remove_location_button,
    )
}

fn connect_discovery(ui: &DiscoveryUi) {
    refresh_custom_locations_label(&ui.custom_roots.borrow(), &ui.locations_label);

    {
        let roots = Rc::clone(&ui.custom_roots);
        let entry = ui.location_entry.clone();
        let label = ui.locations_label.clone();
        let status = ui.locations_status.clone();
        ui.add_location_button.connect_clicked(move |_| {
            let raw_path = entry.text().trim().to_string();
            if raw_path.is_empty() {
                status.set_label("Enter a folder path first.");
                return;
            }
            let path = PathBuf::from(&raw_path);
            if !path.is_dir() {
                status.set_label("The folder does not exist or is not accessible.");
                return;
            }
            let path = path.canonicalize().unwrap_or(path);
            let mut configured = roots.borrow_mut();
            if configured.contains(&path) {
                status.set_label("This folder is already in the custom scan list.");
                return;
            }
            let previous = configured.clone();
            configured.push(path);
            configured.sort();
            match save_custom_discovery_roots(&configured) {
                Ok(()) => {
                    refresh_custom_locations_label(&configured, &label);
                    status.set_label("Custom folder added and saved.");
                    entry.set_text("");
                }
                Err(error) => {
                    *configured = previous;
                    status.set_label(&format!("Could not save custom folders: {error}"));
                }
            }
        });
    }

    {
        let roots = Rc::clone(&ui.custom_roots);
        let entry = ui.location_entry.clone();
        let label = ui.locations_label.clone();
        let status = ui.locations_status.clone();
        ui.remove_location_button.connect_clicked(move |_| {
            let raw_path = entry.text().trim().to_string();
            if raw_path.is_empty() {
                status.set_label("Enter the exact folder path to remove.");
                return;
            }
            let requested = PathBuf::from(&raw_path);
            let requested = requested.canonicalize().unwrap_or(requested);
            let mut configured = roots.borrow_mut();
            let previous = configured.clone();
            let old_len = configured.len();
            configured.retain(|path| path != &requested);
            if configured.len() == old_len {
                status.set_label("That folder is not in the custom scan list.");
                return;
            }
            match save_custom_discovery_roots(&configured) {
                Ok(()) => {
                    refresh_custom_locations_label(&configured, &label);
                    status.set_label("Custom folder removed.");
                    entry.set_text("");
                }
                Err(error) => {
                    *configured = previous;
                    status.set_label(&format!("Could not save custom folders: {error}"));
                }
            }
        });
    }

    let scan_ui = (
        ui.scan_button.clone(),
        ui.dashboard_scan_button.clone(),
        ui.status_label.clone(),
        ui.results_list.clone(),
        ui.dashboard_count.clone(),
        ui.dashboard_storage.clone(),
        ui.images_count.clone(),
    );

    let custom_roots = Rc::clone(&ui.custom_roots);
    for button in [&ui.scan_button, &ui.dashboard_scan_button] {
        let (
            images_button,
            dashboard_button,
            status_label,
            results_list,
            dashboard_count,
            dashboard_storage,
            images_count,
        ) = scan_ui.clone();

        let custom_roots = Rc::clone(&custom_roots);
        button.connect_clicked(move |_| {
            images_button.set_sensitive(false);
            dashboard_button.set_sensitive(false);
            status_label.set_label("Inspecting configured folders with qemu-img… ");

            while let Some(child) = results_list.first_child() {
                results_list.remove(&child);
            }

            let mut roots = default_discovery_roots();
            roots.extend(custom_roots.borrow().iter().cloned());
            roots.sort();
            roots.dedup();
            let no_roots = roots.is_empty();

            // Clone GTK handles for this invocation. The clicked signal is an
            // Fn callback and may run more than once, so its captured handles
            // must remain available for subsequent clicks.
            let images_button = images_button.clone();
            let dashboard_button = dashboard_button.clone();
            let status_label = status_label.clone();
            let results_list = results_list.clone();
            let dashboard_count = dashboard_count.clone();
            let dashboard_storage = dashboard_storage.clone();
            let images_count = images_count.clone();

            gtk::glib::MainContext::default().spawn_local(async move {
                let result = gtk::gio::spawn_blocking(move || {
                    discover_images(&roots, DEFAULT_MAX_DEPTH)
                })
                .await;

                match result {
                    Ok(report) => update_discovery_view(
                        report,
                        no_roots,
                        &status_label,
                        &results_list,
                        &dashboard_count,
                        &dashboard_storage,
                        &images_count,
                    ),
                    Err(_) => {
                        status_label.set_label(
                            "The background scan could not be completed. No files were changed; try again.",
                        );
                        append_result_message(
                            &results_list,
                            "The discovery worker returned an unexpected error.",
                        );
                    }
                }

                images_button.set_sensitive(true);
                dashboard_button.set_sensitive(true);
            });
        });
    }
}

fn default_discovery_roots() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|path| path.join(".local/share")));

    let mut candidates = Vec::new();
    if let Some(data_home) = data_home {
        candidates.push(data_home.join("gnome-boxes/images"));
    }
    if let Some(home) = home {
        candidates.push(home.join(".var/app/org.gnome.Boxes/data/gnome-boxes/images"));
    }

    candidates
        .into_iter()
        .filter(|path| path.is_dir())
        .map(|path| path.canonicalize().unwrap_or(path))
        .collect()
}

fn custom_locations_file() -> Option<PathBuf> {
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|home| home.join(".config"))
        })?;
    Some(config_home.join("boxes-image-optimizer/locations.txt"))
}

fn load_custom_discovery_roots() -> Vec<PathBuf> {
    let Some(file) = custom_locations_file() else {
        return Vec::new();
    };
    let Ok(contents) = std::fs::read_to_string(file) else {
        return Vec::new();
    };

    let mut roots: Vec<PathBuf> = contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect();
    roots.sort();
    roots.dedup();
    roots
}

fn save_custom_discovery_roots(roots: &[PathBuf]) -> std::io::Result<()> {
    let Some(file) = custom_locations_file() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "neither XDG_CONFIG_HOME nor HOME is set",
        ));
    };
    let parent = file.parent().expect("configuration file has a parent");
    std::fs::create_dir_all(parent)?;
    let contents = roots
        .iter()
        .map(|path| path.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(file, contents)
}

fn refresh_custom_locations_label(roots: &[PathBuf], label: &gtk::Label) {
    if roots.is_empty() {
        label.set_label("No custom folders configured.");
    } else {
        let text = roots
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        label.set_label(&text);
    }
}

fn update_discovery_view(
    report: DiscoveryReport,
    no_roots: bool,
    status_label: &gtk::Label,
    results_list: &gtk::ListBox,
    dashboard_count: &gtk::Label,
    dashboard_storage: &gtk::Label,
    images_count: &gtk::Label,
) {
    let image_count = report.candidates.len();
    let total_bytes = report
        .candidates
        .iter()
        .map(|candidate| candidate.file_size)
        .fold(0_u64, |total, size| total.saturating_add(size));

    dashboard_count.set_label(&image_count.to_string());
    dashboard_storage.set_label(&format_size(total_bytes));
    images_count.set_label(&format!("{image_count} images"));

    if no_roots {
        status_label.set_label(
            "No existing scan folders were found. Add a custom folder below or configure a standard GNOME Boxes folder.",
        );
        append_result_message(
            results_list,
            "Standard locations: $XDG_DATA_HOME/gnome-boxes/images (or ~/.local/share/gnome-boxes/images) and ~/.var/app/org.gnome.Boxes/data/gnome-boxes/images",
        );
        return;
    }

    status_label.set_label(&format!(
        "Inspection complete: {image_count} image(s) identified, {} issue(s). Total file size: {}. No files were changed.",
        report.issues.len(),
        format_size(total_bytes)
    ));

    if report.candidates.is_empty() {
        append_result_message(
            results_list,
            "No supported virtual disk images were identified. Files with unknown formats and ambiguous RAW files are skipped.",
        );
    } else {
        for candidate in report.candidates {
            let row_content = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(12)
                .margin_top(10)
                .margin_bottom(10)
                .margin_start(12)
                .margin_end(12)
                .build();

            let details = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .hexpand(true)
                .build();
            let filename = candidate
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| candidate.path.display().to_string());
            let name_label = gtk::Label::builder()
                .label(filename)
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            let path_label = gtk::Label::builder()
                .label(candidate.path.display().to_string())
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(["dim-label"])
                .build();
            details.append(&name_label);
            details.append(&path_label);

            let format_label = gtk::Label::new(Some(candidate.format.as_str()));
            format_label.add_css_class("dim-label");
            let size_label = gtk::Label::new(Some(&format_size(candidate.file_size)));
            size_label.add_css_class("dim-label");

            row_content.append(&details);
            row_content.append(&format_label);
            row_content.append(&size_label);

            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&row_content));
            results_list.append(&row);
        }
    }

    for issue in report.issues {
        append_result_message(
            results_list,
            &format!("Could not scan {}: {}", issue.path.display(), issue.message),
        );
    }
}

fn append_result_message(results_list: &gtk::ListBox, message: &str) {
    let label = gtk::Label::builder()
        .label(message)
        .halign(gtk::Align::Start)
        .wrap(true)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&label));
    results_list.append(&row);
}

fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut size = bytes as f64;
    let mut unit = 0;

    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }

    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

fn make_page(title: &str, description: &str) -> gtk::Widget {
    let status = adw::StatusPage::builder()
        .title(title)
        .description(description)
        .icon_name("drive-harddisk-symbolic")
        .build();
    status.upcast()
}
