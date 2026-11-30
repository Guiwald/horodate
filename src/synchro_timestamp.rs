//! Échange avec TimeStamp (jp.m_c8bit.timestamp) : par sa sauvegarde (`.tsk`) ou son export JSON.
//!
//! **Sauvegarde** (« Settings → Backup Management → Create Backup File ») : voir [`lire_sauvegarde`]. Chaque
//! tampon y a son identifiant (`_id`), son heure d'origine (`date_first`), et les catégories leur place dans
//! le tiroir. C'est la source à préférer.
//!
//! **Export JSON** (TimeStamp 0.5.1, export « Json ») :
//! `{"exportTime","timezone","categories":[{"id","name","stamps":[{"utcTimeInMillis","date","text"}]}],"exportedBy"}`.
//! `utcTimeInMillis` fait foi ; `date` n'est que sa traduction dans le fuseau et la langue du téléphone au
//! moment de l'export. Sans identifiant de tampon, un tampon se reconnaît à sa catégorie et à son instant :
//! une heure changée dans TimeStamp y devient un tampon retiré et un autre ajouté.
//!
//! **Synchronisation.** Chaque fichier de TimeStamp est un état complet. Horodate garde le précédent (tables
//! `ts_categorie`, `ts_tampon`) et compare : ce qui est apparu est ajouté, ce qui a disparu est retiré ici
//! aussi (sauf si on l'a modifié ici depuis), une note, une heure ou une catégorie changée là-bas est reprise
//! (sauf si elle a aussi changé ici : c'est un conflit, la version de Horodate est gardée et signalée).
//! Importer deux fois le même fichier ne change rien. Les catégories se suivent par leur identifiant
//! TimeStamp, contrôlé par le nom.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, TimeZone};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::dates::{self, FormatHeure, Langue};
use crate::donnees::{Base, Erreur, Resultat, maintenant_ms};

#[derive(Deserialize)]
struct ExportLu {
    categories: Vec<CategorieLue>,
}

#[derive(Deserialize)]
struct CategorieLue {
    id: i64,
    name: String,
    #[serde(default)]
    stamps: Vec<TamponLu>,
}

#[derive(Deserialize)]
struct TamponLu {
    #[serde(rename = "utcTimeInMillis")]
    utc_ms: i64,
    #[serde(default)]
    text: Option<String>,
}

/// Contrôle d'une catégorie après import : le fichier et Horodate doivent avoir le même nombre de tampons
/// venus de TimeStamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controle {
    pub nom: String,
    pub ts_id: i64,
    pub dans_le_fichier: usize,
    /// Tampons de cette catégorie présents dans Horodate et liés au fichier.
    pub lies_dans_horodate: usize,
    /// Tampons de cette catégorie créés dans Horodate seulement (absents du fichier).
    pub seulement_dans_horodate: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Rapport {
    pub premiere_fois: bool,
    pub categories_creees: Vec<String>,
    pub categories_renommees: Vec<(String, String)>,
    /// Présentes au dernier import, absentes de celui-ci : gardées dans Horodate.
    pub categories_disparues: Vec<String>,
    /// Supprimées dans Horodate mais toujours dans TimeStamp : laissées supprimées.
    pub categories_supprimees_ici: Vec<String>,
    pub tampons_ajoutes: usize,
    pub tampons_retires: usize,
    pub notes_reprises: usize,
    /// Heure changée dans TimeStamp, reprise ici (sauvegarde seulement).
    pub heures_reprises: usize,
    /// Tampon passé dans une autre catégorie dans TimeStamp, déplacé ici aussi (sauvegarde seulement).
    pub tampons_deplaces: usize,
    /// Supprimés dans Horodate, toujours dans TimeStamp : laissés supprimés.
    pub tampons_supprimes_ici: usize,
    /// Doublons exacts dans le fichier (même catégorie, même milliseconde) : un seul gardé.
    pub doublons_ignores: usize,
    /// Changés des deux côtés : la version de Horodate est gardée.
    pub conflits: Vec<String>,
    pub controles: Vec<Controle>,
}

impl Rapport {
    /// Vrai si chaque catégorie du fichier a autant de tampons liés dans Horodate (hors suppressions faites ici).
    pub fn comptes_justes(&self) -> bool {
        self.controles.iter().all(|c| c.dans_le_fichier == c.lies_dans_horodate)
    }

    pub fn total_dans_le_fichier(&self) -> usize {
        self.controles.iter().map(|c| c.dans_le_fichier).sum()
    }
}

// ── Sauvegarde de TimeStamp (.tsk) ──────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct InfoSauvegarde {
    /// Empreinte MD5 de la partie `data_s`, telle que rangée dans l'archive.
    sd: String,
}

#[derive(Deserialize)]
struct SauvegardeLue {
    categories: Vec<CategorieSauvegarde>,
    timestamps: Vec<TamponSauvegarde>,
}

#[derive(Deserialize)]
struct CategorieSauvegarde {
    #[serde(rename = "_id")]
    id: i64,
    name: String,
    #[serde(default)]
    created: Option<i64>,
    #[serde(default)]
    user_sort_order: Option<i64>,
}

#[derive(Deserialize)]
struct TamponSauvegarde {
    #[serde(rename = "_id")]
    id: i64,
    date: i64,
    category: i64,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    date_first: Option<i64>,
}

fn decompresser(octets: &[u8]) -> Resultat<Vec<u8>> {
    use std::io::Read;
    let mut sortie = Vec::new();
    flate2::read::ZlibDecoder::new(octets)
        .read_to_end(&mut sortie)
        .map_err(|e| Erreur::Format(format!("partie compressée illisible : {e}")))?;
    Ok(sortie)
}

/// Lit une sauvegarde de TimeStamp (« Create Backup File »).
///
/// C'est une archive ZIP : `data` (la base SQLite de l'app), `data_s` (la même base en JSON, compressée,
/// derrière un en-tête `TSDBR` de 14 octets), `info` (JSON compressé : date, versions, empreintes MD5 de
/// `data` et de `data_s`), `settings` et `settings_tli` (réglages). On lit `data_s`, après avoir vérifié
/// son empreinte.
fn lire_sauvegarde(octets: &[u8]) -> Resultat<Instantane> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(octets))
        .map_err(|e| Erreur::Format(format!("pas une sauvegarde de TimeStamp : {e}")))?;
    let mut partie = |nom: &str| -> Resultat<Vec<u8>> {
        let mut f = zip.by_name(nom).map_err(|_| Erreur::Format(format!("sauvegarde sans partie « {nom} »")))?;
        let mut v = Vec::new();
        f.read_to_end(&mut v).map_err(|e| Erreur::Format(format!("partie « {nom} » illisible : {e}")))?;
        Ok(v)
    };
    let info: InfoSauvegarde = serde_json::from_slice(&decompresser(&partie("info")?)?)
        .map_err(|e| Erreur::Format(format!("partie « info » : {e}")))?;
    let data_s = partie("data_s")?;
    if format!("{:x}", md5::compute(&data_s)) != info.sd.to_lowercase() {
        return Err(Erreur::Format("sauvegarde abîmée : l'empreinte de « data_s » ne correspond pas".into()));
    }
    if data_s.len() < 14 || &data_s[..5] != b"TSDBR" {
        return Err(Erreur::Format("en-tête de « data_s » inconnu".into()));
    }
    let lue: SauvegardeLue = serde_json::from_slice(&decompresser(&data_s[14..])?)
        .map_err(|e| Erreur::Format(format!("partie « data_s » : {e}")))?;
    Ok(Instantane {
        categories: lue
            .categories
            .into_iter()
            .map(|c| CatTs { id: c.id, nom: c.name, ordre: c.user_sort_order, cree_ms: c.created })
            .collect(),
        tampons: lue
            .timestamps
            .into_iter()
            .map(|t| TamponTs {
                ts_id: Some(t.id),
                categorie: t.category,
                utc_ms: t.date,
                note: t.text,
                utc_origine_ms: t.date_first,
            })
            .collect(),
        doublons: 0,
    })
}

// ── Fusion ──────────────────────────────────────────────────────────────────────────────────────

/// Un état complet de TimeStamp, lu dans un export JSON ou dans une sauvegarde.
struct Instantane {
    categories: Vec<CatTs>,
    tampons: Vec<TamponTs>,
    /// Doublons exacts écartés à la lecture.
    doublons: usize,
}

struct CatTs {
    id: i64,
    nom: String,
    /// Place dans le tiroir de TimeStamp (`user_sort_order`) ; sauvegarde seulement.
    ordre: Option<i64>,
    cree_ms: Option<i64>,
}

struct TamponTs {
    /// `_id` du tampon dans TimeStamp ; sauvegarde seulement.
    ts_id: Option<i64>,
    categorie: i64,
    utc_ms: i64,
    note: Option<String>,
    /// `date_first` ; sauvegarde seulement.
    utc_origine_ms: Option<i64>,
}

/// Une ligne de l'instantané gardé dans `ts_tampon`.
struct Entree {
    ts_id: Option<i64>,
    categorie: i64,
    utc_ms: i64,
    note: Option<String>,
    tampon_id: Option<i64>,
}

fn lire_export(json: &str) -> Resultat<Instantane> {
    let export: ExportLu = serde_json::from_str(json).map_err(|e| Erreur::Format(e.to_string()))?;
    let mut categories = Vec::with_capacity(export.categories.len());
    let mut tampons = Vec::new();
    let mut doublons = 0;
    for c in export.categories {
        let mut vus: HashSet<i64> = HashSet::with_capacity(c.stamps.len());
        for s in c.stamps {
            if vus.insert(s.utc_ms) {
                tampons.push(TamponTs { ts_id: None, categorie: c.id, utc_ms: s.utc_ms, note: s.text, utc_origine_ms: None });
            } else {
                doublons += 1;
            }
        }
        categories.push(CatTs { id: c.id, nom: c.name, ordre: None, cree_ms: None });
    }
    Ok(Instantane { categories, tampons, doublons })
}

struct TamponLocal {
    id: i64,
    categorie_id: i64,
    utc_ms: i64,
    note: Option<String>,
    rev: i64,
    supprime: bool,
}

fn tampon_local(conn: &rusqlite::Connection, id: i64) -> Resultat<Option<TamponLocal>> {
    Ok(conn
        .query_row(
            "SELECT id, categorie_id, utc_ms, note, rev, supprime_rev IS NOT NULL FROM tampon WHERE id = ?1",
            [id],
            |r| {
                Ok(TamponLocal {
                    id: r.get(0)?,
                    categorie_id: r.get(1)?,
                    utc_ms: r.get(2)?,
                    note: r.get(3)?,
                    rev: r.get(4)?,
                    supprime: r.get(5)?,
                })
            },
        )
        .optional()?)
}

/// Importe un export JSON de TimeStamp (fusion avec le précédent instantané, voir l'en-tête du module).
pub fn importer(base: &mut Base, json: &str) -> Resultat<Rapport> {
    fusionner(base, lire_export(json)?)
}

/// Importe une sauvegarde de TimeStamp (fichier `.tsk`). Mieux que l'export : chaque tampon y a un
/// identifiant, ce qui permet de reprendre une heure changée ou un tampon changé de catégorie, et elle
/// donne l'ordre du tiroir.
pub fn importer_sauvegarde(base: &mut Base, octets: &[u8]) -> Resultat<Rapport> {
    fusionner(base, lire_sauvegarde(octets)?)
}

fn fusionner(base: &mut Base, src: Instantane) -> Resultat<Rapport> {
    let mut ids_categories = HashSet::new();
    for c in &src.categories {
        if !ids_categories.insert(c.id) {
            return Err(Erreur::Format(format!("la catégorie {} apparaît deux fois", c.id)));
        }
    }
    let mut ids_tampons = HashSet::new();
    for t in &src.tampons {
        if !ids_categories.contains(&t.categorie) {
            return Err(Erreur::Format(format!("un tampon est rangé dans une catégorie inconnue ({})", t.categorie)));
        }
        if let Some(id) = t.ts_id {
            if !ids_tampons.insert(id) {
                return Err(Erreur::Format(format!("le tampon {id} apparaît deux fois")));
            }
        }
    }

    let mut rapport = Rapport { doublons_ignores: src.doublons, ..Rapport::default() };
    let tx = base.conn.transaction()?;
    let rev = Base::revision_suivante(&tx)?;
    let rev_dernier_import: i64 = tx
        .query_row("SELECT valeur FROM reglage WHERE cle = 'ts_rev_import'", [], |r| r.get::<_, String>(0))
        .optional()?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let maintenant = maintenant_ms();

    // Instantané précédent.
    let mut anciens_noms: HashMap<i64, String> = HashMap::new();
    {
        let mut st = tx.prepare("SELECT ts_id, nom FROM ts_categorie")?;
        for r in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
            let (id, nom) = r?;
            anciens_noms.insert(id, nom);
        }
    }
    let anciens: Vec<Entree> = {
        let mut st = tx.prepare("SELECT ts_id, ts_categorie_id, utc_ms, note, tampon_id FROM ts_tampon")?;
        st.query_map([], |r| {
            Ok(Entree { ts_id: r.get(0)?, categorie: r.get(1)?, utc_ms: r.get(2)?, note: r.get(3)?, tampon_id: r.get(4)? })
        })?
        .collect::<Result<_, _>>()?
    };
    rapport.premiere_fois = anciens_noms.is_empty() && anciens.is_empty();
    let mut par_id: HashMap<i64, usize> = HashMap::new();
    let mut par_cle: HashMap<(i64, i64), usize> = HashMap::new();
    let mut anciens_par_cat: HashMap<i64, Vec<usize>> = HashMap::new();
    for (j, a) in anciens.iter().enumerate() {
        if let Some(id) = a.ts_id {
            par_id.insert(id, j);
        }
        par_cle.insert((a.categorie, a.utc_ms), j);
        anciens_par_cat.entry(a.categorie).or_default().push(j);
    }
    let mut nouveaux_par_cat: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, t) in src.tampons.iter().enumerate() {
        nouveaux_par_cat.entry(t.categorie).or_default().push(i);
    }
    // L'entrée de l'ancien instantané qui correspond à un tampon du fichier : par identifiant si les deux en
    // ont un, sinon par (catégorie, instant).
    let correspondant = |t: &TamponTs| -> Option<usize> {
        if let Some(j) = t.ts_id.and_then(|id| par_id.get(&id).copied()) {
            return Some(j);
        }
        par_cle
            .get(&(t.categorie, t.utc_ms))
            .copied()
            .filter(|&j| t.ts_id.is_none() || anciens[j].ts_id.is_none())
    };
    let mut consomme = vec![false; anciens.len()];

    let mut ordre_suivant: i64 = tx.query_row(
        "SELECT COALESCE(MAX(ordre), 0) + 1 FROM categorie WHERE supprime_rev IS NULL",
        [],
        |r| r.get(0),
    )?;

    // 1. Les catégories : identifiant TimeStamp → catégorie de Horodate (None : supprimée ici).
    let mut carte: HashMap<i64, Option<i64>> = HashMap::new();
    for c in &src.categories {
        let vides = Vec::new();
        let nouveaux_c = nouveaux_par_cat.get(&c.id).unwrap_or(&vides);
        let anciens_c = anciens_par_cat.get(&c.id).unwrap_or(&vides);
        let liee: Option<(i64, String, bool)> = tx
            .query_row(
                "SELECT id, nom, supprime_rev IS NOT NULL FROM categorie WHERE ts_id = ?1",
                [c.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let mut cat_id: Option<i64> = None;
        match liee {
            Some((_, nom_ici, true)) => {
                // Supprimée ici : on la laisse supprimée, sans toucher à ses tampons.
                rapport.categories_supprimees_ici.push(nom_ici);
                carte.insert(c.id, None);
                anciens_noms.remove(&c.id);
                continue;
            }
            Some((id, nom_ici, false)) => match anciens_noms.get(&c.id).cloned() {
                Some(ancien) if ancien != c.nom => {
                    // Renommée dans TimeStamp… ou identifiant réutilisé pour une autre catégorie ?
                    let recouvre = nouveaux_c.iter().any(|&i| {
                        correspondant(&src.tampons[i]).is_some_and(|j| anciens[j].categorie == c.id)
                    });
                    if !recouvre && !anciens_c.is_empty() && !nouveaux_c.is_empty() {
                        tx.execute("UPDATE categorie SET ts_id = NULL, rev = ?1 WHERE id = ?2", params![rev, id])?;
                        rapport.categories_disparues.push(nom_ici);
                        // Ses anciens tampons ne sont plus ceux de TimeStamp : ni repris, ni retirés.
                        for &j in anciens_c {
                            consomme[j] = true;
                        }
                    } else {
                        if nom_ici == ancien {
                            tx.execute(
                                "UPDATE categorie SET nom = ?1, rev = ?2 WHERE id = ?3",
                                params![c.nom, rev, id],
                            )?;
                            rapport.categories_renommees.push((ancien, c.nom.clone()));
                        } else if nom_ici != c.nom {
                            rapport.conflits.push(format!(
                                "catégorie « {nom_ici} » : renommée ici et dans TimeStamp (« {} »), nom gardé : « {nom_ici} »",
                                c.nom
                            ));
                        }
                        cat_id = Some(id);
                    }
                }
                _ => cat_id = Some(id),
            },
            None => {}
        }
        let cat_id = match cat_id {
            Some(id) => id,
            None => {
                // Une catégorie de même nom, créée dans Horodate et pas encore liée ?
                let meme_nom: Option<i64> = tx
                    .query_row(
                        "SELECT id FROM categorie WHERE nom = ?1 AND ts_id IS NULL AND supprime_rev IS NULL ORDER BY id LIMIT 1",
                        [&c.nom],
                        |r| r.get(0),
                    )
                    .optional()?;
                match meme_nom {
                    Some(id) => {
                        tx.execute("UPDATE categorie SET ts_id = ?1, rev = ?2 WHERE id = ?3", params![c.id, rev, id])?;
                        id
                    }
                    None => {
                        tx.execute(
                            "INSERT INTO categorie (nom, ordre, ts_id, cree_ms, rev) VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![c.nom, ordre_suivant, c.id, c.cree_ms.unwrap_or(maintenant), rev],
                        )?;
                        ordre_suivant += 1;
                        rapport.categories_creees.push(c.nom.clone());
                        tx.last_insert_rowid()
                    }
                }
            }
        };
        carte.insert(c.id, Some(cat_id));
        anciens_noms.remove(&c.id);
    }
    // Catégorie de Horodate pour un identifiant TimeStamp, même absent du fichier.
    let cat_locale = |ts: i64| -> Resultat<Option<i64>> {
        if let Some(c) = carte.get(&ts) {
            return Ok(*c);
        }
        Ok(tx
            .query_row("SELECT id FROM categorie WHERE ts_id = ?1 AND supprime_rev IS NULL", [ts], |r| r.get(0))
            .optional()?)
    };

    // 2. Les tampons.
    let mut nom_ts: HashMap<i64, &str> = HashMap::new();
    for c in &src.categories {
        nom_ts.insert(c.id, &c.nom);
    }
    let mut reclames: HashSet<i64> = HashSet::with_capacity(src.tampons.len());
    let mut instantane: Vec<Entree> = Vec::with_capacity(src.tampons.len());
    for t in &src.tampons {
        let nom = nom_ts[&t.categorie];
        let ancien = correspondant(t).filter(|&j| !consomme[j]);
        if let Some(j) = ancien {
            consomme[j] = true;
        }
        let ancien = ancien.map(|j| &anciens[j]);
        let Some(cat_ici) = carte[&t.categorie] else {
            // Catégorie supprimée ici : rien à faire, on garde le lien.
            instantane.push(Entree {
                ts_id: t.ts_id,
                categorie: t.categorie,
                utc_ms: t.utc_ms,
                note: t.note.clone(),
                tampon_id: ancien.and_then(|a| a.tampon_id),
            });
            continue;
        };
        let local = match ancien.and_then(|a| a.tampon_id) {
            Some(id) => tampon_local(&tx, id)?,
            None => None,
        };
        let tid = match (ancien, local) {
            (Some(_), Some(l)) if l.supprime => {
                rapport.tampons_supprimes_ici += 1;
                l.id
            }
            (Some(a), Some(l)) => {
                // Champ par champ : ce qui a changé dans TimeStamp est repris si on n'y a pas touché ici.
                let (mut cat, mut utc, mut note) = (l.categorie_id, l.utc_ms, l.note.clone());
                if t.categorie != a.categorie {
                    if Some(l.categorie_id) == cat_locale(a.categorie)? {
                        cat = cat_ici;
                        rapport.tampons_deplaces += 1;
                    } else if l.categorie_id != cat_ici {
                        rapport.conflits.push(format!(
                            "{nom} : tampon changé de catégorie ici et dans TimeStamp, gardé là où il est ici"
                        ));
                    }
                }
                if t.utc_ms != a.utc_ms {
                    if l.utc_ms == a.utc_ms {
                        utc = t.utc_ms;
                        rapport.heures_reprises += 1;
                    } else if l.utc_ms != t.utc_ms {
                        rapport.conflits.push(format!("{nom} : heure changée ici et dans TimeStamp, gardée celle d'ici"));
                    }
                }
                if t.note != a.note {
                    if l.note == a.note {
                        note = t.note.clone();
                        rapport.notes_reprises += 1;
                    } else if l.note != t.note {
                        rapport.conflits.push(format!(
                            "{nom} : note changée ici et dans TimeStamp, gardée : « {} »",
                            l.note.as_deref().unwrap_or("")
                        ));
                    }
                }
                if (cat, utc, &note) != (l.categorie_id, l.utc_ms, &l.note) {
                    tx.execute(
                        "UPDATE tampon SET categorie_id = ?1, utc_ms = ?2, note = ?3, rev = ?4 WHERE id = ?5",
                        params![cat, utc, note, rev, l.id],
                    )?;
                }
                l.id
            }
            _ => {
                // Nouveau dans TimeStamp (ou lien perdu). Le même est peut-être déjà ici, fait dans Horodate.
                let existant: Option<i64> = {
                    let mut st = tx.prepare_cached(
                        "SELECT id FROM tampon WHERE categorie_id = ?1 AND utc_ms = ?2 AND supprime_rev IS NULL ORDER BY id",
                    )?;
                    let ids = st.query_map(params![cat_ici, t.utc_ms], |r| r.get::<_, i64>(0))?;
                    let mut trouve = None;
                    for id in ids {
                        let id = id?;
                        if !reclames.contains(&id) {
                            trouve = Some(id);
                            break;
                        }
                    }
                    trouve
                };
                match existant {
                    Some(id) => {
                        let l = tampon_local(&tx, id)?.expect("tampon existant");
                        if l.note != t.note {
                            if l.rev > rev_dernier_import && !rapport.premiere_fois {
                                rapport.conflits.push(format!(
                                    "{nom} : note différente ici et dans TimeStamp, gardée : « {} »",
                                    l.note.as_deref().unwrap_or("")
                                ));
                            } else {
                                tx.execute(
                                    "UPDATE tampon SET note = ?1, rev = ?2 WHERE id = ?3",
                                    params![t.note, rev, id],
                                )?;
                                rapport.notes_reprises += 1;
                            }
                        }
                        id
                    }
                    None => {
                        tx.execute(
                            "INSERT INTO tampon (categorie_id, utc_ms, note, utc_origine_ms, cree_ms, rev)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![cat_ici, t.utc_ms, t.note, t.utc_origine_ms, maintenant, rev],
                        )?;
                        rapport.tampons_ajoutes += 1;
                        tx.last_insert_rowid()
                    }
                }
            }
        };
        if t.utc_origine_ms.is_some() {
            // Donnée de TimeStamp, pas une modification faite ici : la révision ne bouge pas.
            tx.execute(
                "UPDATE tampon SET utc_origine_ms = ?1 WHERE id = ?2 AND utc_origine_ms IS NOT ?1",
                params![t.utc_origine_ms, tid],
            )?;
        }
        reclames.insert(tid);
        instantane.push(Entree {
            ts_id: t.ts_id,
            categorie: t.categorie,
            utc_ms: t.utc_ms,
            note: t.note.clone(),
            tampon_id: Some(tid),
        });
    }

    // 3. Disparus de TimeStamp depuis le dernier import (dans une catégorie toujours là-bas).
    for (j, a) in anciens.iter().enumerate() {
        if consomme[j] || !ids_categories.contains(&a.categorie) {
            continue;
        }
        let Some(l) = (match a.tampon_id {
            Some(id) => tampon_local(&tx, id)?,
            None => None,
        }) else {
            continue;
        };
        if l.supprime || reclames.contains(&l.id) {
            continue;
        }
        if l.rev > rev_dernier_import {
            rapport.conflits.push(format!(
                "{} : tampon supprimé dans TimeStamp mais modifié ici, gardé : « {} »",
                nom_ts[&a.categorie],
                l.note.as_deref().unwrap_or("")
            ));
        } else {
            tx.execute("UPDATE tampon SET supprime_rev = ?1, rev = ?1 WHERE id = ?2", params![rev, l.id])?;
            rapport.tampons_retires += 1;
        }
    }

    // 4. Contrôle, catégorie par catégorie.
    let etat_local: HashMap<i64, (i64, bool)> = {
        let mut st = tx.prepare("SELECT id, categorie_id, supprime_rev IS NOT NULL FROM tampon")?;
        st.query_map([], |r| Ok((r.get::<_, i64>(0)?, (r.get::<_, i64>(1)?, r.get::<_, bool>(2)?))))?
            .collect::<Result<_, _>>()?
    };
    let mut vivants_par_cat: HashMap<i64, usize> = HashMap::new();
    for (cat, supprime) in etat_local.values() {
        if !supprime {
            *vivants_par_cat.entry(*cat).or_default() += 1;
        }
    }
    for c in &src.categories {
        let Some(Some(cat_ici)) = carte.get(&c.id).copied() else { continue };
        let (mut dans_le_fichier, mut lies) = (0, 0);
        for e in instantane.iter().filter(|e| e.categorie == c.id) {
            match e.tampon_id.and_then(|id| etat_local.get(&id)) {
                Some((_, true)) => {}
                Some((cat, false)) => {
                    dans_le_fichier += 1;
                    if *cat == cat_ici {
                        lies += 1;
                    }
                }
                None => dans_le_fichier += 1,
            }
        }
        rapport.controles.push(Controle {
            nom: c.nom.clone(),
            ts_id: c.id,
            dans_le_fichier,
            lies_dans_horodate: lies,
            seulement_dans_horodate: vivants_par_cat.get(&cat_ici).copied().unwrap_or(0).saturating_sub(lies),
        });
    }

    // Catégories présentes au dernier import, absentes de celui-ci : gardées, signalées.
    for (_, nom) in anciens_noms.drain() {
        rapport.categories_disparues.push(nom);
    }
    rapport.categories_disparues.sort();

    // 5. L'ordre du tiroir de TimeStamp, s'il est connu et qu'on n'a touché à aucune catégorie ici depuis le
    //    dernier import. Celles sans numéro d'ordre viennent après, puis celles qui n'existent qu'ici.
    if src.categories.iter().any(|c| c.ordre.is_some()) {
        let touchees_ici: i64 = tx.query_row(
            "SELECT COUNT(*) FROM categorie WHERE rev > ?1 AND rev < ?2",
            params![rev_dernier_import, rev],
            |r| r.get(0),
        )?;
        if rapport.premiere_fois || touchees_ici == 0 {
            let mut liees: Vec<(i64, i64, i64)> = src
                .categories
                .iter()
                .filter_map(|c| carte.get(&c.id).copied().flatten().map(|ici| (c.ordre.unwrap_or(i64::MAX), c.id, ici)))
                .collect();
            liees.sort();
            let mut ordre: Vec<i64> = liees.iter().map(|&(.., ici)| ici).collect();
            let deja: HashSet<i64> = ordre.iter().copied().collect();
            let mut st = tx.prepare("SELECT id FROM categorie WHERE supprime_rev IS NULL ORDER BY ordre, id")?;
            for id in st.query_map([], |r| r.get::<_, i64>(0))? {
                let id = id?;
                if !deja.contains(&id) {
                    ordre.push(id);
                }
            }
            drop(st);
            for (i, id) in ordre.iter().enumerate() {
                tx.execute(
                    "UPDATE categorie SET ordre = ?1, rev = ?2 WHERE id = ?3 AND ordre != ?1",
                    params![i as i64 + 1, rev, id],
                )?;
            }
        }
    }

    // 6. Le nouvel instantané remplace l'ancien.
    tx.execute("DELETE FROM ts_tampon", [])?;
    tx.execute("DELETE FROM ts_categorie", [])?;
    {
        let mut st = tx.prepare("INSERT INTO ts_categorie (ts_id, nom) VALUES (?1, ?2)")?;
        for c in &src.categories {
            st.execute(params![c.id, c.nom])?;
        }
        let mut st = tx.prepare(
            "INSERT INTO ts_tampon (ts_id, ts_categorie_id, utc_ms, note, tampon_id) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for e in &instantane {
            st.execute(params![e.ts_id, e.categorie, e.utc_ms, e.note, e.tampon_id])?;
        }
    }
    tx.execute(
        "INSERT INTO reglage (cle, valeur) VALUES ('ts_rev_import', ?1)
         ON CONFLICT(cle) DO UPDATE SET valeur = excluded.valeur",
        [rev.to_string()],
    )?;
    tx.commit()?;
    Ok(rapport)
}

// ── Export au format de TimeStamp ───────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct ExportEcrit<'a> {
    #[serde(rename = "exportTime")]
    export_time: String,
    timezone: &'a str,
    categories: Vec<CategorieEcrite>,
    #[serde(rename = "exportedBy")]
    exported_by: ParQui,
}

#[derive(Serialize)]
struct CategorieEcrite {
    id: i64,
    name: String,
    stamps: Vec<TamponEcrit>,
}

#[derive(Serialize)]
struct TamponEcrit {
    #[serde(rename = "utcTimeInMillis")]
    utc_ms: i64,
    date: String,
    text: Option<String>,
}

#[derive(Serialize)]
struct ParQui {
    device: String,
    platform: String,
    app: AppQui,
}

#[derive(Serialize)]
struct AppQui {
    name: &'static str,
    version: &'static str,
    #[serde(rename = "versionCode")]
    version_code: u32,
}

pub struct OptionsExport<'a, Tz: TimeZone> {
    pub fuseau: &'a Tz,
    /// Nom du fuseau écrit dans le fichier, comme TimeStamp : « Europe/Paris CET ».
    pub nom_fuseau: &'a str,
    pub langue: Langue,
    pub format: FormatHeure,
    pub appareil: &'a str,
    pub systeme: &'a str,
}

/// Écrit les catégories demandées (toutes si `categories` est vide) au format JSON de TimeStamp.
/// L'`id` écrit est celui de TimeStamp quand la catégorie en vient, sinon celui de Horodate.
pub fn exporter_json<Tz: TimeZone>(
    base: &Base,
    categories: &[i64],
    maintenant: &DateTime<Tz>,
    o: &OptionsExport<'_, Tz>,
) -> Resultat<String>
where
    Tz::Offset: std::fmt::Display,
{
    let mut ecrites = Vec::new();
    for c in base.categories()? {
        if !categories.is_empty() && !categories.contains(&c.id) {
            continue;
        }
        let stamps = base
            .tampons(c.id, None, None)?
            .into_iter()
            .map(|t| {
                let d = o.fuseau.timestamp_millis_opt(t.utc_ms).single().expect("instant valide");
                TamponEcrit { utc_ms: t.utc_ms, date: dates::date_heure(&d, o.langue, o.format), text: t.note }
            })
            .collect();
        ecrites.push(CategorieEcrite { id: c.ts_id.unwrap_or(c.id), name: c.nom, stamps });
    }
    let export = ExportEcrit {
        export_time: maintenant.format("%Y-%m-%d %H:%M").to_string(),
        timezone: o.nom_fuseau,
        categories: ecrites,
        exported_by: ParQui {
            device: o.appareil.to_string(),
            platform: o.systeme.to_string(),
            app: AppQui {
                name: "Horodate",
                version: env!("CARGO_PKG_VERSION"),
                version_code: crate::formats_export::code_de_version(),
            },
        },
    };
    serde_json::to_string(&export).map_err(|e| Erreur::Format(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use serde_json::json;

    fn export(cats: serde_json::Value) -> String {
        json!({"exportTime": "2026-11-29 17:11", "timezone": "Europe/Paris CET", "categories": cats,
               "exportedBy": {"device": "Test", "platform": "Android", "app": {"name": "TimeStamp", "version": "0.5.1", "versionCode": 38}}})
        .to_string()
    }

    fn s(ms: i64, text: &str) -> serde_json::Value {
        json!({"utcTimeInMillis": ms, "date": "ignorée", "text": text})
    }

    /// Les formes rencontrées dans un vrai export : note vide, sur plusieurs lignes, très longue,
    /// milliseconde ronde, accents.
    fn export_type() -> String {
        let longue = "x".repeat(1_400);
        export(json!([
            {"id": 1, "name": "sport", "stamps": [s(1_795_910_600_196, "C"), s(1_795_847_800_000, ""), s(1_795_825_300_210, "R chat")]},
            {"id": 2, "name": "lecture", "stamps": [s(1_795_900_000_001, "Roman"), s(1_795_800_000_002, "deux\nlignes"), s(1_795_700_000_003, &longue)]},
            {"id": 3, "name": "Café du marché", "stamps": []},
        ]))
    }

    fn noms(b: &Base) -> Vec<String> {
        b.categories().unwrap().into_iter().map(|c| c.nom).collect()
    }

    fn notes(b: &Base, nom: &str) -> Vec<(i64, String)> {
        let c = b.categories().unwrap().into_iter().find(|c| c.nom == nom).unwrap();
        b.tampons(c.id, None, None).unwrap().into_iter().map(|t| (t.utc_ms, t.note.unwrap_or_default())).collect()
    }

    #[test]
    fn premier_import_et_reimport_identique() {
        let mut b = Base::en_memoire().unwrap();
        let r = importer(&mut b, &export_type()).unwrap();
        assert!(r.premiere_fois);
        assert_eq!(r.categories_creees, ["sport", "lecture", "Café du marché"]);
        assert_eq!(r.tampons_ajoutes, 6);
        assert!(r.comptes_justes(), "{:?}", r.controles);
        assert_eq!(noms(&b), ["sport", "lecture", "Café du marché"]);
        assert_eq!(notes(&b, "lecture")[1].1, "deux\nlignes");
        assert_eq!(notes(&b, "lecture")[2].1.len(), 1_400);

        let rev = b.revision().unwrap();
        let r = importer(&mut b, &export_type()).unwrap();
        assert!(!r.premiere_fois);
        assert_eq!((r.tampons_ajoutes, r.tampons_retires, r.notes_reprises), (0, 0, 0));
        assert!(r.categories_creees.is_empty() && r.conflits.is_empty() && r.categories_disparues.is_empty());
        assert!(r.comptes_justes());
        // Seul le numéro de révision de l'import a bougé.
        assert_eq!(b.revision().unwrap(), rev + 1);
    }

    #[test]
    fn suppression_ajout_note_et_renommage_dans_timestamp() {
        let mut b = Base::en_memoire().unwrap();
        importer(&mut b, &export_type()).unwrap();
        let suivant = export(json!([
            // « sport » renommée en « gym », un tampon supprimé, un ajouté, une note changée.
            {"id": 1, "name": "gym", "stamps": [s(1_795_999_999_999, "nouveau"), s(1_795_910_600_196, "C modifiée"), s(1_795_825_300_210, "R chat")]},
            {"id": 2, "name": "lecture", "stamps": [s(1_795_900_000_001, "Roman"), s(1_795_800_000_002, "deux\nlignes"), s(1_795_700_000_003, &"x".repeat(1_400))]},
            {"id": 3, "name": "Café du marché", "stamps": []},
        ]));
        let r = importer(&mut b, &suivant).unwrap();
        assert_eq!(r.categories_renommees, [("sport".to_string(), "gym".to_string())]);
        assert_eq!((r.tampons_ajoutes, r.tampons_retires, r.notes_reprises), (1, 1, 1));
        assert!(r.conflits.is_empty());
        assert!(r.comptes_justes());
        assert_eq!(
            notes(&b, "gym"),
            [(1_795_999_999_999, "nouveau".into()), (1_795_910_600_196, "C modifiée".into()), (1_795_825_300_210, "R chat".into())]
        );
        // Et ça ne revient pas au suivant.
        let r = importer(&mut b, &suivant).unwrap();
        assert_eq!((r.tampons_ajoutes, r.tampons_retires), (0, 0));
    }

    #[test]
    fn ce_qui_est_fait_ici_est_respecte() {
        let mut b = Base::en_memoire().unwrap();
        importer(&mut b, &export_type()).unwrap();
        let sport = b.categories().unwrap().into_iter().find(|c| c.nom == "sport").unwrap().id;
        let t = b.tampons(sport, None, None).unwrap();
        // Ici : on supprime « C », on change la note de « R chat », on ajoute un tampon.
        b.supprimer_tampons(&[t[0].id]).unwrap();
        b.modifier_tampon(t[2].id, t[2].utc_ms, Some("R Chat (ici)")).unwrap();
        b.tamponner(sport, 1_796_000_000_000, Some("fait ici")).unwrap();
        // Là-bas : « R chat » change aussi de note, et le tampon vide disparaît.
        let suivant = export(json!([
            {"id": 1, "name": "sport", "stamps": [s(1_795_910_600_196, "C"), s(1_795_825_300_210, "R chat (là-bas)")]},
            {"id": 2, "name": "lecture", "stamps": [s(1_795_900_000_001, "Roman"), s(1_795_800_000_002, "deux\nlignes"), s(1_795_700_000_003, &"x".repeat(1_400))]},
            {"id": 3, "name": "Café du marché", "stamps": []},
        ]));
        let r = importer(&mut b, &suivant).unwrap();
        assert_eq!(r.tampons_supprimes_ici, 1, "« C » reste supprimé ici");
        assert_eq!(r.tampons_retires, 1, "le tampon vide disparu de TimeStamp");
        assert_eq!(r.conflits.len(), 1, "{:?}", r.conflits);
        assert_eq!(
            notes(&b, "sport"),
            [(1_796_000_000_000, "fait ici".into()), (1_795_825_300_210, "R Chat (ici)".into())]
        );
        let c = r.controles.iter().find(|c| c.nom == "sport").unwrap();
        assert_eq!((c.dans_le_fichier, c.lies_dans_horodate, c.seulement_dans_horodate), (1, 1, 1));
    }

    #[test]
    fn categorie_creee_ici_avant_le_premier_import_est_reprise() {
        let mut b = Base::en_memoire().unwrap();
        let a = b.creer_categorie("lecture").unwrap();
        b.tamponner(a, 1_795_900_000_001, Some("Roman")).unwrap();
        let r = importer(&mut b, &export_type()).unwrap();
        assert_eq!(r.categories_creees, ["sport", "Café du marché"]);
        assert_eq!(notes(&b, "lecture").len(), 3, "pas de doublon du tampon déjà présent");
        assert_eq!(b.categorie(a).unwrap().ts_id, Some(2));
    }

    #[test]
    fn categorie_disparue_ou_supprimee_ici() {
        let mut b = Base::en_memoire().unwrap();
        importer(&mut b, &export_type()).unwrap();
        let lecture = b.categories().unwrap().into_iter().find(|c| c.nom == "lecture").unwrap().id;
        b.supprimer_categorie(lecture).unwrap();
        let sans_sport = export(json!([
            {"id": 2, "name": "lecture", "stamps": [s(1_795_900_000_001, "Roman")]},
            {"id": 3, "name": "Café du marché", "stamps": [s(1_795_000_000_000, "")]},
        ]));
        let r = importer(&mut b, &sans_sport).unwrap();
        assert_eq!(r.categories_disparues, ["sport"]);
        assert_eq!(r.categories_supprimees_ici, ["lecture"]);
        assert_eq!(noms(&b), ["sport", "Café du marché"], "sport gardée, lecture reste supprimée");
        assert_eq!(notes(&b, "sport").len(), 3);
    }

    #[test]
    fn identifiant_reutilise_pour_une_autre_categorie() {
        let mut b = Base::en_memoire().unwrap();
        importer(&mut b, &export_type()).unwrap();
        let reutilise = export(json!([
            {"id": 1, "name": "jardin", "stamps": [s(1_796_100_000_000, "sun")]},
        ]));
        let r = importer(&mut b, &reutilise).unwrap();
        assert!(r.categories_disparues.contains(&"sport".to_string()));
        assert_eq!(r.categories_creees, ["jardin"]);
        assert_eq!(notes(&b, "sport").len(), 3, "l'ancienne garde ses tampons");
    }

    #[test]
    fn fichier_invalide_ou_doublons() {
        let mut b = Base::en_memoire().unwrap();
        assert!(matches!(importer(&mut b, "{pas du json"), Err(Erreur::Format(_))));
        let doublon = export(json!([{"id": 1, "name": "a", "stamps": [s(5, "x"), s(5, "x"), s(4, "y")]}]));
        let r = importer(&mut b, &doublon).unwrap();
        assert_eq!((r.doublons_ignores, r.tampons_ajoutes), (1, 2));
        let deux_fois = export(json!([{"id": 1, "name": "a", "stamps": []}, {"id": 1, "name": "b", "stamps": []}]));
        assert!(importer(&mut b, &deux_fois).is_err());
    }

    #[test]
    fn export_au_format_timestamp() {
        let mut b = Base::en_memoire().unwrap();
        importer(&mut b, &export_type()).unwrap();
        let paris_hiver = FixedOffset::east_opt(3600).unwrap();
        let o = OptionsExport {
            fuseau: &paris_hiver,
            nom_fuseau: "Europe/Paris CET",
            langue: Langue::Anglais,
            format: FormatHeure::default(),
            appareil: "Fabricant/Modèle",
            systeme: "Android",
        };
        let maintenant = paris_hiver.timestamp_millis_opt(1_795_968_600_132).unwrap();
        let sortie = exporter_json(&b, &[], &maintenant, &o).unwrap();
        let v: serde_json::Value = serde_json::from_str(&sortie).unwrap();
        assert_eq!(v["exportTime"], "2026-11-29 17:10");
        assert_eq!(v["categories"][0]["name"], "sport");
        assert_eq!(v["categories"][0]["id"], 1);
        assert_eq!(v["categories"][0]["stamps"][0]["date"], "29 Nov 2026 (Sun) 01:03:20");
        assert_eq!(v["categories"][0]["stamps"][0]["text"], "C");
        assert_eq!(v["exportedBy"]["app"]["name"], "Horodate");
        // Réimporter l'export de Horodate ne change rien.
        let r = importer(&mut b, &sortie).unwrap();
        assert_eq!((r.tampons_ajoutes, r.tampons_retires, r.notes_reprises), (0, 0, 0));
    }
}

#[cfg(test)]
mod tests_notes_absentes {
    use super::*;
    use chrono::FixedOffset;
    use serde_json::json;

    /// TimeStamp écrit `null` pour un tampon jamais annoté et `""` pour une note vidée : on garde la nuance.
    #[test]
    fn null_et_vide_survivent_a_l_aller_retour() {
        let fichier = json!({"exportTime": "x", "timezone": "x", "exportedBy": {}, "categories": [
            {"id": 7, "name": "m", "stamps": [
                {"utcTimeInMillis": 3, "date": "x", "text": null},
                {"utcTimeInMillis": 2, "date": "x", "text": ""},
                {"utcTimeInMillis": 1, "date": "x"}
            ]}
        ]})
        .to_string();
        let mut b = Base::en_memoire().unwrap();
        importer(&mut b, &fichier).unwrap();
        let c = b.categories().unwrap()[0].id;
        let v: Vec<_> = b.tampons(c, None, None).unwrap().into_iter().map(|t| t.note).collect();
        assert_eq!(v, [None, Some(String::new()), None]);

        let utc = FixedOffset::east_opt(0).unwrap();
        let o = OptionsExport {
            fuseau: &utc,
            nom_fuseau: "UTC",
            langue: Langue::Anglais,
            format: FormatHeure::default(),
            appareil: "",
            systeme: "",
        };
        let sortie: serde_json::Value =
            serde_json::from_str(&exporter_json(&b, &[], &utc.timestamp_millis_opt(0).unwrap(), &o).unwrap()).unwrap();
        let s = &sortie["categories"][0]["stamps"];
        assert!(s[0]["text"].is_null() && s[1]["text"] == "" && s[2]["text"].is_null());
        let r = importer(&mut b, &sortie.to_string()).unwrap();
        assert_eq!((r.tampons_ajoutes, r.notes_reprises, r.tampons_retires), (0, 0, 0));
    }
}

#[cfg(test)]
mod tests_sauvegarde {
    use super::*;
    use serde_json::{Value, json};
    use std::io::Write;

    fn zlib(octets: &[u8]) -> Vec<u8> {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(octets).unwrap();
        z.finish().unwrap()
    }

    /// Une sauvegarde `.tsk` comme TimeStamp en fait (parties `info` et `data_s` seulement).
    fn tsk_avec(categories: Value, tampons: Value, abimer: bool) -> Vec<u8> {
        let corps = json!({"categories": categories, "timestamps": tampons, "quickTexts": []}).to_string();
        let mut data_s = b"TSDBR\x00\x01\x01\x00\x01\x00\x00\x00\x0d".to_vec();
        data_s.extend(zlib(corps.as_bytes()));
        let sd = format!("{:x}", md5::compute(&data_s));
        if abimer {
            let n = data_s.len();
            data_s[n - 5] ^= 0xff;
        }
        let info = json!({"cd": 1, "ap": 38, "dv": 13, "sd": sd, "st": "tdr"}).to_string();
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        zip.start_file("data_s", o).unwrap();
        zip.write_all(&data_s).unwrap();
        zip.start_file("info", o).unwrap();
        zip.write_all(&zlib(info.as_bytes())).unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn tsk(categories: Value, tampons: Value) -> Vec<u8> {
        tsk_avec(categories, tampons, false)
    }

    fn cat(id: i64, nom: &str, ordre: Option<i64>) -> Value {
        let mut v = json!({"_id": id, "created": 1_000 + id, "lastmodified": 1_000 + id, "name": nom});
        if let Some(o) = ordre {
            v["user_sort_order"] = json!(o);
        }
        v
    }

    fn st(id: i64, date: i64, categorie: i64, texte: Option<&str>, premier: Option<i64>) -> Value {
        let mut v = json!({"_id": id, "date": date, "category": categorie});
        if let Some(t) = texte {
            v["text"] = json!(t);
        }
        if let Some(p) = premier {
            v["date_first"] = json!(p);
        }
        v
    }

    fn cats() -> Value {
        json!([cat(1, "sport", Some(2)), cat(2, "lecture", Some(1)), cat(3, "jardin", None)])
    }

    fn v1() -> Vec<u8> {
        tsk(
            cats(),
            json!([
                st(12, 3_000_000, 1, Some("trois"), Some(3_000_000)),
                st(11, 2_000_000, 1, None, None),
                st(10, 1_000_000, 1, Some("un"), Some(900_000)),
                st(20, 1_500_000, 2, Some(""), Some(1_500_000)),
            ]),
        )
    }

    fn id_de(b: &Base, nom: &str) -> i64 {
        b.categories().unwrap().into_iter().find(|c| c.nom == nom).unwrap().id
    }

    fn contenu(b: &Base, nom: &str) -> Vec<(i64, Option<String>)> {
        b.tampons(id_de(b, nom), None, None).unwrap().into_iter().map(|t| (t.utc_ms, t.note)).collect()
    }

    #[test]
    fn premier_import_ordre_et_heure_d_origine() {
        let mut b = Base::en_memoire().unwrap();
        let r = importer_sauvegarde(&mut b, &v1()).unwrap();
        assert!(r.premiere_fois && r.comptes_justes() && r.conflits.is_empty());
        assert_eq!(r.tampons_ajoutes, 4);
        let noms: Vec<String> = b.categories().unwrap().into_iter().map(|c| c.nom).collect();
        assert_eq!(noms, ["lecture", "sport", "jardin"], "ordre du tiroir, les sans-numéro à la fin");
        let sport = b.tampons(id_de(&b, "sport"), None, None).unwrap();
        assert_eq!(sport.iter().map(|t| t.utc_origine_ms).collect::<Vec<_>>(), [Some(3_000_000), None, Some(900_000)]);
        assert_eq!(sport[1].note, None, "note absente gardée absente");
        assert_eq!(contenu(&b, "lecture"), [(1_500_000, Some(String::new()))]);

        let r = importer_sauvegarde(&mut b, &v1()).unwrap();
        assert_eq!((r.tampons_ajoutes, r.tampons_retires, r.notes_reprises, r.heures_reprises), (0, 0, 0, 0));
    }

    #[test]
    fn heure_categorie_note_et_suppression_reprises() {
        let mut b = Base::en_memoire().unwrap();
        importer_sauvegarde(&mut b, &v1()).unwrap();
        // Dans TimeStamp : heure de 10 changée, 11 passé dans « lecture », note de 12 changée, 20 supprimé.
        let v2 = tsk(
            cats(),
            json!([
                st(12, 3_000_000, 1, Some("trois bis"), Some(3_000_000)),
                st(11, 2_000_000, 2, None, None),
                st(10, 1_100_000, 1, Some("un"), Some(900_000)),
            ]),
        );
        let r = importer_sauvegarde(&mut b, &v2).unwrap();
        assert_eq!(
            (r.tampons_ajoutes, r.tampons_retires, r.notes_reprises, r.heures_reprises, r.tampons_deplaces),
            (0, 1, 1, 1, 1)
        );
        assert!(r.conflits.is_empty() && r.comptes_justes(), "{:?}", r.conflits);
        assert_eq!(contenu(&b, "sport"), [(3_000_000, Some("trois bis".into())), (1_100_000, Some("un".into()))]);
        assert_eq!(contenu(&b, "lecture"), [(2_000_000, None)]);
    }

    #[test]
    fn heure_changee_des_deux_cotes_sans_doublon() {
        let mut b = Base::en_memoire().unwrap();
        importer_sauvegarde(&mut b, &v1()).unwrap();
        let sport = id_de(&b, "sport");
        let t10 = b.tampons(sport, None, None).unwrap().into_iter().find(|t| t.utc_ms == 1_000_000).unwrap();
        b.modifier_tampon(t10.id, 1_200_000, Some("un")).unwrap();
        let v2 = tsk(
            cats(),
            json!([
                st(12, 3_000_000, 1, Some("trois"), Some(3_000_000)),
                st(11, 2_000_000, 1, None, None),
                st(10, 1_100_000, 1, Some("un"), Some(900_000)),
                st(20, 1_500_000, 2, Some(""), Some(1_500_000)),
            ]),
        );
        let r = importer_sauvegarde(&mut b, &v2).unwrap();
        assert_eq!(r.conflits.len(), 1, "{:?}", r.conflits);
        assert_eq!((r.tampons_ajoutes, r.heures_reprises), (0, 0));
        assert_eq!(b.nombre_de_tampons(sport).unwrap(), 3, "pas de doublon");
        assert!(contenu(&b, "sport").contains(&(1_200_000, Some("un".into()))), "l'heure d'ici est gardée");
    }

    #[test]
    fn de_l_export_a_la_sauvegarde() {
        let mut b = Base::en_memoire().unwrap();
        let export = json!({"exportTime": "x", "timezone": "x", "categories": [
            {"id": 1, "name": "sport", "stamps": [
                {"utcTimeInMillis": 3_000_000, "date": "x", "text": "trois"},
                {"utcTimeInMillis": 2_000_000, "date": "x", "text": null},
                {"utcTimeInMillis": 1_000_000, "date": "x", "text": "un"}]},
            {"id": 2, "name": "lecture", "stamps": [{"utcTimeInMillis": 1_500_000, "date": "x", "text": ""}]},
            {"id": 3, "name": "jardin", "stamps": []}]})
        .to_string();
        importer(&mut b, &export).unwrap();
        let r = importer_sauvegarde(&mut b, &v1()).unwrap();
        assert_eq!((r.tampons_ajoutes, r.tampons_retires, r.notes_reprises), (0, 0, 0));
        assert!(r.comptes_justes() && r.conflits.is_empty());
        let noms: Vec<String> = b.categories().unwrap().into_iter().map(|c| c.nom).collect();
        assert_eq!(noms, ["lecture", "sport", "jardin"], "la sauvegarde remet l'ordre du tiroir");
        // Les identifiants sont maintenant connus : une heure changée est reprise, sans doublon.
        let v2 = tsk(
            cats(),
            json!([
                st(12, 3_000_000, 1, Some("trois"), Some(3_000_000)),
                st(11, 2_000_000, 1, None, None),
                st(10, 1_100_000, 1, Some("un"), Some(900_000)),
                st(20, 1_500_000, 2, Some(""), Some(1_500_000)),
            ]),
        );
        let r = importer_sauvegarde(&mut b, &v2).unwrap();
        assert_eq!((r.tampons_ajoutes, r.tampons_retires, r.heures_reprises), (0, 0, 1));
    }

    #[test]
    fn sauvegarde_abimee_ou_incoherente() {
        let mut b = Base::en_memoire().unwrap();
        assert!(matches!(importer_sauvegarde(&mut b, &tsk_avec(cats(), json!([]), true)), Err(Erreur::Format(_))));
        assert!(matches!(importer_sauvegarde(&mut b, b"pas un zip"), Err(Erreur::Format(_))));
        let orphelin = tsk(cats(), json!([st(1, 1, 99, None, None)]));
        assert!(matches!(importer_sauvegarde(&mut b, &orphelin), Err(Erreur::Format(_))));
        let deux_fois = tsk(cats(), json!([st(1, 1, 1, None, None), st(1, 2, 1, None, None)]));
        assert!(matches!(importer_sauvegarde(&mut b, &deux_fois), Err(Erreur::Format(_))));
        assert!(b.categories().unwrap().is_empty(), "rien d'écrit");
    }
}
