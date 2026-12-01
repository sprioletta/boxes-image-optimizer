use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use adw::prelude::*;

use super::pages;
use super::worker_client::{self, ClientCommand, ClientEvent};

pub fn present(application: &adw::Application) {
    let stack = gtk::Stack::builder()
        .hexpand(true)
        .vexpand(true)
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();

    let (
        overview_page,
        overview_status,
        overview_details,
        overview_metrics,
        overview_recent_events,
    ) = pages::overview();
    let (machines_page, machines_status, machines_list, machines_copy_button) = pages::machines();
    let (
        jobs_page,
        jobs_status,
        jobs_list,
        job_detail,
        job_history,
        recovery_status,
        recovery_list,
        jobs_copy_button,
    ) = pages::jobs();
    let (logs_page, logs_status, logs_list, logs_copy_button) = pages::logs();

    stack.add_titled(&overview_page, Some("overview"), "Overview");
    stack.add_titled(&machines_page, Some("machines"), "Machines");
    stack.add_titled(&jobs_page, Some("jobs"), "Jobs");
    stack.add_titled(&logs_page, Some("logs"), "Logs");

    let refresh_button = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Refresh GNOME Boxes inventory")
        .build();

    let menu = gtk::gio::Menu::new();
    menu.append(Some("Help"), Some("win.help"));
    menu.append(Some("Documentation"), Some("win.documentation"));
    menu.append(Some("About"), Some("win.about"));

    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Main Menu")
        .menu_model(&menu)
        .build();

    let content_toolbar = adw::ToolbarView::new();
    let content_header = adw::HeaderBar::new();
    content_header.pack_end(&refresh_button);
    content_header.pack_end(&menu_button);
    content_toolbar.add_top_bar(&content_header);
    content_toolbar.set_content(Some(&stack));

    // Page titles are already displayed inside each page; keep the content
    // header bar free of a duplicate active-tab title.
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
        ("Overview", "go-home-symbolic"),
        ("Machines", "computer-symbolic"),
        ("Jobs", "view-list-bullet-symbolic"),
        ("Logs", "utilities-terminal-symbolic"),
    ];

    let mut overview_row = None;
    for (index, (title, icon_name)) in entries.iter().enumerate() {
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
    }

    navigation_list.set_vexpand(true);

    let sidebar_content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sidebar_content.append(&navigation_list);

    // Read the package version at compile time so the UI always matches Cargo.toml.
    let version_label = gtk::Label::new(Some(&format!(\n        "Version {} · Build {}",\n        env!("CARGO_PKG_VERSION"),\n        env!("BUILD_NUMBER")\n    )));
    version_label.set_xalign(0.0);
    version_label.add_css_class("dim-label");
    version_label.set_margin_start(16);
    version_label.set_margin_end(12);
    version_label.set_margin_top(8);
    version_label.set_margin_bottom(12);
    sidebar_content.append(&version_label);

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

    let (events, commands) = worker_client::spawn_client();
    let jobs_state: Rc<RefCell<Vec<worker_client::JobRecord>>> = Rc::new(RefCell::new(Vec::new()));
    let machines_copy_text = Rc::new(RefCell::new(String::new()));
    let logs_copy_text = Rc::new(RefCell::new(String::new()));
    let jobs_copy_text = Rc::new(RefCell::new(String::new()));
    let _ = commands.send(ClientCommand::LoadEvents);
    let _ = commands.send(ClientCommand::LoadJobs);
    let _ = commands.send(ClientCommand::LoadRecoveryPlan);

    let jobs_state_for_selection = Rc::clone(&jobs_state);
    let commands_for_selection = commands.clone();
    jobs_list.connect_row_selected(move |_, row| {
        let Some(row) = row else {
            return;
        };
        let index = row.index() as usize;
        if let Some(job) = jobs_state_for_selection.borrow().get(index) {
            let _ = commands_for_selection.send(ClientCommand::LoadJob(job.id.clone()));
        }
    });

    let stack_for_navigation = stack.clone();
    let split_view_for_navigation = split_view.clone();
    let commands_for_navigation = commands.clone();
    navigation_list.connect_row_selected(move |_, row| {
        let Some(row) = row else {
            return;
        };

        let selected_index = row.index();
        let page_id = match selected_index {
            0 => "overview",
            1 => "machines",
            2 => "jobs",
            3 => "logs",
            _ => return,
        };

        stack_for_navigation.set_visible_child_name(page_id);
        split_view_for_navigation.set_show_content(true);
        if page_id == "logs" {
            let _ = commands_for_navigation.send(ClientCommand::LoadEvents);
        } else if page_id == "jobs" {
            let _ = commands_for_navigation.send(ClientCommand::LoadJobs);
            let _ = commands_for_navigation.send(ClientCommand::LoadRecoveryPlan);
        }
    });

    if let Some(row) = overview_row {
        navigation_list.select_row(Some(&row));
    }

    let window = adw::ApplicationWindow::builder()
        .application(application)
        .default_width(1120)
        .default_height(780)
        .content(&split_view)
        .build();
    // Preserve the sidebar navigation at every supported window width.
    // The minimum width prevents the content and navigation from becoming unusable.
    window.set_size_request(760, 620);

    connect_worker_updates(
        events,
        WorkerUpdateTargets {
            overview_status,
            overview_details,
            overview_metrics,
            overview_recent_events,
            machines_status,
            machines_list,
            machines_copy_button: machines_copy_button.clone(),
            machines_copy_text: Rc::clone(&machines_copy_text),
            logs_status,
            logs_list,
            logs_copy_button: logs_copy_button.clone(),
            logs_copy_text: Rc::clone(&logs_copy_text),
            jobs_status,
            jobs_list,
            job_detail,
            job_history,
            jobs_copy_button: jobs_copy_button.clone(),
            jobs_copy_text: Rc::clone(&jobs_copy_text),
            recovery_status,
            recovery_list,
            jobs_state,
        },
    );
    connect_refresh_button(&refresh_button, commands);
    connect_window_actions(&window);
    connect_copy_machines(&machines_copy_button, machines_copy_text);
    connect_copy_logs(&logs_copy_button, logs_copy_text);
    connect_copy_job(&jobs_copy_button, jobs_copy_text);

    window.present();
}

fn connect_window_actions(window: &adw::ApplicationWindow) {
    let help_action = gtk::gio::SimpleAction::new("help", None);
    help_action.connect_activate(|_, _| {
        let _ = gtk::gio::AppInfo::launch_default_for_uri(
            "https://github.com/sprioletta/boxes-image-optimizer",
            None::<&gtk::gio::AppLaunchContext>,
        );
    });
    window.add_action(&help_action);

    let documentation_action = gtk::gio::SimpleAction::new("documentation", None);
    documentation_action.connect_activate(|_, _| {
        let _ = gtk::gio::AppInfo::launch_default_for_uri(
            "https://github.com/sprioletta/boxes-image-optimizer/tree/main/docs",
            None::<&gtk::gio::AppLaunchContext>,
        );
    });
    window.add_action(&documentation_action);

    let about_action = gtk::gio::SimpleAction::new("about", None);
    let parent = window.clone();
    about_action.connect_activate(move |_, _| {
        let dialog = adw::AboutDialog::builder()
            .application_name("Boxes Image Optimizer")
            .application_icon("io.github.sprioletta.BoxesImageOptimizer")
            .developer_name("Stéphane Prioletta")
            .version(&format!(\n                "{} (Build {})",\n                env!("CARGO_PKG_VERSION"),\n                env!("BUILD_NUMBER")\n            ))
            .developers(vec![String::from("Stéphane Prioletta")])
            .copyright("© 2026 Stéphane Prioletta")
            .license_type(gtk::License::MitX11)
            .website("https://github.com/sprioletta/boxes-image-optimizer")
            .issue_url("https://github.com/sprioletta/boxes-image-optimizer/issues")
            .comments("A native GNOME application for analyzing and safely optimizing virtual disk images.\n\nDevelopment assistance: ChatGPT (OpenAI).")
            .build();
        dialog.present(Some(&parent));
    });
    window.add_action(&about_action);
}

fn connect_refresh_button(button: &gtk::Button, commands: Sender<ClientCommand>) {
    button.connect_clicked(move |_| {
        let _ = commands.send(ClientCommand::Refresh);
    });
}

fn connect_copy_machines(button: &gtk::Button, text: Rc<RefCell<String>>) {
    button.connect_clicked(move |_| {
        if let Some(display) = gtk::gdk::Display::default() {
            display.clipboard().set_text(&text.borrow());
        }
    });
}

fn connect_copy_logs(button: &gtk::Button, text: Rc<RefCell<String>>) {
    button.connect_clicked(move |_| {
        if let Some(display) = gtk::gdk::Display::default() {
            display.clipboard().set_text(&text.borrow());
        }
    });
}

fn connect_copy_job(button: &gtk::Button, text: Rc<RefCell<String>>) {
    button.connect_clicked(move |_| {
        if let Some(display) = gtk::gdk::Display::default() {
            display.clipboard().set_text(&text.borrow());
        }
    });
}

struct WorkerUpdateTargets {
    overview_status: gtk::Label,
    overview_details: gtk::Box,
    overview_metrics: pages::OverviewMetrics,
    overview_recent_events: gtk::ListBox,
    machines_status: gtk::Label,
    machines_list: gtk::ListBox,
    machines_copy_button: gtk::Button,
    machines_copy_text: Rc<RefCell<String>>,
    logs_status: gtk::Label,
    logs_list: gtk::ListBox,
    logs_copy_button: gtk::Button,
    logs_copy_text: Rc<RefCell<String>>,
    jobs_status: gtk::Label,
    jobs_list: gtk::ListBox,
    job_detail: gtk::Label,
    job_history: gtk::ListBox,
    jobs_copy_button: gtk::Button,
    jobs_copy_text: Rc<RefCell<String>>,
    recovery_status: gtk::Label,
    recovery_list: gtk::ListBox,
    jobs_state: Rc<RefCell<Vec<worker_client::JobRecord>>>,
}

fn connect_worker_updates(events: Receiver<ClientEvent>, targets: WorkerUpdateTargets) {
    let WorkerUpdateTargets {
        overview_status,
        overview_details,
        overview_metrics,
        overview_recent_events,
        machines_status,
        machines_list,
        machines_copy_button,
        machines_copy_text,
        logs_status,
        logs_list,
        logs_copy_button,
        logs_copy_text,
        jobs_status,
        jobs_list,
        job_detail,
        job_history,
        jobs_copy_button,
        jobs_copy_text,
        recovery_status,
        recovery_list,
        jobs_state,
    } = targets;

    gtk::glib::timeout_add_local(Duration::from_millis(250), move || {
        loop {
            match events.try_recv() {
                Ok(ClientEvent::Snapshot(snapshot)) => {
                    pages::update_worker_status(
                        &overview_status,
                        &overview_metrics.worker_summary,
                        &overview_details,
                        &snapshot,
                    );
                    pages::update_overview_inventory_metrics(&overview_metrics, &snapshot);
                    pages::update_inventory_status(&machines_status, &snapshot);
                    if let Some(inventory) = snapshot.inventory.as_ref() {
                        pages::render_inventory(&machines_list, inventory);
                        *machines_copy_text.borrow_mut() =
                            pages::machine_inventory_as_text(inventory);
                        machines_copy_button.set_sensitive(
                            !inventory.machines.is_empty() || !inventory.issues.is_empty(),
                        );
                    } else {
                        machines_copy_text.borrow_mut().clear();
                        machines_copy_button.set_sensitive(false);
                        pages::show_unavailable(
                            &overview_status,
                            &machines_status,
                            &machines_list,
                            "The worker has not completed its first inventory refresh.",
                        );
                    }
                }
                Ok(ClientEvent::Events(audit_events)) => {
                    *logs_copy_text.borrow_mut() = pages::events_as_text(&audit_events);
                    logs_copy_button.set_sensitive(!audit_events.is_empty());
                    pages::render_events(&logs_status, &logs_list, &audit_events);
                    pages::render_recent_events(&overview_recent_events, &audit_events);
                }
                Ok(ClientEvent::EventsUnavailable(message)) => {
                    logs_copy_text.borrow_mut().clear();
                    logs_copy_button.set_sensitive(false);
                    pages::show_events_unavailable(&logs_status, &logs_list, &message);
                    pages::show_recent_events_unavailable(&overview_recent_events, &message);
                }
                Ok(ClientEvent::Jobs(jobs)) => {
                    // Keep the selected job stable while the worker refreshes the list.
                    let selected_job_id = jobs_list.selected_row().and_then(|row| {
                        jobs_state
                            .borrow()
                            .get(row.index() as usize)
                            .map(|job| job.id.clone())
                    });

                    *jobs_state.borrow_mut() = jobs.clone();
                    pages::update_overview_job_metrics(&overview_metrics, &jobs);
                    pages::render_jobs(&jobs_status, &jobs_list, &jobs);

                    if let Some(selected_id) = selected_job_id {
                        if let Some(index) = jobs.iter().position(|job| job.id == selected_id) {
                            if let Some(row) = jobs_list.row_at_index(index as i32) {
                                jobs_list.select_row(Some(&row));
                            }
                        } else {
                            job_detail.set_text(
                                "The selected job is no longer in the worker's current job list.",
                            );
                            jobs_copy_text.borrow_mut().clear();
                            jobs_copy_button.set_sensitive(false);
                            while let Some(child) = job_history.first_child() {
                                job_history.remove(&child);
                            }
                        }
                    }
                }
                Ok(ClientEvent::JobsUnavailable(message)) => {
                    pages::reset_overview_job_metrics(&overview_metrics);
                    pages::show_jobs_unavailable(&jobs_status, &jobs_list, &message);
                }
                Ok(ClientEvent::RecoveryPlan(plan)) => {
                    pages::render_recovery_plan(&recovery_status, &recovery_list, &plan);
                }
                Ok(ClientEvent::RecoveryPlanUnavailable(message)) => {
                    pages::show_recovery_plan_unavailable(
                        &recovery_status,
                        &recovery_list,
                        &message,
                    );
                }
                Ok(ClientEvent::JobDetail(job, transitions)) => {
                    *jobs_copy_text.borrow_mut() = pages::job_as_text(&job, &transitions);
                    jobs_copy_button.set_sensitive(true);
                    pages::render_job_detail(&job_detail, &job_history, &job, &transitions);
                }
                Ok(ClientEvent::JobDetailUnavailable(message)) => {
                    job_detail.set_text(&message);
                    jobs_copy_text.borrow_mut().clear();
                    jobs_copy_button.set_sensitive(false);
                    while let Some(child) = job_history.first_child() {
                        job_history.remove(&child);
                    }
                }
                Ok(ClientEvent::Unavailable(message)) => {
                    while let Some(child) = overview_details.first_child() {
                        overview_details.remove(&child);
                    }
                    machines_copy_text.borrow_mut().clear();
                    machines_copy_button.set_sensitive(false);
                    pages::reset_overview_inventory_metrics(&overview_metrics);
                    pages::show_recent_events_unavailable(
                        &overview_recent_events,
                        "The worker connection is unavailable.",
                    );
                    pages::show_unavailable(
                        &overview_status,
                        &machines_status,
                        &machines_list,
                        &message,
                    );
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    pages::show_unavailable(
                        &overview_status,
                        &machines_status,
                        &machines_list,
                        "The D-Bus client thread stopped unexpectedly.",
                    );
                    return gtk::glib::ControlFlow::Break;
                }
            }
        }
        gtk::glib::ControlFlow::Continue
    });
}
