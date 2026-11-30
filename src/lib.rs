//! Horodate — essai technique (jetable).
//!
//! Vérifie sur un vrai téléphone : saisie au clavier avec accents, longue liste fluide,
//! fichier choisi une fois dans Drive puis réécrit (même après redémarrage de l'app),
//! export ponctuel par le sélecteur de fichiers.

slint::include_modules!();

use std::path::PathBuf;
use std::rc::Rc;

use chrono::Local;
use slint::{ComponentHandle, Model, SharedString, Timer, TimerMode, VecModel};

#[cfg(target_os = "android")]
pub mod android;
pub mod dates;
pub mod donnees;
pub mod formats_export;
pub mod synchro_timestamp;

const REQ_LIER: i32 = 41;
const REQ_EXPORTER: i32 = 42;

fn maintenant() -> String {
    Local::now().format("%d %b %Y (%a) %H:%M:%S").to_string()
}

fn contenu_csv(lignes: &VecModel<Ligne>) -> Vec<u8> {
    // Marque UTF-8 en tête : sans elle, Sheets et Excel lisent « é » comme « Ã© ».
    let mut s = format!("\u{FEFF}# écrit par Horodate essai le {}\nquand;note\n", maintenant());
    for l in lignes.iter().take(200) {
        s.push_str(&format!("{};{}\n", l.quand, l.note.replace(';', ",")));
    }
    s.into_bytes()
}

/// Lance l'interface. `dossier` : dossier privé de l'app (le lien Drive y est gardé).
pub fn lancer(dossier: PathBuf) -> Result<(), slint::PlatformError> {
    let ui = Essai::new()?;
    let fichier_lien = dossier.join("fichier_lie.txt");

    // Longue liste : 10 000 lignes factices, pour juger le défilement.
    let base = Local::now();
    let lignes: Rc<VecModel<Ligne>> = Rc::new(VecModel::from(
        (0..10_000)
            .map(|i| Ligne {
                quand: (base - chrono::Duration::minutes(37 * i as i64))
                    .format("%d %b %Y (%a) %H:%M:%S")
                    .to_string()
                    .into(),
                note: format!("ligne factice n° {i}").into(),
            })
            .collect::<Vec<_>>(),
    ));
    ui.set_lignes(lignes.clone().into());

    // Horloge.
    let horloge = Timer::default();
    {
        let faible = ui.as_weak();
        ui.set_horloge(maintenant().into());
        horloge.start(TimerMode::Repeated, std::time::Duration::from_millis(500), move || {
            if let Some(ui) = faible.upgrade() {
                ui.set_horloge(maintenant().into());
            }
        });
    }

    // Lien Drive déjà enregistré ?
    let lien = std::fs::read_to_string(&fichier_lien).ok().map(|s| s.trim().to_string());
    match &lien {
        Some(uri) if !uri.is_empty() => {
            #[cfg(target_os = "android")]
            let persiste = android::persiste(uri);
            #[cfg(not(target_os = "android"))]
            let persiste = false;
            ui.set_fichier_lie(format!("Fichier lié : {uri}\npermission gardée : {persiste}").into());
        }
        _ => ui.set_fichier_lie("Aucun fichier lié".into()),
    }

    {
        let lignes = lignes.clone();
        let faible = ui.as_weak();
        ui.on_ajouter(move |texte: SharedString| {
            let texte = texte.trim().to_string();
            lignes.insert(0, Ligne { quand: maintenant().into(), note: texte.clone().into() });
            if let Some(ui) = faible.upgrade() {
                ui.set_etat(
                    format!("Ajouté « {texte} » : {} caractères, {} octets", texte.chars().count(), texte.len())
                        .into(),
                );
            }
        });
    }

    ui.on_lier_fichier(|| {
        #[cfg(target_os = "android")]
        if let Err(e) = android::creer_document(REQ_LIER, "horodate-essai.csv", "text/csv") {
            log::error!("creer_document : {e}");
        }
    });
    ui.on_exporter(|| {
        #[cfg(target_os = "android")]
        {
            let nom = format!("horodate-export-{}.csv", Local::now().format("%Y-%m-%d_%H-%M-%S"));
            if let Err(e) = android::creer_document(REQ_EXPORTER, &nom, "text/csv") {
                log::error!("creer_document : {e}");
            }
        }
    });

    // Écriture dans un fichier (Drive ou autre), hors du fil de l'interface.
    let ecrire = {
        let faible = ui.as_weak();
        Rc::new(move |uri: String, donnees: Vec<u8>, quoi: &'static str| {
            let faible = faible.clone();
            let _ = std::thread::spawn(move || {
                let debut = std::time::Instant::now();
                #[cfg(target_os = "android")]
                let r = android::ecrire(&uri, &donnees);
                #[cfg(not(target_os = "android"))]
                let r: Result<String, String> = Err(format!("pas sur Android ({} octets, {uri})", donnees.len()));
                let ms = debut.elapsed().as_millis();
                let msg = match r {
                    Ok(mode) => format!("{quoi} : OK en {ms} ms (mode « {mode} ») à {}", maintenant()),
                    Err(e) => format!("{quoi} : ÉCHEC après {ms} ms : {e}"),
                };
                let _ = faible.upgrade_in_event_loop(move |ui| ui.set_etat(msg.into()));
            });
        })
    };

    {
        let lignes = lignes.clone();
        let ecrire = ecrire.clone();
        let fichier_lien = fichier_lien.clone();
        let faible = ui.as_weak();
        ui.on_reecrire(move || match std::fs::read_to_string(&fichier_lien) {
            Ok(uri) if !uri.trim().is_empty() => {
                ecrire(uri.trim().to_string(), contenu_csv(&lignes), "Réécriture")
            }
            _ => {
                if let Some(ui) = faible.upgrade() {
                    ui.set_etat("Pas de fichier lié : touche « Lier un fichier » d'abord".into());
                }
            }
        });
    }

    // Retour du sélecteur de fichiers (appelé depuis le fil Java, renvoyé dans la boucle Slint).
    #[cfg(target_os = "android")]
    {
        let faible = ui.as_weak();
        let fichier_lien = fichier_lien.clone();
        android::sur_document(move |requete, uri| {
            let fichier_lien = fichier_lien.clone();
            let _ = faible.upgrade_in_event_loop(move |ui| {
                let Some(uri) = uri else {
                    ui.set_etat(format!("Sélecteur fermé sans choix (requête {requete})").into());
                    return;
                };
                let persiste = android::persiste(&uri);
                if requete == REQ_LIER {
                    let _ = std::fs::write(&fichier_lien, &uri);
                    ui.set_fichier_lie(format!("Fichier lié : {uri}\npermission gardée : {persiste}").into());
                }
                ui.invoke_apres_choix(uri.into(), requete);
            });
        });
    }
    {
        let lignes = lignes.clone();
        let ecrire = ecrire.clone();
        ui.on_apres_choix(move |uri, requete| {
            let quoi = if requete == REQ_LIER { "Liaison + première écriture" } else { "Export ponctuel" };
            ecrire(uri.to_string(), contenu_csv(&lignes), quoi);
        });
    }

    ui.run()
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("horodate"),
    );
    let dossier = app.internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp"));
    if let Err(e) = android::init(&app) {
        log::error!("init JNI : {e}");
    }
    slint::android::init(app).expect("plateforme Slint Android");
    if let Err(e) = lancer(dossier) {
        log::error!("lancer : {e}");
    }
}
