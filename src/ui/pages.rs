use gtk::prelude::*;

use super::worker_client::{
    AuditEvent, JobRecord, JobTransition, MachineInventory, RecoveryPlan, WorkerSnapshot,
};

pub struct OverviewMetrics {
    machines: gtk::Label,
    running: gtk::Label,
    verified: gtk::Label,
    candidates: gtk::Label,
    discovery_issues: gtk::Label,
    inventory_freshness: gtk::Label,
    inventory_health: gtk::Label,
    pub(super) worker_summary: gtk::Label,
    active_jobs: gtk::Label,
    attention_jobs: gtk::Label,
    queued_jobs: gtk::Label,
    completed_jobs: gtk::Label,
    cancelled_jobs: gtk::Label,
    failed_jobs: gtk::Label,
    interrupted_jobs: gtk::Label,
    recovery_jobs: gtk::Label,
}

pub fn overview() -> (
    gtk::Box,
    gtk::Label,
    gtk::Box,
    OverviewMetrics,
    gtk::ListBox,
) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_hexpand(true);
    page.set_halign(gtk::Align::Fill);
    page.set_margin_top(18);
    page.set_margin_bottom(18);
    page.set_margin_start(18);
    page.set_margin_end(18);

    let heading = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let title = gtk::Label::builder().label("Overview").xalign(0.0).build();
    title.add_css_class("title-1");
    let description = body_label("Essential system status at a glance.");
    description.add_css_class("dim-label");
    heading.append(&title);
    heading.append(&description);
    page.append(&heading);

    // Keep the first view focused on the three questions users need answered:
    // is the worker ready, how many machines are available, and is attention needed?
    let (worker_card, worker_status) =
        metric_card("system-run-symbolic", "Worker status", "Connecting…");
    let worker_summary = overview_caption("Heartbeat: waiting for worker");
    worker_card.append(&worker_summary);
    let (machines_card, machines) = metric_card("computer-symbolic", "Machine inventory", "—");
    let inventory_freshness = overview_caption("Last scan: waiting for first refresh");
    let inventory_health = overview_caption("Discovery status unavailable");
    machines_card.append(&inventory_health);
    machines_card.append(&inventory_freshness);
    let (job_activity_card, active_jobs) = metric_card(
        "view-list-bullet-symbolic",
        "Job activity",
        "Job activity unavailable",
    );
    let attention_jobs = gtk::Label::builder()
        .label("Job attention status unavailable")
        .xalign(0.0)
        .build();
    attention_jobs.add_css_class("caption");
    attention_jobs.add_css_class("dim-label");
    attention_jobs.set_margin_start(16);
    attention_jobs.set_margin_end(16);
    attention_jobs.set_margin_bottom(14);
    job_activity_card.append(&attention_jobs);

    let primary_grid = gtk::Grid::builder()
        .column_spacing(12)
        .row_spacing(12)
        .column_homogeneous(true)
        .hexpand(true)
        .build();
    // GTK widgets are reference-counted; retain our handle to worker_card
    // so the diagnostics menu can be added after the card enters the grid.
    for (column, card) in [
        worker_card.clone(),
        machines_card.clone(),
        job_activity_card.clone(),
    ]
    .into_iter()
    .enumerate()
    {
        primary_grid.attach(&card, column as i32, 0, 1, 1);
    }
    page.append(&primary_grid);

    let running = detail_value();
    let verified = detail_value();
    let candidates = detail_value();
    let discovery_issues = detail_value();
    let queued_jobs = detail_value();
    let completed_jobs = detail_value();
    let cancelled_jobs = detail_value();
    let failed_jobs = detail_value();
    let interrupted_jobs = detail_value();
    let recovery_jobs = detail_value();

    // Detail popovers use compact rows, not nested status cards.
    let inventory_details = detail_list("Machine inventory");
    append_metric_row(&inventory_details, "Running", &running);
    append_metric_row(&inventory_details, "Verified GNOME Boxes", &verified);
    append_metric_row(&inventory_details, "QCOW2 candidates", &candidates);
    append_metric_row(&inventory_details, "Discovery issues", &discovery_issues);
    let inventory_popover = gtk::Popover::new();
    inventory_popover.set_child(Some(&inventory_details));
    let inventory_button = info_menu_button("Show machine inventory details", &inventory_popover);
    let inventory_heading = machines_card
        .first_child()
        .and_downcast::<gtk::Box>()
        .expect("machine inventory card heading is a horizontal box");
    inventory_heading.append(&inventory_button);

    let details = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let diagnostics_popover = gtk::Popover::new();
    diagnostics_popover.set_child(Some(&details));

    // Technical diagnostics are available from the Worker status card,
    // without adding another section to the Overview page.
    let diagnostics_button =
        info_menu_button("Show worker technical details", &diagnostics_popover);
    let worker_heading = worker_card
        .first_child()
        .and_downcast::<gtk::Box>()
        .expect("worker metric card heading is a horizontal box");
    worker_heading.append(&diagnostics_button);

    // Job activity remains visible in the primary row. Detailed state counts
    // are available from its information menu without duplicating sections.
    let job_details = detail_list("Job activity");
    append_metric_row(&job_details, "Queued", &queued_jobs);
    append_metric_row(&job_details, "Completed", &completed_jobs);
    append_metric_row(&job_details, "Cancelled", &cancelled_jobs);
    append_metric_row(&job_details, "Failed", &failed_jobs);
    append_metric_row(&job_details, "Interrupted", &interrupted_jobs);
    append_metric_row(&job_details, "Recovery required", &recovery_jobs);
    let job_popover = gtk::Popover::new();
    job_popover.set_child(Some(&job_details));
    let job_button = info_menu_button("Show job activity details", &job_popover);
    let job_heading = job_activity_card
        .first_child()
        .and_downcast::<gtk::Box>()
        .expect("job activity card heading is a horizontal box");
    job_heading.append(&job_button);

    let metrics = OverviewMetrics {
        machines,
        running,
        verified,
        candidates,
        discovery_issues,
        inventory_freshness,
        inventory_health,
        worker_summary,
        active_jobs,
        attention_jobs,
        queued_jobs,
        completed_jobs,
        cancelled_jobs,
        failed_jobs,
        interrupted_jobs,
        recovery_jobs,
    };
    let recent_heading = gtk::Box::new(gtk::Orientation::Vertical, 3);
    recent_heading.append(&section_heading("Recent activity"));
    let recent_description =
        overview_caption("The latest worker events, with warnings and errors highlighted.");
    recent_heading.append(&recent_description);
    page.append(&recent_heading);

    let recent_events = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .hexpand(true)
        .build();
    recent_events.add_css_class("boxed-list");
    let recent_scroller = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .halign(gtk::Align::Fill)
        .vexpand(false)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(120)
        .max_content_height(420)
        .propagate_natural_height(true)
        .propagate_natural_width(false)
        .child(&recent_events)
        .build();
    page.append(&recent_scroller);
    render_recent_events(&recent_events, &[]);

    (page, worker_status, details, metrics, recent_events)
}

fn info_menu_button(tooltip: &str, popover: &gtk::Popover) -> gtk::MenuButton {
    let button = gtk::MenuButton::new();
    // GtkMenuButton owns its icon rendering; use the standard symbolic icon
    // size so all Overview information buttons share GTK's native metrics.
    button.set_icon_name("dialog-information-symbolic");
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button.add_css_class("circular");
    button.set_valign(gtk::Align::Center);
    button.set_popover(Some(popover));
    button
}

fn overview_caption(text: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .build();
    label.add_css_class("caption");
    label.add_css_class("dim-label");
    label.set_margin_start(16);
    label.set_margin_end(16);
    label
}

fn detail_value() -> gtk::Label {
    gtk::Label::builder().label("—").xalign(1.0).build()
}

fn detail_list(title: &str) -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    initialize_detail_panel(&content, title);
    content
}

fn initialize_detail_panel(content: &gtk::Box, title: &str) {
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(14);
    content.set_margin_end(14);
    content.set_spacing(8);
    let heading = gtk::Label::builder().label(title).xalign(0.0).build();
    heading.add_css_class("heading");
    content.append(&heading);
}

fn append_metric_row(container: &gtk::Box, title: &str, value: &gtk::Label) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    row.set_hexpand(true);
    let name = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .build();
    name.add_css_class("dim-label");
    value.set_xalign(1.0);
    value.set_halign(gtk::Align::End);
    value.add_css_class("numeric");
    row.append(&name);
    row.append(value);
    container.append(&row);
}

fn section_heading(title: &str) -> gtk::Label {
    let heading = gtk::Label::builder().label(title).xalign(0.0).build();
    heading.add_css_class("heading");
    heading.set_margin_start(4);
    heading.set_margin_end(4);
    heading
}

fn page_heading(title: &str, description: &str) -> gtk::Box {
    let heading = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let title_label = gtk::Label::builder().label(title).xalign(0.0).build();
    title_label.add_css_class("title-1");
    let description_label = body_label(description);
    description_label.add_css_class("dim-label");
    heading.append(&title_label);
    heading.append(&description_label);
    heading
}

fn metric_card(icon_name: &str, title: &str, initial_value: &str) -> (gtk::Box, gtk::Label) {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("card");
    card.set_hexpand(true);
    card.set_margin_start(4);
    card.set_margin_end(4);

    let heading = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    heading.set_margin_top(14);
    heading.set_margin_start(16);
    heading.set_margin_end(16);
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(16);
    icon.add_css_class("dim-label");
    let title_label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .build();
    title_label.add_css_class("heading");
    heading.append(&icon);
    heading.append(&title_label);

    let value = gtk::Label::builder()
        .label(initial_value)
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .valign(gtk::Align::Center)
        .build();
    // Reserve the same metric area in all three Overview cards so their
    // secondary status details start on one shared horizontal baseline.
    value.set_size_request(-1, 48);
    value.add_css_class("title-1");
    value.set_margin_start(16);
    value.set_margin_end(16);
    value.set_margin_bottom(14);

    card.append(&heading);
    card.append(&value);
    (card, value)
}

pub fn machines() -> (gtk::Box, gtk::Label, gtk::ListBox, gtk::Button) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_top(18);
    page.set_margin_bottom(18);
    page.set_margin_start(18);
    page.set_margin_end(18);

    page.append(&page_heading(
        "Machines",
        "Discover GNOME Boxes machines and inspect their attached disks.",
    ));

    let status = body_label("Waiting for the worker inventory…");
    let status_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    status_card.set_margin_start(4);
    status_card.set_margin_end(4);
    status_card.set_hexpand(true);
    status_card.add_css_class("card");

    let status_heading = gtk::Label::builder()
        .label("Inventory summary")
        .xalign(0.0)
        .build();
    status_heading.add_css_class("heading");
    status_heading.set_margin_top(14);
    status_heading.set_margin_start(16);
    status_heading.set_margin_end(16);

    status.set_margin_bottom(14);
    status.set_margin_start(16);
    status.set_margin_end(16);
    status_card.append(&status_heading);
    let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    status.set_hexpand(true);
    status_row.append(&status);
    let copy_button = gtk::Button::with_label("Copy inventory report");
    copy_button.set_sensitive(false);
    status_row.append(&copy_button);
    status_card.append(&status_row);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.add_css_class("boxed-list");

    let scroller = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&list)
        .build();

    page.append(&status_card);
    page.append(&section_heading("Discovered machines"));
    page.append(&scroller);
    (page, status, list, copy_button)
}

pub fn jobs() -> (
    gtk::Box,
    gtk::Label,
    gtk::ListBox,
    gtk::Label,
    gtk::ListBox,
    gtk::Label,
    gtk::ListBox,
    gtk::Button,
) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_top(18);
    page.set_margin_bottom(18);
    page.set_margin_start(18);
    page.set_margin_end(18);

    page.append(&page_heading(
        "Jobs",
        "Review persistent worker jobs, their current state, and execution history.",
    ));

    let status = body_label("Connecting to persistent job history…");
    let status_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    status_card.add_css_class("card");
    let status_heading = gtk::Label::builder()
        .label("Job summary")
        .xalign(0.0)
        .build();
    status_heading.add_css_class("heading");
    status_heading.set_margin_top(14);
    status_heading.set_margin_start(16);
    status_heading.set_margin_end(16);
    status.set_margin_start(16);
    status.set_margin_end(16);
    status.set_margin_bottom(14);
    status_card.append(&status_heading);
    status_card.append(&status);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    list.add_css_class("boxed-list");
    let list_scroller = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .min_content_height(180)
        .child(&list)
        .build();

    status_card.set_margin_start(4);
    status_card.set_margin_end(4);

    let detail_heading = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let detail_title = gtk::Label::builder()
        .label("Job details")
        .xalign(0.0)
        .hexpand(true)
        .build();
    detail_title.add_css_class("title-3");
    let copy_job_button = gtk::Button::with_label("Copy job report");
    copy_job_button.set_sensitive(false);
    detail_heading.append(&detail_title);
    detail_heading.append(&copy_job_button);
    let detail = body_label("Select a job to view its authoritative state and metadata.");
    let detail_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    detail_card.set_margin_start(4);
    detail_card.set_margin_end(4);
    detail_card.add_css_class("card");
    detail_heading.set_margin_top(14);
    detail_heading.set_margin_start(16);
    detail_heading.set_margin_end(16);
    detail.set_margin_start(16);
    detail.set_margin_end(16);
    detail.set_margin_bottom(14);
    detail_card.append(&detail_heading);
    detail_card.append(&detail);

    let history_heading = gtk::Label::builder()
        .label("Transition history")
        .xalign(0.0)
        .build();
    history_heading.add_css_class("heading");
    let history = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    history.add_css_class("boxed-list");
    let history_scroller = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .min_content_height(140)
        .child(&history)
        .build();

    page.append(&status_card);
    page.append(&section_heading("Recorded jobs"));
    page.append(&list_scroller);
    page.append(&detail_card);

    let history_content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    history_content.set_margin_top(8);
    history_content.set_margin_bottom(4);
    history_content.set_margin_start(4);
    history_content.set_margin_end(4);
    history_content.append(&history_heading);
    history_content.append(&history_scroller);
    let history_section = gtk::Expander::new(Some("Transition history"));
    history_section.set_expanded(false);
    history_section.set_child(Some(&history_content));
    page.append(&history_section);

    let recovery_status = body_label("Loading recovery assessment…");
    let recovery_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    recovery_list.add_css_class("boxed-list");
    let recovery_scroller = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .min_content_height(140)
        .child(&recovery_list)
        .build();
    let recovery_content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    recovery_content.set_margin_top(8);
    recovery_content.set_margin_bottom(4);
    recovery_content.set_margin_start(4);
    recovery_content.set_margin_end(4);
    recovery_content.append(&recovery_status);
    recovery_content.append(&recovery_scroller);
    let recovery_section = gtk::Expander::new(Some("Recovery plan · read-only"));
    recovery_section.set_expanded(false);
    recovery_section.set_child(Some(&recovery_content));
    page.append(&recovery_section);
    (
        page,
        status,
        list,
        detail,
        history,
        recovery_status,
        recovery_list,
        copy_job_button,
    )
}

pub fn render_jobs(status: &gtk::Label, list: &gtk::ListBox, jobs: &[JobRecord]) {
    clear_list(list);
    let queued = jobs.iter().filter(|job| job.state == "queued").count();
    let active = jobs
        .iter()
        .filter(|job| {
            matches!(
                job.state.as_str(),
                "validating"
                    | "preparing"
                    | "backing_up"
                    | "compressing"
                    | "verifying"
                    | "installing"
            )
        })
        .count();
    let failed = jobs.iter().filter(|job| job.state == "failed").count();
    let interrupted = jobs.iter().filter(|job| job.state == "interrupted").count();
    let recovery_required = jobs
        .iter()
        .filter(|job| {
            matches!(
                job.state.as_str(),
                "recovery_required" | "manual_intervention_required"
            )
        })
        .count();
    let needs_attention = failed + interrupted + recovery_required;
    let completed = jobs
        .iter()
        .filter(|job| {
            matches!(
                job.state.as_str(),
                "completed" | "recovered" | "rolled_back"
            )
        })
        .count();
    let cancelled = jobs.iter().filter(|job| job.state == "cancelled").count();

    status.set_text(&format!(
        "{} job(s) recorded\n{} queued · {} active · {} completed · {} cancelled\n{} require attention: {} failed · {} interrupted · {} recovery",
        jobs.len(),
        queued,
        active,
        completed,
        cancelled,
        needs_attention,
        failed,
        interrupted,
        recovery_required
    ));
    set_status_tone(
        status,
        if needs_attention > 0 {
            "warning"
        } else {
            "success"
        },
    );
    if jobs.is_empty() {
        list.append(&list_row(
            "No jobs recorded",
            "Persistent operations will appear here when queued by the worker.",
        ));
        return;
    }
    let mut ordered_jobs: Vec<_> = jobs.iter().collect();
    ordered_jobs.sort_by_key(|job| std::cmp::Reverse(job.updated_at_ms));
    for job in ordered_jobs {
        let state = format_job_state(&job.state);
        let error = job
            .error
            .as_deref()
            .map(|message| format!("\nReported error: {message}"))
            .unwrap_or_default();
        let description = format!(
            "Job: {}\nMachine: {} · Disk: {}\nUpdated: {}{}",
            job.id,
            job.machine_id,
            job.disk_id,
            format_unix_millis(job.updated_at_ms),
            error
        );
        let tone = if job.error.is_some() {
            "error"
        } else {
            job_state_css_class(&job.state)
        };
        list.append(&list_row_with_tag(
            &format!("{} · {}", job.machine_id, job.disk_id),
            &description,
            &state,
            tone,
        ));
    }
}

fn job_state_css_class(state: &str) -> &'static str {
    match state {
        "completed" | "recovered" | "rolled_back" => "success",
        "failed" => "error",
        "interrupted" | "recovery_required" | "manual_intervention_required" => "warning",
        "validating" | "preparing" | "backing_up" | "compressing" | "verifying" | "installing" => {
            "accent"
        }
        "queued" | "cancelled" => "dim-label",
        _ => "warning",
    }
}

fn format_job_state(state: &str) -> String {
    state
        .split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn render_job_detail(
    detail: &gtk::Label,
    history: &gtk::ListBox,
    job: &JobRecord,
    transitions: &[JobTransition],
) {
    detail.set_text(&format!(
        "ID: {}\nState: {}\nMachine: {}\nDisk: {}\nSource path: {}\nFingerprint: {}\nCreated: {}\nLast updated: {}{}",
        job.id,
        format_job_state(&job.state),
        job.machine_id,
        job.disk_id,
        job.source_path,
        job.fingerprint,
        format_unix_millis(job.created_at_ms),
        format_unix_millis(job.updated_at_ms),
        job.error.as_deref().map(|error| format!("\n\nReported error: {error}")).unwrap_or_default()
    ));
    detail.set_xalign(0.0);
    detail.set_wrap(true);
    detail.set_selectable(true);
    clear_list(history);
    if transitions.is_empty() {
        history.append(&list_row(
            "No transitions",
            "No state changes have been recorded.",
        ));
        return;
    }
    for transition in transitions.iter().rev() {
        let from = transition
            .from_state
            .as_deref()
            .map(format_job_state)
            .unwrap_or_else(|| "Initial state".to_owned());
        let to = format_job_state(&transition.to_state);
        let detail_text = transition
            .detail
            .as_deref()
            .unwrap_or("No additional details");
        let row = list_row(
            &format!("#{} · {} → {}", transition.sequence, from, to),
            &format!(
                "{} · {}",
                format_unix_millis(transition.timestamp_ms),
                detail_text
            ),
        );
        row.add_css_class(job_state_css_class(&transition.to_state));
        history.append(&row);
    }
}

pub fn job_as_text(job: &JobRecord, transitions: &[JobTransition]) -> String {
    let mut output = format!(
        "Job report\n\
         ID: {}\n\
         State: {}\n\
         Machine: {}\n\
         Disk: {}\n\
         Source path: {}\n\
         Fingerprint: {}\n\
         Created: {}\n\
         Last updated: {}\n",
        job.id,
        format_job_state(&job.state),
        job.machine_id,
        job.disk_id,
        job.source_path,
        job.fingerprint,
        format_unix_millis(job.created_at_ms),
        format_unix_millis(job.updated_at_ms)
    );
    if let Some(error) = job.error.as_deref() {
        output.push_str(&format!("\nReported error: {error}\n"));
    }
    output.push_str("\nTransition history\n");
    if transitions.is_empty() {
        output.push_str("No transitions recorded.\n");
    } else {
        for transition in transitions.iter().rev() {
            let from = transition
                .from_state
                .as_deref()
                .map(format_job_state)
                .unwrap_or_else(|| "Initial state".to_owned());
            let detail = transition
                .detail
                .as_deref()
                .unwrap_or("No additional details");
            output.push_str(&format!(
                "#{} · {} → {} · {} · {}\n",
                transition.sequence,
                from,
                format_job_state(&transition.to_state),
                format_unix_millis(transition.timestamp_ms),
                detail
            ));
        }
    }
    output
}

pub fn render_recovery_plan(status: &gtk::Label, list: &gtk::ListBox, plan: &RecoveryPlan) {
    clear_list(list);
    let status_message = if plan.entries.is_empty() {
        "No jobs require reconciliation · assessment complete · no operation was resumed".to_owned()
    } else {
        format!(
            "{} job(s) require reconciliation · assessment only · no operation is resumed",
            plan.entries.len()
        )
    };
    status.set_text(&status_message);
    status.remove_css_class("success");
    status.remove_css_class("warning");
    if plan.entries.is_empty() {
        status.add_css_class("success");
    } else {
        status.add_css_class("warning");
    }
    if plan.entries.is_empty() {
        list.append(&list_row(
            "No recovery action required",
            "There are no interrupted or unresolved jobs in the current recovery plan.",
        ));
        return;
    }
    for entry in &plan.entries {
        let reasons = if entry.reasons.is_empty() {
            "No blocking reason reported".to_owned()
        } else {
            entry.reasons.join("\n• ")
        };
        let inspection = &entry.artifact_inspection;
        let inspected_at = inspection
            .inspected_at_ms
            .map(format_unix_millis)
            .unwrap_or_else(|| "Not inspected".to_owned());
        let inspection_reasons = if inspection.reasons.is_empty() {
            "None".to_owned()
        } else {
            inspection.reasons.join("\n• ")
        };
        let description = format!(
            "Machine: {}\nDisk: {}\nJob state: {}\nArtifact inspection: {} · {}/{} artifact(s) · {}\nReasons: • {}\nInspection notes: {}",
            entry.machine_id,
            entry.disk_id,
            format_job_state(&entry.state),
            format_job_state(&inspection.state),
            inspection.inspected_artifact_count,
            inspection.manifest_artifact_count,
            inspected_at,
            reasons,
            inspection_reasons
        );
        let disposition = format_job_state(&entry.disposition);
        let tone = match entry.disposition.as_str() {
            "evidence_consistent_awaiting_coordinator" => "success",
            "manual_intervention_required" => "error",
            _ => "warning",
        };
        list.append(&list_row_with_tag(
            &entry.job_id,
            &description,
            &disposition,
            tone,
        ));
    }
}

pub fn show_recovery_plan_unavailable(status: &gtk::Label, list: &gtk::ListBox, message: &str) {
    status.set_text("Read-only recovery assessment is temporarily unavailable.");
    set_status_tone(status, "warning");
    clear_list(list);
    list.append(&list_row("Could not load recovery plan", message));
}

pub fn show_jobs_unavailable(status: &gtk::Label, list: &gtk::ListBox, message: &str) {
    status.set_text("Persistent job history is temporarily unavailable.");
    set_status_tone(status, "warning");
    clear_list(list);
    list.append(&list_row("Could not load jobs", message));
}

pub fn logs() -> (gtk::Box, gtk::Label, gtk::ListBox, gtk::Button) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_top(18);
    page.set_margin_bottom(18);
    page.set_margin_start(18);
    page.set_margin_end(18);

    page.append(&page_heading(
        "Logs",
        "Review recent worker events and diagnostic details.",
    ));

    let status = body_label("Loading persistent worker events…");
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.add_css_class("boxed-list");

    let scroller = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&list)
        .build();

    let copy_button = gtk::Button::with_label("Copy loaded events");
    copy_button.set_sensitive(false);
    let status_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    status_card.set_margin_start(4);
    status_card.set_margin_end(4);
    status_card.add_css_class("card");
    let status_heading = gtk::Label::builder()
        .label("Event history")
        .xalign(0.0)
        .build();
    status_heading.add_css_class("heading");
    status_heading.set_margin_top(14);
    status_heading.set_margin_start(16);
    status_heading.set_margin_end(16);

    let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    status.set_hexpand(true);
    status.set_margin_start(16);
    status.set_margin_bottom(14);
    status_row.set_margin_end(16);
    status_row.append(&status);
    status_row.append(&copy_button);
    status_card.append(&status_heading);
    status_card.append(&status_row);

    page.append(&status_card);
    page.append(&section_heading("Recent events"));
    page.append(&scroller);
    (page, status, list, copy_button)
}

pub fn render_inventory(list: &gtk::ListBox, inventory: &MachineInventory) {
    clear_list(list);

    if inventory.machines.is_empty() {
        list.append(&list_row(
            "No GNOME Boxes machines found",
            "The worker is connected, but its current inventory contains no visible machines.",
        ));
    }

    for machine in &inventory.machines {
        let state = if machine.active {
            "Running"
        } else {
            "Shut down"
        };
        let provenance = if machine.trust == "BoxesCreated" {
            "GNOME Boxes machine"
        } else {
            "Unverified origin · read-only"
        };
        let (persistence, persistence_tone) = match machine.persistent {
            Some(true) => ("Persistent", "success"),
            Some(false) => ("Transient", "dim-label"),
            None => ("Persistence unknown", "warning"),
        };

        let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
        card.set_margin_top(14);
        card.set_margin_bottom(14);
        card.set_margin_start(16);
        card.set_margin_end(16);
        card.add_css_class("card");

        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let name = gtk::Label::builder()
            .label(&machine.name)
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .selectable(true)
            .build();
        name.add_css_class("title-4");
        let state_tag = status_tag(
            state,
            if machine.active {
                "success"
            } else {
                "dim-label"
            },
        );
        heading.append(&name);
        heading.append(&state_tag);
        card.append(&heading);

        let metadata = gtk::Box::new(gtk::Orientation::Vertical, 4);
        metadata.set_homogeneous(false);
        let disk_count = machine.disks.len();
        let candidate_count = machine
            .disks
            .iter()
            .filter(|disk| disk.declared_candidate)
            .count();
        let tags = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tags.set_homogeneous(false);
        tags.append(&status_tag(
            provenance,
            if machine.trust == "BoxesCreated" {
                "success"
            } else {
                "warning"
            },
        ));
        tags.append(&status_tag(persistence, persistence_tone));
        metadata.append(&tags);
        let disk_word = if disk_count == 1 { "disk" } else { "disks" };
        let candidate_word = if candidate_count == 1 {
            "declared QCOW2 candidate"
        } else {
            "declared QCOW2 candidates"
        };
        let disk_summary = metadata_label(&format!(
            "{disk_count} {disk_word} · {candidate_count} {candidate_word}"
        ));
        metadata.append(&disk_summary);
        card.append(&metadata);

        let uuid = gtk::Label::builder()
            .label(&machine.id)
            .xalign(0.0)
            .selectable(true)
            .wrap(true)
            .build();
        uuid.add_css_class("caption");
        uuid.add_css_class("dim-label");
        let identity_section = gtk::Expander::new(Some("Machine identifier · UUID"));
        identity_section.set_expanded(false);
        identity_section.set_child(Some(&uuid));
        card.append(&identity_section);

        let disks_content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        disks_content.set_margin_top(6);
        disks_content.set_margin_bottom(4);
        disks_content.set_margin_start(4);
        disks_content.set_margin_end(4);
        if machine.disks.is_empty() {
            disks_content.append(&metadata_label("No disk attachments reported"));
        } else {
            for disk in &machine.disks {
                disks_content.append(&disk_card(machine.active, disk));
            }
        }

        let disk_attachment_word = if machine.disks.len() == 1 {
            "disk attachment"
        } else {
            "disk attachments"
        };
        let disks_section = gtk::Expander::new(Some(&format!(
            "{disk_attachment_word} · {}",
            machine.disks.len()
        )));
        disks_section.set_expanded(false);
        disks_section.set_child(Some(&disks_content));
        card.append(&disks_section);

        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&card));
        list.append(&row);
    }

    if !inventory.issues.is_empty() {
        let issues = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .build();
        issues.add_css_class("boxed-list");

        for issue in &inventory.issues {
            let domain = issue.domain_name.as_deref().unwrap_or("Unknown domain");
            let row = list_row(&format!("Discovery issue — {domain}"), &issue.message);
            row.add_css_class("warning");
            issues.append(&row);
        }

        let issues_section = gtk::Expander::new(Some(&format!(
            "Discovery issues · {}",
            inventory.issues.len()
        )));
        issues_section.set_expanded(false);
        issues_section.set_child(Some(&issues));
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&issues_section));
        list.append(&row);
    }
}

pub fn machine_inventory_as_text(inventory: &MachineInventory) -> String {
    let verified = inventory
        .machines
        .iter()
        .filter(|machine| machine.trust == "BoxesCreated")
        .count();
    let candidates = inventory
        .machines
        .iter()
        .flat_map(|machine| machine.disks.iter())
        .filter(|disk| disk.declared_candidate)
        .count();
    let mut output = format!(
        "GNOME Boxes inventory report\nConnection: {}\nMachines: {}\nVerified GNOME Boxes machines: {}\nDeclared QCOW2 candidates: {}\nDiscovery issues: {}\n",
        inventory.connection_uri,
        inventory.machines.len(),
        verified,
        candidates,
        inventory.issues.len()
    );
    for machine in &inventory.machines {
        output.push_str(&format!(
            "\nMachine: {}\nUUID: {}\nState: {}\nPersistence: {}\nProvenance: {}\nDisks: {}\n",
            machine.name,
            machine.id,
            if machine.active {
                "Running"
            } else {
                "Shut down"
            },
            match machine.persistent {
                Some(true) => "Persistent",
                Some(false) => "Transient",
                None => "Unknown",
            },
            machine.trust,
            machine.disks.len()
        ));
        for disk in &machine.disks {
            let attachment = &disk.attachment;
            output.push_str(&format!(
                "  Disk {}\n    Device: {}\n    Source type: {}\n    Source: {}\n    Format: {}\n    Target: {}\n    Bus: {}\n    Access: {}\n    Declared QCOW2 candidate: {}\n",
                disk.id, attachment.device_type, attachment.source_type,
                attachment.source.as_deref().unwrap_or("Unavailable"),
                attachment.driver_format.as_deref().unwrap_or("Unknown"),
                attachment.target_device.as_deref().unwrap_or("Unknown"),
                attachment.target_bus.as_deref().unwrap_or("Unknown"),
                if attachment.read_only { "Read-only" } else { "Writable" },
                if disk.declared_candidate { "Yes" } else { "No" }
            ));
        }
    }
    if !inventory.issues.is_empty() {
        output.push_str("\nDiscovery issues\n");
        for issue in &inventory.issues {
            output.push_str(&format!(
                "- {}: {}\n",
                issue.domain_name.as_deref().unwrap_or("Unknown domain"),
                issue.message
            ));
        }
    }
    output
}

fn disk_card(machine_active: bool, disk: &super::worker_client::MachineDisk) -> gtk::Frame {
    let attachment = &disk.attachment;
    let target = attachment
        .target_device
        .as_deref()
        .unwrap_or(disk.id.as_str());
    let bus = attachment.target_bus.as_deref().unwrap_or("bus unknown");
    let format = attachment
        .driver_format
        .as_deref()
        .unwrap_or("format unknown");
    let source = attachment.source.as_deref().unwrap_or("Source unavailable");
    let device = match attachment.device_type.as_str() {
        "Disk" => "Hard disk",
        "Cdrom" => "Optical drive",
        "Floppy" => "Floppy drive",
        _ => "Other device",
    };

    let eligibility = if disk.declared_candidate {
        "Declared QCOW2 candidate · safety checks still required"
    } else if machine_active {
        "Unavailable while the machine is running"
    } else if attachment.read_only {
        "Read-only attachment"
    } else if attachment.device_type != "Disk" {
        "Not a hard disk"
    } else if attachment.source.is_none() {
        "Source unavailable"
    } else if attachment
        .source
        .as_deref()
        .is_some_and(|source| !std::path::Path::new(source).is_absolute())
    {
        "Source path is not absolute"
    } else {
        "Not a declared QCOW2 candidate"
    };

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_top(10);
    content.set_margin_bottom(10);
    content.set_margin_start(12);
    content.set_margin_end(12);

    let heading = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let target_label = gtk::Label::builder()
        .label(target)
        .xalign(0.0)
        .hexpand(true)
        .selectable(true)
        .build();
    target_label.add_css_class("heading");
    heading.append(&target_label);
    heading.append(&metadata_label(device));
    content.append(&heading);

    let properties = gtk::Label::builder()
        .label(format!("{} · {} · {}", bus, format, attachment.source_type))
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .build();
    properties.add_css_class("caption");
    properties.add_css_class("dim-label");
    content.append(&properties);

    let access_label = status_tag(
        if attachment.read_only {
            "Read-only"
        } else {
            "Writable"
        },
        if attachment.read_only {
            "dim-label"
        } else {
            "warning"
        },
    );
    content.append(&access_label);

    let source_label = gtk::Label::builder()
        .label(source)
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .build();
    content.append(&source_label);

    let eligibility_tone =
        if disk.declared_candidate || machine_active || attachment.source.is_none() {
            "warning"
        } else {
            "dim-label"
        };
    content.append(&status_tag(eligibility, eligibility_tone));

    let frame = gtk::Frame::new(None);
    frame.add_css_class("card");
    frame.set_child(Some(&content));
    frame
}

fn set_status_tone(label: &gtk::Label, tone: &str) {
    for class in ["success", "warning", "error", "accent", "dim-label"] {
        label.remove_css_class(class);
    }
    label.add_css_class(tone);
}

fn status_tag(text: &str, tone: &str) -> gtk::Label {
    let tag = gtk::Label::builder().label(text).xalign(0.5).build();
    tag.add_css_class("caption");
    tag.add_css_class("pill");
    set_status_tone(&tag, tone);
    tag
}

fn list_row_with_tag(title: &str, description: &str, tag: &str, tone: &str) -> gtk::ListBoxRow {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(14);
    content.set_margin_end(14);

    let heading = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title_label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .build();
    title_label.add_css_class("heading");
    heading.append(&title_label);
    heading.append(&status_tag(tag, tone));

    let detail = gtk::Label::builder()
        .label(description)
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .build();
    detail.add_css_class("dim-label");
    content.append(&heading);
    content.append(&detail);

    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    row
}

fn metadata_label(text: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .build();
    label.add_css_class("caption");
    label.add_css_class("dim-label");
    label
}

pub fn events_as_text(events: &[AuditEvent]) -> String {
    let mut output = String::new();
    for event in events {
        output.push_str(&format!(
            "#{} [{}] {} · {}\n{}\nTimestamp: {}\n",
            event.sequence,
            event.severity,
            event.component,
            event.code,
            event.message,
            format_unix_millis(event.timestamp_unix_millis)
        ));
        for (label, value) in [
            ("Job", event.job_id.as_deref()),
            ("Machine", event.machine_id.as_deref()),
            ("Disk", event.disk_id.as_deref()),
            ("Stage", event.stage.as_deref()),
        ] {
            if let Some(value) = value {
                output.push_str(&format!("{label}: {value}\n"));
            }
        }
        if let Some(duration_ms) = event.duration_ms {
            output.push_str(&format!("Duration: {duration_ms} ms\n"));
        }
        output.push_str(&format!(
            "Redaction policy version: {}\n",
            event.redaction_version
        ));
        if event.context != serde_json::Value::Null {
            let context = serde_json::to_string_pretty(&event.context)
                .unwrap_or_else(|_| "Event context unavailable".to_owned());
            output.push_str("Event context · JSON:\n");
            output.push_str(&context);
            output.push('\n');
        }
        output.push('\n');
    }
    output
}

pub fn render_events(status: &gtk::Label, list: &gtk::ListBox, events: &[AuditEvent]) {
    clear_list(list);
    let errors = events
        .iter()
        .filter(|event| event.severity == "ERROR")
        .count();
    let warnings = events
        .iter()
        .filter(|event| event.severity == "WARN")
        .count();
    let informational = events
        .iter()
        .filter(|event| matches!(event.severity.as_str(), "INFO" | "DEBUG"))
        .count();
    let other = events
        .len()
        .saturating_sub(errors + warnings + informational);
    let status_detail = format!(
        "Showing latest {} event(s) · {} error(s) · {} warning(s) · {} informational/debug · {} other · newest first · full history retained by the worker",
        events.len(),
        errors,
        warnings,
        informational,
        other
    );
    status.set_text(&status_detail);
    let status_tone = if events.is_empty() {
        "dim-label"
    } else if errors > 0 {
        "error"
    } else if warnings > 0 || other > 0 {
        "warning"
    } else {
        "success"
    };
    set_status_tone(status, status_tone);

    if events.is_empty() {
        list.append(&list_row(
            "No events recorded yet",
            "Worker lifecycle and discovery events will appear here.",
        ));
        return;
    }

    for event in events {
        let timestamp = format_unix_millis(event.timestamp_unix_millis);
        let title = format!("#{} · {} · {}", event.sequence, event.component, event.code);
        let mut details = Vec::new();
        if let Some(job_id) = event.job_id.as_deref() {
            details.push(format!("Job: {job_id}"));
        }
        if let Some(machine_id) = event.machine_id.as_deref() {
            details.push(format!("Machine: {machine_id}"));
        }
        if let Some(disk_id) = event.disk_id.as_deref() {
            details.push(format!("Disk: {disk_id}"));
        }
        if let Some(stage) = event.stage.as_deref() {
            details.push(format!("Stage: {stage}"));
        }
        if let Some(duration_ms) = event.duration_ms {
            details.push(format!("Duration: {duration_ms} ms"));
        }
        details.push(format!(
            "Redaction policy version: {}",
            event.redaction_version
        ));

        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(14);
        content.set_margin_end(14);
        content.add_css_class("card");

        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title_label = gtk::Label::builder()
            .label(&title)
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .build();
        title_label.add_css_class("heading");

        let severity_class = match event.severity.as_str() {
            "ERROR" => "error",
            "WARN" => "warning",
            "INFO" => "accent",
            "DEBUG" => "dim-label",
            _ => "warning",
        };
        let severity_label = status_tag(&event.severity, severity_class);
        heading.append(&title_label);
        heading.append(&severity_label);

        let message_label = gtk::Label::builder()
            .label(&event.message)
            .xalign(0.0)
            .wrap(true)
            .selectable(true)
            .build();
        message_label.add_css_class("body");

        let detail = gtk::Label::builder()
            .label(details.join("\n"))
            .xalign(0.0)
            .wrap(true)
            .selectable(true)
            .build();
        detail.add_css_class("caption");
        detail.add_css_class("dim-label");

        let timestamp_label = gtk::Label::builder()
            .label(format!("Recorded · {timestamp}"))
            .xalign(0.0)
            .build();
        timestamp_label.add_css_class("caption");
        timestamp_label.add_css_class("dim-label");

        content.append(&heading);
        content.append(&timestamp_label);
        content.append(&message_label);
        if !details.is_empty() {
            content.append(&detail);
        }

        if event.context != serde_json::Value::Null {
            let context_json = serde_json::to_string_pretty(&event.context)
                .unwrap_or_else(|_| "Event context unavailable".to_owned());
            let context_label = gtk::Label::builder()
                .label(&context_json)
                .xalign(0.0)
                .wrap(true)
                .selectable(true)
                .build();
            context_label.add_css_class("monospace");
            context_label.set_margin_top(6);
            context_label.set_margin_bottom(6);
            context_label.set_margin_start(8);
            context_label.set_margin_end(8);
            let context_expander = gtk::Expander::new(Some("Event context · JSON"));
            context_expander.set_expanded(false);
            context_expander.set_child(Some(&context_label));
            content.append(&context_expander);
        }

        let row = gtk::ListBoxRow::new();
        row.add_css_class(severity_class);
        row.set_child(Some(&content));
        list.append(&row);
    }
}

pub fn render_recent_events(list: &gtk::ListBox, events: &[AuditEvent]) {
    clear_list(list);
    if events.is_empty() {
        list.append(&list_row(
            "No recent activity",
            "Worker lifecycle, discovery, and job events will appear here.",
        ));
        return;
    }

    for event in events.iter().take(5) {
        let tone = match event.severity.as_str() {
            "ERROR" => "error",
            "WARN" => "warning",
            "INFO" => "accent",
            "DEBUG" => "dim-label",
            _ => "warning",
        };
        let metadata = format!(
            "{} · {} · {}",
            format_unix_millis(event.timestamp_unix_millis),
            event.component,
            event.code
        );
        list.append(&recent_event_row(
            &metadata,
            &event.message,
            &event.severity,
            tone,
        ));
    }
}

fn recent_event_row(metadata: &str, message: &str, severity: &str, tone: &str) -> gtk::ListBoxRow {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.set_margin_start(12);
    content.set_margin_end(12);

    let heading = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let metadata_label = gtk::Label::builder()
        .label(metadata)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .build();
    metadata_label.add_css_class("caption");
    metadata_label.add_css_class("dim-label");
    metadata_label.add_css_class("monospace");
    heading.append(&metadata_label);
    heading.append(&status_tag(severity, tone));

    let message_label = gtk::Label::builder()
        .label(message)
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .build();
    message_label.add_css_class("caption");

    content.append(&heading);
    content.append(&message_label);

    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    row
}

pub fn show_recent_events_unavailable(list: &gtk::ListBox, message: &str) {
    clear_list(list);
    list.append(&list_row(
        "Recent activity unavailable",
        &format!("The worker event history could not be loaded: {message}"),
    ));
}

pub fn show_events_unavailable(status: &gtk::Label, list: &gtk::ListBox, message: &str) {
    status.set_text("Persistent event history is temporarily unavailable.");
    set_status_tone(status, "warning");
    clear_list(list);
    list.append(&list_row("Could not load event history", message));
}

pub fn update_worker_status(
    status: &gtk::Label,
    summary: &gtk::Label,
    details: &gtk::Box,
    snapshot: &WorkerSnapshot,
) {
    clear_box(details);
    initialize_detail_panel(details, "Worker technical details");
    details.set_spacing(10);
    // Older installed workers may omit heartbeat_status from GetSnapshot.
    // A ready service with no reported error is still Ready; do not leave the
    // dashboard stuck on Connecting while remaining explicit about heartbeat data.
    let heartbeat = snapshot
        .heartbeat_status
        .as_deref()
        .unwrap_or("not reported");
    let heartbeat_failed = matches!(heartbeat, "error" | "ownership_lost");
    let degraded = snapshot.status == "degraded" || snapshot.last_error.is_some();
    let ready = snapshot.status == "ready" && !degraded && !heartbeat_failed;
    let tone = if heartbeat_failed {
        "error"
    } else if degraded {
        "warning"
    } else if ready {
        "success"
    } else {
        "accent"
    };

    let label = if heartbeat_failed {
        "Attention required"
    } else if degraded {
        "Degraded"
    } else if ready {
        if heartbeat == "healthy" {
            "Healthy"
        } else {
            "Ready"
        }
    } else {
        "Connecting…"
    };
    status.set_text(label);
    let heartbeat_summary = match heartbeat {
        "healthy" => "Heartbeat: healthy".to_owned(),
        "error" | "ownership_lost" => "Heartbeat: attention required".to_owned(),
        "not reported" => "Heartbeat: not reported by worker".to_owned(),
        other => format!("Heartbeat: {}", format_job_state(other)),
    };
    summary.set_text(&heartbeat_summary);
    set_status_tone(summary, tone);
    status.add_css_class("pill");
    set_status_tone(status, tone);

    let service = append_status_section(details, "Service");
    append_status_detail(&service, "API version", &snapshot.api_version.to_string());
    append_status_detail(&service, "State", &format_job_state(&snapshot.status));

    let heartbeat_section = append_status_section(details, "Heartbeat");
    append_status_detail(&heartbeat_section, "Health", &format_job_state(heartbeat));

    let runtime = append_status_section(details, "Runtime");
    if let Some(inventory) = snapshot.inventory.as_ref() {
        append_status_detail(&runtime, "Libvirt connection", &inventory.connection_uri);
    } else {
        append_status_detail(&runtime, "Libvirt connection", "Not available");
    }
    let refresh = snapshot
        .last_refresh_unix_seconds
        .map(format_unix_seconds)
        .unwrap_or_else(|| "Not reported".to_owned());
    append_status_detail(&runtime, "Last inventory refresh", &refresh);

    if let Some(message) = snapshot.last_error.as_deref() {
        let issue = append_status_section(details, "Last reported error");
        append_status_detail(&issue, "Message", message);
    }
}

pub fn update_overview_inventory_metrics(metrics: &OverviewMetrics, snapshot: &WorkerSnapshot) {
    let Some(inventory) = snapshot.inventory.as_ref() else {
        for label in [
            &metrics.machines,
            &metrics.running,
            &metrics.verified,
            &metrics.candidates,
            &metrics.discovery_issues,
        ] {
            label.set_text("—");
        }
        metrics
            .inventory_freshness
            .set_text("Last scan: unavailable");
        metrics
            .inventory_health
            .set_text("Discovery status unavailable");
        set_status_tone(&metrics.inventory_health, "warning");
        return;
    };
    let discovered = inventory.machines.len();
    let running = inventory
        .machines
        .iter()
        .filter(|machine| machine.active)
        .count();
    let verified = inventory
        .machines
        .iter()
        .filter(|machine| machine.trust == "BoxesCreated")
        .count();
    let candidates = inventory
        .machines
        .iter()
        .flat_map(|machine| machine.disks.iter())
        .filter(|disk| disk.declared_candidate)
        .count();
    metrics.machines.set_text(&discovered.to_string());
    metrics.running.set_text(&running.to_string());
    metrics.verified.set_text(&verified.to_string());
    metrics.candidates.set_text(&candidates.to_string());
    metrics
        .discovery_issues
        .set_text(&inventory.issues.len().to_string());
    let freshness = snapshot
        .last_refresh_unix_seconds
        .map(format_unix_seconds)
        .unwrap_or_else(|| "Not reported".to_owned());
    metrics
        .inventory_freshness
        .set_text(&format!("Last scan: {freshness}"));
    let issue_count = inventory.issues.len();
    let health_text = match issue_count {
        0 => "No discovery issues".to_owned(),
        1 => "1 discovery issue".to_owned(),
        count => format!("{count} discovery issues"),
    };
    metrics.inventory_health.set_text(&health_text);
    set_status_tone(
        &metrics.inventory_health,
        if issue_count == 0 {
            "success"
        } else {
            "warning"
        },
    );
}

pub fn reset_overview_inventory_metrics(metrics: &OverviewMetrics) {
    metrics
        .inventory_freshness
        .set_text("Last scan: unavailable");
    metrics
        .inventory_health
        .set_text("Discovery status unavailable");
    set_status_tone(&metrics.inventory_health, "warning");
    for label in [
        &metrics.machines,
        &metrics.running,
        &metrics.verified,
        &metrics.candidates,
        &metrics.discovery_issues,
    ] {
        label.set_text("—");
    }
}

pub fn reset_overview_job_metrics(metrics: &OverviewMetrics) {
    metrics.active_jobs.set_text("Job activity unavailable");
    metrics
        .attention_jobs
        .set_text("Job attention status unavailable");
    set_status_tone(&metrics.attention_jobs, "dim-label");
    for label in [
        &metrics.queued_jobs,
        &metrics.completed_jobs,
        &metrics.cancelled_jobs,
        &metrics.failed_jobs,
        &metrics.interrupted_jobs,
        &metrics.recovery_jobs,
    ] {
        label.set_text("—");
    }
}

pub fn update_overview_job_metrics(metrics: &OverviewMetrics, jobs: &[JobRecord]) {
    let active = jobs
        .iter()
        .filter(|job| {
            matches!(
                job.state.as_str(),
                "validating"
                    | "preparing"
                    | "backing_up"
                    | "compressing"
                    | "verifying"
                    | "installing"
            )
        })
        .count();
    let attention = jobs
        .iter()
        .filter(|job| {
            matches!(
                job.state.as_str(),
                "failed" | "interrupted" | "recovery_required" | "manual_intervention_required"
            )
        })
        .count();
    let count = |state: &str| jobs.iter().filter(|job| job.state == state).count();
    let completed = jobs
        .iter()
        .filter(|job| {
            matches!(
                job.state.as_str(),
                "completed" | "recovered" | "rolled_back"
            )
        })
        .count();
    let recovery = jobs
        .iter()
        .filter(|job| {
            matches!(
                job.state.as_str(),
                "recovery_required" | "manual_intervention_required"
            )
        })
        .count();
    metrics.active_jobs.set_text(&format!(
        "{active} active {}",
        if active == 1 { "job" } else { "jobs" }
    ));
    let attention_text = match attention {
        0 => "No jobs need attention".to_owned(),
        1 => "1 job needs attention".to_owned(),
        count => format!("{count} jobs need attention"),
    };
    metrics.attention_jobs.set_text(&attention_text);
    metrics.queued_jobs.set_text(&count("queued").to_string());
    metrics.completed_jobs.set_text(&completed.to_string());
    metrics
        .cancelled_jobs
        .set_text(&count("cancelled").to_string());

    metrics.failed_jobs.set_text(&count("failed").to_string());
    metrics
        .interrupted_jobs
        .set_text(&count("interrupted").to_string());
    metrics.recovery_jobs.set_text(&recovery.to_string());
    set_status_tone(
        &metrics.attention_jobs,
        if attention > 0 { "warning" } else { "success" },
    );
}

fn append_status_section(container: &gtk::Box, title: &str) -> gtk::Box {
    let section = gtk::Box::new(gtk::Orientation::Vertical, 8);
    section.set_margin_top(4);
    section.set_margin_bottom(4);

    let heading = gtk::Label::builder().label(title).xalign(0.0).build();
    heading.add_css_class("heading");
    heading.add_css_class("dim-label");
    section.append(&heading);
    container.append(&section);
    section
}

fn append_status_detail(container: &gtk::Box, key: &str, value: &str) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_start(14);
    row.set_margin_end(14);
    let key_label = gtk::Label::builder()
        .label(key)
        .xalign(0.0)
        .valign(gtk::Align::Start)
        .width_chars(22)
        .build();
    key_label.add_css_class("dim-label");
    key_label.add_css_class("caption");
    let value_label = gtk::Label::builder()
        .label(value)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .selectable(true)
        .build();
    row.append(&key_label);
    row.append(&value_label);
    container.append(&row);
}

fn clear_box(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

pub fn update_inventory_status(label: &gtk::Label, snapshot: &WorkerSnapshot) {
    let Some(inventory) = snapshot.inventory.as_ref() else {
        label.set_text("Waiting for the worker to provide an inventory.");
        set_status_tone(label, "warning");
        return;
    };

    let discovered = inventory.machines.len();
    let verified = inventory
        .machines
        .iter()
        .filter(|machine| machine.trust == "BoxesCreated")
        .count();
    let candidates = inventory
        .machines
        .iter()
        .flat_map(|machine| machine.disks.iter())
        .filter(|disk| disk.declared_candidate)
        .count();
    let running = inventory
        .machines
        .iter()
        .filter(|machine| machine.active)
        .count();
    let shut_down = discovered.saturating_sub(running);

    label.set_text(&format!(
        "{} machine(s) discovered · {} running · {} shut down · {} verified GNOME Boxes machine(s) · {} declared QCOW2 candidate(s) · {} discovery issue(s) · {}",
        discovered,
        running,
        shut_down,
        verified,
        candidates,
        inventory.issues.len(),
        inventory.connection_uri
    ));
    set_status_tone(
        label,
        if inventory.issues.is_empty() {
            "success"
        } else {
            "warning"
        },
    );
}

pub fn show_unavailable(
    overview_status: &gtk::Label,
    machines_status: &gtk::Label,
    list: &gtk::ListBox,
    message: &str,
) {
    overview_status.set_text(&format!(
        "Worker unavailable — retrying automatically.\n{message}"
    ));
    set_status_tone(overview_status, "warning");
    machines_status
        .set_text("Inventory unavailable. The application will reconnect automatically.");
    set_status_tone(machines_status, "warning");
    clear_list(list);
    list.append(&list_row("Worker unavailable", message));
}

fn format_unix_seconds(timestamp_seconds: u64) -> String {
    i64::try_from(timestamp_seconds)
        .ok()
        .and_then(|timestamp| gtk::glib::DateTime::from_unix_utc(timestamp).ok())
        .and_then(|date_time| date_time.to_local().ok())
        .and_then(|date_time| date_time.format("%Y-%m-%d %H:%M:%S %Z").ok())
        .map(|value| value.to_string())
        .unwrap_or_else(|| format!("Unix timestamp: {timestamp_seconds} s"))
}

fn format_unix_millis(timestamp_ms: i64) -> String {
    gtk::glib::DateTime::from_unix_utc(timestamp_ms / 1000)
        .ok()
        .and_then(|date_time| date_time.to_local().ok())
        .and_then(|date_time| date_time.format("%Y-%m-%d %H:%M:%S %Z").ok())
        .map(|value| value.to_string())
        .unwrap_or_else(|| format!("Unix timestamp: {timestamp_ms} ms"))
}

fn body_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .build()
}

fn list_row(title: &str, description: &str) -> gtk::ListBoxRow {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(14);
    content.set_margin_end(14);

    let heading = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .wrap(true)
        .build();
    heading.add_css_class("heading");
    let detail = gtk::Label::builder()
        .label(description)
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .build();

    content.append(&heading);
    content.append(&detail);

    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    row
}

fn clear_list(list: &gtk::ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}
