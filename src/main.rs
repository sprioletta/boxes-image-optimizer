use adw::prelude::*;
use gtk::prelude::*;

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
        .default_width(1080)
        .default_height(720)
    .build();

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "Boxes Image Optimizer",
        "Virtual disk image analysis",
    )));

    let welcome = gtk::Label::builder()
        .label("Discover, analyze and optimize virtual disk images.")
        .wrap(true)
        .halign(gtk::Align::Start)
        .css_classes(["title-2"])
        .build();

    let detail = gtk::Label::builder()
        .label("The application foundation is in place. Image discovery and analysis are coming next.\n\nNothing on your system is scanned or modified in this initial build.")
        .wrap(true)
        .halign(gtk::Align::Start)
        .build();

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(16)
        .margin_top(32)
        .margin_bottom(32)
        .margin_start(32)
        .margin_end(32)
        .build();
    content.append(&welcome);
    content.append(&detail);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    window.set_content(Some(&toolbar));
    window.present();
}
