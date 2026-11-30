# RustyChess

Application d'échecs en Rust ([egui](https://github.com/emilk/egui)) pour **Linux** et **Android**,
avec Stockfish intégré, un moteur d'analyse en continu et la possibilité de jouer contre des
moteurs UCI distants.

## Fonctionnalités

- **Jouer contre un moteur** avec les Blancs ou les Noirs :
  - **Stockfish intégré**, à quatre niveaux : Débutant, Occasionnel, Club, Maximum ;
  - **Shuffle**, le moteur maison de [Hydra64](https://github.com/Antidote1911/Hydra64), qui joue
    presque au hasard (style *Farfelu* : attiré par les captures, les échecs et le mat en un ;
    style *Aléatoire* : tous les coups légaux ont la même chance). Idéal pour débuter ou se détendre ;
  - **modules réseau** : n'importe quel moteur UCI exposé en TCP (adresse IP + port), avec force
    et nombre de threads réglables, et indicateur en ligne / hors ligne ;
  - **Aucun** : analyse libre, on déplace les pièces des deux camps.
- **Moteur d'analyse en continu** (Stockfish local ou module réseau), activable d'un appui sur 🔍 :
  évaluation, profondeur, ligne principale et flèche du meilleur coup sur l'échiquier.
  Le **camp analysé** se choisit : *Blancs*, *Noirs* ou *Les deux* (bouton dans la barre
  d'analyse ou dans les paramètres). Shuffle n'est pas proposé pour l'analyse.
- **Navigation** dans la partie (coup précédent / suivant), échiquier retournable, coup forcé.
- **PGN** : enregistrement et chargement de parties (version desktop).
- **Cinq sets de pièces** : alpha, cburnett, chesscases, merida, pixel.
- Les réglages sont sauvegardés (`~/.config/rustychess/config.json` sur desktop).

## Compilation

Prérequis : Rust (rustup), `make` et un compilateur C++ pour Stockfish.

```sh
git clone --recurse-submodules git@github.com:Antidote1911/rustychess.git
cd rustychess
cargo run --release
```

Si le dépôt a été cloné sans `--recurse-submodules` : `git submodule update --init`.

`build.rs` compile Stockfish (sous-module `stockfish/`, Makefile officiel) et Shuffle
(`shuffle/`, crate Rust autonome) pour la cible courante. Sur desktop, les deux binaires sont
embarqués dans l'exécutable et extraits au lancement. La variable `STOCKFISH_JOBS` règle le
parallélisme de `make` (4 par défaut).

## Android

Prérequis :

- Android SDK dans `~/Android/Sdk` avec la plateforme `android-36` et les build-tools ;
- NDK **30.0.14904198** (chemin attendu par `.cargo/config.toml`) :
  `sdkmanager "ndk;30.0.14904198"` ;
- la cible Rust : `rustup target add aarch64-linux-android` ;
- `cargo install cargo-apk` ;
- un keystore de signature `~/.android/rustychess-debug.jks` (alias `rustychess`, mot de passe
  `android`) :

  ```sh
  keytool -genkeypair -keystore ~/.android/rustychess-debug.jks -storepass android \
      -keypass android -alias rustychess -keyalg RSA -keysize 2048 -validity 10000 \
      -dname "CN=RustyChess"
  ```

Puis, téléphone branché en USB avec le débogage activé :

```sh
./build-android.sh --install    # APK release + installation par adb
./build-android.sh              # APK seul : target/release/apk/rustychess.apk
```

Android n'autorisant l'exécution de binaires que depuis le répertoire des bibliothèques natives,
le script injecte les moteurs dans l'APK sous les noms `libstockfish.so` et `libshuffle.so`,
puis aligne et signe l'APK. `cargo-apk` 0.10 affiche un panic (« Bin is not compatible with
Cdylib ») après avoir produit l'APK : il est attendu et ignoré par le script.

## Structure

| Chemin | Rôle |
|---|---|
| `src/app.rs` | Interface, logique de partie, paramètres |
| `src/board.rs` | Widget échiquier (sélection, coups légaux, flèche d'analyse) |
| `src/engine.rs` | Moteurs UCI : processus local (Stockfish, Shuffle) ou TCP, analyse |
| `src/network.rs` | Modules réseau, niveaux de force, configuration persistante |
| `src/pieces.rs` | Chargement des sets de pièces (SVG dans `assets/pieces/*.zip`) |
| `src/lib.rs` | Point d'entrée Android (`android_main`) |
| `stockfish/` | Sous-module Stockfish |
| `shuffle/` | Moteur Shuffle (issu de Hydra64, licence MIT) |

## Licences

Stockfish est distribué sous licence GPL-3.0, Shuffle sous licence MIT.
