// build.rs — Compile Stockfish pour la cible courante via son Makefile officiel.
//
// La compilation produit un binaire dans OUT_DIR/stockfish (ou stockfish.exe).
// Ce binaire est ensuite embarqué dans le crate via include_bytes! dans engine.rs.
//
// Variables d'environnement utiles :
//   ANDROID_NDK_ROOT — requis pour les cibles Android (ex: $HOME/Android/Sdk/ndk/27.x)
//   STOCKFISH_JOBS   — parallélisme make (défaut: 4)

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir  = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target   = env::var("TARGET").unwrap();
    let host     = env::var("HOST").unwrap();

    let sf_src = manifest.join("stockfish").join("src");

    if !sf_src.exists() {
        panic!(
            "\n\
             ╔══════════════════════════════════════════════════════════════╗\n\
             ║  Sources Stockfish introuvables dans stockfish/src/          ║\n\
             ║  Exécutez :                                                  ║\n\
             ║    git submodule update --init                               ║\n\
             ╚══════════════════════════════════════════════════════════════╝\n"
        );
    }

    // Nom du binaire selon l'OS cible
    let bin_name = if target.contains("windows") { "stockfish.exe" } else { "stockfish" };
    let dst_bin  = out_dir.join(bin_name);

    // Court-circuit : si le binaire est déjà dans OUT_DIR, inutile de relancer make.
    // Cargo relance ce script uniquement si evaluate.h (version NNUE) a changé.
    if dst_bin.exists() {
        // Même en court-circuit, s'assurer que stockfish-android est à jour.
        copy_stockfish_android(&target, &out_dir, &dst_bin);
        return;
    }

    // Paramètres de compilation
    let arch  = target_to_sf_arch(&target);
    let comp  = if target.contains("android") { "ndk" } else { native_comp() };
    let jobs  = env::var("STOCKFISH_JOBS").unwrap_or_else(|_| "4".into());

    // Ajouter le NDK au PATH pour les cibles Android
    let mut path_extra: Option<String> = None;
    if target.contains("android") {
        path_extra = Some(ndk_bin_dir(&host));
    }

    let ndk_prefix = path_extra.as_deref().map(|p| format!("{p}:")).unwrap_or_default();
    let current_path = env::var("PATH").unwrap_or_default();
    let full_path = format!("{ndk_prefix}{current_path}");

    // `make clean` pour s'assurer qu'il n'y a pas de .o d'une architecture précédente.
    // On ignore les erreurs (dossier déjà propre).
    let _ = Command::new("make")
        .current_dir(&sf_src)
        .arg("clean")
        .env("PATH", &full_path)
        .status();

    println!("cargo:warning=Compilation Stockfish : ARCH={arch} COMP={comp} (cible: {target})");

    // Lance `make -j<N> ARCH=... COMP=... build`
    let status = Command::new("make")
        .current_dir(&sf_src)
        .arg(format!("-j{}", jobs))
        .arg(format!("ARCH={}", arch))
        .arg(format!("COMP={}", comp))
        .arg("build")
        .env("PATH", &full_path)
        .status()
        .unwrap_or_else(|e| {
            panic!(
                "Impossible de lancer 'make' : {e}\n\
                 Installez les outils de compilation (build-essential sur Debian/Ubuntu)."
            )
        });

    if !status.success() {
        panic!(
            "La compilation Stockfish a échoué (ARCH={arch}, COMP={comp}).\n\
             Consultez les messages ci-dessus pour le détail de l'erreur."
        );
    }

    // Copier le binaire dans OUT_DIR (hors du répertoire de package),
    // puis supprimer celui de stockfish/src/ pour éviter que Cargo ne détecte
    // une modification du package et ne relance le build script inutilement.
    let src_bin = sf_src.join(bin_name);
    std::fs::copy(&src_bin, &dst_bin).unwrap_or_else(|e| {
        panic!(
            "Impossible de copier {} → {} : {e}",
            src_bin.display(),
            dst_bin.display()
        )
    });
    let _ = std::fs::remove_file(&src_bin); // supprime de l'arbre source

    println!("cargo:warning=Stockfish compilé → {}", dst_bin.display());

    copy_stockfish_android(&target, &out_dir, &dst_bin);

    // Forcer la recompilation uniquement si les sources Stockfish ou ce script changent
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=stockfish/src/evaluate.h"); // version NNUE
    println!("cargo:rerun-if-env-changed=ANDROID_NDK_ROOT");
    println!("cargo:rerun-if-env-changed=STOCKFISH_JOBS");
}

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Copie Stockfish vers un emplacement fixe pour le script build-android.sh.
/// Appelé aussi bien après compilation qu'en court-circuit (binaire déjà présent).
fn copy_stockfish_android(target: &str, out_dir: &PathBuf, src: &PathBuf) {
    if !target.contains("android") { return; }
    // Remonter de OUT_DIR (…/release/build/<crate>-<hash>/out) vers …/release/
    let release_dir = out_dir
        .ancestors()
        .find(|p| p.file_name().map_or(false, |n| n == "release"))
        .map(|p| p.to_owned())
        .unwrap_or_else(|| out_dir.clone());
    let dst = release_dir.join("stockfish-android");
    std::fs::copy(src, &dst)
        .unwrap_or_else(|e| panic!("Impossible de copier stockfish-android : {e}"));
    println!("cargo:warning=stockfish-android → {}", dst.display());
}

/// Architecture Stockfish correspondant à la cible Rust.
fn target_to_sf_arch(target: &str) -> &'static str {
    if target.contains("aarch64") {
        // ARM 64-bit (téléphones Android récents)
        "armv8"
    } else if target.contains("armv7") || target.contains("arm-linux") {
        "armv7-neon"
    } else if target.contains("x86_64") {
        // Émulateur Android ou desktop
        "x86-64-sse41-popcnt"
    } else if target.contains("i686") {
        "x86-32"
    } else {
        "general-64"
    }
}

/// Compilateur natif (desktop).
fn native_comp() -> &'static str {
    if cfg!(target_os = "macos") { "clang" } else { "gcc" }
}

/// Répertoire bin/ du NDK pour la compilation croisée Android.
fn ndk_bin_dir(host: &str) -> String {
    let ndk = env::var("ANDROID_NDK_ROOT")
        .or_else(|_| env::var("NDK_HOME"))
        .unwrap_or_else(|_| {
            panic!(
                "\n\
                 ╔═══════════════════════════════════════════════════════════════════╗\n\
                 ║  ANDROID_NDK_ROOT non défini — requis pour la compilation Android ║\n\
                 ║  Exemple :                                                        ║\n\
                 ║    export ANDROID_NDK_ROOT=$HOME/Android/Sdk/ndk/30.0.14904198   ║\n\
                 ╚═══════════════════════════════════════════════════════════════════╝\n"
            )
        });

    let host_tag = if host.contains("darwin") { "darwin-x86_64" } else { "linux-x86_64" };
    format!("{ndk}/toolchains/llvm/prebuilt/{host_tag}/bin")
}

