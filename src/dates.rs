//! Affichage des dates et des durées (« il y a 3 min »), dans les six langues de Horodate.
//!
//! Le format de la date reprend celui de TimeStamp : « 29 Nov 2026 (Sun) 16:26:47 » — jour sans zéro,
//! mois et jour de la semaine abrégés. En anglais, septembre s'écrit « Sept », comme sur Android.

use chrono::{DateTime, Datelike, TimeZone, Timelike};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Langue {
    Anglais,
    Francais,
    Italien,
    Castillan,
    Valencien,
    Irlandais,
}

impl Langue {
    pub const TOUTES: [Langue; 6] = [
        Langue::Francais,
        Langue::Anglais,
        Langue::Italien,
        Langue::Castillan,
        Langue::Valencien,
        Langue::Irlandais,
    ];

    /// Code utilisé pour les traductions Slint et les réglages.
    pub fn code(self) -> &'static str {
        match self {
            Langue::Anglais => "en",
            Langue::Francais => "fr",
            Langue::Italien => "it",
            Langue::Castillan => "es",
            Langue::Valencien => "ca",
            Langue::Irlandais => "ga",
        }
    }

    pub fn depuis_code(code: &str) -> Option<Langue> {
        let c = code.to_ascii_lowercase();
        let base = c.split(['-', '_', '@']).next().unwrap_or("");
        Some(match base {
            "en" => Langue::Anglais,
            "fr" => Langue::Francais,
            "it" => Langue::Italien,
            "es" => Langue::Castillan,
            "ca" | "va" => Langue::Valencien,
            "ga" => Langue::Irlandais,
            _ => return None,
        })
    }

    /// Nom de la langue, écrit dans la langue elle-même (pour le menu des réglages).
    pub fn nom(self) -> &'static str {
        match self {
            Langue::Anglais => "English",
            Langue::Francais => "Français",
            Langue::Italien => "Italiano",
            Langue::Castillan => "Castellano",
            Langue::Valencien => "Valencià",
            Langue::Irlandais => "Gaeilge",
        }
    }

    fn mois(self) -> [&'static str; 12] {
        match self {
            Langue::Anglais => ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sept", "Oct", "Nov", "Dec"],
            Langue::Francais => [
                "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc.",
            ],
            Langue::Italien => ["gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"],
            Langue::Castillan => ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"],
            Langue::Valencien => [
                "gen.", "febr.", "març", "abr.", "maig", "juny", "jul.", "ag.", "set.", "oct.", "nov.", "des.",
            ],
            Langue::Irlandais => [
                "Ean", "Feabh", "Márta", "Aib", "Beal", "Meith", "Iúil", "Lún", "MFómh", "DFómh", "Samh", "Noll",
            ],
        }
    }

    /// Lundi d'abord (ordre de chrono : `weekday().num_days_from_monday()`).
    fn jours(self) -> [&'static str; 7] {
        match self {
            Langue::Anglais => ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
            Langue::Francais => ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."],
            Langue::Italien => ["lun", "mar", "mer", "gio", "ven", "sab", "dom"],
            Langue::Castillan => ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"],
            Langue::Valencien => ["dl.", "dt.", "dc.", "dj.", "dv.", "ds.", "dg."],
            Langue::Irlandais => ["Luan", "Máirt", "Céad", "Déar", "Aoine", "Sath", "Domh"],
        }
    }
}

/// Réglages d'affichage de l'heure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatHeure {
    pub h24: bool,
    pub secondes: bool,
}

impl Default for FormatHeure {
    fn default() -> Self {
        FormatHeure { h24: true, secondes: true }
    }
}

/// « 29 Nov 2026 (Sun) »
pub fn jour<Tz: TimeZone>(d: &DateTime<Tz>, l: Langue) -> String {
    format!(
        "{} {} {} ({})",
        d.day(),
        l.mois()[d.month0() as usize],
        d.year(),
        l.jours()[d.weekday().num_days_from_monday() as usize]
    )
}

/// « 16:26:47 », « 16:26 », « 4:26:47 pm »…
pub fn heure<Tz: TimeZone>(d: &DateTime<Tz>, f: FormatHeure) -> String {
    let (h, suffixe) = if f.h24 {
        (d.hour(), "")
    } else {
        let h12 = match d.hour() % 12 {
            0 => 12,
            h => h,
        };
        (h12, if d.hour() < 12 { " am" } else { " pm" })
    };
    let hh = if f.h24 { format!("{h:02}") } else { format!("{h}") };
    if f.secondes {
        format!("{hh}:{:02}:{:02}{suffixe}", d.minute(), d.second())
    } else {
        format!("{hh}:{:02}{suffixe}", d.minute())
    }
}

/// « 29 Nov 2026 (Sun) 16:26:47 »
pub fn date_heure<Tz: TimeZone>(d: &DateTime<Tz>, l: Langue, f: FormatHeure) -> String {
    format!("{} {}", jour(d, l), heure(d, f))
}

/// Durée écoulée, comme dans la liste : « 1 min ago », « 31 mins ago », « 18 hours ago », « 1 day ago ».
/// Rien pendant la première minute : TimeStamp n'affiche pas de ligne sous un tampon tout juste fait.
pub fn il_y_a(ecart_ms: i64, l: Langue) -> String {
    let s = ecart_ms.max(0) / 1000;
    let (n, unite) = if s < 60 {
        return String::new();
    } else if s < 3600 {
        (s / 60, Unite::Minute)
    } else if s < 86_400 {
        (s / 3600, Unite::Heure)
    } else if s < 30 * 86_400 {
        (s / 86_400, Unite::Jour)
    } else if s < 365 * 86_400 {
        (s / (30 * 86_400), Unite::Mois)
    } else {
        (s / (365 * 86_400), Unite::An)
    };
    formuler(n, unite, l)
}

#[derive(Clone, Copy)]
enum Unite {
    Minute,
    Heure,
    Jour,
    Mois,
    An,
}

fn formuler(n: i64, u: Unite, l: Langue) -> String {
    let un = n == 1;
    match l {
        Langue::Anglais => {
            let mot = match u {
                Unite::Minute if un => "min",
                Unite::Minute => "mins",
                Unite::Heure if un => "hour",
                Unite::Heure => "hours",
                Unite::Jour if un => "day",
                Unite::Jour => "days",
                Unite::Mois if un => "month",
                Unite::Mois => "months",
                Unite::An if un => "year",
                Unite::An => "years",
            };
            format!("{n} {mot} ago")
        }
        Langue::Francais => {
            let mot = match u {
                Unite::Minute => "min",
                Unite::Heure if un => "heure",
                Unite::Heure => "heures",
                Unite::Jour if un => "jour",
                Unite::Jour => "jours",
                Unite::Mois => "mois",
                Unite::An if un => "an",
                Unite::An => "ans",
            };
            format!("il y a {n} {mot}")
        }
        Langue::Italien => {
            let mot = match u {
                Unite::Minute => "min",
                Unite::Heure if un => "ora",
                Unite::Heure => "ore",
                Unite::Jour if un => "giorno",
                Unite::Jour => "giorni",
                Unite::Mois if un => "mese",
                Unite::Mois => "mesi",
                Unite::An if un => "anno",
                Unite::An => "anni",
            };
            format!("{n} {mot} fa")
        }
        Langue::Castillan => {
            let mot = match u {
                Unite::Minute => "min",
                Unite::Heure if un => "hora",
                Unite::Heure => "horas",
                Unite::Jour if un => "día",
                Unite::Jour => "días",
                Unite::Mois if un => "mes",
                Unite::Mois => "meses",
                Unite::An if un => "año",
                Unite::An => "años",
            };
            format!("hace {n} {mot}")
        }
        Langue::Valencien => {
            let mot = match u {
                Unite::Minute => "min",
                Unite::Heure if un => "hora",
                Unite::Heure => "hores",
                Unite::Jour if un => "dia",
                Unite::Jour => "dies",
                Unite::Mois if un => "mes",
                Unite::Mois => "mesos",
                Unite::An if un => "any",
                Unite::An => "anys",
            };
            format!("fa {n} {mot}")
        }
        Langue::Irlandais => {
            let mot = match u {
                Unite::Minute => "nóim",
                Unite::Heure if un => "uair",
                Unite::Heure => "uair an chloig",
                Unite::Jour if un => "lá",
                Unite::Jour => "lá",
                Unite::Mois if un => "mhí",
                Unite::Mois => "mhí",
                Unite::An if un => "bhliain",
                Unite::An => "bliana",
            };
            format!("{n} {mot} ó shin")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, TimeZone};

    fn d(y: i32, m: u32, j: u32, h: u32, mi: u32, s: u32) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(3600).unwrap().with_ymd_and_hms(y, m, j, h, mi, s).unwrap()
    }

    #[test]
    fn format_timestamp_anglais() {
        let f = FormatHeure::default();
        assert_eq!(date_heure(&d(2026, 11, 29, 16, 26, 47), Langue::Anglais, f), "29 Nov 2026 (Sun) 16:26:47");
        assert_eq!(date_heure(&d(2026, 11, 9, 1, 20, 43), Langue::Anglais, f), "9 Nov 2026 (Mon) 01:20:43");
        assert_eq!(date_heure(&d(2026, 9, 26, 9, 43, 45), Langue::Anglais, f), "26 Sept 2026 (Sat) 09:43:45");
    }

    #[test]
    fn heures_12_et_sans_secondes() {
        let f = FormatHeure { h24: false, secondes: false };
        assert_eq!(heure(&d(2026, 1, 1, 0, 5, 0), f), "12:05 am");
        assert_eq!(heure(&d(2026, 1, 1, 18, 1, 0), f), "6:01 pm");
        let f = FormatHeure { h24: true, secondes: false };
        assert_eq!(heure(&d(2026, 1, 1, 7, 3, 59), f), "07:03");
    }

    #[test]
    fn durees() {
        assert_eq!(il_y_a(30_000, Langue::Anglais), "");
        assert_eq!(il_y_a(31 * 60_000 + 7, Langue::Anglais), "31 mins ago");
        assert_eq!(il_y_a(61_000, Langue::Anglais), "1 min ago");
        assert_eq!(il_y_a(18 * 3_600_000 + 5, Langue::Anglais), "18 hours ago");
        assert_eq!(il_y_a(3_600_000, Langue::Anglais), "1 hour ago");
        assert_eq!(il_y_a(86_400_000 * 2, Langue::Francais), "il y a 2 jours");
        assert_eq!(il_y_a(-5, Langue::Francais), "");
    }

    #[test]
    fn codes_de_langue() {
        assert_eq!(Langue::depuis_code("fr-FR"), Some(Langue::Francais));
        assert_eq!(Langue::depuis_code("ca_ES@valencia"), Some(Langue::Valencien));
        assert_eq!(Langue::depuis_code("de"), None);
        for l in Langue::TOUTES {
            assert_eq!(Langue::depuis_code(l.code()), Some(l));
        }
    }
}
