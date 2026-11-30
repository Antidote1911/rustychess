use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use egui::{Color32, Context, RichText};
use shakmaty::{Chess, Color, Move, Position, Role, Square};

use crate::board::{uci_to_squares, BoardWidget};
use crate::engine::{AnalysisEngine, AnalysisInfo, BundledEngine, Engine};
use crate::network::{local_uci_options, AnalysisSide, AnalysisSource, Config, EngineSource, NetworkModule, ProbeState, ShuffleStyle, StrengthLevel};
use crate::pieces::{load_all_piece_sets, PieceSet};

// ── Statut de connectivité d'un module réseau ─────────────────────────────────

enum ModuleStatus {
    Checking(Arc<Mutex<ProbeState>>),
    Online,
    Offline,
}

// ── État de la partie ─────────────────────────────────────────────────────────

#[derive(PartialEq)]
enum GameState {
    Idle,
    PlayerTurn,
    EngineTurn,
    GameOver(String),
}

// ── Application principale ────────────────────────────────────────────────────

pub struct RustyChessApp {
    // Partie
    position:    Chess,
    selected:    Option<Square>,
    last_move:   Option<(Square, Square)>,
    engine:      Engine,
    state:       GameState,
    player_color: Color,
    status:      String,

    // Source du moteur sélectionnée
    engine_source: EngineSource,

    // Modules réseau configurés
    modules: Vec<NetworkModule>,

    // Vue courante
    show_settings: bool,

    // Formulaire d'ajout de module (champs temporaires — connexion uniquement)
    form_name:     String,
    form_ip:       String,
    form_port:     String,
    form_error:    Option<String>,
    show_add_form: bool,

    // Vérification asynchrone du module en cours d'ajout
    probe: Option<Arc<Mutex<ProbeState>>>,

    // Index du module dont les paramètres sont ouverts (None = tous fermés)
    settings_open: Option<usize>,

    // Statut de connectivité de chaque module (clé = nom du module)
    module_status: HashMap<String, ModuleStatus>,

    // Moteur d'analyse
    analysis_engine: AnalysisEngine,
    analysis_source: AnalysisSource,
    analysis_active: bool,
    analysis_info:   Option<AnalysisInfo>,

    // true dès qu'une partie a été démarrée
    game_started:  bool,
    // Échiquier retourné (joueur joue les Noirs)
    board_flipped: bool,
    // Force du Stockfish intégré (moteur de jeu)
    local_strength:      StrengthLevel,
    local_settings_open: bool,

    // Paramètres indépendants pour le moteur d'analyse local
    analysis_local_strength: StrengthLevel,
    analysis_local_open:     bool,
    analysis_net_open:       bool,
    // Paramètres d'analyse mémorisés par module (name → (strength, threads))
    analysis_module_params:  HashMap<String, (StrengthLevel, u8)>,
    // Camp(s) analysé(s) : Blancs, Noirs ou les deux
    analysis_side:           AnalysisSide,
    // Style de Shuffle (adversaire)
    shuffle_style:           ShuffleStyle,

    // Historique des positions pour la navigation ←/→
    history:       Vec<(Chess, Option<(Square, Square)>)>,
    history_index: usize,

    // Sets de pièces chargés et sélection courante
    piece_sets:     Vec<PieceSet>,
    piece_set_idx:  usize,

    // Panneau de sélection de set visible
    show_piece_picker: bool,
}

impl RustyChessApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let config = Config::load();
        let piece_sets    = load_all_piece_sets(&_cc.egui_ctx);
        let piece_set_idx = piece_sets.iter().position(|s| s.name == config.piece_set).unwrap_or(0);
        RustyChessApp {
            position:     Chess::default(),
            selected:     None,
            last_move:    None,
            engine:       Engine::new(),
            state:        GameState::Idle,
            player_color: Color::White,
            status:       String::new(),

            engine_source: config.engine_source,
            modules:       config.modules,

            show_settings: false,
            form_name:     String::new(),
            form_ip:       String::new(),
            form_port:     String::new(),
            form_error:    None,
            show_add_form: false,
            probe:         None,
            settings_open: None,
            module_status: HashMap::new(),

            analysis_engine: AnalysisEngine::new(),
            analysis_source: config.analysis_source,
            analysis_active: false,
            analysis_info:   None,

            game_started:  false,
            board_flipped: false,
            local_strength:      config.local_strength,
            local_settings_open: false,

            analysis_local_strength: config.analysis_local_strength,
            analysis_local_open:     false,
            analysis_net_open:       false,
            analysis_module_params:  config.analysis_module_params,
            analysis_side:           config.analysis_side,
            shuffle_style:           config.shuffle_style,
            history:       vec![(Chess::default(), None)],
            history_index: 0,

            piece_sets,
            piece_set_idx,
            show_piece_picker: false,
        }
    }

    // ── Logique de partie ─────────────────────────────────────────────────────

    fn start_game(&mut self) {
        self.position      = Chess::default();
        self.selected      = None;
        self.last_move     = None;
        self.state         = GameState::Idle;
        self.game_started  = true;
        self.history       = vec![(Chess::default(), None)];
        self.history_index = 0;
        self.analysis_info = None;

        if self.engine_source == EngineSource::None {
            self.state  = GameState::PlayerTurn;
            self.status = "Mode analyse libre — Blancs à jouer.".to_string();
            self.refresh_analysis();
            return;
        }

        let ok = self.start_game_engine();

        if ok {
            if self.player_color == Color::White {
                self.state  = GameState::PlayerTurn;
                self.status = "Votre tour (Blancs).".to_string();
            } else {
                self.state  = GameState::EngineTurn;
                self.status = format!("{} réfléchit…", self.engine.source_label());
                self.request_engine_move();
            }
            self.refresh_analysis();
        } else {
            self.status = self
                .engine
                .error()
                .unwrap_or_else(|| "Erreur au démarrage du moteur.".to_string());
        }
    }

    /// Démarre le moteur adversaire selon `engine_source`.
    fn start_game_engine(&mut self) -> bool {
        match self.engine_source.clone() {
            EngineSource::None       => false,
            EngineSource::Local      => self.engine.start_local(&local_uci_options(self.local_strength)),
            EngineSource::Shuffle    => self.engine.start_bundled(
                BundledEngine::Shuffle,
                &self.shuffle_style.uci_options(),
            ),
            EngineSource::Network(m) => self.engine.start_network(&m),
        }
    }

    fn stop_game(&mut self) {
        if self.engine_source != EngineSource::None {
            self.engine.stop();
        }
        if self.analysis_active {
            self.analysis_engine.stop_analyze();
            self.analysis_info = None;
        }
        self.state  = GameState::Idle;
        self.status = "Partie arrêtée.".to_string();
    }

    fn resume_game(&mut self) {
        self.selected = None;
        self.state    = GameState::Idle;

        if self.engine_source == EngineSource::None {
            self.state  = GameState::PlayerTurn;
            self.status = free_mode_status(self.position.turn());
            return;
        }

        let ok = self.start_game_engine();

        if ok {
            if self.position.turn() == self.player_color {
                self.state  = GameState::PlayerTurn;
                self.status = "Votre tour.".to_string();
            } else {
                self.state  = GameState::EngineTurn;
                self.status = format!("{} réfléchit…", self.engine.source_label());
                self.request_engine_move();
            }
        } else {
            self.status = self
                .engine
                .error()
                .unwrap_or_else(|| "Erreur au démarrage du moteur.".to_string());
        }
    }

    fn flip_board(&mut self) {
        self.board_flipped = !self.board_flipped;
        self.player_color  = match self.player_color {
            Color::White => Color::Black,
            Color::Black => Color::White,
        };
        self.selected = None;

        // Pas de moteur actif ou pas en cours → rien d'autre à faire
        if self.engine_source == EngineSource::None || !self.engine.is_running() {
            return;
        }

        // Adapter l'état en fonction du nouveau camp du joueur
        match self.position.turn() == self.player_color {
            true => {
                // C'est maintenant le tour du joueur humain
                if self.state == GameState::EngineTurn {
                    self.engine.stop_search();
                    self.state  = GameState::PlayerTurn;
                    self.status = "Votre tour.".to_string();
                }
            }
            false => {
                // C'est maintenant le tour du moteur
                if self.state == GameState::PlayerTurn {
                    self.state  = GameState::EngineTurn;
                    self.status = format!("{} réfléchit…", self.engine.source_label());
                    self.request_engine_move();
                }
            }
        }

        self.refresh_analysis();
    }

    fn request_engine_move(&self) {
        let fen = position_to_fen(&self.position);
        self.engine.search(&fen, 1000);
    }

    fn apply_engine_move(&mut self, uci_move: &str) {
        let legal = self.position.legal_moves();
        if let Some(mv) = legal.iter().find(|m| move_to_uci(m) == uci_move).cloned() {
            let from = mv.from().unwrap_or(Square::A1);
            let to   = mv.to();
            self.last_move = Some((from, to));
            self.position  = self.position.clone().play(&mv).unwrap();
            self.push_history();
        }
    }

    fn push_history(&mut self) {
        self.history.truncate(self.history_index + 1);
        self.history.push((self.position.clone(), self.last_move));
        self.history_index = self.history.len() - 1;
    }

    fn go_back(&mut self) {
        if self.history_index == 0 { return; }
        if self.engine.is_running() {
            self.engine.stop();
            self.state = GameState::Idle;
        }
        self.history_index -= 1;
        let (pos, lm) = self.history[self.history_index].clone();
        self.position  = pos;
        self.last_move = lm;
        self.selected  = None;
        self.refresh_analysis();
    }

    fn go_forward(&mut self) {
        if self.history_index >= self.history.len() - 1 { return; }
        self.history_index += 1;
        let (pos, lm) = self.history[self.history_index].clone();
        self.position  = pos;
        self.last_move = lm;
        self.selected  = None;
        self.refresh_analysis();
    }

    fn go_to_history(&mut self, index: usize) {
        if index >= self.history.len() { return; }
        if self.engine.is_running() {
            self.engine.stop();
            self.state = GameState::Idle;
        }
        self.history_index = index;
        let (pos, lm) = self.history[index].clone();
        self.position  = pos;
        self.last_move = lm;
        self.selected  = None;
        self.refresh_analysis();
    }

    fn handle_square_click(&mut self, clicked: Square) {
        let free = self.engine_source == EngineSource::None;
        // Démarrage ou reprise automatique
        if self.state == GameState::Idle
            && (free || self.position.turn() == self.player_color)
        {
            if self.game_started {
                self.resume_game();
            } else {
                self.start_game();
            }
        }
        if self.state != GameState::PlayerTurn {
            return;
        }
        // En mode libre les deux camps sont jouables, sinon uniquement la couleur du joueur
        let moveable = if free { self.position.turn() } else { self.player_color };
        let board = self.position.board();

        match self.selected {
            None => {
                if let Some(p) = board.piece_at(clicked) {
                    if p.color == moveable {
                        self.selected = Some(clicked);
                    }
                }
            }
            Some(from) => {
                if clicked == from {
                    self.selected = None;
                    return;
                }
                // Chercher le coup légal EN PREMIER (avant la re-sélection)
                // pour que le roque (clic sur la tour) fonctionne :
                // shakmaty représente Move::Castle.to() = case de la tour, pas g1/c1.
                let legal = self.position.legal_moves();
                let mv = legal.iter().find(|m| {
                    if m.from() != Some(from) { return false; }
                    if !m.promotion().map_or(true, |r| r == Role::Queen) { return false; }
                    // Pour le roque : accepter clic sur g1/c1 OU sur la case de la tour
                    match m {
                        Move::Castle { king, rook } => {
                            let dest = if rook.file() > king.file() {
                                Square::from_coords(shakmaty::File::G, king.rank())
                            } else {
                                Square::from_coords(shakmaty::File::C, king.rank())
                            };
                            clicked == dest || clicked == *rook
                        }
                        _ => m.to() == clicked,
                    }
                });
                if let Some(mv) = mv.cloned() {
                    // Pour l'affichage de la flèche on veut from→destination_roi
                    let display_to = match &mv {
                        Move::Castle { king, rook } => {
                            if rook.file() > king.file() {
                                Square::from_coords(shakmaty::File::G, king.rank())
                            } else {
                                Square::from_coords(shakmaty::File::C, king.rank())
                            }
                        }
                        _ => mv.to(),
                    };
                    self.last_move = Some((from, display_to));
                    self.position  = self.position.clone().play(&mv).unwrap();
                    self.selected  = None;
                    self.push_history();
                    self.after_player_move();
                } else if let Some(p) = board.piece_at(clicked) {
                    // Pas de coup légal → re-sélectionner si c'est une pièce amie
                    if p.color == moveable {
                        self.selected = Some(clicked);
                    } else {
                        self.selected = None;
                    }
                } else {
                    self.selected = None;
                }
            }
        }
    }

    fn after_player_move(&mut self) {
        self.refresh_analysis();
        if self.position.outcome().is_some() {
            self.state  = GameState::GameOver(String::new());
            self.status = outcome_message(self.position.outcome().as_ref());
            if self.engine_source != EngineSource::None {
                self.engine.stop();
            }
            return;
        }
        if self.engine_source == EngineSource::None {
            self.state  = GameState::PlayerTurn;
            self.status = free_mode_status(self.position.turn());
        } else {
            self.state  = GameState::EngineTurn;
            self.status = format!("{} réfléchit…", self.engine.source_label());
            self.request_engine_move();
        }
    }

    fn poll_engine(&mut self) {
        if self.state != GameState::EngineTurn {
            return;
        }
        if let Some(best_move) = self.engine.take_best_move() {
            self.apply_engine_move(&best_move);
            self.refresh_analysis();
            if self.position.outcome().is_some() {
                self.state  = GameState::GameOver(String::new());
                self.status = outcome_message(self.position.outcome().as_ref());
                self.engine.stop();
            } else {
                self.state  = GameState::PlayerTurn;
                self.status = "Votre tour.".to_string();
            }
        }
    }

    /// Vérifie si la sonde est terminée et traite son résultat.
    /// Retourne `true` si la sonde vient de se terminer (succès ou erreur).
    /// Demande un repaint pendant que la sonde est en cours.
    fn poll_probe(&mut self, ctx: &Context) -> bool {
        let state = match self.probe {
            None       => return false,
            Some(ref s) => s.lock().unwrap().clone(),
        };

        match state {
            ProbeState::Pending => {
                // Toujours en cours : repaint pour rafraîchir le spinner
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                false
            }
            ProbeState::Ok(module) => {
                // Le module vient d'être confirmé en ligne par la sonde d'ajout
                self.module_status.insert(module.name.clone(), ModuleStatus::Online);
                self.modules.push(module);
                self.form_name     = String::new();
                self.form_ip       = String::new();
                self.form_port     = String::new();
                self.form_error    = None;
                self.probe         = None;
                self.show_add_form = false;
                self.save_config();
                true
            }
            ProbeState::Err(msg) => {
                self.form_error = Some(msg);
                self.probe      = None;
                true
            }
        }
    }

    /// Ouvre l'écran de paramètres et lance immédiatement les sondes pour tous les modules.
    fn open_settings(&mut self) {
        self.show_settings = true;
        self.module_status.clear();
        for module in &self.modules {
            let probe = crate::network::start_probe(module.clone());
            self.module_status.insert(
                module.name.clone(),
                ModuleStatus::Checking(probe),
            );
        }
    }

    /// Démarre le moteur d'analyse selon `analysis_source` et retourne `true` si ok.
    fn start_analysis_engine(&mut self) -> bool {
        if self.analysis_engine.is_running() { return true; }
        let ok = match self.analysis_source.clone() {
            AnalysisSource::None       => return false,
            AnalysisSource::Local      => {
                let opts = local_uci_options(self.analysis_local_strength);
                self.analysis_engine.start_local(&opts)
            }
            AnalysisSource::Network(m) => self.analysis_engine.start_network(&m),
        };
        ok
    }

    /// Active ou désactive l'analyse en continu.
    fn toggle_analysis(&mut self) {
        if self.analysis_active {
            self.analysis_engine.stop_analyze();
            self.analysis_active = false;
            self.analysis_info   = None;
        } else {
            if self.start_analysis_engine() {
                self.analysis_active = true;
                self.refresh_analysis();
            }
        }
    }

    /// Change le camp analysé, relance/arrête l'analyse en conséquence et sauvegarde.
    fn set_analysis_side(&mut self, side: AnalysisSide) {
        if self.analysis_side == side { return; }
        self.analysis_side = side;
        self.refresh_analysis();
        self.save_config();
    }

    /// À appeler après chaque changement de position.
    /// N'analyse que si c'est au(x) camp(s) sélectionné(s) de jouer.
    fn refresh_analysis(&mut self) {
        if !self.analysis_active || !self.analysis_engine.is_running() {
            return;
        }
        if self.analysis_side.includes(self.position.turn()) {
            let fen = position_to_fen(&self.position);
            self.analysis_engine.analyze(&fen);
        } else {
            self.analysis_engine.stop_analyze();
            self.analysis_info = None;
        }
    }

    /// Poll le moteur d'analyse et met à jour `analysis_info`.
    fn poll_analysis(&mut self) {
        if let Some(info) = self.analysis_engine.take_info() {
            self.analysis_info = Some(info);
        }
        // Si le moteur s'est arrêté de façon inattendue
        if self.analysis_active && !self.analysis_engine.is_running() {
            self.analysis_active = false;
            self.analysis_info   = None;
        }
    }

    /// Avance les sondes de connectivité et met à jour les statuts.
    /// Retourne `true` si au moins une sonde est encore en cours (→ besoin de repaint).
    fn poll_module_status(&mut self) -> bool {
        let mut still_checking = false;
        let names: Vec<String> = self.module_status.keys().cloned().collect();

        for name in names {
            let new_status = match self.module_status.get(&name) {
                Some(ModuleStatus::Checking(arc)) => {
                    match arc.lock().unwrap().clone() {
                        ProbeState::Pending     => { still_checking = true; None }
                        ProbeState::Ok(_)       => Some(ModuleStatus::Online),
                        ProbeState::Err(_)      => Some(ModuleStatus::Offline),
                    }
                }
                _ => None,
            };
            if let Some(s) = new_status {
                self.module_status.insert(name, s);
            }
        }
        still_checking
    }

    fn is_module_online(&self, name: &str) -> bool {
        matches!(self.module_status.get(name), Some(ModuleStatus::Online))
    }

    fn save_config(&self) {
        Config {
            modules:                 self.modules.clone(),
            engine_source:           self.engine_source.clone(),
            analysis_source:         self.analysis_source.clone(),
            local_strength:          self.local_strength,
            analysis_local_strength: self.analysis_local_strength,
            analysis_module_params:  self.analysis_module_params.clone(),
            analysis_side:           self.analysis_side,
            shuffle_style:           self.shuffle_style,
            piece_set:               self.piece_sets.get(self.piece_set_idx)
                                         .map(|s| s.name.clone())
                                         .unwrap_or_default(),
        }.save();
    }

    fn generate_pgn(&self) -> String {
        use shakmaty::san::SanPlus;
        let (white_name, black_name) = self.player_names();
        let result = match self.position.outcome() {
            Some(shakmaty::Outcome::Decisive { winner: Color::White }) => "1-0",
            Some(shakmaty::Outcome::Decisive { winner: Color::Black }) => "0-1",
            Some(shakmaty::Outcome::Draw)                              => "1/2-1/2",
            None                                                       => "*",
        };
        let mut pgn = format!(
            "[Event \"RustyChess\"]\n[Site \"Local\"]\n[White \"{}\"]\n[Black \"{}\"]\n[Result \"{}\"]\n\n",
            white_name, black_name, result,
        );
        let mut move_num = 1u32;
        for i in 1..self.history.len() {
            let prev_pos = &self.history[i - 1].0;
            let Some((from, to)) = self.history[i].1 else { continue };
            let legal = prev_pos.legal_moves();
            let mv = legal.iter().find(|m| {
                if m.from() != Some(from) { return false; }
                match m {
                    Move::Castle { king, rook } => {
                        let dest = if rook.file() > king.file() {
                            Square::from_coords(shakmaty::File::G, king.rank())
                        } else {
                            Square::from_coords(shakmaty::File::C, king.rank())
                        };
                        to == dest
                    }
                    _ => m.to() == to && m.promotion().map_or(true, |r| r == Role::Queen),
                }
            });
            let Some(mv) = mv else { continue };
            if prev_pos.turn() == Color::White {
                pgn.push_str(&format!("{}. ", move_num));
            }
            pgn.push_str(&format!("{} ", SanPlus::from_move(prev_pos.clone(), mv)));
            if prev_pos.turn() == Color::Black {
                move_num += 1;
            }
        }
        pgn.push_str(result);
        pgn.push('\n');
        pgn
    }

    fn load_pgn(&mut self, pgn: &str) -> Result<(), String> {
        use shakmaty::san::San;
        let tokens = pgn_move_tokens(pgn);
        let mut pos = Chess::default();
        let mut history: Vec<(Chess, Option<(Square, Square)>)> = vec![(pos.clone(), None)];
        for token in &tokens {
            let san: San = token.parse().map_err(|_| format!("Notation invalide : {token}"))?;
            let mv = san.to_move(&pos).map_err(|_| format!("Coup illégal : {token}"))?;
            let from = mv.from().unwrap_or(Square::A1);
            let display_to = match &mv {
                Move::Castle { king, rook } => {
                    if rook.file() > king.file() {
                        Square::from_coords(shakmaty::File::G, king.rank())
                    } else {
                        Square::from_coords(shakmaty::File::C, king.rank())
                    }
                }
                _ => mv.to(),
            };
            pos = pos.play(&mv).map_err(|_| format!("Erreur au coup : {token}"))?;
            history.push((pos.clone(), Some((from, display_to))));
        }
        if self.engine.is_running() { self.engine.stop(); }
        if self.analysis_active {
            self.analysis_engine.stop_analyze();
            self.analysis_info   = None;
            self.analysis_active = false;
        }
        self.position      = pos;
        self.history       = history;
        self.history_index = self.history.len() - 1;
        self.last_move     = self.history[self.history_index].1;
        self.selected      = None;
        self.state         = GameState::Idle;
        self.game_started  = true;
        self.status        = format!("PGN chargé ({} coup(s)).", tokens.len());
        self.refresh_analysis();
        Ok(())
    }

    fn save_pgn_to_file(&self) {
        #[cfg(not(target_os = "android"))]
        {
            let pgn = self.generate_pgn();
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("PGN", &["pgn"])
                .set_file_name("partie.pgn")
                .save_file()
            {
                let _ = std::fs::write(path, pgn);
            }
        }
    }

    fn load_pgn_from_file(&mut self) {
        #[cfg(not(target_os = "android"))]
        {
            let path = rfd::FileDialog::new()
                .add_filter("PGN", &["pgn"])
                .pick_file();
            if let Some(path) = path {
                match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        if let Err(e) = self.load_pgn(&text) {
                            self.status = format!("Erreur PGN : {}", e);
                        }
                    }
                    Err(e) => { self.status = format!("Erreur lecture : {}", e); }
                }
            }
        }
    }

    /// Retourne (nom_blancs, nom_noirs) selon la source du moteur et la couleur du joueur.
    fn player_names(&self) -> (String, String) {
        match &self.engine_source {
            EngineSource::None => ("Blancs".into(), "Noirs".into()),
            src => {
                let engine = src.label();
                if self.player_color == Color::White {
                    ("Vous".into(), engine)
                } else {
                    (engine, "Vous".into())
                }
            }
        }
    }

    fn legal_destinations(&self) -> Vec<Square> {
        let Some(from) = self.selected else { return vec![] };
        self.position
            .legal_moves()
            .iter()
            .filter(|m| m.from() == Some(from))
            .map(|m| match m {
                // Pour le roque : montrer la destination du roi (g1/c1) plutôt que la case de la tour
                Move::Castle { king, rook } => {
                    if rook.file() > king.file() {
                        Square::from_coords(shakmaty::File::G, king.rank())
                    } else {
                        Square::from_coords(shakmaty::File::C, king.rank())
                    }
                }
                _ => m.to(),
            })
            .collect()
    }

    // ── Rendu : échiquier principal ───────────────────────────────────────────

    fn show_game_view(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(8.0);

            // Titre + boutons haut
            ui.horizontal(|ui| {
                ui.add_space(8.0);

                // ☰ Menu (gauche)
                ui.menu_button(RichText::new("☰").size(20.0), |ui| {
                    if ui.button("▶  Nouvelle partie").clicked() {
                        self.start_game();
                        ui.close_menu();
                    }
                    let can_stop = self.engine.is_running() || self.analysis_active;
                    if ui.add_enabled(can_stop, egui::Button::new("■  Arrêter")).clicked() {
                        self.stop_game();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("↕  Retourner l'échiquier").clicked() {
                        self.flip_board();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("↓  Enregistrer PGN").clicked() {
                        self.save_pgn_to_file();
                        ui.close_menu();
                    }
                    if ui.button("↑  Charger PGN").clicked() {
                        self.load_pgn_from_file();
                        ui.close_menu();
                    }
                });

                // Titre
                ui.add_space(6.0);
                ui.label(RichText::new("♔ RustyChess").size(24.0).strong());

                // ⚙ Paramètres (droite)
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    if ui.button(RichText::new("⚙").size(20.0)).on_hover_text("Modules réseau").clicked() {
                        self.open_settings();
                    }
                });
            });

            ui.add_space(4.0);

            // ── Bandeau joueurs ───────────────────────────────────────────────
            {
                let (white_name, black_name) = self.player_names();
                let turn  = self.position.turn();
                let avail = ui.available_width();

                // Hauteur fixe pour éviter que columns() prenne toute la hauteur restante
                ui.allocate_ui_with_layout(
                    egui::Vec2::new(avail, 22.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.columns(3, |cols| {
                            cols[0].with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(
                                        RichText::new(&white_name)
                                            .size(13.0)
                                            .color(Color32::from_gray(210)),
                                    ).truncate());
                                },
                            );

                            cols[1].with_layout(
                                egui::Layout::top_down(egui::Align::Center),
                                |ui| {
                                    let sq  = 16.0_f32;
                                    let gap = 2.0_f32;
                                    let (combined, _) = ui.allocate_exact_size(
                                        egui::Vec2::new(sq * 2.0 + gap, sq),
                                        egui::Sense::hover(),
                                    );
                                    let r_w = egui::Rect::from_min_size(combined.min, egui::Vec2::splat(sq));
                                    let r_b = egui::Rect::from_min_size(
                                        combined.min + egui::Vec2::new(sq + gap, 0.0),
                                        egui::Vec2::splat(sq),
                                    );
                                    let p = ui.painter();
                                    p.rect_filled(r_w, 2.0, Color32::from_rgb(235, 210, 170));
                                    if turn == Color::White {
                                        p.rect_stroke(r_w, 2.0, egui::Stroke::new(2.0, Color32::from_rgb(255, 210, 50)));
                                    }
                                    p.rect_filled(r_b, 2.0, Color32::from_rgb(90, 65, 45));
                                    if turn == Color::Black {
                                        p.rect_stroke(r_b, 2.0, egui::Stroke::new(2.0, Color32::from_rgb(255, 210, 50)));
                                    }
                                },
                            );

                            cols[2].with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(
                                        RichText::new(&black_name)
                                            .size(13.0)
                                            .color(Color32::from_gray(210)),
                                    ).truncate());
                                },
                            );
                        });
                    },
                );
            }

            ui.add_space(6.0);

            // Statut
            let status_color = match &self.state {
                GameState::GameOver(_) => Color32::from_rgb(200, 80, 80),
                GameState::EngineTurn  => Color32::from_rgb(80, 150, 220),
                _                      => Color32::GRAY,
            };
            ui.label(RichText::new(&self.status).color(status_color).size(14.0));

            ui.add_space(6.0);

            // Échiquier
            let legal_dests = self.legal_destinations();
            let free = self.engine_source == EngineSource::None;
            let interactive = self.state == GameState::PlayerTurn
                || (self.state == GameState::Idle
                    && (free || self.position.turn() == self.player_color));
            let analysis_arrow = if self.analysis_active {
                self.analysis_info
                    .as_ref()
                    .and_then(|info| info.best_move.as_ref())
                    .and_then(|mv| uci_to_squares(mv))
            } else {
                None
            };

            // Réserve 54 px pour la barre de contrôle + espacements en dessous
            let ctrl_reserve = 54.0_f32;
            let avail = ui.available_size();
            let board_size = avail.x.min((avail.y - ctrl_reserve).max(80.0));

            let widget = BoardWidget {
                board:           self.position.board(),
                selected:        self.selected,
                legal_dests:     &legal_dests,
                last_move:       self.last_move,
                interactive,
                analysis_arrow,
                flipped:         self.board_flipped,
                piece_textures:  &self.piece_sets[self.piece_set_idx].textures,
            };
            if let Some(sq) = widget.show(ui, board_size) {
                self.handle_square_click(sq);
            }

            // ── Barre de contrôle (centrée) ───────────────────────────────────
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let btn = egui::Vec2::splat(38.0);
                ui.spacing_mut().item_spacing.x = 6.0;
                // 5 boutons × 38 + 4 espaces × 6 = 214
                let total   = 5.0 * 38.0 + 4.0 * 6.0;
                let padding = ((ui.available_width() - total) / 2.0).max(0.0);
                ui.add_space(padding);

                // ■ Forcer le coup (actif uniquement quand le moteur réfléchit)
                let engine_thinking = self.state == GameState::EngineTurn;
                if ui.add_enabled(engine_thinking,
                        egui::Button::new(RichText::new("■").size(20.0)).min_size(btn))
                    .on_hover_text("Forcer le coup maintenant")
                    .clicked()
                { self.engine.stop_search(); }

                // ⏮ Coup précédent
                if ui.add_enabled(self.history_index > 0,
                        egui::Button::new(RichText::new("⏮").size(20.0)).min_size(btn))
                    .on_hover_text("Coup précédent").clicked()
                { self.go_back(); }

                // ⏭ Coup suivant
                if ui.add_enabled(self.history_index < self.history.len() - 1,
                        egui::Button::new(RichText::new("⏭").size(20.0)).min_size(btn))
                    .on_hover_text("Coup suivant").clicked()
                { self.go_forward(); }

                // ↕ Retourner l'échiquier
                let flip_color = if self.board_flipped { Color32::from_rgb(80, 200, 120) } else { Color32::GRAY };
                if ui.add(egui::Button::new(RichText::new("↕").size(20.0).color(flip_color)).min_size(btn))
                    .on_hover_text(if self.board_flipped { "Jouer avec les Blancs" } else { "Jouer avec les Noirs" })
                    .clicked()
                { self.flip_board(); }

                // 🎨 Sélecteur de set de pièces
                let picker_color = if self.show_piece_picker {
                    Color32::from_rgb(80, 200, 120)
                } else {
                    Color32::GRAY
                };
                if ui.add(egui::Button::new(RichText::new("🎨").size(20.0).color(picker_color)).min_size(btn))
                    .on_hover_text("Choisir le set de pièces")
                    .clicked()
                { self.show_piece_picker = !self.show_piece_picker; }
            });

            // ── Historique des coups ──────────────────────────────────────────
            if self.history.len() > 1 {
                ui.add_space(4.0);

                // Pré-calcul des coups en NAF (hors closure pour éviter les conflits d'emprunt)
                let fan_moves: Vec<Option<String>> = (0..self.history.len())
                    .map(|i| {
                        if i == 0 { return None; }
                        let (from, to) = self.history[i].1?;
                        Some(move_to_fan(&self.history[i - 1].0, from, to))
                    })
                    .collect();
                let cur = self.history_index;
                let mut nav: Option<usize> = None;

                egui::Frame::none()
                    .fill(Color32::from_gray(22))
                    .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                    .rounding(4.0)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("history_scroll")
                            .max_height(90.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    let mut i = 1usize;
                                    let mut move_num = 1u32;
                                    while i < fan_moves.len() {
                                        ui.label(
                                            RichText::new(format!("{}.", move_num))
                                                .color(Color32::from_gray(110))
                                                .size(15.0),
                                        );
                                        // Coup des Blancs
                                        if let Some(ref s) = fan_moves[i] {
                                            if ui.selectable_label(i == cur, RichText::new(s).size(15.0)).clicked() {
                                                nav = Some(i);
                                            }
                                        }
                                        i += 1;
                                        // Coup des Noirs
                                        if i < fan_moves.len() {
                                            if let Some(ref s) = fan_moves[i] {
                                                if ui.selectable_label(i == cur, RichText::new(s).size(15.0)).clicked() {
                                                    nav = Some(i);
                                                }
                                            }
                                            i += 1;
                                        }
                                        move_num += 1;
                                    }
                                });
                            });
                    });

                if let Some(idx) = nav {
                    self.go_to_history(idx);
                }
            }

        });
    }

    // ── Rendu : écran de configuration réseau ─────────────────────────────────

    fn show_settings_view(&mut self, ctx: &Context, ui: &mut egui::Ui) {
        ui.add_space(8.0);

        // En-tête
        ui.horizontal(|ui| {
            if ui.button(RichText::new("‹ Retour").size(16.0)).clicked() {
                self.show_settings = false;
                self.form_error    = None;
            }
            ui.add_space(8.0);
            ui.label(RichText::new("Modules réseau").size(20.0).strong());
        });

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);

        // Avancer les sondes ; demander repaint tant que des checks tournent
        let still_checking = self.poll_module_status();
        if still_checking {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }

        // ── Sélection du moteur de jeu ────────────────────────────────────────

        let mut config_changed = false;

        ui.label(RichText::new("Moteur de jeu").size(15.0).strong());
        ui.label(
            RichText::new("'Aucun' permet de déplacer librement les pièces des deux camps.")
                .size(11.0)
                .color(Color32::GRAY),
        );
        ui.add_space(6.0);

        egui::Frame::none()
            .inner_margin(egui::Margin::symmetric(6.0, 4.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(Color32::TRANSPARENT).size(10.0));
                    if ui.radio(self.engine_source == EngineSource::None, "Aucun (analyse libre)").clicked() {
                        if self.engine.is_running() { self.engine.stop(); }
                        self.engine_source = EngineSource::None;
                        self.state         = GameState::Idle;
                        config_changed     = true;
                    }
                });
            });

        let is_local    = self.engine_source == EngineSource::Local;
        let local_open  = self.local_settings_open;
        egui::Frame::none()
            .fill(if local_open { Color32::from_gray(30) } else { Color32::TRANSPARENT })
            .inner_margin(egui::Margin::symmetric(6.0, 4.0))
            .rounding(4.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(Color32::from_rgb(60, 200, 80)).size(10.0))
                        .on_hover_text("Toujours disponible");
                    if ui.radio(is_local, "Stockfish intégré (local)").clicked() {
                        self.engine_source = EngineSource::Local;
                        config_changed     = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let gear_color = if local_open {
                            Color32::from_rgb(80, 160, 230)
                        } else {
                            Color32::GRAY
                        };
                        if ui.button(RichText::new("⚙").color(gear_color))
                            .on_hover_text("Paramètres")
                            .clicked()
                        {
                            self.local_settings_open = !self.local_settings_open;
                        }
                    });
                });
                // Résumé de la force (toujours visible)
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(
                        RichText::new(self.local_strength.label())
                            .color(Color32::from_rgb(80, 160, 230))
                            .size(11.0),
                    );
                });
                // Panneau inline
                if local_open {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Force :");
                        for &level in StrengthLevel::ALL {
                            let selected = self.local_strength == level;
                            if ui.selectable_label(selected, level.label()).clicked() && !selected {
                                self.local_strength = level;
                                self.save_config();
                            }
                        }
                    });
                }
            });

        // Shuffle (Hydra64) — adversaire qui joue presque au hasard
        let is_shuffle = self.engine_source == EngineSource::Shuffle;
        egui::Frame::none()
            .fill(if is_shuffle { Color32::from_gray(30) } else { Color32::TRANSPARENT })
            .inner_margin(egui::Margin::symmetric(6.0, 4.0))
            .rounding(4.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(Color32::from_rgb(60, 200, 80)).size(10.0))
                        .on_hover_text("Toujours disponible");
                    if ui.radio(is_shuffle, "Shuffle (coups presque au hasard)").clicked() {
                        self.engine_source = EngineSource::Shuffle;
                        config_changed     = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(
                        RichText::new("Moteur de Hydra64, pour débuter ou se détendre. Pas d'analyse.")
                            .color(Color32::GRAY)
                            .size(11.0),
                    );
                });
                if is_shuffle {
                    ui.horizontal(|ui| {
                        ui.add_space(18.0);
                        ui.label("Style :");
                        for style in ShuffleStyle::ALL {
                            let selected = self.shuffle_style == style;
                            if ui.selectable_label(selected, style.label())
                                .on_hover_text(style.description())
                                .clicked() && !selected
                            {
                                self.shuffle_style = style;
                                self.save_config();
                            }
                        }
                    });
                }
            });

        // Modules réseau — radio + statut + ⚙ + ✕ intégrés
        let mut to_remove:       Option<usize> = None;
        let mut toggle_settings: Option<usize> = None;

        for i in 0..self.modules.len() {
            let is_open   = self.settings_open == Some(i);
            let is_active = matches!(&self.engine_source, EngineSource::Network(m) if m.name == self.modules[i].name);
            let online    = self.is_module_online(&self.modules[i].name);

            egui::Frame::none()
                .fill(if is_open { Color32::from_gray(30) } else { Color32::TRANSPARENT })
                .inner_margin(egui::Margin::symmetric(6.0, 4.0))
                .rounding(4.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // Indicateur de connectivité
                        let module_name = self.modules[i].name.clone();
                        match self.module_status.get(&module_name) {
                            Some(ModuleStatus::Checking(_)) => { ui.spinner(); }
                            Some(ModuleStatus::Online) => {
                                ui.label(RichText::new("●").color(Color32::from_rgb(60, 200, 80)).size(10.0))
                                    .on_hover_text("En ligne");
                            }
                            _ => {
                                ui.label(RichText::new("●").color(Color32::from_rgb(200, 60, 60)).size(10.0))
                                    .on_hover_text("Hors ligne");
                            }
                        }
                        // Radio (activable uniquement si en ligne)
                        let label = format!("{} — {}", self.modules[i].name, self.modules[i].addr());
                        if ui.add_enabled(online, egui::RadioButton::new(is_active, label)).clicked() {
                            self.engine_source = EngineSource::Network(self.modules[i].clone());
                            config_changed     = true;
                        }
                        // Boutons droite
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let gear_color = if is_open { Color32::from_rgb(80, 160, 230) } else { Color32::GRAY };
                            if ui.button(RichText::new("⚙").color(gear_color))
                                .on_hover_text("Paramètres").clicked()
                            {
                                toggle_settings = Some(i);
                            }
                            if ui.button(RichText::new("✕").color(Color32::from_rgb(200, 80, 60)))
                                .on_hover_text("Supprimer").clicked()
                            {
                                to_remove = Some(i);
                            }
                        });
                    });
                    // Résumé force · threads
                    ui.horizontal(|ui| {
                        ui.add_space(18.0);
                        let s = self.modules[i].strength;
                        ui.label(
                            RichText::new(format!("{} · {} thread(s)", s.label(), self.modules[i].threads))
                                .color(Color32::from_rgb(80, 160, 230))
                                .size(11.0),
                        );
                    });
                    // Panneau inline
                    if is_open {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        egui::Grid::new(format!("mod_params_{}", i))
                            .num_columns(2).spacing([12.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("Force :");
                                ui.horizontal(|ui| {
                                    for &level in StrengthLevel::ALL {
                                        let sel = self.modules[i].strength == level;
                                        if ui.selectable_label(sel, level.label()).clicked() && !sel {
                                            self.modules[i].strength = level;
                                            if let EngineSource::Network(ref mut m) = self.engine_source {
                                                if m.name == self.modules[i].name { m.strength = level; }
                                            }
                                            config_changed = true;
                                        }
                                    }
                                });
                                ui.end_row();
                                ui.label("Threads :");
                                let mut t = self.modules[i].threads as i32;
                                if ui.add(egui::Slider::new(&mut t, 1..=16)
                                        .text("thread(s)")
                                        .clamping(egui::SliderClamping::Always))
                                    .changed()
                                {
                                    self.modules[i].threads = t as u8;
                                    if let EngineSource::Network(ref mut m) = self.engine_source {
                                        if m.name == self.modules[i].name { m.threads = t as u8; }
                                    }
                                    config_changed = true;
                                }
                                ui.end_row();
                            });
                    }
                });
            ui.add_space(2.0);
        }

        // Appliquer les mutations hors de la boucle
        if let Some(i) = toggle_settings {
            self.settings_open = if self.settings_open == Some(i) { None } else { Some(i) };
        }
        if let Some(i) = to_remove {
            let removed = self.modules.remove(i);
            self.module_status.remove(&removed.name);
            if matches!(&self.engine_source, EngineSource::Network(m) if m.name == removed.name) {
                self.engine_source = EngineSource::Local;
            }
            if self.settings_open == Some(i) { self.settings_open = None; }
            config_changed = true;
        }
        if config_changed { self.save_config(); }

        // ── Bouton + formulaire d'ajout ────────────────────────────────────────
        ui.add_space(8.0);
        let add_label = if self.show_add_form {
            RichText::new("⏶ Ajouter un moteur réseau").size(13.0)
        } else {
            RichText::new("+ Ajouter un moteur réseau").size(13.0)
        };
        if ui.button(add_label).clicked() {
            self.show_add_form = !self.show_add_form;
            if !self.show_add_form {
                self.form_name  = String::new();
                self.form_ip    = String::new();
                self.form_port  = String::new();
                self.form_error = None;
            }
        }

        if self.show_add_form {
            ui.add_space(6.0);
            let _probe_done = self.poll_probe(ctx);
            let probing = self.probe.is_some();

            egui::Grid::new("add_module_form")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Nom :");
                    {
                        let r = ui.add_enabled(
                            !probing,
                            egui::TextEdit::singleline(&mut self.form_name)
                                .hint_text("ex: MonServeurEchecs")
                                .desired_width(200.0),
                        );
                        crate::clipboard::context_menu_for_field(r, &mut self.form_name);
                    }
                    ui.end_row();
                    ui.label("Adresse IP :");
                    {
                        let r = ui.add_enabled(
                            !probing,
                            egui::TextEdit::singleline(&mut self.form_ip)
                                .hint_text("ex: 192.168.1.10")
                                .desired_width(200.0),
                        );
                        crate::clipboard::context_menu_for_field(r, &mut self.form_ip);
                    }
                    ui.end_row();
                    ui.label("Port :");
                    {
                        let r = ui.add_enabled(
                            !probing,
                            egui::TextEdit::singleline(&mut self.form_port)
                                .hint_text("ex: 3000")
                                .desired_width(80.0),
                        );
                        crate::clipboard::context_menu_for_field(r, &mut self.form_port);
                    }
                    ui.end_row();
                });

            ui.add_space(4.0);
            if probing {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Connexion en cours…").color(Color32::from_rgb(80, 150, 220)));
                });
            } else if let Some(ref err) = self.form_error {
                ui.label(RichText::new(err).color(Color32::from_rgb(220, 80, 60)).size(13.0));
            }
            ui.add_space(4.0);
            if ui.add_enabled(!probing, egui::Button::new(RichText::new("Confirmer").size(14.0))).clicked() {
                match NetworkModule::validate(&self.form_name, &self.form_ip, &self.form_port) {
                    Err(e) => self.form_error = Some(e),
                    Ok(module) => {
                        if self.modules.iter().any(|m| m.name == module.name) {
                            self.form_error = Some(format!("Un module nommé '{}' existe déjà.", module.name));
                        } else {
                            self.probe      = Some(crate::network::start_probe(module));
                            self.form_error = None;
                        }
                    }
                }
            }
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);

        // ── Moteur d'analyse ───────────────────────────────────────────────────

        ui.label(RichText::new("Moteur d'analyse").size(15.0).strong());
        ui.label(
            RichText::new("Analyse en continu de la position, activable depuis l'échiquier.")
                .size(11.0)
                .color(Color32::GRAY),
        );
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label("Camp analysé :");
            for side in AnalysisSide::ALL {
                if ui.radio(self.analysis_side == side, side.label()).clicked() {
                    self.set_analysis_side(side);
                }
            }
        });
        ui.add_space(6.0);

        let mut analysis_changed = false;

        // Option : aucun moteur d'analyse
        if ui.radio(self.analysis_source == AnalysisSource::None, "Aucun").clicked() {
            if self.analysis_active { self.toggle_analysis(); }
            self.analysis_source = AnalysisSource::None;
            analysis_changed = true;
        }

        // Option : Stockfish local avec ⚙ indépendant
        let is_local_anal  = self.analysis_source == AnalysisSource::Local;
        let local_anal_open = self.analysis_local_open;
        egui::Frame::none()
            .fill(if local_anal_open { Color32::from_gray(30) } else { Color32::TRANSPARENT })
            .inner_margin(egui::Margin::symmetric(6.0, 4.0))
            .rounding(4.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(Color32::from_rgb(60, 200, 80)).size(10.0))
                        .on_hover_text("Toujours disponible");
                    if ui.radio(is_local_anal, "Stockfish intégré (local)").clicked() {
                        self.analysis_source = AnalysisSource::Local;
                        analysis_changed = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let gear_color = if local_anal_open {
                            Color32::from_rgb(80, 160, 230)
                        } else {
                            Color32::GRAY
                        };
                        if ui.button(RichText::new("⚙").color(gear_color))
                            .on_hover_text("Paramètres analyse")
                            .clicked()
                        {
                            self.analysis_local_open = !self.analysis_local_open;
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(
                        RichText::new(self.analysis_local_strength.label())
                            .color(Color32::from_rgb(80, 160, 230))
                            .size(11.0),
                    );
                });
                if local_anal_open {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Force :");
                        for &level in StrengthLevel::ALL {
                            let sel = self.analysis_local_strength == level;
                            if ui.selectable_label(sel, level.label()).clicked() && !sel {
                                self.analysis_local_strength = level;
                                // Redémarrer si le moteur local d'analyse tourne
                                if is_local_anal && self.analysis_engine.is_running() {
                                    self.analysis_engine.stop();
                                }
                                analysis_changed = true;
                            }
                        }
                    });
                }
            });

        // Modules réseau en ligne uniquement (avec ⚙ pour le module sélectionné)
        let modules_snap = self.modules.clone();
        for module in &modules_snap {
            if !self.is_module_online(&module.name) { continue; }
            let active = matches!(&self.analysis_source, AnalysisSource::Network(m) if m.name == module.name);
            let net_open = active && self.analysis_net_open;

            egui::Frame::none()
                .fill(if net_open { Color32::from_gray(30) } else { Color32::TRANSPARENT })
                .inner_margin(egui::Margin::symmetric(6.0, 4.0))
                .rounding(4.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("●").color(Color32::from_rgb(60, 200, 80)).size(10.0))
                            .on_hover_text("En ligne");
                        let label = format!("{} — {}", module.name, module.addr());
                        if ui.radio(active, label).clicked() {
                            // Sauvegarder les paramètres du module d'analyse actuel AVANT de switcher
                            let prev = if let AnalysisSource::Network(ref m) = self.analysis_source {
                                Some((m.name.clone(), m.strength, m.threads))
                            } else { None };
                            if let Some((name, s, t)) = prev {
                                self.analysis_module_params.insert(name, (s, t));
                            }
                            // Restaurer les paramètres mémorisés du nouveau module (ou defaults)
                            let mut new_m = module.clone();
                            if let Some(&(strength, threads)) = self.analysis_module_params.get(&module.name) {
                                new_m.strength = strength;
                                new_m.threads  = threads;
                            } else {
                                new_m.strength = StrengthLevel::Maximum;
                            }
                            self.analysis_source   = AnalysisSource::Network(new_m);
                            self.analysis_net_open = false;
                            analysis_changed       = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if active {
                                let gear_color = if net_open {
                                    Color32::from_rgb(80, 160, 230)
                                } else {
                                    Color32::GRAY
                                };
                                if ui.button(RichText::new("⚙").color(gear_color))
                                    .on_hover_text("Paramètres analyse")
                                    .clicked()
                                {
                                    self.analysis_net_open = !self.analysis_net_open;
                                }
                            }
                        });
                    });
                    // Résumé force · threads — toujours depuis les params d'analyse mémorisés
                    let (s_label, t_count) = if let AnalysisSource::Network(ref m) = self.analysis_source {
                        if m.name == module.name {
                            (m.strength.label(), m.threads)
                        } else if let Some(&(s, t)) = self.analysis_module_params.get(&module.name) {
                            (s.label(), t)
                        } else {
                            (StrengthLevel::Maximum.label(), crate::network::default_threads())
                        }
                    } else if let Some(&(s, t)) = self.analysis_module_params.get(&module.name) {
                        (s.label(), t)
                    } else {
                        (StrengthLevel::Maximum.label(), crate::network::default_threads())
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(18.0);
                        ui.label(
                            RichText::new(format!("{} · {} thread(s)", s_label, t_count))
                                .color(Color32::from_rgb(80, 160, 230))
                                .size(11.0),
                        );
                    });
                    // Panneau inline paramètres analyse réseau
                    if net_open {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        egui::Grid::new(format!("anal_params_{}", module.name))
                            .num_columns(2).spacing([12.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("Force :");
                                ui.horizontal(|ui| {
                                    if let AnalysisSource::Network(ref mut m) = self.analysis_source {
                                        for &level in StrengthLevel::ALL {
                                            let sel = m.strength == level;
                                            if ui.selectable_label(sel, level.label()).clicked() && !sel {
                                                m.strength = level;
                                                analysis_changed = true;
                                            }
                                        }
                                    }
                                });
                                ui.end_row();
                                ui.label("Threads :");
                                if let AnalysisSource::Network(ref mut m) = self.analysis_source {
                                    let mut t = m.threads as i32;
                                    if ui.add(egui::Slider::new(&mut t, 1..=16)
                                            .text("thread(s)")
                                            .clamping(egui::SliderClamping::Always))
                                        .changed()
                                    {
                                        m.threads = t as u8;
                                        analysis_changed = true;
                                    }
                                }
                                ui.end_row();
                            });
                    }
                });
            ui.add_space(2.0);
        }

        if analysis_changed {
            // Mémoriser les paramètres du module d'analyse courant
            if let AnalysisSource::Network(ref m) = self.analysis_source {
                self.analysis_module_params.insert(m.name.clone(), (m.strength, m.threads));
            }
            // Si le moteur d'analyse tourne, redémarrer avec la nouvelle source
            if self.analysis_engine.is_running() {
                self.analysis_engine.stop();
            }
            self.analysis_info = None;
            if self.analysis_active {
                if !self.start_analysis_engine() {
                    self.analysis_active = false;
                } else {
                    self.refresh_analysis();
                }
            }
            self.save_config();
        }

    }

    fn show_piece_picker_window(&mut self, ctx: &Context) {
        let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0));
        let preview_pieces: &[(Color, Role)] = &[
            (Color::White, Role::King),
            (Color::White, Role::Queen),
            (Color::White, Role::Rook),
            (Color::Black, Role::King),
            (Color::Black, Role::Queen),
            (Color::Black, Role::Rook),
        ];

        let mut new_idx: Option<usize> = None;
        let mut close = false;

        egui::Window::new("Pièces")
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_min_width(340.0);

                for (i, set) in self.piece_sets.iter().enumerate() {
                    let is_current = i == self.piece_set_idx;

                    let frame = egui::Frame::none()
                        .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                        .rounding(egui::Rounding::same(6.0))
                        .stroke(if is_current {
                            egui::Stroke::new(2.0, Color32::from_rgb(80, 200, 120))
                        } else {
                            egui::Stroke::new(1.0, Color32::from_gray(60))
                        })
                        .fill(if is_current {
                            Color32::from_rgb(20, 50, 30)
                        } else {
                            Color32::from_gray(30)
                        });

                    let response = frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_min_width(320.0);
                            ui.add_sized(
                                [90.0, 40.0],
                                egui::Label::new(
                                    RichText::new(&set.name)
                                        .size(13.0)
                                        .color(if is_current {
                                            Color32::from_rgb(80, 200, 120)
                                        } else {
                                            Color32::LIGHT_GRAY
                                        }),
                                ),
                            );

                            let piece_size = egui::Vec2::splat(36.0);
                            for (color, role) in preview_pieces {
                                if let Some(tex) = set.textures.get(&(*color, *role)) {
                                    let bg = if *color == Color::White {
                                        Color32::from_gray(160)
                                    } else {
                                        Color32::from_gray(65)
                                    };
                                    let (rect, _) = ui.allocate_exact_size(piece_size, egui::Sense::hover());
                                    ui.painter().rect_filled(rect, 2.0, bg);
                                    ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
                                }
                            }
                        });
                    });

                    if response.response.interact(egui::Sense::click()).clicked() {
                        new_idx = Some(i);
                        close = true;
                    }

                    ui.add_space(4.0);
                }

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let pad = ((ui.available_width() - 100.0) / 2.0).max(0.0);
                    ui.add_space(pad);
                    if ui.button(RichText::new("Fermer").size(14.0)).clicked() {
                        close = true;
                    }
                });
            });

        if let Some(i) = new_idx {
            self.piece_set_idx = i;
            let mut cfg = Config::load();
            cfg.piece_set = self.piece_sets[i].name.clone();
            cfg.save();
        }
        if close {
            self.show_piece_picker = false;
        }
    }
}

impl eframe::App for RustyChessApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll_engine();
        self.poll_analysis();

        if self.state == GameState::EngineTurn || self.analysis_active {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }

        // ── Insets système Android (status bar haut, nav bar bas) ────────────
        let (inset_top, inset_bottom) = crate::android_system_insets(
            ctx.pixels_per_point(),
            ctx.screen_rect().height(),
        );
        if inset_top > 0.0 {
            egui::TopBottomPanel::top("sys_inset_top")
                .exact_height(inset_top)
                .frame(egui::Frame::none().fill(Color32::BLACK))
                .show(ctx, |_| {});
        }
        if inset_bottom > 0.0 {
            egui::TopBottomPanel::bottom("sys_inset_bottom")
                .exact_height(inset_bottom)
                .frame(egui::Frame::none().fill(Color32::BLACK))
                .show(ctx, |_| {});
        }

        // Panneau d'analyse fixé en bas de la fenêtre (toujours visible hors paramètres)
        if !self.show_settings {
            egui::TopBottomPanel::bottom("analysis_bar")
                .frame(egui::Frame::none()
                    .fill(Color32::from_gray(28))
                    .inner_margin(egui::Margin::symmetric(10.0, 8.0)))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        // 🔍 Bouton toggle analyse (toujours à gauche)
                        let has_analysis = self.analysis_source != AnalysisSource::None;
                        let lens_color = if self.analysis_active {
                            Color32::from_rgb(80, 200, 120)
                        } else {
                            Color32::GRAY
                        };
                        if ui.add_enabled(
                                has_analysis,
                                egui::Button::new(RichText::new("🔍").size(16.0).color(lens_color))
                                    .min_size(egui::Vec2::new(28.0, 28.0)),
                            )
                            .on_hover_text(if has_analysis {
                                "Activer / désactiver l'analyse"
                            } else {
                                "Configurez un moteur d'analyse dans ⚙ Paramètres"
                            })
                            .clicked()
                        {
                            self.toggle_analysis();
                        }

                        // Sélecteur de camp analysé (clic = camp suivant)
                        if has_analysis {
                            if ui.add(
                                    egui::Button::new(
                                        RichText::new(self.analysis_side.label()).size(12.0),
                                    )
                                    .min_size(egui::Vec2::new(0.0, 28.0)),
                                )
                                .on_hover_text("Camp analysé : Blancs → Noirs → Les deux")
                                .clicked()
                            {
                                self.set_analysis_side(self.analysis_side.next());
                            }
                        }

                        // Résultat d'analyse (uniquement si active)
                        if self.analysis_active {
                            if !self.analysis_side.includes(self.position.turn()) {
                                ui.separator();
                                ui.label(
                                    RichText::new(format!(
                                        "En attente ({} seulement)",
                                        self.analysis_side.label()
                                    ))
                                    .color(Color32::GRAY)
                                    .size(12.0),
                                );
                            } else if let Some(ref info) = self.analysis_info {
                                let eval_txt = eval_text(info, self.position.turn());
                                let pv_short = pv_preview(&info.pv, 8);
                                ui.separator();
                                ui.label(
                                    RichText::new(&eval_txt)
                                        .color(eval_color(info, self.position.turn()))
                                        .size(15.0)
                                        .strong(),
                                );
                                ui.separator();
                                ui.label(
                                    RichText::new(format!("d{}", info.depth))
                                        .color(Color32::GRAY)
                                        .size(12.0),
                                );
                                if !pv_short.is_empty() {
                                    ui.separator();
                                    ui.label(
                                        RichText::new(pv_short)
                                            .color(Color32::from_gray(170))
                                            .size(12.0),
                                    );
                                }
                            } else {
                                ui.separator();
                                ui.label(
                                    RichText::new("Analyse en cours…")
                                        .color(Color32::GRAY)
                                        .size(12.0),
                                );
                            }
                        }
                    });
                });
        }

        // ── Fenêtre de sélection de set de pièces ────────────────────────────
        if self.show_piece_picker {
            self.show_piece_picker_window(ctx);
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.show_settings {
                egui::ScrollArea::vertical()
                    .id_salt("settings_scroll")
                    .show(ui, |ui| {
                        self.show_settings_view(ctx, ui);
                    });
            } else {
                self.show_game_view(ui);
            }
        });
    }
}

// ── Utilitaires ───────────────────────────────────────────────────────────────

fn position_to_fen(pos: &Chess) -> String {
    use shakmaty::fen::Fen;
    format!("{}", Fen::from_position(pos.clone(), shakmaty::EnPassantMode::Legal))
}

fn move_to_uci(mv: &Move) -> String {
    match mv {
        Move::Normal { from, to, promotion, .. } => {
            let promo = promotion.map_or(String::new(), |r| role_char(r).to_string());
            format!("{}{}{}", sq(from), sq(to), promo)
        }
        Move::Castle { king, rook } => {
            let to = if rook.file() > king.file() {
                Square::from_coords(shakmaty::File::G, king.rank())
            } else {
                Square::from_coords(shakmaty::File::C, king.rank())
            };
            format!("{}{}", sq(king), sq(&to))
        }
        Move::EnPassant { from, to } => format!("{}{}", sq(from), sq(to)),
        Move::Put { to, .. } => format!("@{}", sq(to)),
    }
}

fn sq(s: &Square) -> String {
    let file = (b'a' + s.file() as u8) as char;
    let rank = s.rank() as u8 + 1;
    format!("{}{}", file, rank)
}

fn role_char(role: Role) -> char {
    match role {
        Role::Queen  => 'q',
        Role::Rook   => 'r',
        Role::Bishop => 'b',
        Role::Knight => 'n',
        _ => '?',
    }
}

/// Convertit un coup (from, to) en Notation Algébrique Figurine.
/// Utilise la position AVANT le coup pour résoudre le coup légal et générer le SAN,
/// puis remplace les lettres de pièces par les symboles unicode (♔♕♖♗♘ / ♚♛♜♝♞).
fn move_to_fan(pos: &Chess, from: Square, to: Square) -> String {
    use shakmaty::san::SanPlus;
    let legal = pos.legal_moves();
    let mv = legal.iter().find(|m| {
        m.from() == Some(from)
            && m.to() == to
            && m.promotion().map_or(true, |r| r == Role::Queen)
    });
    let Some(mv) = mv else {
        return sq(&from) + &sq(&to); // fallback UCI
    };
    let color = pos.turn();
    let san = SanPlus::from_move(pos.clone(), mv).to_string();
    if color == Color::White {
        san.replace('K', "♔").replace('Q', "♕").replace('R', "♖").replace('B', "♗").replace('N', "♘")
    } else {
        san.replace('K', "♚").replace('Q', "♛").replace('R', "♜").replace('B', "♝").replace('N', "♞")
    }
}

fn free_mode_status(turn: Color) -> String {
    match turn {
        Color::White => "Mode analyse libre — Blancs à jouer.".to_string(),
        Color::Black => "Mode analyse libre — Noirs à jouer.".to_string(),
    }
}

fn outcome_message(outcome: Option<&shakmaty::Outcome>) -> String {
    match outcome {
        Some(shakmaty::Outcome::Decisive { winner: Color::White }) => "Les Blancs gagnent ! ♔".to_string(),
        Some(shakmaty::Outcome::Decisive { winner: Color::Black }) => "Les Noirs gagnent ! ♚".to_string(),
        Some(shakmaty::Outcome::Draw)                              => "Nulle !".to_string(),
        None => String::new(),
    }
}

// ── Affichage de l'évaluation ─────────────────────────────────────────────────

/// Formate le score en centipions ou mat, du point de vue des Blancs.
fn eval_text(info: &AnalysisInfo, side_to_move: Color) -> String {
    let sign = if side_to_move == Color::Black { -1 } else { 1 };

    if let Some(mate) = info.score_mate {
        let m = mate * sign;
        if m > 0 { format!("♔ Mat en {}", m) }
        else      { format!("♚ Mat en {}", m.abs()) }
    } else if let Some(cp) = info.score_cp {
        let val = cp * sign;
        if val > 0 { format!("+{:.2}", val as f32 / 100.0) }
        else        { format!("{:.2}",  val as f32 / 100.0) }
    } else {
        "…".to_string()
    }
}

/// Couleur de l'évaluation : vert si avantage blanc, rouge si avantage noir.
fn eval_color(info: &AnalysisInfo, side_to_move: Color) -> Color32 {
    let sign = if side_to_move == Color::Black { -1i32 } else { 1 };
    let positive = info.score_mate.map(|m| m * sign > 0)
        .or_else(|| info.score_cp.map(|cp| cp * sign > 0))
        .unwrap_or(false);
    if positive { Color32::from_rgb(80, 200, 120) }
    else        { Color32::from_rgb(220, 80, 60) }
}

/// Extrait les tokens de coups d'un texte PGN (ignore en-têtes, commentaires, variations).
fn pgn_move_tokens(pgn: &str) -> Vec<String> {
    let move_text: String = pgn.lines()
        .filter(|l| !l.trim().starts_with('['))
        .collect::<Vec<_>>()
        .join(" ");
    let mut clean        = String::new();
    let mut brace_depth  = 0usize;
    let mut paren_depth  = 0usize;
    let mut in_semicolon = false;
    for c in move_text.chars() {
        if c == '\n' { in_semicolon = false; clean.push(' '); continue; }
        if in_semicolon { continue; }
        match c {
            ';' => { in_semicolon = true; }
            '{' => { brace_depth += 1; }
            '}' => { brace_depth = brace_depth.saturating_sub(1); }
            '(' => { paren_depth += 1; }
            ')' => { paren_depth = paren_depth.saturating_sub(1); }
            _ if brace_depth == 0 && paren_depth == 0 => { clean.push(c); }
            _ => {}
        }
    }
    clean.split_whitespace()
        .filter(|t| {
            !t.chars().all(|c| c.is_ascii_digit() || c == '.')
            && !matches!(*t, "*" | "1-0" | "0-1" | "1/2-1/2")
            && !t.starts_with('$')
        })
        .map(|t| t.trim_end_matches(|c: char| matches!(c, '!' | '?' | '+' | '#')).to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// Résumé lisible des N premiers coups de la variante principale.
fn pv_preview(pv: &[String], max_moves: usize) -> String {
    pv.iter()
        .take(max_moves)
        .cloned()
        .collect::<Vec<_>>()
        .join(" ")
}
