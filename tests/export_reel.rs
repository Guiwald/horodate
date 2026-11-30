//! Contrôle sur un vrai export de TimeStamp, qui ne vit jamais dans ce dépôt.
//!
//!     HORODATE_EXPORT_REEL=/chemin/vers/export.json cargo test --test export_reel -- --ignored --nocapture
//!
//! Vérifie : tous les tampons importés (comptes par catégorie), un second import ne change rien, et
//! l'export de Horodate redonne le fichier d'origine (id, nom, utcTimeInMillis, text, date) dans le fuseau
//! écrit dans le fichier.

use chrono::TimeZone;
use horodate::dates::{FormatHeure, Langue};
use horodate::donnees::Base;
use horodate::synchro_timestamp::{OptionsExport, exporter_json, importer};

/// Le fuseau d'un export de TimeStamp, tel qu'il l'écrit (« Zone/Ville ABR ») et tel que chrono le lit.
fn fuseau_de(export: &str) -> (String, chrono_tz::Tz) {
    let v: serde_json::Value = serde_json::from_str(export).unwrap();
    let nom = v["timezone"].as_str().expect("timezone").to_string();
    let tz = nom.split_whitespace().next().unwrap().parse().expect("fuseau connu");
    (nom, tz)
}

#[test]
#[ignore = "demande HORODATE_EXPORT_REEL"]
fn aller_retour_sur_un_vrai_export() {
    let chemin = std::env::var("HORODATE_EXPORT_REEL").expect("HORODATE_EXPORT_REEL");
    let texte = std::fs::read_to_string(&chemin).unwrap();
    let original: serde_json::Value = serde_json::from_str(&texte).unwrap();

    let mut b = Base::en_memoire().unwrap();
    let debut = std::time::Instant::now();
    let r = importer(&mut b, &texte).unwrap();
    println!(
        "import : {} catégories, {} tampons en {:?}",
        r.categories_creees.len(),
        r.tampons_ajoutes,
        debut.elapsed()
    );
    assert!(r.comptes_justes(), "{:?}", r.controles.iter().filter(|c| c.dans_le_fichier != c.lies_dans_horodate).collect::<Vec<_>>());
    assert_eq!(r.doublons_ignores, 0);
    assert!(r.conflits.is_empty());

    let r2 = importer(&mut b, &texte).unwrap();
    assert_eq!((r2.tampons_ajoutes, r2.tampons_retires, r2.notes_reprises), (0, 0, 0), "second import");

    let (nom_fuseau, tz) = fuseau_de(&texte);
    let o = OptionsExport {
        fuseau: &tz,
        nom_fuseau: &nom_fuseau,
        langue: Langue::Anglais,
        format: FormatHeure::default(),
        appareil: "test",
        systeme: "test",
    };
    let maintenant = tz.timestamp_millis_opt(0).unwrap();
    let sortie: serde_json::Value = serde_json::from_str(&exporter_json(&b, &[], &maintenant, &o).unwrap()).unwrap();
    let (a, z) = (original["categories"].as_array().unwrap(), sortie["categories"].as_array().unwrap());
    assert_eq!(a.len(), z.len());
    let mut n = 0;
    for (ca, cz) in a.iter().zip(z) {
        for cle in ["id", "name"] {
            assert_eq!(ca[cle], cz[cle]);
        }
        let (sa, sz) = (ca["stamps"].as_array().unwrap(), cz["stamps"].as_array().unwrap());
        assert_eq!(sa.len(), sz.len(), "catégorie {}", ca["id"]);
        for (x, y) in sa.iter().zip(sz) {
            for cle in ["utcTimeInMillis", "text", "date"] {
                assert_eq!(x[cle], y[cle], "catégorie {} : {cle}", ca["id"]);
            }
            n += 1;
        }
    }
    println!("aller-retour identique : {n} tampons");
}

/// Compare octet pour octet les exports CSV, XML et texte de Horodate avec ceux de TimeStamp, pour les
/// catégories de ces fichiers, après import du JSON. Chaque variable est facultative.
///
///     HORODATE_EXPORT_REEL=… HORODATE_CSV_REEL=… HORODATE_XML_REEL=… HORODATE_TXT_REEL=… \
///         cargo test --test export_reel -- --ignored --nocapture
#[test]
#[ignore = "demande HORODATE_EXPORT_REEL et au moins un de HORODATE_CSV_REEL, HORODATE_XML_REEL, HORODATE_TXT_REEL"]
fn formats_comme_timestamp() {
    use horodate::formats_export::{exporter_csv, exporter_texte, exporter_xml};

    let texte = std::fs::read_to_string(std::env::var("HORODATE_EXPORT_REEL").expect("HORODATE_EXPORT_REEL")).unwrap();
    let mut b = Base::en_memoire().unwrap();
    importer(&mut b, &texte).unwrap();
    let (nom_fuseau, tz) = fuseau_de(&texte);
    let o = OptionsExport {
        fuseau: &tz,
        nom_fuseau: &nom_fuseau,
        langue: Langue::Anglais,
        format: FormatHeure::default(),
        appareil: "Fabricant/Modèle",
        systeme: "Android",
    };
    let par_ts_id = |ts: i64| b.categories().unwrap().into_iter().find(|c| c.ts_id == Some(ts)).expect("catégorie").id;
    let lire = |v: &str| std::env::var(v).ok().map(|p| std::fs::read_to_string(p).unwrap());

    if let Some(attendu) = lire("HORODATE_CSV_REEL") {
        let ts: i64 = attendu.lines().nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
        assert_eq!(exporter_csv(&b, &[par_ts_id(ts)], &o).unwrap(), attendu, "CSV, catégorie {ts}");
        println!("CSV identique (catégorie {ts}, {} octets)", attendu.len());
    }
    if let Some(attendu) = lire("HORODATE_XML_REEL") {
        let apres = |cle: &str| attendu.split(cle).nth(1).unwrap().split('"').next().unwrap().to_string();
        let ts: i64 = apres("<category id=\"").parse().unwrap();
        let heure = chrono::NaiveDateTime::parse_from_str(&apres("exportTime=\""), "%Y-%m-%d %H:%M").unwrap();
        let maintenant = tz.from_local_datetime(&heure).single().unwrap();
        let sortie = exporter_xml(&b, &[par_ts_id(ts)], &maintenant, &o).unwrap();
        let jusqu_a_l_auteur = |s: &str| s.split("<exportedby>").next().unwrap().to_string();
        assert_eq!(jusqu_a_l_auteur(&sortie), jusqu_a_l_auteur(&attendu), "XML, catégorie {ts}");
        println!("XML identique jusqu'à <exportedby> (catégorie {ts}, {} octets)", attendu.len());
    }
    if let Some(attendu) = lire("HORODATE_TXT_REEL") {
        let trouvee = b.categories().unwrap().into_iter().find(|c| exporter_texte(&b, &[c.id], &o).unwrap() == attendu);
        let c = trouvee.expect("aucune catégorie ne donne ce fichier texte");
        println!("texte identique (catégorie {:?}, {} octets)", c.ts_id, attendu.len());
    }
}

/// Import d'une vraie sauvegarde de TimeStamp (`.tsk`) : tout arrive, un second import ne change rien, et
/// l'ordre des catégories suit le tiroir. Si `HORODATE_EXPORT_REEL` est aussi donné (un export JSON fait
/// avant la sauvegarde), on importe d'abord l'export puis la sauvegarde, comme un utilisateur qui passe de
/// l'un à l'autre, et on affiche ce que la sauvegarde change.
///
///     HORODATE_SAUVEGARDE_REELLE=… [HORODATE_EXPORT_REEL=…] cargo test --test export_reel sauvegarde -- --ignored --nocapture
#[test]
#[ignore = "demande HORODATE_SAUVEGARDE_REELLE"]
fn sauvegarde_reelle() {
    use horodate::synchro_timestamp::importer_sauvegarde;
    let octets = std::fs::read(std::env::var("HORODATE_SAUVEGARDE_REELLE").expect("HORODATE_SAUVEGARDE_REELLE")).unwrap();

    let mut b = Base::en_memoire().unwrap();
    let debut = std::time::Instant::now();
    let r = importer_sauvegarde(&mut b, &octets).unwrap();
    println!(
        "sauvegarde seule : {} catégories, {} tampons en {:?}",
        r.categories_creees.len(),
        r.tampons_ajoutes,
        debut.elapsed()
    );
    assert!(r.comptes_justes());
    assert!(r.conflits.is_empty());
    let r2 = importer_sauvegarde(&mut b, &octets).unwrap();
    assert_eq!(
        (r2.tampons_ajoutes, r2.tampons_retires, r2.notes_reprises, r2.heures_reprises, r2.tampons_deplaces),
        (0, 0, 0, 0, 0),
        "second import"
    );
    let noms: Vec<String> = b.categories().unwrap().into_iter().map(|c| c.nom).collect();
    println!("ordre du tiroir : {}", noms[..8].join(", "));

    if let Ok(chemin) = std::env::var("HORODATE_EXPORT_REEL") {
        let mut b = Base::en_memoire().unwrap();
        importer(&mut b, &std::fs::read_to_string(chemin).unwrap()).unwrap();
        let r = importer_sauvegarde(&mut b, &octets).unwrap();
        println!(
            "export puis sauvegarde : +{} tampons, -{} retirés, {} notes, {} heures, {} déplacés, {} conflits, {} catégories créées, comptes justes : {}",
            r.tampons_ajoutes,
            r.tampons_retires,
            r.notes_reprises,
            r.heures_reprises,
            r.tampons_deplaces,
            r.conflits.len(),
            r.categories_creees.len(),
            r.comptes_justes()
        );
        for c in r.conflits.iter().take(5) {
            println!("  conflit : {c}");
        }
        assert!(r.comptes_justes());
        let n: usize = b.categories().unwrap().iter().map(|c| b.nombre_de_tampons(c.id).unwrap() as usize).sum();
        println!("total après les deux : {n}");
        let r3 = importer_sauvegarde(&mut b, &octets).unwrap();
        assert_eq!((r3.tampons_ajoutes, r3.tampons_retires, r3.heures_reprises), (0, 0, 0), "réimport");
    }
}
