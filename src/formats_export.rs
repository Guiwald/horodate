//! Exports CSV, XML et texte, écrits comme TimeStamp 0.5.1 les écrit.
//!
//! Formes relevées sur de vrais fichiers de TimeStamp :
//! - **CSV** : fins de ligne CRLF, y compris après la dernière ligne ; en-tête
//!   `Category ID,Category name,UNIX time,Date (<fuseau>),Text` ; textes entre guillemets, nombres nus ;
//!   « UNIX time » en secondes.
//! - **XML** : sortie du sérialiseur d'Android (`android.util.Xml`) : prologue
//!   `<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>`, aucun retour à la ligne entre les balises
//!   ni à la fin ; une note absente donne `<text />`.
//! - **Texte** : pour chaque tampon, la date puis la note, une ligne vide entre deux tampons (pas après le
//!   dernier) ; fins de ligne LF.
//!
//! Pas encore vu dans un vrai fichier, donc choisi ici : une note absente en CSV (`""`) et en texte (ligne
//! vide), une note vide en XML (`<text></text>`), plusieurs catégories dans un même fichier texte (mises
//! bout à bout).

use std::fmt::Display;

use chrono::{DateTime, TimeZone};

use crate::dates;
use crate::donnees::{Base, Resultat};
use crate::synchro_timestamp::OptionsExport;

/// Numéro de version entier, le même que le `versionCode` de l'APK : 1.2.3 donne 10203.
pub fn code_de_version() -> u32 {
    let n = |s: &str| s.parse::<u32>().unwrap_or(0);
    n(env!("CARGO_PKG_VERSION_MAJOR")) * 10_000
        + n(env!("CARGO_PKG_VERSION_MINOR")) * 100
        + n(env!("CARGO_PKG_VERSION_PATCH"))
}

struct Ligne {
    utc_ms: i64,
    date: String,
    note: Option<String>,
}

struct Bloc {
    id: i64,
    nom: String,
    lignes: Vec<Ligne>,
}

/// Les catégories demandées (toutes si `categories` est vide), dans l'ordre du tiroir, tampons du plus
/// récent au plus ancien. L'`id` est celui de TimeStamp quand la catégorie en vient.
fn rassembler<Tz: TimeZone>(base: &Base, categories: &[i64], o: &OptionsExport<'_, Tz>) -> Resultat<Vec<Bloc>> {
    let mut blocs = Vec::new();
    for c in base.categories()? {
        if !categories.is_empty() && !categories.contains(&c.id) {
            continue;
        }
        let lignes = base
            .tampons(c.id, None, None)?
            .into_iter()
            .map(|t| {
                let d = o.fuseau.timestamp_millis_opt(t.utc_ms).single().expect("instant valide");
                Ligne { utc_ms: t.utc_ms, date: dates::date_heure(&d, o.langue, o.format), note: t.note }
            })
            .collect();
        blocs.push(Bloc { id: c.ts_id.unwrap_or(c.id), nom: c.nom, lignes });
    }
    Ok(blocs)
}

pub fn exporter_csv<Tz: TimeZone>(base: &Base, categories: &[i64], o: &OptionsExport<'_, Tz>) -> Resultat<String> {
    let mut s = format!("Category ID,Category name,UNIX time,Date ({}),Text\r\n", o.nom_fuseau);
    for b in rassembler(base, categories, o)? {
        for l in &b.lignes {
            s += &format!(
                "{},{},{},{},{}\r\n",
                b.id,
                entre_guillemets(&b.nom),
                l.utc_ms.div_euclid(1000),
                entre_guillemets(&l.date),
                entre_guillemets(l.note.as_deref().unwrap_or(""))
            );
        }
    }
    Ok(s)
}

fn entre_guillemets(t: &str) -> String {
    format!("\"{}\"", t.replace('"', "\"\""))
}

pub fn exporter_xml<Tz: TimeZone>(
    base: &Base,
    categories: &[i64],
    maintenant: &DateTime<Tz>,
    o: &OptionsExport<'_, Tz>,
) -> Resultat<String>
where
    Tz::Offset: Display,
{
    let blocs = rassembler(base, categories, o)?;
    let mut s = String::from("<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>");
    s += &format!(
        "<timestamp exportTime=\"{}\" timezone=\"{}\">",
        xml(&maintenant.format("%Y-%m-%d %H:%M").to_string(), true),
        xml(o.nom_fuseau, true)
    );
    if blocs.is_empty() {
        s += "<categories />";
    } else {
        s += "<categories>";
        for b in &blocs {
            s += &format!("<category id=\"{}\" name=\"{}\">", b.id, xml(&b.nom, true));
            if b.lignes.is_empty() {
                s += "<stamps />";
            } else {
                s += "<stamps>";
                for l in &b.lignes {
                    s += &format!("<stamp utcTimeInMillis=\"{}\">", l.utc_ms);
                    s += &element("date", Some(&l.date));
                    s += &element("text", l.note.as_deref());
                    s += "</stamp>";
                }
                s += "</stamps>";
            }
            s += "</category>";
        }
        s += "</categories>";
    }
    s += &format!(
        "<exportedby><app name=\"Horodate\" version=\"{}\" versionCode=\"{}\" />{}{}</exportedby>",
        env!("CARGO_PKG_VERSION"),
        code_de_version(),
        element("device", Some(o.appareil)),
        element("platform", Some(o.systeme)),
    );
    s += "</timestamp>";
    Ok(s)
}

/// `<nom />` sans contenu ; sinon `<nom>…</nom>`, même vide, comme quand Android reçoit un texte vide.
fn element(nom: &str, contenu: Option<&str>) -> String {
    match contenu {
        None => format!("<{nom} />"),
        Some(t) => format!("<{nom}>{}</{nom}>", xml(t, false)),
    }
}

/// Échappement du sérialiseur XML d'Android (KXmlSerializer) en UTF-8 : `&`, `<`, `>` toujours ; `"` dans
/// les attributs ; retours à la ligne et tabulations gardés dans le texte, en `&#10;` dans les attributs ;
/// caractères hors du plan de base (émojis) en référence numérique. Les caractères interdits en XML, qu'Android
/// refuse, sont omis.
fn xml(t: &str, attribut: bool) -> String {
    let mut s = String::with_capacity(t.len());
    for c in t.chars() {
        match c {
            '\n' | '\r' | '\t' if attribut => s += &format!("&#{};", c as u32),
            '\n' | '\r' | '\t' => s.push(c),
            '&' => s += "&amp;",
            '>' => s += "&gt;",
            '<' => s += "&lt;",
            '"' if attribut => s += "&quot;",
            c if (c as u32) > 0xFFFF => s += &format!("&#{};", c as u32),
            c if ('\u{20}'..='\u{D7FF}').contains(&c) || ('\u{E000}'..='\u{FFFD}').contains(&c) => s.push(c),
            _ => {}
        }
    }
    s
}

pub fn exporter_texte<Tz: TimeZone>(base: &Base, categories: &[i64], o: &OptionsExport<'_, Tz>) -> Resultat<String> {
    let mut s = String::new();
    for b in rassembler(base, categories, o)? {
        for l in &b.lignes {
            if !s.is_empty() {
                s.push('\n');
            }
            s += &l.date;
            s.push('\n');
            s += l.note.as_deref().unwrap_or("");
            s.push('\n');
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::{FormatHeure, Langue};
    use chrono::FixedOffset;

    fn base() -> (Base, i64) {
        let mut b = Base::en_memoire().unwrap();
        let c = b.creer_categorie("a \"b\" & <c>").unwrap();
        b.tamponner(c, 1_000_000_001_999, None).unwrap();
        b.tamponner(c, 1_000_000_002_000, Some("")).unwrap();
        b.tamponner(c, 1_000_000_003_000, Some("dit \"oui\"\ndeux & <trois> 😀")).unwrap();
        (b, c)
    }

    fn options(f: &FixedOffset) -> OptionsExport<'_, FixedOffset> {
        OptionsExport {
            fuseau: f,
            nom_fuseau: "Europe/Paris CET",
            langue: Langue::Anglais,
            format: FormatHeure::default(),
            appareil: "Fabricant/Modèle",
            systeme: "Android",
        }
    }

    #[test]
    fn csv() {
        let (b, _) = base();
        let f = FixedOffset::east_opt(3600).unwrap();
        let s = exporter_csv(&b, &[], &options(&f)).unwrap();
        assert_eq!(
            s,
            "Category ID,Category name,UNIX time,Date (Europe/Paris CET),Text\r\n\
             1,\"a \"\"b\"\" & <c>\",1000000003,\"9 Sept 2001 (Sun) 02:46:43\",\"dit \"\"oui\"\"\ndeux & <trois> 😀\"\r\n\
             1,\"a \"\"b\"\" & <c>\",1000000002,\"9 Sept 2001 (Sun) 02:46:42\",\"\"\r\n\
             1,\"a \"\"b\"\" & <c>\",1000000001,\"9 Sept 2001 (Sun) 02:46:41\",\"\"\r\n"
        );
    }

    #[test]
    fn xml_comme_android() {
        let (b, _) = base();
        let f = FixedOffset::east_opt(3600).unwrap();
        let maintenant = f.timestamp_millis_opt(1_795_973_400_000).unwrap();
        let s = exporter_xml(&b, &[], &maintenant, &options(&f)).unwrap();
        let attendu = format!(
            "<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>\
             <timestamp exportTime=\"2026-11-29 18:30\" timezone=\"Europe/Paris CET\"><categories>\
             <category id=\"1\" name=\"a &quot;b&quot; &amp; &lt;c&gt;\"><stamps>\
             <stamp utcTimeInMillis=\"1000000003000\"><date>9 Sept 2001 (Sun) 02:46:43</date>\
             <text>dit \"oui\"\ndeux &amp; &lt;trois&gt; &#128512;</text></stamp>\
             <stamp utcTimeInMillis=\"1000000002000\"><date>9 Sept 2001 (Sun) 02:46:42</date><text></text></stamp>\
             <stamp utcTimeInMillis=\"1000000001999\"><date>9 Sept 2001 (Sun) 02:46:41</date><text /></stamp>\
             </stamps></category></categories>\
             <exportedby><app name=\"Horodate\" version=\"{}\" versionCode=\"{}\" />\
             <device>Fabricant/Modèle</device><platform>Android</platform></exportedby></timestamp>",
            env!("CARGO_PKG_VERSION"),
            code_de_version()
        );
        assert_eq!(s, attendu);
        assert_eq!(xml("a\nb\t\"", true), "a&#10;b&#9;&quot;");
        assert_eq!(xml("x\u{1}y", false), "xy");
    }

    #[test]
    fn xml_categorie_vide() {
        let mut b = Base::en_memoire().unwrap();
        b.creer_categorie("vide").unwrap();
        let f = FixedOffset::east_opt(0).unwrap();
        let s = exporter_xml(&b, &[], &f.timestamp_millis_opt(0).unwrap(), &options(&f)).unwrap();
        assert!(s.contains("<category id=\"1\" name=\"vide\"><stamps /></category>"), "{s}");
    }

    #[test]
    fn texte() {
        let (b, _) = base();
        let f = FixedOffset::east_opt(3600).unwrap();
        let s = exporter_texte(&b, &[], &options(&f)).unwrap();
        assert_eq!(
            s,
            "9 Sept 2001 (Sun) 02:46:43\ndit \"oui\"\ndeux & <trois> 😀\n\n\
             9 Sept 2001 (Sun) 02:46:42\n\n\n\
             9 Sept 2001 (Sun) 02:46:41\n\n"
        );
    }

    #[test]
    fn version_entiere() {
        let v = code_de_version();
        assert_eq!(v / 10_000, env!("CARGO_PKG_VERSION_MAJOR").parse::<u32>().unwrap());
    }
}
