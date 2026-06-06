pub mod app;
pub mod board;
pub mod clipboard;
pub mod engine;
pub mod network;
pub mod pieces;

// ── Handle global AndroidApp pour les insets système ─────────────────────────

#[cfg(target_os = "android")]
static ANDROID_APP: std::sync::OnceLock<android_activity::AndroidApp> =
    std::sync::OnceLock::new();

/// Retourne (inset_top, inset_bottom) en points egui (1 point ≈ 1 dp Android).
///
/// Stratégie :
///  1. Tente content_rect() de android-activity — fiable si le système remplit
///     onContentRectChanged (Android < 10 ou sans mode edge-to-edge).
///  2. Sinon repli sur les hauteurs standard Android : status bar 24 dp,
///     barre de navigation 48 dp (navigation 3-boutons).
///
/// Sur desktop retourne (0, 0).
pub fn android_system_insets(pixels_per_point: f32, screen_height_pts: f32) -> (f32, f32) {
    #[cfg(target_os = "android")]
    if let Some(a) = ANDROID_APP.get() {
        let r           = a.content_rect();
        let screen_h_px = screen_height_pts * pixels_per_point;

        let top_px = r.top    as f32;
        let bot_px = (screen_h_px - r.bottom as f32).max(0.0);

        if top_px > 4.0 || bot_px > 4.0 {
            // content_rect donne de vrais insets — on les utilise.
            return (top_px / pixels_per_point, bot_px / pixels_per_point);
        }

        // Mode edge-to-edge : content_rect couvre tout l'écran.
        // Repli sur les valeurs standard Android en dp.
        // 1 dp = 1 point egui (pixels_per_point absorbe la densité physique).
        let status_bar_dp: f32 = 28.0; // Android status bar typique
        let nav_bar_dp:    f32 = 52.0; // barre navigation 3-boutons typique
        return (status_bar_dp, nav_bar_dp);
    }
    (0.0, 0.0)
}

/// Point d'entrée Android — compilé uniquement pour la cible android.
#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: android_activity::AndroidApp) {
    use std::path::PathBuf;
    use winit::platform::android::EventLoopBuilderExtAndroid;

    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("rustychess"),
    );

    // Conserver l'AndroidApp pour les insets système
    let _ = ANDROID_APP.set(app.clone());

    // Répertoire de données interne → extraction de Stockfish
    if let Some(path) = app.internal_data_path() {
        crate::engine::set_android_data_dir(PathBuf::from(path));
    }

    // eframe 0.29 : l'AndroidApp est transmise via le hook EventLoopBuilder
    let app_clone = app.clone();
    let options = eframe::NativeOptions {
        event_loop_builder: Some(Box::new(move |builder| {
            builder.with_android_app(app_clone);
        })),
        ..Default::default()
    };

    eframe::run_native(
        "RustyChess",
        options,
        Box::new(|cc| Ok(Box::new(crate::app::RustyChessApp::new(cc)))),
    )
    .expect("Échec du démarrage eframe");
}
