/// Lit le contenu textuel du presse-papier système.
pub fn read() -> Option<String> {
    #[cfg(not(target_os = "android"))]
    { arboard::Clipboard::new().ok()?.get_text().ok() }
    #[cfg(target_os = "android")]
    { None }
}

/// Écrit du texte dans le presse-papier système.
pub fn write(text: &str) {
    #[cfg(not(target_os = "android"))]
    { let _ = arboard::Clipboard::new().map(|mut c| c.set_text(text)); }
    #[cfg(target_os = "android")]
    { let _ = text; }
}

/// Menu contextuel Couper / Copier / Coller / Sélectionner tout
/// pour un champ de formulaire.
///
/// Couper/Copier/Coller manipulent directement `text` via `arboard`,
/// sans dépendre du focus egui (contrairement à `Event::Paste` qui
/// n'est traité que si le TextEdit est toujours actif).
/// Sélectionner tout injecte Ctrl+A (reste dans egui, sans effet si défocusé).
pub fn context_menu_for_field(response: egui::Response, text: &mut String) {
    let mut do_cut   = false;
    let mut do_copy  = false;
    let mut do_paste = false;

    // Capturer le contexte egui avant de déplacer response dans context_menu.
    let ctx = response.ctx.clone();

    response.context_menu(|ui| {
        if ui.button("✂  Couper").clicked()         { do_cut   = true; ui.close_menu(); }
        if ui.button("⎘  Copier").clicked()         { do_copy  = true; ui.close_menu(); }
        if ui.button("📋 Coller").clicked()         { do_paste = true; ui.close_menu(); }
        ui.separator();
        if ui.button("Sélectionner tout").clicked() {
            ui.ctx().input_mut(|i| i.events.push(egui::Event::Key {
                key:          egui::Key::A,
                physical_key: None,
                pressed:      true,
                repeat:       false,
                modifiers:    egui::Modifiers::CTRL,
            }));
            ui.close_menu();
        }
    });

    if do_copy || do_cut {
        write(text);
        // Synchronise aussi le buffer egui pour que Ctrl+V reste cohérent après un Copier.
        ctx.output_mut(|o| o.copied_text = text.clone());
    }
    if do_cut   { text.clear(); }
    if do_paste {
        if let Some(s) = read() { *text = s; }
    }
}
