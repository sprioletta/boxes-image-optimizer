use adw::prelude::*;

use super::window;

pub fn run() {
    let application = adw::Application::builder()
        .application_id("io.github.sprioletta.BoxesImageOptimizer")
        .build();

    application.connect_activate(|application| {
        window::present(application);
    });

    application.run();
}
