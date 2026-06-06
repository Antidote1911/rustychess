// Point d'entrée desktop uniquement.
// Sur Android, le point d'entrée est android_main() dans lib.rs.
fn main() -> eframe::Result<()> {
    #[cfg(not(target_os = "android"))]
    env_logger::init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustyChess")
            .with_inner_size([420.0, 560.0])
            .with_min_inner_size([320.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "RustyChess",
        options,
        Box::new(|cc| Ok(Box::new(rustychess::app::RustyChessApp::new(cc)))),
    )
}
