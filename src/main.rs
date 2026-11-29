use adw::prelude::*;
use boxes_image_optimizer::core::compression::{
    CompressionEstimate, ImageFingerprint, current_format_compression,
    estimate_current_format_compression,
};
use boxes_image_optimizer::core::discovery::{
    DEFAULT_MAX_DEPTH, DiscoveryReport, ImageCandidate, discover_images,
};
use boxes_image_optimizer::core::optimizer::ensure_image_not_in_use;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

type EstimateCallback = Box<dyn FnOnce(Result<CompressionEstimate, String>)>;

#[derive(Clone)]
struct EstimateManager {
    state: Rc<RefCell<EstimateQueue>>,
    logs: LogManager,
}

#[derive(Clone)]
struct LogManager {
    buffer: gtk::TextBuffer,
}

impl LogManager {
    fn log(&self, level: &str, message: impl AsRef<str>) {
        let timestamp = gtk::glib::DateTime::now_local()
            .ok()
            .and_then(|date| date.format("%Y-%m-%d %H:%M:%S").ok())
            .map(|formatted| formatted.to_string())
            .unwrap_or_else(|| "unknown-time".to_owned());
        let line = format!("[{timestamp}] [{level}] {}\n", message.as_ref());
        let tag_name = match level {
            "ERROR" => "log-error",
            "PERF" => "log-perf",
            "DEBUG" => "log-debug",
            _ => "log-info",
        };
        let mut end = self.buffer.end_iter();
        if let Some(tag) = self.buffer.tag_table().lookup(tag_name) {
            self.buffer.insert_with_tags(&mut end, &line, &[&tag]);
        } else {
            self.buffer.insert(&mut end, &line);
        }
    }
}

struct EstimateQueue {
    cache: HashMap<PathBuf, CachedEstimate>,
    pending: VecDeque<EstimateJob>,
    in_flight: HashMap<PathBuf, Vec<EstimateCallback>>,
    active: bool,
}

struct CachedEstimate {
    fingerprint: ImageFingerprint,
    estimate: CompressionEstimate,
}

struct EstimateJob {
    candidate: ImageCandidate,
    fingerprint: ImageFingerprint,
    callbacks: Vec<EstimateCallback>,
}

impl EstimateManager {
    fn new(logs: LogManager) -> Self {
        Self {
            state: Rc::new(RefCell::new(EstimateQueue {
                cache: HashMap::new(),
                pending: VecDeque::new(),
                in_flight: HashMap::new(),
                active: false,
            })),
            logs,
        }
    }
}

impl EstimateManager {
    fn request(
        &self,
        candidate: ImageCandidate,
        priority: bool,
        callback: impl FnOnce(Result<CompressionEstimate, String>) + 'static,
    ) {
        let path = candidate.path.clone();
        let fingerprint = match ImageFingerprint::from_path(&path) {
            Ok(fingerprint) => fingerprint,
            Err(error) => {
                callback(Err(error));
                return;
            }
        };
        let mut callback: Option<EstimateCallback> = Some(Box::new(callback));

        {
            let mut state = self.state.borrow_mut();
            if let Some(cached) = state.cache.get(&path) {
                if cached.fingerprint == fingerprint {
                    self.logs.log(
                        "DEBUG",
                        format!("Cached estimate reused: {}", path.display()),
                    );
                    callback.take().expect("callback is present")(Ok(cached.estimate.clone()));
                    return;
                }
            }

            if let Some(callbacks) = state.in_flight.get_mut(&path) {
                callbacks.push(callback.take().expect("callback is present"));
                return;
            }

            if let Some(index) = state
                .pending
                .iter()
                .position(|job| job.candidate.path == path)
            {
                let mut job = state.pending.remove(index).expect("queued job exists");
                job.callbacks
                    .push(callback.take().expect("callback is present"));
                if priority {
                    state.pending.push_front(job);
                } else {
                    state.pending.insert(index, job);
                }
                return;
            }

            let job = EstimateJob {
                candidate,
                fingerprint,
                callbacks: vec![callback.take().expect("callback is present")],
            };
            if priority {
                state.pending.push_front(job);
            } else {
                state.pending.push_back(job);
            }
        }
        self.pump();
    }

    fn cached_estimate(
        &self,
        path: &std::path::Path,
    ) -> Option<(ImageFingerprint, CompressionEstimate)> {
        let fingerprint = ImageFingerprint::from_path(path).ok()?;
        let state = self.state.borrow();
        let cached = state.cache.get(path)?;
        (cached.fingerprint == fingerprint)
            .then(|| (cached.fingerprint.clone(), cached.estimate.clone()))
    }

    fn pump(&self) {
        let job = {
            let mut state = self.state.borrow_mut();
            if state.active {
                return;
            }
            let Some(mut job) = state.pending.pop_front() else {
                return;
            };
            state.active = true;
            state.in_flight.insert(
                job.candidate.path.clone(),
                std::mem::take(&mut job.callbacks),
            );
            job
        };

        let manager = self.clone();
        gtk::glib::MainContext::default().spawn_local(async move {
            let path = job.candidate.path.clone();
            let path_label = path.display().to_string();
            manager
                .logs
                .log("INFO", format!("Estimation started: {path_label}"));
            let format = job.candidate.format;
            let details = job.candidate.details.clone();
            let estimate_path = path.clone();
            let result = gtk::gio::spawn_blocking(move || {
                estimate_current_format_compression(&estimate_path, format, &details)
            })
            .await
            .map_err(|error| {
                format!("The image optimization process could not be completed: {error:?}")
            })
            .and_then(|result| result);
            let result = match result {
                Ok(estimate) => match ImageFingerprint::from_path(&path) {
                    Ok(current) if current == job.fingerprint => Ok(estimate),
                    Ok(_) => Err(
                        "The image changed while its compression estimate was being calculated. Analyze it again."
                            .to_owned(),
                    ),
                    Err(error) => Err(error),
                },
                Err(error) => Err(error),
            };

            match &result {
                Ok(estimate) => {
                    for timing in &estimate.stage_timings {
                        manager
                            .logs
                            .log("PERF", format!("Estimate {path_label} — {timing}"));
                    }
                    manager
                        .logs
                        .log("INFO", format!("Estimation completed: {path_label}"));
                }
                Err(error) => manager.logs.log(
                    "ERROR",
                    format!("Estimation failed for {path_label}: {error}"),
                ),
            }

            let callbacks = {
                let mut state = manager.state.borrow_mut();
                if let Ok(estimate) = &result {
                    state.cache.insert(
                        job.candidate.path.clone(),
                        CachedEstimate {
                            fingerprint: job.fingerprint.clone(),
                            estimate: estimate.clone(),
                        },
                    );
                }
                state.active = false;
                state
                    .in_flight
                    .remove(&job.candidate.path)
                    .unwrap_or_default()
            };

            for callback in callbacks {
                callback(result.clone());
            }
            manager.pump();
        });
    }
}

fn main() {
    let application = adw::Application::builder()
        .application_id("io.github.sprioletta.BoxesImageOptimizer")
        .build();
    application.connect_activate(build_ui);
    application.run();
}

struct DiscoveryUi {
    scan_button: gtk::Button,
    status_label: gtk::Label,
    results_list: gtk::ListBox,
    details_panel: gtk::Box,
    candidates: Rc<RefCell<Vec<ImageCandidate>>>,
    dashboard_count: gtk::Label,
    dashboard_storage: gtk::Label,
    dashboard_savings_value: gtk::Label,
    dashboard_reduction_value: gtk::Label,
    dashboard_savings_detail: gtk::Label,
    dashboard_savings_progress: gtk::ProgressBar,
    dashboard_savings_status: gtk::Label,
    images_count: gtk::Label,
    result_count_label: gtk::Label,
    estimate_manager: EstimateManager,
    active_technical_popover: Rc<RefCell<Option<gtk::Popover>>>,
}

struct ImagesPage {
    widget: gtk::Widget,
    scan_button: gtk::Button,
    status_label: gtk::Label,
    results_list: gtk::ListBox,
    details_panel: gtk::Box,
    candidates: Rc<RefCell<Vec<ImageCandidate>>>,
    images_count: gtk::Label,
    result_count_label: gtk::Label,
    active_technical_popover: Rc<RefCell<Option<gtk::Popover>>>,
}

struct DiscoveryView<'a> {
    status_label: &'a gtk::Label,
    results_list: &'a gtk::ListBox,
    details_panel: &'a gtk::Box,
    candidates: &'a Rc<RefCell<Vec<ImageCandidate>>>,
    dashboard_count: &'a gtk::Label,
    dashboard_storage: &'a gtk::Label,
    images_count: &'a gtk::Label,
    result_count_label: &'a gtk::Label,
    dashboard_savings_value: &'a gtk::Label,
    dashboard_reduction_value: &'a gtk::Label,
    dashboard_savings_detail: &'a gtk::Label,
    dashboard_savings_progress: &'a gtk::ProgressBar,
    dashboard_savings_status: &'a gtk::Label,
    estimate_manager: &'a EstimateManager,
    active_technical_popover: &'a Rc<RefCell<Option<gtk::Popover>>>,
}

fn build_ui(application: &adw::Application) {
    install_app_typography_css();
    let window = adw::ApplicationWindow::builder()
        .application(application)
        .title("Boxes Image Optimizer")
        .default_width(1360)
        .default_height(900)
        .build();

    let keep_backup_setting = Rc::new(Cell::new(load_keep_backup_setting()));

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "Boxes Image Optimizer",
        "Discover, inspect and optimize virtual disk images",
    )));

    let help_action = gtk::gio::SimpleAction::new("help", None);
    help_action.connect_activate(|_, _| {
        let _ = gtk::gio::AppInfo::launch_default_for_uri(
            "https://github.com/sprioletta/boxes-image-optimizer/issues",
            None::<&gtk::gio::AppLaunchContext>,
        );
    });
    application.add_action(&help_action);

    let documentation_action = gtk::gio::SimpleAction::new("documentation", None);
    documentation_action.connect_activate(|_, _| {
        let _ = gtk::gio::AppInfo::launch_default_for_uri(
            "https://github.com/sprioletta/boxes-image-optimizer/tree/main/docs",
            None::<&gtk::gio::AppLaunchContext>,
        );
    });
    application.add_action(&documentation_action);

    let preferences_action = gtk::gio::SimpleAction::new("preferences", None);
    preferences_action.connect_activate({
        let window = window.clone();
        let keep_backup_setting = keep_backup_setting.clone();
        move |_, _| show_preferences(&window, &keep_backup_setting)
    });
    application.add_action(&preferences_action);

    let about_action = gtk::gio::SimpleAction::new("about", None);
    about_action.connect_activate({
        let window = window.clone();
        move |_, _| {
            let about = adw::AboutWindow::builder()
                .transient_for(&window)
                .application_name("Boxes Image Optimizer")
                .developer_name("Stéphane Prioletta")
                .copyright("© 2026 Stéphane Prioletta")
                .version(env!("CARGO_PKG_VERSION"))
                .website("https://github.com/sprioletta/boxes-image-optimizer")
                .issue_url("https://github.com/sprioletta/boxes-image-optimizer/issues")
                .comments(
                    "Created by Stéphane Prioletta. Development assistance provided by ChatGPT (OpenAI) for software design, implementation and documentation. Inspect and safely optimize virtual disk images used by GNOME Boxes and QEMU.",
                )
                .license_type(gtk::License::MitX11)
                .build();
            about.present();
        }
    });
    application.add_action(&about_action);

    let primary_menu = gtk::gio::Menu::new();
    primary_menu.append(Some("Preferences"), Some("app.preferences"));
    primary_menu.append(Some("Help"), Some("app.help"));
    primary_menu.append(Some("Documentation"), Some("app.documentation"));
    primary_menu.append(Some("About"), Some("app.about"));
    let app_menu = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Main Menu")
        .build();
    app_menu.set_popover(Some(&gtk::PopoverMenu::from_model(Some(&primary_menu))));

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

    let (
        dashboard,
        dashboard_count,
        dashboard_storage,
        dashboard_savings_value,
        dashboard_reduction_value,
        dashboard_savings_detail,
        dashboard_savings_progress,
        dashboard_savings_status,
    ) = make_dashboard_page();
    stack.add_named(&dashboard, Some("dashboard"));

    let (logs_page, logs_buffer) = make_logs_page();
    stack.add_named(&logs_page, Some("logs"));
    let estimate_manager = EstimateManager::new(LogManager {
        buffer: logs_buffer,
    });
    let images_page = make_images_page(
        estimate_manager.clone(),
        keep_backup_setting.clone(),
        &window,
    );
    stack.add_named(&images_page.widget, Some("images"));
    let scan_button = images_page.scan_button.clone();
    let status_label = images_page.status_label.clone();
    let results_list = images_page.results_list.clone();
    let details_panel = images_page.details_panel.clone();
    let candidates = images_page.candidates.clone();
    let images_count = images_page.images_count.clone();
    let result_count_label = images_page.result_count_label.clone();
    let active_technical_popover = images_page.active_technical_popover.clone();

    let pages = [
        ("Dashboard", "view-grid-symbolic"),
        ("Images", "drive-harddisk-symbolic"),
        ("Logs", "text-x-generic-symbolic"),
    ];

    for (label, icon_name) in pages {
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
    }

    nav_list.connect_row_selected({
        let stack = stack.clone();
        move |_, row| {
            if let Some(row) = row {
                match row.index() {
                    0 => stack.set_visible_child_name("dashboard"),
                    1 => stack.set_visible_child_name("images"),
                    2 => stack.set_visible_child_name("logs"),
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
    let sidebar = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    app_menu.set_halign(gtk::Align::Start);
    app_menu.set_margin_top(6);
    app_menu.set_margin_start(6);
    sidebar.append(&app_menu);
    sidebar.append(&nav_list);
    body.append(&sidebar);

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
        status_label,
        results_list,
        details_panel,
        candidates,
        dashboard_count,
        dashboard_storage,
        dashboard_savings_value,
        dashboard_reduction_value,
        dashboard_savings_detail,
        dashboard_savings_progress,
        dashboard_savings_status,
        images_count,
        result_count_label,
        estimate_manager,
        active_technical_popover,
    };
    connect_discovery(&discovery_ui);
    window.present();
    discovery_ui.scan_button.emit_clicked();
}

fn make_logs_page() -> (gtk::Widget, gtk::TextBuffer) {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    let heading = gtk::Label::builder()
        .label("Performance logs")
        .halign(gtk::Align::Start)
        .css_classes(["title-1"])
        .build();
    let description = gtk::Label::builder()
        .label("Internal timings for compression estimates and image conversions.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    let copy_button = gtk::Button::with_label("Copy logs");
    let export_button = gtk::Button::with_label("Export logs");
    let clear_button = gtk::Button::with_label("Clear logs");
    toolbar.append(&copy_button);
    toolbar.append(&export_button);
    toolbar.append(&clear_button);
    let export_status = gtk::Label::builder()
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label", "caption"])
        .build();

    let buffer = gtk::TextBuffer::new(None);
    for (name, foreground) in [
        ("log-info", "#3584e4"),
        ("log-perf", "#26a269"),
        ("log-error", "#e01b24"),
        ("log-debug", "#986a44"),
    ] {
        let tag = gtk::TextTag::builder()
            .name(name)
            .foreground(foreground)
            .build();
        buffer.tag_table().add(&tag);
    }
    let view = gtk::TextView::builder()
        .buffer(&buffer)
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::None)
        .left_margin(12)
        .right_margin(12)
        .top_margin(12)
        .bottom_margin(12)
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&view)
        .build();

    clear_button.connect_clicked({
        let buffer = buffer.clone();
        move |_| buffer.set_text("")
    });
    copy_button.connect_clicked({
        let buffer = buffer.clone();
        move |_| {
            if let Some(display) = gtk::gdk::Display::default() {
                let start = buffer.start_iter();
                let end = buffer.end_iter();
                display
                    .clipboard()
                    .set_text(&buffer.text(&start, &end, false));
            }
        }
    });
    export_button.connect_clicked({
        let buffer = buffer.clone();
        let export_status = export_status.clone();
        move |_| {
            let dialog = gtk::FileChooserNative::new(
                Some("Export performance logs"),
                None::<&gtk::Window>,
                gtk::FileChooserAction::Save,
                Some("Export"),
                Some("Cancel"),
            );
            dialog.set_current_name("boxes-image-optimizer.log");
            dialog.connect_response({
                let buffer = buffer.clone();
                let export_status = export_status.clone();
                move |dialog, response| {
                    if response == gtk::ResponseType::Accept {
                        if let Some(path) = dialog.file().and_then(|file| file.path()) {
                            let start = buffer.start_iter();
                            let end = buffer.end_iter();
                            let logs = buffer.text(&start, &end, false);
                            match fs::write(&path, logs.as_str()) {
                                Ok(()) => export_status
                                    .set_label(&format!("Logs exported to {}", path.display())),
                                Err(error) => export_status
                                    .set_label(&format!("Could not export logs: {error}")),
                            }
                        } else {
                            export_status
                                .set_label("The selected destination is not a local file.");
                        }
                    }
                }
            });
            dialog.show();
        }
    });

    content.append(&heading);
    content.append(&description);
    content.append(&toolbar);
    content.append(&export_status);
    content.append(&scrolled);
    (content.upcast(), buffer)
}

fn make_dashboard_page() -> (
    gtk::Widget,
    gtk::Label,
    gtk::Label,
    gtk::Label,
    gtk::Label,
    gtk::Label,
    gtk::ProgressBar,
    gtk::Label,
) {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(32)
        .margin_bottom(32)
        .margin_start(32)
        .margin_end(32)
        .build();

    let heading = gtk::Label::builder()
        .label("Dashboard")
        .halign(gtk::Align::Start)
        .css_classes(["title-1"])
        .build();
    let subtitle = gtk::Label::builder()
        .label("Monitor discovered images, storage usage and estimated compression savings.")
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

    let (count_card, count_value) =
        make_metric_card("Disk images", "0", "Detected in GNOME Boxes storage");
    let (storage_card, storage_value) =
        make_metric_card("Total image size", "—", "Combined size of discovered files");
    let (savings_card, savings_value) =
        make_metric_card("Estimated savings", "—", "Potential space recovered");
    let reduction_title = gtk::Label::builder()
        .label("Reduction")
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();
    let reduction_value = gtk::Label::builder()
        .label("—")
        .halign(gtk::Align::Start)
        .css_classes(["title-2"])
        .build();
    let savings_detail = gtk::Label::builder()
        .label("Based on sampled guest data. Actual compression results may differ.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let savings_progress = gtk::ProgressBar::builder()
        .show_text(true)
        .visible(false)
        .build();
    let savings_status = gtk::Label::builder()
        .label("Estimates are calculated automatically after discovery.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    if let Some(frame) = savings_card.downcast_ref::<gtk::Frame>() {
        if let Some(card_content) = frame.child().and_downcast::<gtk::Box>() {
            card_content.append(&reduction_title);
            card_content.append(&reduction_value);
            card_content.append(&savings_progress);
        }
    }
    metrics.append(&count_card);
    metrics.append(&storage_card);
    metrics.append(&savings_card);
    content.append(&metrics);
    content.append(&savings_detail);
    content.append(&savings_status);

    let section_title = gtk::Label::builder()
        .label("Image discovery")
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
        .label("Automatic inventory and analysis")
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();
    let start_description = gtk::Label::builder()
        .label(
            "At startup, the application checks the standard GNOME Boxes image folders and identifies supported virtual disk formats with QEMU. Discovery and diagnostics run in the background without modifying image files.",
        )
        .halign(gtk::Align::Start)
        .wrap(true)
        .build();
    getting_started.append(&start_title);
    getting_started.append(&start_description);
    let getting_started_frame = gtk::Frame::new(None);
    getting_started_frame.add_css_class("card");
    getting_started_frame.set_child(Some(&getting_started));
    content.append(&getting_started_frame);

    let safety_note = gtk::Label::builder()
        .label("Discovery and diagnostics are read-only. Image compression is a separate, explicitly confirmed operation that replaces the selected image only after verification.")
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    content.append(&safety_note);

    (
        content.upcast(),
        count_value,
        storage_value,
        savings_value,
        reduction_value,
        savings_detail,
        savings_progress,
        savings_status,
    )
}

fn start_dashboard_estimator(
    candidates: Vec<ImageCandidate>,
    manager: &EstimateManager,
    savings_value: &gtk::Label,
    reduction_value: &gtk::Label,
    savings_detail: &gtk::Label,
    progress: &gtk::ProgressBar,
    status: &gtk::Label,
) {
    let discovered = candidates.len();
    let eligible: Vec<_> = candidates
        .into_iter()
        .filter(|candidate| {
            ensure_image_not_in_use(&candidate.path, None).is_ok()
                && image_health(candidate) != ImageHealth::Critical
                && current_format_compression(candidate.format, &candidate.details)
                    .iter()
                    .any(|method| {
                        method.support
                            == boxes_image_optimizer::core::compression::SupportLevel::Supported
                    })
        })
        .collect();

    if eligible.is_empty() {
        savings_value.set_label("—");
        reduction_value.set_label("—");
        savings_detail.set_label(if discovered == 0 {
            "No images discovered."
        } else {
            "No images with supported native compression were found."
        });
        progress.set_visible(false);
        status.set_label("No eligible images to estimate.");
        return;
    }

    let total = eligible.len();
    progress.set_visible(true);
    progress.set_fraction(0.0);
    progress.set_text(Some(&format!("0 / {total} images")));
    savings_value.set_label("Estimating…");
    reduction_value.set_label("…");
    savings_detail.set_label(
        "Savings are estimated from sampled guest data; actual optimization results may differ.",
    );
    status.set_label(
        "Estimates are shared with the selected-image view; calculations run one at a time.",
    );

    let totals = Rc::new(RefCell::new((0_usize, 0_usize, 0_u64, 0_u64)));
    for candidate in eligible {
        let totals = totals.clone();
        let savings_value = savings_value.clone();
        let reduction_value = reduction_value.clone();
        let savings_detail = savings_detail.clone();
        let progress = progress.clone();
        let status = status.clone();
        manager.request(candidate, false, move |result| {
            let mut state = totals.borrow_mut();
            state.0 += 1;
            if let Ok(estimate) = result {
                state.1 += 1;
                state.2 = state.2.saturating_add(estimate.original_file_bytes);
                state.3 = state
                    .3
                    .saturating_add(estimate.deflate.estimated_final_file_bytes);
            }
            let (done, successful, original, final_size) = *state;
            progress.set_fraction(done as f64 / total as f64);
            progress.set_text(Some(&format!("{done} / {total} images")));
            status.set_label(&format!(
                "Completed {done} of {total} estimates · {successful} available · {} unavailable.",
                done - successful
            ));

            if done == total {
                if successful == 0 {
                    savings_value.set_label("—");
                    reduction_value.set_label("—");
                    savings_detail.set_label("No usable estimates were returned.");
                    status.set_label(&format!(
                        "No usable estimate was available for any of the {total} eligible images."
                    ));
                } else {
                    let saved = original.saturating_sub(final_size);
                    let percent = if original == 0 {
                        0.0
                    } else {
                        saved as f64 * 100.0 / original as f64
                    };
                    savings_value.set_label(&format_size(saved));
                    reduction_value.set_label(&format!("{percent:.1}%"));
                    savings_detail.set_label("");
                    let unavailable = total - successful;
                    let status_text = if unavailable == 0 {
                        String::new()
                    } else {
                        format!("{unavailable} estimates unavailable.")
                    };
                    status.set_label(&status_text);
                }
                progress.set_visible(false);
            }
        });
    }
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

fn make_images_page(
    estimate_manager: EstimateManager,
    keep_backup_setting: Rc<Cell<bool>>,
    window: &adw::ApplicationWindow,
) -> ImagesPage {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(16)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();

    let heading = gtk::Label::builder()
        .label("Virtual disk images")
        .halign(gtk::Align::Start)
        .css_classes(["title-1"])
        .build();
    let toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .build();
    let scan_button = gtk::Button::from_icon_name("view-refresh-symbolic");
    scan_button.set_tooltip_text(Some("Refresh the image inventory and diagnostics"));
    let images_count = gtk::Label::builder()
        .label("0 images")
        .halign(gtk::Align::End)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();
    toolbar.append(&heading);
    toolbar.append(&scan_button);
    toolbar.append(&images_count);

    let compression_progress = gtk::ProgressBar::builder()
        .pulse_step(0.08)
        .visible(false)
        .build();
    let compression_status = gtk::Label::builder()
        .label("No optimization running")
        .halign(gtk::Align::Start)
        .wrap(true)
        .selectable(true)
        .css_classes(["body"])
        .build();
    let compression_busy = Rc::new(Cell::new(false));

    let monitor_title = gtk::Label::builder()
        .label("Optimization activity")
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();

    // Use the same GtkFrame.card structure as the other panels so its
    // outer bounds, background and border align consistently.
    let compression_monitor_content = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(14)
        .margin_end(14)
        .build();
    compression_status.set_halign(gtk::Align::Start);
    compression_status.set_hexpand(true);
    compression_status.set_wrap(false);
    compression_status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    compression_progress.set_size_request(140, -1);
    compression_monitor_content.append(&monitor_title);
    compression_monitor_content.append(&compression_status);
    compression_monitor_content.append(&compression_progress);

    let compression_monitor = gtk::Frame::builder()
        .hexpand(true)
        .halign(gtk::Align::Fill)
        .child(&compression_monitor_content)
        .build();
    compression_monitor.add_css_class("card");
    compression_monitor_content.set_hexpand(true);

    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text("Search images by name, location or format")
        .hexpand(true)
        .build();
    search_entry.set_tooltip_text(Some(
        "Search the discovered image inventory by filename, folder path or detected format.",
    ));

    let status_label = gtk::Label::builder()
        .label("Inventory is refreshed automatically at startup.")
        .halign(gtk::Align::Start)
        .wrap(false)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();

    let results_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["boxed-list"])
        .build();
    let candidates = Rc::new(RefCell::new(Vec::<ImageCandidate>::new()));
    let active_technical_popover = Rc::new(RefCell::new(None::<gtk::Popover>));

    let format_filter = gtk::DropDown::from_strings(&[
        "All formats",
        "QCOW",
        "QCOW2",
        "RAW",
        "VDI",
        "VMDK",
        "VHD",
        "VHDX",
    ]);
    format_filter.set_tooltip_text(Some("Filter images by detected disk format."));

    let sort_dropdown = gtk::DropDown::from_strings(&[
        "Name (A–Z)",
        "Name (Z–A)",
        "Format",
        "Largest first",
        "Smallest first",
        "Recently modified",
    ]);
    sort_dropdown.set_tooltip_text(Some("Choose how the image inventory is sorted."));

    let result_count_label = gtk::Label::builder()
        .label("Showing 0 of 0 images")
        .halign(gtk::Align::End)
        .hexpand(false)
        .css_classes(["dim-label", "caption"])
        .build();
    results_list.set_placeholder(Some(
        &adw::StatusPage::builder()
            .icon_name("drive-harddisk-symbolic")
            .title("No virtual disk images found")
            .description("No supported images were found in the standard GNOME Boxes image folders. Check that Boxes has created its image directory and that QEMU can read the files.")
            .build(),
    ));

    let filter_entry = search_entry.clone();
    let filter_format = format_filter.clone();
    let filter_candidates = candidates.clone();
    results_list.set_filter_func(move |row: &gtk::ListBoxRow| {
        let query = filter_entry.text().to_string().to_lowercase();
        let selected_format = filter_format.selected();
        let row_path = row.widget_name().to_string();
        let format_matches = selected_format == 0
            || filter_candidates
                .borrow()
                .iter()
                .find(|candidate| candidate.path.to_string_lossy() == row_path)
                .is_some_and(|candidate| {
                    let expected = match selected_format {
                        1 => "QCOW",
                        2 => "QCOW2",
                        3 => "RAW",
                        4 => "VDI",
                        5 => "VMDK",
                        6 => "VHD",
                        7 => "VHDX",
                        _ => "",
                    };
                    candidate.format.as_str() == expected
                });
        let search_matches = query.is_empty()
            || row
                .tooltip_text()
                .is_some_and(|text| text.to_lowercase().contains(&query));
        format_matches && search_matches
    });

    let sort_candidates = candidates.clone();
    let sort_order = sort_dropdown.clone();
    results_list.set_sort_func(move |left: &gtk::ListBoxRow, right: &gtk::ListBoxRow| {
        let candidates = sort_candidates.borrow();
        let left_path = left.widget_name().to_string();
        let right_path = right.widget_name().to_string();
        let left_candidate = candidates
            .iter()
            .find(|candidate| candidate.path.to_string_lossy() == left_path);
        let right_candidate = candidates
            .iter()
            .find(|candidate| candidate.path.to_string_lossy() == right_path);

        match (left_candidate, right_candidate) {
            (Some(left), Some(right)) => {
                let ordering = match sort_order.selected() {
                    1 => {
                        let left_name = left.path.file_name().unwrap_or_default().to_string_lossy();
                        let right_name =
                            right.path.file_name().unwrap_or_default().to_string_lossy();
                        right_name.to_lowercase().cmp(&left_name.to_lowercase())
                    }
                    2 => left.format.as_str().cmp(right.format.as_str()),
                    3 => right.file_size.cmp(&left.file_size),
                    4 => left.file_size.cmp(&right.file_size),
                    5 => {
                        let left_modified = fs::metadata(&left.path)
                            .and_then(|metadata| metadata.modified())
                            .ok();
                        let right_modified = fs::metadata(&right.path)
                            .and_then(|metadata| metadata.modified())
                            .ok();
                        right_modified.cmp(&left_modified)
                    }
                    _ => {
                        let left_name = left.path.file_name().unwrap_or_default().to_string_lossy();
                        let right_name =
                            right.path.file_name().unwrap_or_default().to_string_lossy();
                        left_name.to_lowercase().cmp(&right_name.to_lowercase())
                    }
                };
                ordering.then_with(|| left.path.cmp(&right.path)).into()
            }
            (Some(_), None) => std::cmp::Ordering::Less.into(),
            (None, Some(_)) => std::cmp::Ordering::Greater.into(),
            (None, None) => std::cmp::Ordering::Equal.into(),
        }
    });
    let list_scrolled = gtk::ScrolledWindow::builder()
        .min_content_width(280)
        .vexpand(true)
        .child(&results_list)
        .build();
    let optimize_action_area = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(8)
        .build();
    let left_panel = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .build();
    left_panel.append(&list_scrolled);
    left_panel.append(&optimize_action_area);

    let details_panel = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(20)
        .margin_end(20)
        .build();
    let details_placeholder = adw::StatusPage::builder()
        .icon_name("document-properties-symbolic")
        .title("Select an image")
        .description(
            "Select an image to review its health assessment, capacity information, compression estimate and detailed diagnostics.",
        )
        .build();
    details_panel.append(&details_placeholder);

    search_entry.connect_search_changed({
        let results_list = results_list.clone();
        let details_panel = details_panel.clone();
        let candidates = candidates.clone();
        let format_filter = format_filter.clone();
        let result_count_label = result_count_label.clone();
        move |entry| {
            results_list.invalidate_filter();
            update_inventory_result_count(
                &result_count_label,
                &candidates,
                entry.text().as_ref(),
                format_filter.selected(),
            );
            if results_list.selected_row().is_none() {
                reset_details_panel(&details_panel);
            }
        }
    });

    format_filter.connect_selected_notify({
        let results_list = results_list.clone();
        let search_entry = search_entry.clone();
        let candidates = candidates.clone();
        let format_filter = format_filter.clone();
        let result_count_label = result_count_label.clone();
        move |_| {
            results_list.invalidate_filter();
            update_inventory_result_count(
                &result_count_label,
                &candidates,
                search_entry.text().as_ref(),
                format_filter.selected(),
            );
        }
    });

    sort_dropdown.connect_selected_notify({
        let results_list = results_list.clone();
        move |_| results_list.invalidate_sort()
    });
    let selected_candidates = candidates.clone();
    let selected_details_panel = details_panel.clone();
    let selected_estimate_manager = estimate_manager.clone();
    let selected_compression_status = compression_status.clone();
    let selected_compression_progress = compression_progress.clone();
    let selected_compression_busy = compression_busy.clone();
    let selected_keep_backup_setting = keep_backup_setting.clone();
    let selected_window = window.clone();
    let selected_optimize_action_area = optimize_action_area.clone();
    let selected_technical_popover = active_technical_popover.clone();
    let selected_scan_button = scan_button.clone();
    results_list.connect_row_selected(move |_, row| {
        if let Some(popover) = selected_technical_popover.borrow_mut().take() {
            popover.popdown();
        }
        while let Some(child) = selected_optimize_action_area.first_child() {
            selected_optimize_action_area.remove(&child);
        }
        let Some(row) = row else {
            reset_details_panel(&selected_details_panel);
            return;
        };
        // Resolve the selected image by its stable path, not its current
        // ListBox index: filtering changes visible row positions.
        let selected_path = row.widget_name().to_string();
        let candidate = selected_candidates
            .borrow()
            .iter()
            .find(|candidate| candidate.path.to_string_lossy() == selected_path)
            .cloned();
        if let Some(candidate) = candidate {
            show_image_details(
                &selected_details_panel,
                &candidate,
                ImageDetailsContext {
                    estimate_manager: &selected_estimate_manager,
                    compression_status: &selected_compression_status,
                    compression_progress: &selected_compression_progress,
                    compression_busy: &selected_compression_busy,
                    keep_backup_setting: &selected_keep_backup_setting,
                    window: &selected_window,
                    optimize_action_area: &selected_optimize_action_area,
                    scan_button: &selected_scan_button,
                },
            );
        } else {
            reset_details_panel(&selected_details_panel);
        }
    });

    let details_scrolled = gtk::ScrolledWindow::builder()
        .min_content_width(340)
        .vexpand(true)
        .child(&details_panel)
        .build();

    let split_view = gtk::Paned::builder()
        .orientation(gtk::Orientation::Horizontal)
        .position(380)
        .wide_handle(true)
        .shrink_start_child(true)
        .shrink_end_child(true)
        .start_child(&left_panel)
        .end_child(&details_scrolled)
        .vexpand(true)
        .build();

    let inventory_controls = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    let inventory_toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    search_entry.set_hexpand(true);
    format_filter.set_size_request(128, -1);
    sort_dropdown.set_size_request(152, -1);
    inventory_toolbar.append(&search_entry);
    inventory_toolbar.append(&format_filter);
    inventory_toolbar.append(&sort_dropdown);

    let inventory_status = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    status_label.set_hexpand(true);
    result_count_label.set_halign(gtk::Align::End);
    inventory_status.append(&status_label);
    inventory_status.append(&result_count_label);

    inventory_controls.append(&inventory_toolbar);
    inventory_controls.append(&inventory_status);

    content.append(&toolbar);
    content.append(&compression_monitor);
    content.append(&inventory_controls);
    content.append(&split_view);

    ImagesPage {
        widget: content.upcast(),
        scan_button,
        status_label,
        results_list,
        details_panel,
        candidates,
        images_count,
        result_count_label,
        active_technical_popover,
    }
}

fn connect_discovery(ui: &DiscoveryUi) {
    let scan_ui = (
        ui.scan_button.clone(),
        ui.status_label.clone(),
        ui.results_list.clone(),
        ui.details_panel.clone(),
        ui.candidates.clone(),
        ui.dashboard_count.clone(),
        ui.dashboard_storage.clone(),
        ui.dashboard_savings_value.clone(),
        ui.dashboard_reduction_value.clone(),
        ui.dashboard_savings_detail.clone(),
        ui.dashboard_savings_progress.clone(),
        ui.dashboard_savings_status.clone(),
        ui.images_count.clone(),
        ui.result_count_label.clone(),
        ui.estimate_manager.clone(),
        ui.active_technical_popover.clone(),
    );

    {
        let (
            images_button,
            status_label,
            results_list,
            details_panel,
            candidates,
            dashboard_count,
            dashboard_storage,
            dashboard_savings_value,
            dashboard_reduction_value,
            dashboard_savings_detail,
            dashboard_savings_progress,
            dashboard_savings_status,
            images_count,
            result_count_label,
            estimate_manager,
            active_technical_popover,
        ) = scan_ui.clone();

        let click_button = images_button.clone();
        click_button.connect_clicked(move |_| {
            images_button.set_sensitive(false);
            status_label.set_label("Inspecting GNOME Boxes image folders and running QEMU diagnostics…");

            while let Some(child) = results_list.first_child() {
                results_list.remove(&child);
            }
            candidates.borrow_mut().clear();
            reset_details_panel(&details_panel);

            let roots = default_discovery_roots();
            let no_roots = roots.is_empty();

            // Clone GTK handles for this invocation. The clicked signal is an
            // Fn callback and may run more than once, so its captured handles
            // must remain available for subsequent clicks.
            let images_button = images_button.clone();
            let status_label = status_label.clone();
            let results_list = results_list.clone();
            let details_panel = details_panel.clone();
            let candidates = candidates.clone();
            let dashboard_count = dashboard_count.clone();
            let dashboard_storage = dashboard_storage.clone();
            let dashboard_savings_value = dashboard_savings_value.clone();
            let dashboard_reduction_value = dashboard_reduction_value.clone();
            let dashboard_savings_detail = dashboard_savings_detail.clone();
            let dashboard_savings_progress = dashboard_savings_progress.clone();
            let dashboard_savings_status = dashboard_savings_status.clone();
            let images_count = images_count.clone();
            let result_count_label = result_count_label.clone();
            let estimate_manager = estimate_manager.clone();
            let active_technical_popover = active_technical_popover.clone();

            gtk::glib::MainContext::default().spawn_local(async move {
                let result = gtk::gio::spawn_blocking(move || {
                    discover_images(&roots, DEFAULT_MAX_DEPTH)
                })
                .await;

                match result {
                    Ok(report) => update_discovery_view(
                        report,
                        no_roots,
                        &DiscoveryView {
                            status_label: &status_label,
                            results_list: &results_list,
                            details_panel: &details_panel,
                            candidates: &candidates,
                            dashboard_count: &dashboard_count,
                            dashboard_storage: &dashboard_storage,
                            images_count: &images_count,
                            result_count_label: &result_count_label,
                            dashboard_savings_value: &dashboard_savings_value,
                            dashboard_reduction_value: &dashboard_reduction_value,
                            dashboard_savings_detail: &dashboard_savings_detail,
                            dashboard_savings_progress: &dashboard_savings_progress,
                            dashboard_savings_status: &dashboard_savings_status,
                            estimate_manager: &estimate_manager,
                            active_technical_popover: &active_technical_popover,
                        },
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
            });
        });
    }
}

fn default_discovery_roots() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };

    let candidates = [
        home.join(".local/share/gnome-boxes/images"),
        home.join(".var/app/org.gnome.Boxes/data/gnome-boxes/images"),
    ];

    candidates
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

fn update_discovery_view(report: DiscoveryReport, no_roots: bool, view: &DiscoveryView<'_>) {
    let image_count = report.candidates.len();
    *view.candidates.borrow_mut() = report.candidates.clone();
    let total_bytes = report
        .candidates
        .iter()
        .map(|candidate| candidate.file_size)
        .fold(0_u64, |total, size| total.saturating_add(size));

    let in_use_count = report
        .candidates
        .iter()
        .filter(|candidate| image_health(candidate) == ImageHealth::InUse)
        .count();
    let critical_count = report
        .candidates
        .iter()
        .filter(|candidate| image_health(candidate) == ImageHealth::Critical)
        .count();
    let review_count = report
        .candidates
        .iter()
        .filter(|candidate| image_health(candidate) == ImageHealth::Warning)
        .count();
    let partial_count = report
        .candidates
        .iter()
        .filter(|candidate| image_health(candidate) == ImageHealth::Partial)
        .count();
    let clear_count =
        image_count.saturating_sub(critical_count + review_count + partial_count + in_use_count);

    view.dashboard_count.set_label(&image_count.to_string());
    view.dashboard_storage.set_label(&format_size(total_bytes));
    view.images_count.set_label(&format!(
        "{image_count} {}",
        if image_count == 1 { "image" } else { "images" }
    ));
    update_inventory_result_count(view.result_count_label, view.candidates, "", 0);

    if no_roots {
        view.status_label.set_label(
            "No standard GNOME Boxes image folder was found. The application checks the native and Flatpak locations only.",
        );
        start_dashboard_estimator(
            Vec::new(),
            view.estimate_manager,
            view.dashboard_savings_value,
            view.dashboard_reduction_value,
            view.dashboard_savings_detail,
            view.dashboard_savings_progress,
            view.dashboard_savings_status,
        );
        append_result_message(
            view.results_list,
            "Expected folders: ~/.local/share/gnome-boxes/images and ~/.var/app/org.gnome.Boxes/data/gnome-boxes/images",
        );
        reset_details_panel(view.details_panel);
        return;
    }

    view.status_label.set_label(&format!(
        "{image_count} images · {clear_count} no issue reported · {in_use_count} in use · {review_count} review · {partial_count} partial · {critical_count} critical · {} scan issue(s). Read-only scan.",
        report.issues.len()
    ));

    if report.candidates.is_empty() {
        append_result_message(
            view.results_list,
            "No supported virtual disk images were identified. Unsupported formats and files that cannot be safely identified as RAW images are omitted.",
        );
    } else {
        for candidate in &report.candidates {
            view.results_list.append(&make_image_inventory_row(
                candidate,
                view.results_list,
                view.active_technical_popover,
            ));
        }
        view.results_list.invalidate_sort();

        let first_usable_path = view
            .candidates
            .borrow()
            .iter()
            .find(|candidate| image_health(candidate) != ImageHealth::Critical)
            .map(|candidate| candidate.path.to_string_lossy().to_string());
        let mut index = 0;
        let first_usable_row = loop {
            let Some(row) = view.results_list.row_at_index(index) else {
                break None;
            };
            if first_usable_path
                .as_ref()
                .is_some_and(|path| row.widget_name() == *path)
            {
                break Some(row);
            }
            index += 1;
        };

        if let Some(row) = first_usable_row {
            view.results_list.select_row(Some(&row));
        } else {
            reset_details_panel(view.details_panel);
        }
    }

    start_dashboard_estimator(
        report.candidates,
        view.estimate_manager,
        view.dashboard_savings_value,
        view.dashboard_reduction_value,
        view.dashboard_savings_detail,
        view.dashboard_savings_progress,
        view.dashboard_savings_status,
    );

    for issue in report.issues {
        append_result_message(
            view.results_list,
            &format!("Could not scan {}: {}", issue.path.display(), issue.message),
        );
    }
}

fn update_inventory_result_count(
    label: &gtk::Label,
    candidates: &Rc<RefCell<Vec<ImageCandidate>>>,
    query: &str,
    selected_format: u32,
) {
    let query = query.to_lowercase();
    let candidates = candidates.borrow();
    let visible_count = candidates
        .iter()
        .filter(|candidate| {
            let format = candidate.format.as_str();
            let format_matches = selected_format == 0
                || match selected_format {
                    1 => format == "QCOW",
                    2 => format == "QCOW2",
                    3 => format == "RAW",
                    4 => format == "VDI",
                    5 => format == "VMDK",
                    6 => format == "VHD",
                    7 => format == "VHDX",
                    _ => true,
                };
            let (health, _) = health_label(image_health(candidate));
            let searchable =
                format!("{} {} {}", candidate.path.display(), format, health).to_lowercase();
            format_matches && (query.is_empty() || searchable.contains(&query))
        })
        .count();
    label.set_label(&format!(
        "Showing {visible_count} of {} images",
        candidates.len()
    ));
}

fn make_technical_details_popover(candidate: &ImageCandidate) -> gtk::Popover {
    let popover = gtk::Popover::new();
    // Open toward the image list, not over the main details panel.
    popover.set_position(gtk::PositionType::Left);
    popover.set_has_arrow(true);
    popover.set_autohide(true);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    let heading = gtk::Label::builder()
        .label("Technical details")
        .halign(gtk::Align::Start)
        .css_classes(["title-3"])
        .build();
    content.append(&heading);

    let mut sections: Vec<(&str, Vec<String>)> = vec![
        ("Image configuration", Vec::new()),
        ("Integrity and diagnostics", Vec::new()),
        ("Backing chain", Vec::new()),
        ("Internal snapshots", Vec::new()),
        ("Allocation map", Vec::new()),
    ];

    for line in format_image_details(&candidate.details).lines() {
        let section_index = if line.starts_with("Backing file")
            || line.starts_with("Backing-chain")
            || line.starts_with("Layer ")
        {
            2
        } else if line.starts_with("Internal snapshots") || line.starts_with("Snapshot ") {
            3
        } else if line.starts_with("Data extents")
            || line.starts_with("Known-zero extents")
            || line.starts_with("Unallocated guest extents")
            || line.starts_with("Backing-chain extents")
            || line.starts_with("Preallocated unused extents")
            || line.starts_with("No preallocated unused extents")
            || line.starts_with("Allocation map unavailable")
        {
            4
        } else if line.starts_with("Consistency check")
            || line.starts_with("Checked clusters")
            || line.starts_with("Allocated clusters")
            || line.starts_with("Fragmented clusters")
            || line.starts_with("Compressed clusters")
            || line.starts_with("Check errors")
            || line.starts_with("Corruptions")
            || line.starts_with("Cluster leaks")
            || line.starts_with("QEMU diagnostic")
            || line.starts_with("Example")
            || line.starts_with("WARNING")
        {
            1
        } else {
            0
        };
        sections[section_index].1.push(line.to_owned());
    }

    let compression_methods = current_format_compression(candidate.format, &candidate.details);
    if !compression_methods.is_empty() {
        sections[0].1.push("Compression methods:".to_owned());
        for method in compression_methods {
            sections[0]
                .1
                .push(format!("{}: {}", method.name, method.support.label()));
            sections[0]
                .1
                .push(format!("Explanation: {}", method.explanation));
        }
    }

    let mut has_content = false;
    for (section_title, lines) in sections {
        if lines.is_empty() {
            continue;
        }

        let group = adw::PreferencesGroup::new();
        group.set_title(section_title);

        for line in lines {
            if line == "Compression methods:" {
                let row = adw::ActionRow::builder()
                    .title("Compression methods")
                    .build();
                row.add_css_class("property");
                group.add(&row);
                continue;
            }

            let (field, value) = line
                .split_once(':')
                .map(|(field, value)| (field.trim(), value.trim()))
                .unwrap_or(("Details", line.as_str()));

            let row = adw::ActionRow::builder()
                .title(field)
                .subtitle(value)
                .subtitle_selectable(true)
                .build();
            row.set_subtitle_lines(3);
            row.add_css_class("property");

            if line.starts_with("WARNING:")
                || value.contains("CORRUPTED")
                || value.to_lowercase().contains("corrupt")
            {
                row.add_css_class("error");
            }
            group.add(&row);
        }

        content.append(&group);
        has_content = true;
    }

    if !has_content {
        let empty = gtk::Label::builder()
            .label("QEMU did not provide additional technical information for this image.")
            .halign(gtk::Align::Start)
            .wrap(true)
            .css_classes(["dim-label"])
            .build();
        content.append(&empty);
    }

    let scrolled = gtk::ScrolledWindow::new();
    // Use an explicit viewport size: natural-width propagation lets long
    // ActionRow subtitles make the popover wider than the application window.
    scrolled.set_size_request(380, 560);
    scrolled.set_min_content_width(360);
    scrolled.set_max_content_width(380);
    scrolled.set_min_content_height(480);
    scrolled.set_max_content_height(560);
    scrolled.set_propagate_natural_width(false);
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scrolled.set_child(Some(&content));
    popover.set_child(Some(&scrolled));
    popover
}

fn make_image_inventory_row(
    candidate: &ImageCandidate,
    results_list: &gtk::ListBox,
    active_technical_popover: &Rc<RefCell<Option<gtk::Popover>>>,
) -> gtk::ListBoxRow {
    let health = image_health(candidate);
    let is_critical = health == ImageHealth::Critical;

    let row_content = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(10)
        .margin_top(9)
        .margin_bottom(9)
        .margin_start(12)
        .margin_end(12)
        .build();
    let row = gtk::ListBoxRow::new();

    let icon = gtk::Image::from_icon_name("drive-harddisk-symbolic");
    icon.add_css_class("dim-label");

    let summary = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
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
        .css_classes(["body"])
        .build();
    summary.append(&name_label);

    let metadata = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Center)
        .build();
    metadata.append(&make_health_badge(candidate));

    let technical_button = gtk::Button::from_icon_name("dialog-information-symbolic");
    technical_button.add_css_class("flat");
    technical_button.add_css_class("circular");
    technical_button.set_tooltip_text(Some("Show additional technical details"));
    let technical_popover = make_technical_details_popover(candidate);
    technical_popover.set_parent(&technical_button);
    // Let GTK dismiss the popover on outside click and Escape.
    technical_popover.set_autohide(true);

    let row_for_button = row.clone();
    let list_for_button = results_list.clone();
    let popover_for_button = technical_popover.clone();
    let active_for_button = active_technical_popover.clone();
    technical_button.connect_clicked(move |_| {
        let was_open = popover_for_button.is_visible();

        // Keep row selection and the technical popover synchronized.
        // The list owns one selection handler; rows do not register handlers.
        list_for_button.select_row(Some(&row_for_button));

        if was_open {
            popover_for_button.popdown();
            active_for_button.borrow_mut().take();
        } else {
            let previous = active_for_button.borrow_mut().take();
            if let Some(previous) = previous {
                previous.popdown();
            }
            *active_for_button.borrow_mut() = Some(popover_for_button.clone());
            popover_for_button.popup();
        }
    });
    metadata.append(&technical_button);

    row_content.append(&icon);
    row_content.append(&summary);
    row_content.append(&metadata);

    // Keep a stable identity on the row so selection remains correct after
    // the ListBox filter hides preceding images.
    row.set_widget_name(&candidate.path.to_string_lossy());
    row.set_child(Some(&row_content));

    if is_critical {
        // Critical images remain selectable for inspection, but stay visually muted.
        // Compression remains blocked by the health and safety checks.
        row.set_opacity(0.72);
    }

    row
}
fn reset_details_panel(details_panel: &gtk::Box) {
    while let Some(child) = details_panel.first_child() {
        details_panel.remove(&child);
    }
    details_panel.append(
        &adw::StatusPage::builder()
            .icon_name("document-properties-symbolic")
            .title("Select an image")
            .description(
                "Select an image to review its health assessment, capacity information, compression estimate and detailed diagnostics.",
            )
            .build(),
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageHealth {
    Critical,
    Warning,
    Partial,
    InUse,
    NoAnomalyReported,
}

fn image_health(candidate: &ImageCandidate) -> ImageHealth {
    let details = &candidate.details;

    if details
        .qcow2
        .as_ref()
        .is_some_and(|qcow2| qcow2.corrupt == Some(true))
        || details.consistency_check.as_ref().is_some_and(|check| {
            check.exit_code == 2
                || check.corruptions.is_some_and(|value| value > 0)
                || check.check_errors.is_some_and(|value| value > 0)
        })
    {
        return ImageHealth::Critical;
    }

    if details
        .consistency_check
        .as_ref()
        .is_some_and(|check| check.exit_code == 3 || check.leaks.is_some_and(|value| value > 0))
        || !details.backing_chain_anomalies.is_empty()
        || !details.snapshot_anomalies.is_empty()
    {
        return ImageHealth::Warning;
    }

    // A live image is not a clean bill of health: deeper diagnostics are
    // intentionally skipped while another process owns the image. Prefer this
    // availability state over "Partial" when missing checks are expected
    // because the image is active. Known corruption and review findings above
    // still retain their higher-severity health states.
    match ensure_image_not_in_use(&candidate.path, None) {
        Ok(()) => {}
        Err(error) if error.starts_with("This image is currently open by process ") => {
            return ImageHealth::InUse;
        }
        Err(_) => return ImageHealth::Partial,
    }

    if details.consistency_check_issue.is_some()
        || details.backing_chain_issue.is_some()
        || details.space_analysis_issue.is_some()
    {
        return ImageHealth::Partial;
    }

    ImageHealth::NoAnomalyReported
}

fn health_label(health: ImageHealth) -> (&'static str, &'static str) {
    match health {
        ImageHealth::Critical => ("Critical", "error"),
        ImageHealth::Warning => ("Review", "warning"),
        ImageHealth::Partial => ("Partial", "warning"),
        ImageHealth::InUse => ("In use", "warning"),
        ImageHealth::NoAnomalyReported => ("No issue reported", "success"),
    }
}

fn make_health_badge(candidate: &ImageCandidate) -> gtk::Button {
    let health = image_health(candidate);
    let (label, css_class) = health_label(health);
    let badge = make_compact_tag(label, css_class);
    badge.set_tooltip_text(Some(match health {
        ImageHealth::Critical => "QEMU reported corruption or consistency-check errors.",
        ImageHealth::Warning => {
            "Anomalies were found in the backing chain, snapshots or consistency check."
        }
        ImageHealth::Partial => "One or more diagnostic checks could not be completed.",
        ImageHealth::InUse => "The image is open by another process; full diagnostics and estimates are skipped.",
        ImageHealth::NoAnomalyReported => {
            "The available checks did not report an issue. This is not a guarantee that the image is free of all faults."
        }
    }));
    badge
}

fn install_app_typography_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        "button.compact-tag.pill { padding: 0.12em 0.48em; min-height: 0; min-width: 0; }\\
         button.compact-tag label { padding: 0; margin: 0; }",
    );

    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn make_compact_tag(value: &str, style_class: &str) -> gtk::Button {
    let label = gtk::Label::new(Some(value));
    label.add_css_class("caption");

    let badge = gtk::Button::new();
    badge.set_child(Some(&label));
    badge.add_css_class("pill");
    badge.add_css_class("compact-tag");
    badge.add_css_class(style_class);
    badge.set_margin_top(0);
    badge.set_margin_bottom(0);
    badge.set_margin_start(2);
    badge.set_margin_end(2);
    badge.set_can_target(false);
    badge.set_focusable(false);
    badge
}

fn make_tag_badge(value: &str, style_class: &str) -> gtk::Button {
    make_compact_tag(value, style_class)
}

fn make_detail_metric(title: &str, value: &str, explanation: &str) -> gtk::Widget {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(14)
        .margin_end(14)
        .build();

    let title_label = gtk::Label::builder()
        .label(title)
        .halign(gtk::Align::Start)
        .css_classes(["caption", "dim-label"])
        .build();
    let value_label = gtk::Label::builder()
        .label(value)
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["title-3", "numeric"])
        .build();
    let explanation_label = gtk::Label::builder()
        .label(explanation)
        .halign(gtk::Align::Start)
        .wrap(true)
        .css_classes(["caption", "dim-label"])
        .build();

    content.append(&title_label);
    content.append(&value_label);
    content.append(&explanation_label);

    let frame = gtk::Frame::new(None);
    frame.add_css_class("card");
    frame.set_child(Some(&content));
    frame.upcast()
}

struct ImageDetailsContext<'a> {
    estimate_manager: &'a EstimateManager,
    compression_status: &'a gtk::Label,
    compression_progress: &'a gtk::ProgressBar,
    compression_busy: &'a Rc<Cell<bool>>,
    keep_backup_setting: &'a Rc<Cell<bool>>,
    window: &'a adw::ApplicationWindow,
    optimize_action_area: &'a gtk::Box,
    scan_button: &'a gtk::Button,
}

fn show_image_details(
    details_panel: &gtk::Box,
    candidate: &ImageCandidate,
    context: ImageDetailsContext<'_>,
) {
    while let Some(child) = details_panel.first_child() {
        details_panel.remove(&child);
    }

    let image_heading = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    let image_name = candidate
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| candidate.path.display().to_string());
    let image_name_label = gtk::Label::builder()
        .label(image_name)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["title-2"])
        .build();
    let format_badge = make_tag_badge(&candidate.format.as_str().to_ascii_uppercase(), "accent");
    image_heading.append(&image_name_label);
    image_heading.append(&format_badge);
    details_panel.append(&image_heading);

    let image_path_label = gtk::Label::builder()
        .label(candidate.path.display().to_string())
        .halign(gtk::Align::Start)
        .hexpand(true)
        .wrap(true)
        .selectable(true)
        .css_classes(["dim-label", "caption"])
        .build();
    details_panel.append(&image_path_label);

    let usage_check = ensure_image_not_in_use(&candidate.path, None);
    let in_use = matches!(
        &usage_check,
        Err(error) if error.starts_with("This image is currently open by process ")
    );
    let health = image_health(candidate);
    let (summary_text, summary_style) = if in_use {
        (
            "Image is currently in use by another process. Estimation and optimization are disabled.",
            "warning",
        )
    } else {
        match health {
            ImageHealth::Critical => ("Image unavailable: corruption was reported.", "error"),
            ImageHealth::Warning => (
                "Review recommended: one or more anomalies were reported.",
                "warning",
            ),
            ImageHealth::Partial => (
                "Partial inspection: some diagnostic checks were unavailable.",
                "warning",
            ),
            ImageHealth::InUse => (
                "Image is currently in use. Full diagnostics and compression estimates are skipped.",
                "warning",
            ),
            ImageHealth::NoAnomalyReported => {
                ("No issue reported by the available checks.", "success")
            }
        }
    };
    let metrics = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .homogeneous(true)
        .build();
    metrics.append(&make_detail_metric(
        "File size",
        &format_size(candidate.file_size),
        "Length of the image file.",
    ));
    if let Some(size) = candidate.details.virtual_size {
        metrics.append(&make_detail_metric(
            "Virtual capacity",
            &format_size(size),
            "Disk capacity presented to the virtual machine.",
        ));
    }
    if let Some(size) = candidate.details.allocated_size {
        metrics.append(&make_detail_metric(
            "Allocated on disk",
            &format_size(size),
            "Storage space QEMU reports as used by the image.",
        ));
    }
    details_panel.append(&metrics);

    // Compression estimation is a primary workflow, so keep it visible
    // instead of nesting it inside the technical disclosure sections.
    details_panel.append(&make_compression_estimator(candidate, context));

    let sections = [
        (
            "Integrity and diagnostics",
            "security-high-symbolic",
            Vec::<String>::new(),
        ),
        (
            "Compression options",
            "weather-clear-symbolic",
            Vec::<String>::new(),
        ),
        (
            "Image configuration",
            "dialog-information-symbolic",
            Vec::<String>::new(),
        ),
        ("Backing chain", "folder-symbolic", Vec::<String>::new()),
        (
            "Internal snapshots",
            "camera-photo-symbolic",
            Vec::<String>::new(),
        ),
        ("Allocation map", "view-list-symbolic", Vec::<String>::new()),
    ];
    let mut section_lines = sections;
    section_lines[0]
        .2
        .push(format!("Scan status: {summary_text}"));

    for line in format_image_details(&candidate.details).lines() {
        if line.starts_with("Virtual:")
            || line.starts_with("QEMU allocated:")
            || (line.starts_with("Backing file:") && candidate.details.backing_chain.is_some())
        {
            continue;
        }

        let index = if line.starts_with("Backing file:") {
            3
        } else if line.starts_with("Compatibility:")
            || line.starts_with("Configured compression:")
            || line.starts_with("Refcount bits:")
            || line.starts_with("Lazy refcounts:")
            || line.starts_with("Extended L2:")
        {
            2
        } else if line.starts_with("Consistency check:")
            || line.starts_with("Checked clusters:")
            || line.starts_with("Allocated clusters:")
            || line.starts_with("Fragmented clusters:")
            || line.starts_with("Compressed clusters:")
            || line.starts_with("Check errors:")
            || line.starts_with("Corruptions:")
            || line.starts_with("Cluster leaks:")
            || line.starts_with("QEMU diagnostic")
            || line.starts_with("Example:")
            || line.starts_with("Consistency check unavailable:")
            || line.starts_with("WARNING:")
        {
            0
        } else if line.starts_with("Backing-chain")
            || line.starts_with("Layer ")
            || line.starts_with("Backing-chain inspection unavailable:")
        {
            3
        } else if line.starts_with("Internal snapshots:") || line.starts_with("Snapshot ") {
            4
        } else if line.starts_with("Data extents:")
            || line.starts_with("Known-zero extents:")
            || line.starts_with("Unallocated guest extents:")
            || line.starts_with("Backing-chain extents:")
            || line.starts_with("Preallocated unused extents:")
            || line.starts_with("No preallocated unused extents")
            || line.starts_with("Allocation map unavailable:")
        {
            5
        } else {
            2
        };
        section_lines[index].2.push(line.to_owned());
    }

    for method in current_format_compression(candidate.format, &candidate.details) {
        section_lines[1]
            .2
            .push(format!("{}: {}", method.name, method.support.label()));
        section_lines[1]
            .2
            .push(format!("NOTE: {}", method.explanation));
    }

    let technical_sections = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .build();

    for (title, _icon_name, lines) in section_lines {
        if lines.is_empty() {
            continue;
        }

        let section_content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(8)
            .margin_end(8)
            .build();
        let group = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        let mut detail_rows: Vec<(String, String, Option<String>)> = Vec::new();
        for line in lines {
            if let Some(note) = line.strip_prefix("NOTE:") {
                if let Some((_, _, existing_note)) = detail_rows.last_mut() {
                    *existing_note = Some(note.trim().to_owned());
                }
                continue;
            }

            let (row_title, value) = line
                .split_once(':')
                .map(|(title, value)| (title.trim(), value.trim()))
                .unwrap_or(("Details", line.as_str()));
            detail_rows.push((row_title.to_owned(), value.to_owned(), None));
        }

        for (row_title, value, note) in detail_rows {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(3)
                .build();
            let title_label = gtk::Label::builder()
                .label(&row_title)
                .halign(gtk::Align::Start)
                .css_classes(["caption", "dim-label"])
                .build();
            let value_label = gtk::Label::builder()
                .label(&value)
                .halign(gtk::Align::Start)
                .wrap(true)
                .selectable(true)
                .css_classes(["body"])
                .build();

            if row_title.contains("CORRUPTED")
                || value.contains("CORRUPTED")
                || value.to_lowercase().contains("corrupt")
            {
                value_label.add_css_class("error");
            } else if row_title == "WARNING" || value.contains("cluster leaks detected") {
                value_label.add_css_class("warning");
            }

            row.append(&title_label);
            row.append(&value_label);
            if let Some(note) = note {
                let note_label = gtk::Label::builder()
                    .label(note)
                    .halign(gtk::Align::Start)
                    .wrap(true)
                    .css_classes(["caption", "dim-label"])
                    .build();
                row.append(&note_label);
            }
            group.append(&row);
        }
        section_content.append(&group);

        if title == "Integrity and diagnostics" {
            let scan_card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(8)
                .margin_top(4)
                .build();
            scan_card.add_css_class("card");

            let scan_content = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(8)
                .margin_top(12)
                .margin_bottom(12)
                .margin_start(12)
                .margin_end(12)
                .build();

            let scan_header = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .build();
            let scan_title = gtk::Label::builder()
                .label("Scan results")
                .halign(gtk::Align::Start)
                .hexpand(true)
                .css_classes(["heading"])
                .build();
            let scan_button = gtk::Button::with_label("View scan details");
            scan_button.add_css_class("flat");
            scan_header.append(&scan_title);
            scan_header.append(&scan_button);

            let scan_summary = gtk::Label::builder()
                .label(summary_text)
                .halign(gtk::Align::Start)
                .wrap(true)
                .css_classes([summary_style])
                .build();

            let scan_revealer = gtk::Revealer::builder()
                .transition_type(gtk::RevealerTransitionType::SlideDown)
                .reveal_child(false)
                .child(&section_content)
                .build();
            scan_button.connect_clicked({
                let scan_revealer = scan_revealer.clone();
                move |button| {
                    let reveal = !scan_revealer.reveals_child();
                    scan_revealer.set_reveal_child(reveal);
                    button.set_label(if reveal {
                        "Hide scan details"
                    } else {
                        "View scan details"
                    });
                }
            });

            scan_content.append(&scan_header);
            scan_content.append(&scan_summary);
            scan_content.append(&scan_revealer);
            scan_card.append(&scan_content);
            details_panel.append(&scan_card);
        } else {
            let expander = gtk::Expander::builder()
                .label(title)
                .expanded(false)
                .child(&section_content)
                .build();
            technical_sections.append(&expander);
        }
    }

    if details_panel.first_child().is_none() {
        let empty_label = gtk::Label::builder()
            .label("QEMU did not report additional diagnostic or configuration information for this image.")
            .halign(gtk::Align::Start)
            .wrap(true)
            .css_classes(["dim-label"])
            .build();
        details_panel.append(&empty_label);
    }
}

fn make_compression_estimator(
    candidate: &ImageCandidate,
    context: ImageDetailsContext<'_>,
) -> gtk::Widget {
    let ImageDetailsContext {
        estimate_manager,
        compression_status: persistent_status,
        compression_progress: persistent_progress,
        compression_busy,
        keep_backup_setting,
        window,
        optimize_action_area,
        ..
    } = context;
    let logs = estimate_manager.logs.clone();
    let estimate_manager = estimate_manager.clone();

    let container = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .build();

    let estimate_card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(4)
        .build();
    estimate_card.add_css_class("card");
    let estimate_content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    let title = gtk::Label::builder()
        .label("Compression estimate")
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();

    let in_use_reason = ensure_image_not_in_use(&candidate.path, None).err();
    let in_use = in_use_reason.is_some();
    let can_estimate = !in_use
        && image_health(candidate) != ImageHealth::Critical
        && current_format_compression(candidate.format, &candidate.details)
            .iter()
            .any(|method| {
                method.support == boxes_image_optimizer::core::compression::SupportLevel::Supported
            });
    let estimate_progress = gtk::ProgressBar::builder()
        .show_text(false)
        .pulse_step(0.08)
        .visible(can_estimate)
        .build();
    let estimate_status_text = if let Some(reason) = in_use_reason.as_deref() {
        reason
    } else if image_health(candidate) == ImageHealth::Critical {
        "Unavailable: QEMU reported corruption or consistency-check errors."
    } else if can_estimate {
        "Estimating final image size and potential reduction…"
    } else {
        "A compression estimate is not available for this format or its detected subformat."
    };
    let estimate_status_style = if in_use {
        "warning"
    } else if image_health(candidate) == ImageHealth::Critical {
        "error"
    } else {
        "dim-label"
    };
    let estimate_status = gtk::Label::builder()
        .label(estimate_status_text)
        .halign(gtk::Align::Start)
        .wrap(true)
        .selectable(true)
        .css_classes([estimate_status_style, "caption"])
        .build();
    let estimate_results = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .visible(false)
        .build();

    let has_backing = candidate
        .details
        .backing_file
        .as_ref()
        .is_some_and(|value| !value.is_empty())
        || candidate
            .details
            .backing_chain
            .as_ref()
            .is_some_and(|chain| chain.len() > 1);
    let has_snapshots = candidate
        .details
        .snapshots
        .as_ref()
        .is_some_and(|snapshots| !snapshots.is_empty());
    let qcow2_check_passed = candidate.format
        != boxes_image_optimizer::core::discovery::ImageFormat::Qcow2
        || candidate
            .details
            .consistency_check
            .as_ref()
            .is_some_and(|check| check.exit_code == 0);
    let can_compress = !in_use
        && can_estimate
        && image_health(candidate) != ImageHealth::Warning
        && !has_backing
        && !has_snapshots
        && qcow2_check_passed;

    let unavailable_reason = if in_use {
        "Unavailable: this image is currently open by another process."
    } else if has_backing {
        "Unavailable: this image depends on a backing file."
    } else if has_snapshots {
        "Unavailable: internal snapshots must be preserved before optimization."
    } else if !qcow2_check_passed {
        "Unavailable: a successful QCOW2 integrity check is required."
    } else if image_health(candidate) == ImageHealth::Warning {
        "Unavailable: resolve the reported image warnings before optimization."
    } else if !can_compress {
        "Optimization is unavailable for this format or image state."
    } else {
        "Optimize image"
    };

    let action_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    let optimize_button = gtk::Button::new();
    let optimize_button_content = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk::Align::Center)
        .build();
    let optimize_icon = gtk::Image::from_icon_name("system-run-symbolic");
    let optimize_label = gtk::Label::new(Some("Optimize image"));
    optimize_button_content.append(&optimize_icon);
    optimize_button_content.append(&optimize_label);
    optimize_button.set_child(Some(&optimize_button_content));
    optimize_button.set_tooltip_text(Some(unavailable_reason));
    optimize_button.add_css_class("destructive-action");
    optimize_button.set_sensitive(can_compress);
    optimize_button.set_hexpand(true);
    action_row.append(&optimize_button);
    optimize_action_area.append(&action_row);

    let operation_results = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .visible(false)
        .build();

    let persistent_status = persistent_status.clone();
    let persistent_progress = persistent_progress.clone();
    let compression_busy = compression_busy.clone();
    let scan_button = context.scan_button.clone();
    optimize_button.connect_clicked({
        let path = candidate.path.clone();
        let format = candidate.format;
        let details = candidate.details.clone();
        let source_file_size = candidate.file_size;
        let source_virtual_size = candidate.details.virtual_size;
        let button = optimize_button.clone();
        let results = operation_results.clone();
        let keep_backup_setting = keep_backup_setting.clone();
        let window = window.clone();
        let scan_button = scan_button.clone();
        let logs = logs.clone();
        let estimate_manager = estimate_manager.clone();
        move |_| {
            if compression_busy.get() {
                persistent_status.set_label(
                    "Another image optimization is already running. Please wait until it finishes.",
                );
                return;
            }

            let dialog = adw::AlertDialog::new(
                Some("Optimize image?"),
                Some("This replaces the selected image after verification. Confirm that its virtual machine is shut down and no other process is using the image."),
            );
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("optimize", "Optimize image");
            dialog.set_response_appearance("optimize", adw::ResponseAppearance::Destructive);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");

            let path = path.clone();
            let details = details.clone();
            let button = button.clone();
            let results = results.clone();
            let persistent_status = persistent_status.clone();
            let persistent_progress = persistent_progress.clone();
            let compression_busy = compression_busy.clone();
            let keep_backup_setting = keep_backup_setting.clone();
            let scan_button = scan_button.clone();
            let logs = logs.clone();
            let estimate_manager = estimate_manager.clone();

            dialog.connect_response(None, move |_, response| {
                if response != "optimize" {
                    return;
                }

                if compression_busy.get() {
                    persistent_status.set_label(
                        "Another image optimization is already running. Please wait until it finishes.",
                    );
                    return;
                }

                compression_busy.set(true);
                logs.log("INFO", format!("Conversion started: {}", path.display()));
                logs.log("DEBUG", format!("Source format: {}", format.as_str()));
                logs.log("DEBUG", format!("Source physical size: {source_file_size} bytes"));
                if let Some(size) = source_virtual_size {
                    logs.log("DEBUG", format!("Source virtual capacity: {size} bytes"));
                }
                logs.log("DEBUG", format!("Backup enabled: {}", keep_backup_setting.get()));
                for line in format_image_details(&details).lines() {
                    logs.log("DEBUG", format!("Source metadata — {line}"));
                }
                persistent_status.set_label(&format!(
                    "Optimizing: {} — preparing conversion and verification…",
                    path.display()
                ));
                persistent_progress.set_visible(true);
                persistent_progress.pulse();
                let persistent_pulse = persistent_progress.clone();
                let persistent_pulse_source = gtk::glib::timeout_add_local(
                    std::time::Duration::from_millis(100),
                    move || {
                        persistent_pulse.pulse();
                        gtk::glib::ControlFlow::Continue
                    },
                );

                button.set_sensitive(false);
                results.set_visible(false);
                while let Some(child) = results.first_child() {
                    results.remove(&child);
                }

                let image_path_label = path.display().to_string();
                let path = path.clone();
                let details = details.clone();
                let keep_backup_value = keep_backup_setting.get();
                let button = button.clone();
                let results = results.clone();
                let persistent_status = persistent_status.clone();
                let persistent_progress = persistent_progress.clone();
                let compression_busy = compression_busy.clone();
                let scan_button = scan_button.clone();
                let logs = logs.clone();
                let cached_estimate = estimate_manager.cached_estimate(&path);

                gtk::glib::MainContext::default().spawn_local(async move {
                    let result = gtk::gio::spawn_blocking(move || {
                        boxes_image_optimizer::core::optimizer::compress_image_in_place_with_cached_estimate(
                            &path,
                            format,
                            &details,
                            keep_backup_value,
                            cached_estimate,
                        )
                    })
                    .await;

                    persistent_pulse_source.remove();
                    persistent_progress.set_visible(false);
                    match &result {
                        Ok(Ok(compression)) => {
                            for detail in &compression.technical_details {
                                logs.log(
                                    "DEBUG",
                                    format!("Conversion {} — {detail}", image_path_label),
                                );
                            }
                            for timing in &compression.stage_timings {
                                logs.log(
                                    "PERF",
                                    format!("Conversion {} — {timing}", image_path_label),
                                );
                            }
                            logs.log(
                                "INFO",
                                format!("Conversion completed: {}", image_path_label),
                            );
                        }
                        Ok(Err(error)) => logs.log(
                            "ERROR",
                            format!("Conversion failed for {}: {error}", image_path_label),
                        ),
                        Err(error) => logs.log(
                            "ERROR",
                            format!("Conversion task failed for {}: {error:?}", image_path_label),
                        ),
                    }

                    match result {
                        Ok(Ok(compression)) => {
                            let savings_bytes = compression.savings_bytes();
                            let (change_title, change_value, change_detail) = if savings_bytes >= 0 {
                                (
                                    "Space recovered",
                                    format_size(savings_bytes as u64),
                                    format!("{:.1}% smaller", compression.actual_savings_percent),
                                )
                            } else {
                                (
                                    "Additional space used",
                                    format_size(savings_bytes.unsigned_abs() as u64),
                                    format!("{:.1}% larger", compression.actual_savings_percent.abs()),
                                )
                            };
                            let completed_message = format!(
                                "Optimization completed: {} — content verification passed using {}.",
                                image_path_label, compression.algorithm
                            );
                            persistent_status.set_label(&completed_message);

                            let summary = gtk::Box::builder()
                                .orientation(gtk::Orientation::Horizontal)
                                .spacing(8)
                                .homogeneous(true)
                                .build();
                            let (final_card, _) = make_metric_card(
                                "Final image size",
                                &format_size(compression.compressed_bytes),
                                "Verified result",
                            );
                            let (change_card, _) =
                                make_metric_card(change_title, &change_value, &change_detail);
                            summary.append(&final_card);
                            summary.append(&change_card);
                            results.append(&summary);

                            let technical_details = gtk::Box::builder()
                                .orientation(gtk::Orientation::Vertical)
                                .spacing(6)
                                .build();
                            append_compression_result(
                                &technical_details,
                                "Compression method",
                                compression.algorithm,
                            );
                            append_compression_result(
                                &technical_details,
                                "Original file size",
                                &format_size(compression.original_bytes),
                            );
                            let mut diagnostic_lines = vec![
                                "Boxes Image Optimizer — Compression diagnostic".to_owned(),
                                format!("Image: {image_path_label}"),
                                format!("Compression method: {}", compression.algorithm),
                                format!("Original file size: {}", format_size(compression.original_bytes)),
                                format!("Final file size: {}", format_size(compression.compressed_bytes)),
                                format!("Actual savings: {:.1}%", compression.actual_savings_percent),
                            ];
                            if let Some(estimate) = compression.estimated_deflate_savings_percent {
                                diagnostic_lines.push(format!("Estimated savings: {estimate:.1}%"));
                            }
                            if let Some(backup_path) = compression.backup_path.as_ref() {
                                diagnostic_lines.push(format!("Original backup: {}", backup_path.display()));
                            } else {
                                diagnostic_lines.push("Original backup: Not retained".to_owned());
                            }
                            diagnostic_lines.push(String::new());
                            diagnostic_lines.push("Stage timings:".to_owned());
                            diagnostic_lines.extend(compression.stage_timings.iter().cloned());
                            let diagnostic_report = diagnostic_lines.join("\n");

                            if let Some(estimate) = compression.estimated_deflate_savings_percent {
                                append_compression_result(
                                    &technical_details,
                                    "Estimated savings",
                                    &format!("{estimate:.1}%"),
                                );
                                append_compression_result(
                                    &technical_details,
                                    "Difference from actual result",
                                    &format!(
                                        "{:.1} percentage points",
                                        compression.actual_savings_percent - estimate
                                    ),
                                );
                            } else {
                                append_compression_result(
                                    &technical_details,
                                    "Estimated savings",
                                    "Unavailable; the actual result was measured.",
                                );
                            }
                            if let Some(backup_path) = compression.backup_path {
                                append_compression_result(
                                    &technical_details,
                                    "Original backup",
                                    &backup_path.display().to_string(),
                                );
                            } else {
                                append_compression_result(
                                    &technical_details,
                                    "Original backup",
                                    "Not retained.",
                                );
                            }
                            for timing in &compression.stage_timings {
                                append_compression_result(&technical_details, "Timing", timing);
                            }
                            let copy_report_button =
                                gtk::Button::with_label("Copy diagnostic report");
                            copy_report_button.set_halign(gtk::Align::Start);
                            copy_report_button.connect_clicked({
                                let report = diagnostic_report.clone();
                                move |button| {
                                    if let Some(display) = gtk::gdk::Display::default() {
                                        display.clipboard().set_text(&report);
                                        button.set_label("Copied to clipboard");
                                    }
                                }
                            });
                            technical_details.append(&copy_report_button);

                            let caveat = gtk::Label::builder()
                                .label("The estimate is based on sampled guest-data payload. The actual result measures the complete image file, including metadata and sparse zero-block handling; the two percentages are therefore not identical metrics.")
                                .halign(gtk::Align::Start)
                                .wrap(true)
                                .css_classes(["dim-label", "caption"])
                                .build();
                            technical_details.append(&caveat);
                            let details_expander = gtk::Expander::builder()
                                .label("Technical details")
                                .expanded(false)
                                .child(&technical_details)
                                .build();
                            results.append(&details_expander);
                            results.set_visible(true);
                        }
                        Ok(Err(error)) => {
                            persistent_status.set_label(&format!(
                                "Optimization failed for {}: {error}",
                                image_path_label
                            ));

                            // The optimizer's final in-use check can detect that a VM
                            // was started after the inventory scan. Refresh discovery
                            // so the row badge, dashboard counts and details panel all
                            // reflect the current In Use state instead of stale results.
                            if error.contains("currently open by process") {
                                scan_button.emit_clicked();
                            }
                        }
                        Err(error) => {
                            persistent_status.set_label(&format!(
                                "Optimization process failed for {}: {error:?}",
                                image_path_label
                            ));
                        }
                    }

                    compression_busy.set(false);
                    button.set_sensitive(can_compress);
                });
            });
            dialog.present(Some(&window));
        }
    });

    estimate_content.append(&title);
    estimate_content.append(&estimate_progress);
    estimate_content.append(&estimate_status);
    estimate_content.append(&estimate_results);
    estimate_card.append(&estimate_content);

    if can_estimate {
        let progress = estimate_progress.clone();
        let status = estimate_status.clone();
        let results = estimate_results.clone();
        let pulse_progress = progress.clone();
        let pulse_source =
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
                pulse_progress.pulse();
                gtk::glib::ControlFlow::Continue
            });

        estimate_manager.request(candidate.clone(), true, move |result| {
            pulse_source.remove();
            progress.set_visible(false);
            match result {
                Ok(estimate) => {
                    status.set_label("Compression estimate completed.");
                    status.remove_css_class("dim-label");
                    status.add_css_class("success");
                    let algorithm_cards = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(8)
                        .homogeneous(true)
                        .build();
                    algorithm_cards.append(&make_compression_result_card(&estimate.deflate));
                    if let Some(zstd) = &estimate.zstd {
                        algorithm_cards.append(&make_compression_result_card(zstd));
                    }
                    results.append(&algorithm_cards);
                    results.set_visible(true);
                }
                Err(error) => {
                    status.set_label(&format!("Compression estimate unavailable: {error}"));
                    status.remove_css_class("dim-label");
                    status.add_css_class("warning");
                }
            }
        });
    }

    container.append(&estimate_card);
    container.append(&operation_results);
    container.upcast()
}

fn append_compression_result(results: &gtk::Box, title: &str, value: &str) {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .build();
    let title_label = gtk::Label::builder()
        .label(title)
        .halign(gtk::Align::Start)
        .css_classes(["caption", "dim-label"])
        .build();
    let value_label = gtk::Label::builder()
        .label(value)
        .halign(gtk::Align::Start)
        .wrap(true)
        .selectable(true)
        .css_classes(["body"])
        .build();
    row.append(&title_label);
    row.append(&value_label);
    results.append(&row);
}

fn make_compression_result_card(
    estimate: &boxes_image_optimizer::core::compression::AlgorithmEstimate,
) -> gtk::Widget {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    let algorithm = gtk::Label::builder()
        .label(estimate.algorithm)
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();
    let final_size = gtk::Label::builder()
        .label(format_size(estimate.estimated_final_file_bytes))
        .halign(gtk::Align::Start)
        .css_classes(["title-1"])
        .build();
    let final_size_caption = gtk::Label::builder()
        .label("Estimated final size")
        .halign(gtk::Align::Start)
        .css_classes(["dim-label", "caption"])
        .build();
    let rate = gtk::Label::builder()
        .label(format!(
            "{:.1}% smaller",
            estimate.estimated_savings_percent
        ))
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();

    content.append(&algorithm);
    content.append(&final_size);
    content.append(&final_size_caption);
    content.append(&rate);

    let frame = gtk::Frame::new(None);
    frame.add_css_class("card");
    frame.set_child(Some(&content));
    frame.upcast()
}

fn format_image_details(details: &boxes_image_optimizer::core::discovery::ImageDetails) -> String {
    let mut parts = Vec::new();

    if let Some(size) = details.virtual_size {
        parts.push(format!("Virtual: {}", format_size(size)));
    }
    if let Some(size) = details.allocated_size {
        parts.push(format!("QEMU allocated: {}", format_size(size)));
    }
    if let Some(backing) = &details.backing_file {
        parts.push(format!("Backing file: {backing}"));
    }
    if let Some(qcow2) = &details.qcow2 {
        if let Some(compatibility) = &qcow2.compatibility {
            parts.push(format!("Compatibility: {compatibility}"));
        }
        if let Some(compression) = &qcow2.compression_type {
            parts.push(format!("Configured compression: {compression}"));
        }
        if let Some(bits) = qcow2.refcount_bits {
            parts.push(format!("Refcount bits: {bits}"));
        }
        if let Some(lazy_refcounts) = qcow2.lazy_refcounts {
            parts.push(format!(
                "Lazy refcounts: {}",
                if lazy_refcounts {
                    "enabled"
                } else {
                    "disabled"
                }
            ));
        }
        if let Some(extended_l2) = qcow2.extended_l2 {
            parts.push(format!(
                "Extended L2: {}",
                if extended_l2 { "enabled" } else { "disabled" }
            ));
        }
        if qcow2.corrupt == Some(true) {
            parts.push("WARNING: QEMU reports this image as corrupt".to_owned());
        }
    }

    if let Some(check) = &details.consistency_check {
        let status = match check.exit_code {
            0 => "consistent",
            2 => "CORRUPTED",
            3 => "cluster leaks detected",
            _ => "unknown status",
        };
        parts.push(format!(
            "Consistency check: {status} (qemu-img exit {})",
            check.exit_code
        ));
        if let Some(value) = check.total_clusters {
            parts.push(format!("Checked clusters: {value}"));
        }
        if let Some(value) = check.allocated_clusters {
            parts.push(format!("Allocated clusters: {value}"));
        }
        if let Some(value) = check.fragmented_clusters {
            parts.push(format!("Fragmented clusters: {value}"));
        }
        if let Some(value) = check.compressed_clusters {
            let ratio = check
                .total_clusters
                .filter(|total| *total > 0)
                .map(|total| {
                    format!(
                        " ({:.1}% of total clusters)",
                        value as f64 * 100.0 / total as f64
                    )
                })
                .unwrap_or_default();
            parts.push(format!("Compressed clusters: {value}{ratio}"));
        }
        if let Some(value) = check.check_errors {
            parts.push(format!("Check errors: {value}"));
        }
        if let Some(value) = check.corruptions {
            parts.push(format!("Corruptions: {value}"));
        }
        if let Some(value) = check.leaks {
            parts.push(format!("Cluster leaks: {value}"));
        }
        for diagnostic in &check.diagnostics {
            parts.push(format!(
                "QEMU diagnostic ({} occurrence(s)): {}",
                diagnostic.count, diagnostic.category
            ));
            parts.push(format!("Example: {}", diagnostic.example));
        }
    } else if let Some(issue) = &details.consistency_check_issue {
        parts.push(format!("Consistency check unavailable: {issue}"));
    }

    if let Some(chain) = &details.backing_chain {
        for (index, layer) in chain.iter().enumerate().skip(1) {
            let mut description = format!("Backing file {}: {}", index, layer.filename);
            if let Some(format) = &layer.format {
                description.push_str(&format!(" · {format}"));
            }
            if let Some(size) = layer.virtual_size {
                description.push_str(&format!(" · virtual: {}", format_size(size)));
            }
            if let Some(size) = layer.allocated_size {
                description.push_str(&format!(" · allocated: {}", format_size(size)));
            }
            if let Some(backing) = &layer.backing_file {
                description.push_str(&format!(" · backing: {backing}"));
            }
            parts.push(description);
        }
    } else if let Some(issue) = &details.backing_chain_issue {
        parts.push(format!("Backing-chain inspection unavailable: {issue}"));
    }
    for anomaly in &details.backing_chain_anomalies {
        parts.push(format!("WARNING: {anomaly}"));
    }

    if let Some(snapshots) = &details.snapshots {
        for snapshot in snapshots {
            let mut snapshot_details = format!("Snapshot {} — {}", snapshot.id, snapshot.name);
            if let Some(size) = snapshot.vm_state_size {
                snapshot_details.push_str(&format!(" · VM state: {}", format_size(size)));
            }
            if let Some(timestamp) = snapshot.date_sec {
                snapshot_details.push_str(&format!(" · UTC epoch: {timestamp}"));
            }
            parts.push(snapshot_details);
        }
    }
    for anomaly in &details.snapshot_anomalies {
        parts.push(format!("WARNING: {anomaly}"));
    }

    if let Some(analysis) = &details.space_analysis {
        parts.push(format!(
            "Data extents: {} across {} extent(s)",
            format_size(analysis.data_bytes),
            analysis.data_extents
        ));
        parts.push(format!(
            "Known-zero extents: {} across {} extent(s)",
            format_size(analysis.zero_bytes),
            analysis.zero_extents
        ));
        parts.push(format!(
            "Unallocated guest extents: {} across {} extent(s) — not a host-space savings estimate",
            format_size(analysis.unallocated_bytes),
            analysis.unallocated_extents
        ));
        parts.push(format!(
            "Backing-chain extents: {} across {} extent(s)",
            format_size(analysis.backing_chain_bytes),
            analysis.backing_chain_extents
        ));

        if analysis.preallocated_bytes > 0 {
            parts.push(format!(
                "Preallocated unused extents: {} across {} extent(s) — review only, not guaranteed savings",
                format_size(analysis.preallocated_bytes),
                analysis.preallocated_extents
            ));
        } else {
            parts.push("No preallocated unused extents reported by qemu-img map".to_owned());
        }
    } else if let Some(issue) = &details.space_analysis_issue {
        parts.push(format!("Allocation map unavailable: {issue}"));
    }

    if parts.is_empty() {
        "QEMU did not provide additional image metadata.".to_owned()
    } else {
        parts.join("\n")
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
    row.set_selectable(false);
    row.set_activatable(false);
    row.set_child(Some(&label));
    results_list.append(&row);
}

fn settings_file_path() -> PathBuf {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    config_dir
        .join("boxes-image-optimizer")
        .join("settings.conf")
}

fn load_keep_backup_setting() -> bool {
    fs::read_to_string(settings_file_path())
        .map(|settings| {
            settings
                .lines()
                .all(|line| line.trim() != "keep_backup=false")
        })
        .unwrap_or(true)
}

fn save_keep_backup_setting(enabled: bool) {
    let path = settings_file_path();
    if let Some(parent) = path.parent() {
        if let Err(error) = fs::create_dir_all(parent) {
            eprintln!("Could not create application settings directory: {error}");
            return;
        }
    }
    if let Err(error) = fs::write(
        path,
        if enabled {
            "keep_backup=true\n"
        } else {
            "keep_backup=false\n"
        },
    ) {
        eprintln!("Could not save application settings: {error}");
    }
}

fn show_preferences(window: &adw::ApplicationWindow, keep_backup_setting: &Rc<Cell<bool>>) {
    let preferences = adw::PreferencesDialog::builder()
        .title("Preferences")
        .build();

    let page = adw::PreferencesPage::new();
    page.set_title("General");
    page.set_icon_name(Some("preferences-system-symbolic"));

    let group = adw::PreferencesGroup::new();
    group.set_title("Optimization");
    group.set_description(Some("Choose how original virtual disk images are handled."));

    let backup_row = adw::SwitchRow::builder()
        .title("Keep a backup of the original image")
        .subtitle("Create a separate .bak copy before replacing an image. Existing backups are never overwritten.")
        .active(keep_backup_setting.get())
        .build();
    backup_row.connect_active_notify({
        let setting = keep_backup_setting.clone();
        move |row| {
            let enabled = row.is_active();
            setting.set(enabled);
            save_keep_backup_setting(enabled);
        }
    });

    group.add(&backup_row);
    page.add(&group);
    preferences.add(&page);
    preferences.present(Some(window));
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
