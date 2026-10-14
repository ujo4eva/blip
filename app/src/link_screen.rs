use eframe::egui;

pub fn show(ctx: &egui::Context) {
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(120.0);
            ui.heading("Link your phone");
            ui.add_space(12.0);
            ui.label("blip links as a companion device, like Signal Desktop.");
            ui.add_space(12.0);
            if ui.button("Start linking").clicked() {
                // M1: dispatch Command::Link to the core thread, then swap in the QR code.
            }
        });
    });
}
