use eframe::egui;

/// Shown when no registered session is available. Provisioning (M3) will
/// render the QR code here; for now, point at the CLI link example.
pub fn show(ui: &mut egui::Ui, status: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(120.0);
        ui.heading("Not linked");
        ui.add_space(12.0);
        ui.label("blip links as a companion device, like Signal Desktop.");
        ui.add_space(12.0);
        ui.label(egui::RichText::new(status).weak());
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new(
                "To link this device, run: cargo run -p blip-core --example link",
            )
            .weak(),
        );
    });
}