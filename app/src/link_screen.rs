use eframe::egui;

pub fn show(ui: &mut egui::Ui, connect: &mut impl FnMut()) {
    ui.vertical_centered(|ui| {
        ui.add_space(120.0);
        ui.heading("Link your phone");
        ui.add_space(12.0);
        ui.label("blip links as a companion device, like Signal Desktop.");
        ui.add_space(12.0);
        if ui.button("Connect").clicked() {
            connect();
        }
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new("If this device was already linked from the command line, connecting reuses that session.")
                .weak(),
        );
    });
}
