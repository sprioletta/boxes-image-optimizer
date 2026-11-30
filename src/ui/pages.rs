use gtk::prelude::*;

use super::worker_client::{MachineInventory, WorkerSnapshot};

pub fn overview() -> (gtk::Box, gtk::Label) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_top(24);
    page.set_margin_bottom(24);
    page.set_margin_start(24);
    page.set_margin_end(24);

    let heading = adw::StatusPage::builder()
        .icon_name("computer-symbolic")
        .title("GNOME Boxes inventory")
        .description("Connects to the independent worker to discover your GNOME Boxes machines.")
        .build();

    let status = body_label("Connecting to the worker…");
    page.append(&heading);
    page.append(&status);
    (page, status)
}

pub fn machines() -> (gtk::Box, gtk::Label, gtk::ListBox) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_top(18);
    page.set_margin_bottom(18);
    page.set_margin_start(18);
    page.set_margin_end(18);

    let status = body_label("Waiting for the worker inventory…");
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.add_css_class("boxed-list");

    let scroller = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&list)
        .build();

    page.append(&status);
    page.append(&scroller);
    (page, status, list)
}

pub fn jobs() -> adw::StatusPage {
    placeholder(
        "view-list-bullet-symbolic",
        "Job history is not connected",
        "Operations and their authoritative state will appear here once persistent job tracking is implemented.",
    )
}

pub fn logs() -> adw::StatusPage {
    placeholder(
        "utilities-terminal-symbolic",
        "Persistent logs are not connected",
        "Structured worker events, filters and diagnostic export will be added with the logging service.",
    )
}

pub fn preferences() -> adw::StatusPage {
    placeholder(
        "preferences-system-symbolic",
        "Preferences are not available yet",
        "Only settings with implemented and tested behavior will be exposed here.",
    )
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
        let state = if machine.active { "Running" } else { "Shut down" };
        let provenance = if machine.trust == "BoxesCreated" {
            "GNOME Boxes machine"
        } else {
            "Unverified origin — read-only"
        };
        let persistence = match machine.persistent {
            Some(true) => "Persistent",
            Some(false) => "Transient",
            None => "Persistence unknown",
        };

        let mut details = vec![
            format!("{state} · {provenance} · {persistence}"),
            format!("UUID: {}", machine.id),
        ];

        if machine.disks.is_empty() {
            details.push("No disk attachments reported".to_owned());
        }

        for disk in &machine.disks {
            let attachment = &disk.attachment;
            let target = attachment
                .target_device
                .as_deref()
                .unwrap_or(disk.id.as_str());
            let bus = attachment.target_bus.as_deref().unwrap_or("bus unknown");
            let format = attachment.driver_format.as_deref().unwrap_or("format unknown");
            let source = attachment.source.as_deref().unwrap_or("source unavailable");
            let eligibility = if disk.declared_candidate {
                "Declared QCOW2 candidate — safety checks still required"
            } else if machine.active {
                "Unavailable while machine is running"
            } else if attachment.read_only {
                "Read-only attachment"
            } else if attachment.device_type != "Disk" {
                "Not a hard disk"
            } else {
                "Not currently eligible"
            };
            details.push(format!(
                "{target} · {bus} · {format} · {}\n{source}\n{eligibility}",
                attachment.source_type
            ));
        }

        list.append(&list_row(&machine.name, &details.join("\n")));
    }

    for issue in &inventory.issues {
        let domain = issue.domain_name.as_deref().unwrap_or("Unknown domain");
        list.append(&list_row(
            &format!("Discovery issue — {domain}"),
            &issue.message,
        ));
    }
}

pub fn update_worker_status(label: &gtk::Label, snapshot: &WorkerSnapshot) {
    let Some(inventory) = snapshot.inventory.as_ref() else {
        label.set_text(&format!(
            "Worker status: {} · Inventory is not available yet",
            snapshot.status
        ));
        return;
    };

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

    let refresh = snapshot
        .last_refresh_unix_seconds
        .map(|timestamp| format!(" · Last refresh: {timestamp}"))
        .unwrap_or_default();
    let error = snapshot
        .last_error
        .as_deref()
        .map(|message| format!(" · {message}"))
        .unwrap_or_default();

    label.set_text(&format!(
        "Worker API {}: {} · {} verified machine(s) · {} declared QCOW2 candidate(s){}{}",
        snapshot.api_version, snapshot.status, verified, candidates, refresh, error
    ));
}

pub fn update_inventory_status(label: &gtk::Label, snapshot: &WorkerSnapshot) {
    let Some(inventory) = snapshot.inventory.as_ref() else {
        label.set_text("Waiting for the worker to provide an inventory.");
        return;
    };

    label.set_text(&format!(
        "{} machine(s) discovered · {} discovery issue(s) · {}",
        inventory.machines.len(),
        inventory.issues.len(),
        inventory.connection_uri
    ));
}

pub fn show_unavailable(
    overview_status: &gtk::Label,
    machines_status: &gtk::Label,
    list: &gtk::ListBox,
    message: &str,
) {
    overview_status.set_text(&format!("Worker unavailable — retrying automatically.\n{message}"));
    machines_status.set_text("Inventory unavailable. The application will reconnect automatically.");
    clear_list(list);
    list.append(&list_row("Worker unavailable", message));
}

fn placeholder(icon: &str, title: &str, description: &str) -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .description(description)
        .build()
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
