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
