// Sur desktop : Stockfish est embarqué dans le binaire et extrait à l'exécution.
// Sur Android : il est packagé comme libstockfish.so dans les libs natives de l'APK
//               (seul répertoire exécutable sur Android 10+ à cause de SELinux/W^X).
#[cfg(not(target_os = "android"))]
static STOCKFISH_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stockfish"));

// Shuffle (moteur de Hydra64) : même mécanisme que Stockfish (libshuffle.so sur Android).
#[cfg(not(target_os = "android"))]
static SHUFFLE_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shuffle"));

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::network::NetworkModule;

// ── Chemin de données Android (initialisé depuis android_main) ───────────────

#[cfg(target_os = "android")]
static ANDROID_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
pub fn set_android_data_dir(path: PathBuf) {
    let _ = ANDROID_DATA_DIR.set(path);
}

/// Retourne le répertoire de données de l'app Android (pour la config et Stockfish).
#[cfg(target_os = "android")]
pub fn android_data_dir() -> Option<PathBuf> {
    ANDROID_DATA_DIR.get().cloned()
}

#[cfg(not(target_os = "android"))]
pub fn android_data_dir() -> Option<PathBuf> {
    None
}

// ── Extraction du binaire Stockfish local ────────────────────────────────────

fn stockfish_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        ANDROID_DATA_DIR
            .get()
            .cloned()
            .unwrap_or_else(|| PathBuf::from("/data/local/tmp"))
            .join("rustychess")
    }
    #[cfg(not(target_os = "android"))]
    {
        std::env::temp_dir().join("rustychess")
    }
}

/// Moteurs embarqués dans l'application.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BundledEngine {
    Stockfish,
    Shuffle,
}

impl BundledEngine {
    /// Nom du fichier : binaire extrait (desktop) et libNOM.so (Android).
    fn file_name(self) -> &'static str {
        match self {
            BundledEngine::Stockfish => "stockfish",
            BundledEngine::Shuffle   => "shuffle",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BundledEngine::Stockfish => "Stockfish (local)",
            BundledEngine::Shuffle   => "Shuffle",
        }
    }

    #[cfg(not(target_os = "android"))]
    fn bytes(self) -> &'static [u8] {
        match self {
            BundledEngine::Stockfish => STOCKFISH_BIN,
            BundledEngine::Shuffle   => SHUFFLE_BIN,
        }
    }
}

fn extract_stockfish() -> Result<PathBuf, String> {
    extract_engine(BundledEngine::Stockfish)
}

fn extract_engine(which: BundledEngine) -> Result<PathBuf, String> {
    #[cfg(target_os = "android")]
    {
        // Sur Android, les moteurs sont packagés comme libNOM.so dans les libs
        // natives de l'APK. On retrouve le répertoire via /proc/self/maps.
        let lib = format!("lib{}.so", which.file_name());
        return native_lib_path(&lib)
            .ok_or_else(|| format!("{lib} introuvable dans les libs natives de l'APK"));
    }

    #[cfg(not(target_os = "android"))]
    {
        let dir = stockfish_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Impossible de créer {}: {}", dir.display(), e))?;

        let path = dir.join(which.file_name());
        let bin  = which.bytes();

        let needs_write = std::fs::read(&path)
            .map(|existing| existing != bin)
            .unwrap_or(true);

        if needs_write {
            std::fs::write(&path, bin)
                .map_err(|e| format!("Écriture {} échouée : {}", which.file_name(), e))?;

            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&path)
                .map_err(|e| e.to_string())?
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&path, perms)
                .map_err(|e| format!("chmod {} échoué : {}", which.file_name(), e))?;
        }

        Ok(path)
    }
}

/// Trouve `lib` (ex. libstockfish.so) dans le répertoire des libs natives de
/// l'APK en lisant les mappings mémoire du processus courant.
#[cfg(target_os = "android")]
fn native_lib_path(lib: &str) -> Option<PathBuf> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    for line in maps.lines() {
        // Chercher une lib connue pour déduire le répertoire
        if line.contains("librustychess.so") || line.contains("libmain.so") {
            if let Some(path) = line.split_whitespace().last() {
                if path.starts_with('/') {
                    if let Some(dir) = PathBuf::from(path).parent() {
                        let sf = dir.join(lib);
                        if sf.exists() {
                            return Some(sf);
                        }
                    }
                }
            }
        }
    }
    None
}

// ── Moteur ────────────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Mutex<EngineInner>>,
}

struct EngineInner {
    child:         Option<Child>,
    stdin_writer:  Option<Box<dyn Write + Send>>,
    // Maintenu ouvert pour que le BufReader côté lecture reste valide.
    _tcp_stream:   Option<TcpStream>,
    pub best_move: Option<String>,
    pub error:     Option<String>,
    pub running:   bool,
    pub source:    String, // description affichée à l'utilisateur
}

impl Engine {
    pub fn new() -> Self {
        Engine {
            inner: Arc::new(Mutex::new(EngineInner {
                child:        None,
                stdin_writer: None,
                _tcp_stream:  None,
                best_move:    None,
                error:        None,
                running:      false,
                source:       String::new(),
            })),
        }
    }

    // ── Démarrage Stockfish local ─────────────────────────────────────────────

    pub fn start_local(&self, options: &[String]) -> bool {
        self.start_bundled(BundledEngine::Stockfish, options)
    }

    /// Lance un moteur embarqué (Stockfish ou Shuffle) en sous-processus UCI.
    pub fn start_bundled(&self, which: BundledEngine, options: &[String]) -> bool {
        let sf_path = match extract_engine(which) {
            Ok(p) => p,
            Err(e) => {
                self.inner.lock().unwrap().error = Some(e);
                return false;
            }
        };

        match Command::new(&sf_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Err(e) => {
                self.inner.lock().unwrap().error = Some(format!(
                    "Lancement {} échoué : {}", which.label(), e
                ));
                false
            }
            Ok(mut child) => {
                let stdout = child.stdout.take().unwrap();
                let stdin  = child.stdin.take().unwrap();
                self.spawn_reader(BufReader::new(stdout));
                {
                    let mut g = self.inner.lock().unwrap();
                    g.stdin_writer = Some(Box::new(stdin));
                    g.child        = Some(child);
                    g.running      = true;
                    g.error        = None;
                    g.source       = which.label().to_string();
                }
                self.init_uci(options);
                true
            }
        }
    }

    // ── Démarrage moteur réseau UCI via TCP ───────────────────────────────────

    pub fn start_network(&self, module: &NetworkModule) -> bool {
        let addr = module.addr();

        let stream = match TcpStream::connect_timeout(
            &addr.parse().unwrap_or_else(|_| "0.0.0.0:0".parse().unwrap()),
            Duration::from_secs(5),
        )
        .or_else(|_| TcpStream::connect(&addr))
        {
            Ok(s) => s,
            Err(e) => {
                self.inner.lock().unwrap().error = Some(format!(
                    "Connexion à {} échouée : {}", addr, e
                ));
                return false;
            }
        };

        let reader_stream = match stream.try_clone() {
            Ok(s) => s,
            Err(e) => {
                self.inner.lock().unwrap().error = Some(format!(
                    "Clone du stream TCP échoué : {}", e
                ));
                return false;
            }
        };

        self.spawn_reader(BufReader::new(reader_stream));

        {
            let write_stream = match stream.try_clone() {
                Ok(s) => s,
                Err(e) => {
                    self.inner.lock().unwrap().error = Some(e.to_string());
                    return false;
                }
            };
            let mut g = self.inner.lock().unwrap();
            g.stdin_writer = Some(Box::new(write_stream));
            g._tcp_stream  = Some(stream);
            g.running      = true;
            g.error        = None;
            g.source       = format!("{} ({})", module.name, addr);
        }
        self.init_uci(&module.uci_options());
        true
    }

    // ── Arrêt ─────────────────────────────────────────────────────────────────

    pub fn stop(&self) {
        self.send("quit");
        let mut g = self.inner.lock().unwrap();
        g.stdin_writer = None;
        g._tcp_stream  = None;
        if let Some(mut child) = g.child.take() {
            let _ = child.kill();
        }
        g.running = false;
    }

    // ── Recherche UCI ─────────────────────────────────────────────────────────

    pub fn search(&self, fen: &str, movetime_ms: u64) {
        self.send(&format!("position fen {}", fen));
        self.send(&format!("go movetime {}", movetime_ms));
    }

    pub fn stop_search(&self) {
        self.send("stop");
    }

    // ── Accesseurs ────────────────────────────────────────────────────────────

    pub fn take_best_move(&self) -> Option<String> {
        self.inner.lock().unwrap().best_move.take()
    }

    pub fn is_running(&self) -> bool {
        self.inner.lock().unwrap().running
    }

    pub fn error(&self) -> Option<String> {
        self.inner.lock().unwrap().error.clone()
    }

    pub fn source_label(&self) -> String {
        self.inner.lock().unwrap().source.clone()
    }

    // ── Internes ─────────────────────────────────────────────────────────────

    fn init_uci(&self, options: &[String]) {
        self.send("uci");
        for opt in options {
            self.send(opt);
        }
        self.send("isready");
    }

    fn send(&self, cmd: &str) {
        let mut g = self.inner.lock().unwrap();
        if let Some(ref mut w) = g.stdin_writer {
            let _ = writeln!(w, "{}", cmd);
            let _ = w.flush();
        }
    }

    /// Lance un thread qui lit les lignes UCI et extrait `bestmove`.
    fn spawn_reader<R: BufRead + Send + 'static>(&self, reader: R) {
        let inner_arc = Arc::clone(&self.inner);
        thread::spawn(move || {
            for line in reader.lines().map_while(Result::ok) {
                if line.starts_with("bestmove") {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if let Some(&mv) = parts.get(1) {
                        // "(none)" (Stockfish) / "0000" (Shuffle) : aucun coup légal
                        if mv != "(none)" && mv != "0000" {
                            inner_arc.lock().unwrap().best_move = Some(mv.to_string());
                        }
                    }
                }
            }
            // Connexion fermée → marquer le moteur comme arrêté
            inner_arc.lock().unwrap().running = false;
        });
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if self.is_running() {
            self.stop();
        }
    }
}

// ── Moteur d'analyse ──────────────────────────────────────────────────────────

/// Dernière ligne `info` reçue du moteur UCI.
#[derive(Clone, Default, Debug)]
pub struct AnalysisInfo {
    pub depth:      u32,
    /// Évaluation en centipions du point de vue des Blancs.
    pub score_cp:   Option<i32>,
    /// Mat en N coups (positif = gagne, négatif = perd) du point de vue des Blancs.
    pub score_mate: Option<i32>,
    /// Premier coup de la variante principale.
    pub best_move:  Option<String>,
    /// Variante principale complète (notation UCI).
    pub pv:         Vec<String>,
    /// `true` si l'info a été mise à jour depuis le dernier `take_info()`.
    pub fresh:      bool,
}

#[derive(Clone)]
pub struct AnalysisEngine {
    inner: Arc<Mutex<AnalysisInner>>,
}

struct AnalysisInner {
    child:        Option<Child>,
    stdin_writer: Option<Box<dyn Write + Send>>,
    _tcp_stream:  Option<TcpStream>,
    pub info:     AnalysisInfo,
    pub running:  bool,
    pub error:    Option<String>,
    pub source:   String,
    /// `true` si le moteur est en train de calculer (`go infinite` actif).
    pub analyzing: bool,
}

impl AnalysisEngine {
    pub fn new() -> Self {
        AnalysisEngine {
            inner: Arc::new(Mutex::new(AnalysisInner {
                child:        None,
                stdin_writer: None,
                _tcp_stream:  None,
                info:         AnalysisInfo::default(),
                running:      false,
                error:        None,
                source:       String::new(),
                analyzing:    false,
            })),
        }
    }

    pub fn start_local(&self, options: &[String]) -> bool {
        let sf_path = match extract_stockfish() {
            Ok(p) => p,
            Err(e) => { self.inner.lock().unwrap().error = Some(e); return false; }
        };
        match Command::new(&sf_path)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
        {
            Err(e) => {
                self.inner.lock().unwrap().error = Some(format!("Lancement moteur d'analyse : {}", e));
                false
            }
            Ok(mut child) => {
                let stdout = child.stdout.take().unwrap();
                let stdin  = child.stdin.take().unwrap();
                self.spawn_reader(BufReader::new(stdout));
                let mut g = self.inner.lock().unwrap();
                g.stdin_writer = Some(Box::new(stdin));
                g.child        = Some(child);
                g.running      = true;
                g.error        = None;
                g.source       = "Stockfish (local)".into();
                drop(g);
                self.send("uci");
                for opt in options { self.send(opt); }
                self.send("isready");
                true
            }
        }
    }

    pub fn start_network(&self, module: &NetworkModule) -> bool {
        let addr = module.addr();
        let addr_parsed: std::net::SocketAddr = match addr.parse() {
            Ok(a) => a,
            Err(_) => {
                self.inner.lock().unwrap().error = Some(format!("Adresse invalide : {}", addr));
                return false;
            }
        };
        let stream = match TcpStream::connect_timeout(&addr_parsed, Duration::from_secs(5))
            .or_else(|_| TcpStream::connect(&addr))
        {
            Ok(s) => s,
            Err(e) => {
                self.inner.lock().unwrap().error = Some(format!("Connexion {} échouée : {}", addr, e));
                return false;
            }
        };
        let reader_stream = stream.try_clone().unwrap();
        self.spawn_reader(BufReader::new(reader_stream));
        let write_stream = stream.try_clone().unwrap();
        {
            let mut g = self.inner.lock().unwrap();
            g.stdin_writer = Some(Box::new(write_stream));
            g._tcp_stream  = Some(stream);
            g.running      = true;
            g.error        = None;
            g.source       = format!("{} ({})", module.name, addr);
        }
        self.send("uci");
        for opt in &module.uci_options() { self.send(opt); }
        self.send("isready");
        true
    }

    /// Arrête le calcul en cours et commence à analyser la position FEN donnée.
    pub fn analyze(&self, fen: &str) {
        self.send("stop");
        self.send(&format!("position fen {}", fen));
        self.send("go infinite");
        let mut g = self.inner.lock().unwrap();
        g.analyzing = true;
        g.info = AnalysisInfo::default(); // repart de zéro pour la nouvelle position
    }

    /// Arrête l'analyse sans quitter le moteur.
    pub fn stop_analyze(&self) {
        self.send("stop");
        self.inner.lock().unwrap().analyzing = false;
    }

    /// Quitte le moteur.
    pub fn stop(&self) {
        self.send("stop");
        self.send("quit");
        let mut g = self.inner.lock().unwrap();
        g.stdin_writer = None;
        g._tcp_stream  = None;
        if let Some(mut c) = g.child.take() { let _ = c.kill(); }
        g.running   = false;
        g.analyzing = false;
    }

    /// Retourne les dernières infos si elles ont été mises à jour, sinon `None`.
    pub fn take_info(&self) -> Option<AnalysisInfo> {
        let mut g = self.inner.lock().unwrap();
        if g.info.fresh {
            g.info.fresh = false;
            Some(g.info.clone())
        } else {
            None
        }
    }

    pub fn is_running(&self)   -> bool          { self.inner.lock().unwrap().running }
    pub fn is_analyzing(&self) -> bool          { self.inner.lock().unwrap().analyzing }
    pub fn error(&self)        -> Option<String>{ self.inner.lock().unwrap().error.clone() }
    pub fn source_label(&self) -> String        { self.inner.lock().unwrap().source.clone() }

    fn send(&self, cmd: &str) {
        let mut g = self.inner.lock().unwrap();
        if let Some(ref mut w) = g.stdin_writer {
            let _ = writeln!(w, "{}", cmd);
            let _ = w.flush();
        }
    }

    fn spawn_reader<R: BufRead + Send + 'static>(&self, reader: R) {
        let inner_arc = Arc::clone(&self.inner);
        thread::spawn(move || {
            for line in reader.lines().map_while(Result::ok) {
                if line.starts_with("info ") {
                    if let Some(info) = parse_info(&line) {
                        let mut g = inner_arc.lock().unwrap();
                        g.info       = info;
                        g.info.fresh = true;
                    }
                }
                // `bestmove` arrive après `stop` — on ignore pour l'analyse
            }
            inner_arc.lock().unwrap().running = false;
        });
    }
}

impl Drop for AnalysisEngine {
    fn drop(&mut self) {
        if self.is_running() { self.stop(); }
    }
}

// ── Parser de ligne `info` UCI ────────────────────────────────────────────────

/// Extrait depth, score et variante d'une ligne `info` UCI.
/// Ne traite que les lignes avec `multipv 1` (ou sans `multipv`).
fn parse_info(line: &str) -> Option<AnalysisInfo> {
    let tokens: Vec<&str> = line.split_whitespace().collect();

    // Ignorer les lignes multipv > 1
    if let Some(pos) = tokens.iter().position(|&t| t == "multipv") {
        if tokens.get(pos + 1).and_then(|v| v.parse::<u32>().ok()).unwrap_or(1) > 1 {
            return None;
        }
    }

    let mut depth      = 0u32;
    let mut score_cp   = None::<i32>;
    let mut score_mate = None::<i32>;
    let mut pv         = vec![];
    let mut i          = 0;

    while i < tokens.len() {
        match tokens[i] {
            "depth" => {
                depth = tokens.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(0);
                i += 2;
            }
            "score" => {
                match tokens.get(i + 1).copied() {
                    Some("cp")   => { score_cp   = tokens.get(i + 2).and_then(|v| v.parse().ok()); i += 3; }
                    Some("mate") => { score_mate = tokens.get(i + 2).and_then(|v| v.parse().ok()); i += 3; }
                    _ => { i += 1; }
                }
            }
            "pv" => {
                pv = tokens[i + 1..].iter().map(|s| s.to_string()).collect();
                break;
            }
            _ => { i += 1; }
        }
    }

    if depth == 0 || pv.is_empty() { return None; }

    Some(AnalysisInfo {
        depth,
        score_cp,
        score_mate,
        best_move: pv.first().cloned(),
        pv,
        fresh: true,
    })
}
