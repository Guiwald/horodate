# Horodate

Noter l'heure d'un geste en un tap, rangé par catégories : un horodateur simple pour Android, écrit en Rust
avec [Slint](https://slint.dev).

Une catégorie par chose à suivre (une promenade, un médicament, un café…). Un tap sur le bouton du bas
enregistre l'instant ; on peut y ajouter une note, changer l'heure, déplacer ou supprimer un tampon, et tout
exporter.

## État

En chantier. Ce qui existe déjà :

- le cœur des données : une base SQLite, où rien n'est effacé pour de bon, pour que la synchronisation sache
  ce qui a été supprimé ;
- l'import depuis l'appli [TimeStamp](https://play.google.com/store/apps/details?id=jp.m_c8bit.timestamp) :
  par ses sauvegardes (`.tsk`) ou ses exports JSON, en fusion (ce qui a changé de part et d'autre est repris,
  les conflits gardent la version de Horodate et sont signalés) ;
- les exports CSV, XML, texte et JSON, dans les mêmes formats que TimeStamp ;
- la date et la durée écoulée en six langues : français, anglais, italien, castillan, valencien, irlandais.

L'interface actuelle n'est qu'un essai technique (rendu, clavier, longue liste, fichier tenu à jour dans
Google Drive). La vraie interface vient ensuite.

Horodate n'a aucun lien avec TimeStamp ni avec son auteur. Il sait seulement lire ses fichiers et écrire dans
ses formats, pour qu'on puisse passer de l'un à l'autre.

## Construire l'APK

Sans Gradle : `cargo` et le NDK pour la bibliothèque Rust, `javac` et `d8` pour la petite activité Java,
`aapt2`, `zipalign` et `apksigner` pour l'APK.

Il faut :

- Rust, avec la cible `aarch64-linux-android` (`rustup target add aarch64-linux-android`) ;
- le SDK Android : `platforms;android-37.0`, `build-tools;36.0.0`, `ndk;28.2.13676358` ;
- un JDK 17.

```bash
ESSAI=1 scripts/build-apk.sh
```

donne `dist/Horodate-essai.apk`, signé avec une clé jetable créée au premier passage. Les variables reconnues
sont décrites en tête du script.

## Tests

```bash
cargo test
```

Des tests sur de vrais fichiers de TimeStamp existent aussi (`tests/export_reel.rs`). Ils prennent les chemins
dans des variables d'environnement, et ces fichiers ne vont jamais dans le dépôt.

## Licence

GPL-3.0 (voir [LICENSE](LICENSE)), comme l'une des licences de Slint.
