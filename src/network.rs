use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

// ── Niveau de force ───────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum StrengthLevel {
    Debutant,    // Skill Level 2
    Occasionnel, // Skill Level 8
    Club,        // Skill Level 15
    Maximum,     // Skill Level 20, pas de limitation
}

impl StrengthLevel {
    pub const ALL: &'static [StrengthLevel] = &[
        StrengthLevel::Debutant,
        StrengthLevel::Occasionnel,
        StrengthLevel::Club,
        StrengthLevel::Maximum,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StrengthLevel::Debutant    => "Débutant",
            StrengthLevel::Occasionnel => "Occasionnel",
            StrengthLevel::Club        => "Club",
            StrengthLevel::Maximum     => "Maximum",
        }
    }

    pub fn skill_level(self) -> u8 {
        match self {
            StrengthLevel::Debutant    => 2,
            StrengthLevel::Occasionnel => 8,
            StrengthLevel::Club        => 15,
            StrengthLevel::Maximum     => 20,
        }
    }
}

impl Default for StrengthLevel {
    fn default() -> Self { StrengthLevel::Maximum }
}

// ── Module réseau ─────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetworkModule {
    pub name:     String,
    pub ip:       String,
    pub port:     u16,
    #[serde(default)]
    pub strength: StrengthLevel,
    #[serde(default = "default_threads")]
    pub threads:  u8,
}

pub fn default_threads() -> u8 { 2 }

impl NetworkModule {
    pub fn addr(&self) -> String {
        format!("{}:{}", self.ip, self.port)
    }

    /// Validation des champs de connexion uniquement (force/threads ont des défauts).
    pub fn validate(name: &str, ip: &str, port_str: &str) -> Result<Self, String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("Le nom du module est requis.".into());
        }
        let ip = ip.trim().to_string();
        if ip.is_empty() {
            return Err("L'adresse IP est requise.".into());
        }
        if ip.contains(' ') {
            return Err("L'adresse IP ne doit pas contenir d'espaces.".into());
        }
        let port: u16 = port_str
            .trim()
            .parse()
            .map_err(|_| "Le port doit être un entier entre 1 et 65535.".to_string())?;
        if port == 0 {
            return Err("Le port doit être supérieur à 0.".into());
        }
        Ok(NetworkModule {
            name,
            ip,
            port,
            strength: StrengthLevel::default(),
            threads:  default_threads(),
        })
    }

    /// Commandes UCI à envoyer après `uci` et avant `isready`.
    pub fn uci_options(&self) -> Vec<String> {
        let mut opts = Vec::new();
        opts.push(format!("setoption name Threads value {}", self.threads));
        opts.push(format!(
            "setoption name Skill Level value {}",
            self.strength.skill_level()
        ));
        if self.strength != StrengthLevel::Maximum {
            opts.push("setoption name UCI_LimitStrength value true".into());
        }
        opts
    }
}

// ── Source du moteur de partie ────────────────────────────────────────────────

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, Default)]
pub enum EngineSource {
    None,
    #[default]
    Local,
    /// Shuffle (moteur de Hydra64) : joue presque au hasard. Adversaire uniquement,
    /// jamais proposé pour l'analyse.
    Shuffle,
    Network(NetworkModule),
}

impl EngineSource {
    pub fn label(&self) -> String {
        match self {
            EngineSource::None       => "Aucun (analyse libre)".to_string(),
            EngineSource::Local      => "Stockfish (local)".to_string(),
            EngineSource::Shuffle    => "Shuffle".to_string(),
            EngineSource::Network(m) => format!("{} ({})", m.name, m.addr()),
        }
    }
}

// ── Style de Shuffle ──────────────────────────────────────────────────────────

/// Option UCI `Style` de Shuffle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum ShuffleStyle {
    /// Au hasard, mais attiré par les captures, les échecs, la promotion et le mat en un.
    #[default]
    Silly,
    /// Tous les coups légaux avec la même probabilité.
    Random,
}

impl ShuffleStyle {
    pub const ALL: [ShuffleStyle; 2] = [ShuffleStyle::Silly, ShuffleStyle::Random];

    pub fn label(self) -> &'static str {
        match self {
            ShuffleStyle::Silly  => "Farfelu",
            ShuffleStyle::Random => "Aléatoire",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ShuffleStyle::Silly  => "Au hasard, mais attiré par les captures, les échecs et le mat en un.",
            ShuffleStyle::Random => "Tous les coups légaux ont la même chance.",
        }
    }

    pub fn uci_options(self) -> Vec<String> {
        let v = match self { ShuffleStyle::Silly => "Silly", ShuffleStyle::Random => "Random" };
        vec![format!("setoption name Style value {v}")]
    }
}

// ── Source du moteur d'analyse ────────────────────────────────────────────────

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, Default)]
pub enum AnalysisSource {
    #[default]
    None,
    Local,
    Network(NetworkModule),
}

impl AnalysisSource {
    pub fn label(&self) -> &str {
        match self {
            AnalysisSource::None         => "Désactivé",
            AnalysisSource::Local        => "Stockfish (local)",
            AnalysisSource::Network(m)   => &m.name,
        }
    }
}

// ── Camp analysé ──────────────────────────────────────────────────────────────

/// Camp(s) pour lequel le moteur d'analyse calcule : il n'analyse que les
/// positions où c'est au camp sélectionné de jouer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum AnalysisSide {
    White,
    Black,
    #[default]
    Both,
}

impl AnalysisSide {
    pub const ALL: [AnalysisSide; 3] = [AnalysisSide::White, AnalysisSide::Black, AnalysisSide::Both];

    pub fn label(self) -> &'static str {
        match self {
            AnalysisSide::White => "Blancs",
            AnalysisSide::Black => "Noirs",
            AnalysisSide::Both  => "Les deux",
        }
    }

    /// Camp suivant (pour le bouton cyclique de la barre d'analyse).
    pub fn next(self) -> Self {
        match self {
            AnalysisSide::White => AnalysisSide::Black,
            AnalysisSide::Black => AnalysisSide::Both,
            AnalysisSide::Both  => AnalysisSide::White,
        }
    }

    pub fn includes(self, color: shakmaty::Color) -> bool {
        match self {
            AnalysisSide::White => color == shakmaty::Color::White,
            AnalysisSide::Black => color == shakmaty::Color::Black,
            AnalysisSide::Both  => true,
        }
    }
}

// ── Persistance (config.json) ─────────────────────────────────────────────────

/// Options UCI pour le moteur local (sans threads, uniquement la force).
pub fn local_uci_options(strength: StrengthLevel) -> Vec<String> {
    let mut opts = vec![
        format!("setoption name Skill Level value {}", strength.skill_level()),
    ];
    if strength != StrengthLevel::Maximum {
        opts.push("setoption name UCI_LimitStrength value true".into());
    }
    opts
}

#[derive(Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub modules:                 Vec<NetworkModule>,
    #[serde(default)]
    pub engine_source:           EngineSource,
    #[serde(default)]
    pub analysis_source:         AnalysisSource,
    #[serde(default)]
    pub local_strength:          StrengthLevel,
    #[serde(default)]
    pub analysis_local_strength: StrengthLevel,
    /// Paramètres d'analyse mémorisés par nom de module (strength, threads).
    #[serde(default)]
    pub analysis_module_params:  HashMap<String, (StrengthLevel, u8)>,
    #[serde(default)]
    pub analysis_side:           AnalysisSide,
    #[serde(default)]
    pub shuffle_style:           ShuffleStyle,
    #[serde(default = "default_piece_set")]
    pub piece_set:               String,
}

pub fn default_piece_set() -> String {
    "chesscases".to_string()
}

impl Config {
    pub fn load() -> Self {
        let path = config_path();
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = config_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(&path, json);
        }
    }
}

fn config_path() -> std::path::PathBuf {
    #[cfg(target_os = "android")]
    {
        use crate::engine::android_data_dir;
        android_data_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("/data/local/tmp"))
            .join("rustychess")
            .join("config.json")
    }
    #[cfg(not(target_os = "android"))]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        std::path::PathBuf::from(home)
            .join(".config")
            .join("rustychess")
            .join("config.json")
    }
}

// ── Sonde UCI ─────────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub enum ProbeState {
    Pending,
    Ok(NetworkModule),
    Err(String),
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

fn probe_blocking(module: &NetworkModule) -> Result<(), String> {
    let addr = module.addr();
    let addr_parsed: std::net::SocketAddr = addr
        .parse()
        .map_err(|_| format!("Adresse invalide : {}", addr))?;

    let stream = TcpStream::connect_timeout(&addr_parsed, PROBE_TIMEOUT)
        .map_err(|e| format!("Connexion à {} impossible : {}", addr, e))?;
    stream.set_read_timeout(Some(PROBE_TIMEOUT)).map_err(|e| e.to_string())?;

    {
        let mut w = &stream;
        writeln!(w, "uci").map_err(|e| format!("Envoi 'uci' échoué : {}", e))?;
        w.flush().map_err(|e| e.to_string())?;
    }

    let reader = BufReader::new(&stream);
    for line in reader.lines() {
        match line {
            Err(e) => return Err(format!("Lecture UCI échouée : {}", e)),
            Ok(l) if l.starts_with("uciok") => return Ok(()),
            Ok(_) => {}
        }
    }
    Err("Connexion fermée sans réponse 'uciok'.".into())
}

pub fn start_probe(module: NetworkModule) -> Arc<Mutex<ProbeState>> {
    let state = Arc::new(Mutex::new(ProbeState::Pending));
    let state_clone = Arc::clone(&state);
    thread::spawn(move || {
        let result = match probe_blocking(&module) {
            Ok(())   => ProbeState::Ok(module),
            Err(msg) => ProbeState::Err(msg),
        };
        *state_clone.lock().unwrap() = result;
    });
    state
}
