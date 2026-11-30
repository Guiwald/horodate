//! La base de Horodate (SQLite, un seul fichier dans le dossier privé de l'app).
//!
//! Rien n'est effacé pour de bon : une suppression pose `supprime_rev`. C'est ce qui permet à la
//! synchronisation avec TimeStamp de savoir qu'un tampon a été retiré, au lieu de le faire revenir.
//!
//! Chaque écriture prend un numéro de révision croissant (`meta.rev`) : la synchro compare ces numéros,
//! pas des heures, pour savoir ce qui a changé ici depuis le dernier import.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

pub type Resultat<T> = Result<T, Erreur>;

#[derive(Debug)]
pub enum Erreur {
    Sqlite(rusqlite::Error),
    Format(String),
    Introuvable(String),
}

impl std::fmt::Display for Erreur {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Erreur::Sqlite(e) => write!(f, "base : {e}"),
            Erreur::Format(e) => write!(f, "fichier illisible : {e}"),
            Erreur::Introuvable(e) => write!(f, "introuvable : {e}"),
        }
    }
}

impl std::error::Error for Erreur {}

impl From<rusqlite::Error> for Erreur {
    fn from(e: rusqlite::Error) -> Self {
        Erreur::Sqlite(e)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Categorie {
    pub id: i64,
    pub nom: String,
    pub ordre: i64,
    /// Identifiant de la catégorie correspondante dans TimeStamp, si elle y existe.
    pub ts_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tampon {
    pub id: i64,
    pub categorie_id: i64,
    /// Instant du tampon, en millisecondes depuis 1970 (UTC), comme `utcTimeInMillis` de TimeStamp.
    pub utc_ms: i64,
    /// `None` : jamais de note (`null` chez TimeStamp) ; `Some("")` : note vidée.
    pub note: Option<String>,
    /// Heure à laquelle le tampon a été fait, si on l'a changée depuis (`date_first` chez TimeStamp).
    /// `None` pour les plus vieux tampons de TimeStamp, qui ne la gardaient pas.
    pub utc_origine_ms: Option<i64>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (cle TEXT PRIMARY KEY, valeur INTEGER NOT NULL);
INSERT OR IGNORE INTO meta (cle, valeur) VALUES ('schema', 1), ('rev', 0);

CREATE TABLE IF NOT EXISTS categorie (
    id INTEGER PRIMARY KEY,
    nom TEXT NOT NULL,
    ordre INTEGER NOT NULL,
    ts_id INTEGER UNIQUE,
    cree_ms INTEGER NOT NULL,
    rev INTEGER NOT NULL,
    supprime_rev INTEGER
);

CREATE TABLE IF NOT EXISTS tampon (
    id INTEGER PRIMARY KEY,
    categorie_id INTEGER NOT NULL REFERENCES categorie(id),
    utc_ms INTEGER NOT NULL,
    note TEXT,
    utc_origine_ms INTEGER,
    cree_ms INTEGER NOT NULL,
    rev INTEGER NOT NULL,
    supprime_rev INTEGER
);
CREATE INDEX IF NOT EXISTS tampon_par_categorie ON tampon (categorie_id, utc_ms DESC);

CREATE TABLE IF NOT EXISTS reglage (cle TEXT PRIMARY KEY, valeur TEXT NOT NULL);

-- Dernier instantané importé de TimeStamp : la synchro le compare au suivant.
CREATE TABLE IF NOT EXISTS ts_categorie (
    ts_id INTEGER PRIMARY KEY,
    nom TEXT NOT NULL
);
-- `ts_id` : `_id` du tampon dans TimeStamp, connu quand l'instantané vient d'une sauvegarde (NULL s'il
-- vient d'un export JSON, qui ne le donne pas).
CREATE TABLE IF NOT EXISTS ts_tampon (
    ts_id INTEGER,
    ts_categorie_id INTEGER NOT NULL,
    utc_ms INTEGER NOT NULL,
    note TEXT,
    tampon_id INTEGER
);
";

pub struct Base {
    pub(crate) conn: Connection,
}

pub fn maintenant_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Base {
    pub fn ouvrir(chemin: &Path) -> Resultat<Base> {
        Self::preparer(Connection::open(chemin)?)
    }

    pub fn en_memoire() -> Resultat<Base> {
        Self::preparer(Connection::open_in_memory()?)
    }

    fn preparer(conn: Connection) -> Resultat<Base> {
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Base { conn })
    }

    /// Prend le numéro de révision suivant (à appeler dans la transaction de l'écriture).
    pub(crate) fn revision_suivante(conn: &Connection) -> Resultat<i64> {
        conn.execute("UPDATE meta SET valeur = valeur + 1 WHERE cle = 'rev'", [])?;
        Ok(conn.query_row("SELECT valeur FROM meta WHERE cle = 'rev'", [], |r| r.get(0))?)
    }

    pub fn revision(&self) -> Resultat<i64> {
        Ok(self.conn.query_row("SELECT valeur FROM meta WHERE cle = 'rev'", [], |r| r.get(0))?)
    }

    // ── Catégories ──────────────────────────────────────────────────────────────────────────────

    pub fn categories(&self) -> Resultat<Vec<Categorie>> {
        let mut st = self.conn.prepare(
            "SELECT id, nom, ordre, ts_id FROM categorie WHERE supprime_rev IS NULL ORDER BY ordre, id",
        )?;
        let v = st
            .query_map([], |r| Ok(Categorie { id: r.get(0)?, nom: r.get(1)?, ordre: r.get(2)?, ts_id: r.get(3)? }))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn categorie(&self, id: i64) -> Resultat<Categorie> {
        self.conn
            .query_row(
                "SELECT id, nom, ordre, ts_id FROM categorie WHERE id = ?1 AND supprime_rev IS NULL",
                [id],
                |r| Ok(Categorie { id: r.get(0)?, nom: r.get(1)?, ordre: r.get(2)?, ts_id: r.get(3)? }),
            )
            .optional()?
            .ok_or_else(|| Erreur::Introuvable(format!("catégorie {id}")))
    }

    pub fn creer_categorie(&mut self, nom: &str) -> Resultat<i64> {
        let tx = self.conn.transaction()?;
        let rev = Self::revision_suivante(&tx)?;
        let ordre: i64 = tx.query_row(
            "SELECT COALESCE(MAX(ordre), 0) + 1 FROM categorie WHERE supprime_rev IS NULL",
            [],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO categorie (nom, ordre, cree_ms, rev) VALUES (?1, ?2, ?3, ?4)",
            params![nom.trim(), ordre, maintenant_ms(), rev],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    pub fn renommer_categorie(&mut self, id: i64, nom: &str) -> Resultat<()> {
        let tx = self.conn.transaction()?;
        let rev = Self::revision_suivante(&tx)?;
        tx.execute("UPDATE categorie SET nom = ?1, rev = ?2 WHERE id = ?3", params![nom.trim(), rev, id])?;
        tx.commit()?;
        Ok(())
    }

    /// Met la catégorie et ses tampons à la corbeille (rien n'est effacé du fichier).
    pub fn supprimer_categorie(&mut self, id: i64) -> Resultat<()> {
        let tx = self.conn.transaction()?;
        let rev = Self::revision_suivante(&tx)?;
        tx.execute("UPDATE categorie SET supprime_rev = ?1, rev = ?1 WHERE id = ?2", params![rev, id])?;
        tx.execute(
            "UPDATE tampon SET supprime_rev = ?1, rev = ?1 WHERE categorie_id = ?2 AND supprime_rev IS NULL",
            params![rev, id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Range les catégories dans l'ordre donné (les autres gardent leur ordre, après celles-ci).
    pub fn ordonner_categories(&mut self, ids: &[i64]) -> Resultat<()> {
        let tx = self.conn.transaction()?;
        let rev = Self::revision_suivante(&tx)?;
        for (i, id) in ids.iter().enumerate() {
            tx.execute("UPDATE categorie SET ordre = ?1, rev = ?2 WHERE id = ?3", params![i as i64 + 1, rev, id])?;
        }
        tx.commit()?;
        Ok(())
    }

    // ── Tampons ─────────────────────────────────────────────────────────────────────────────────

    pub fn tamponner(&mut self, categorie_id: i64, utc_ms: i64, note: Option<&str>) -> Resultat<i64> {
        let tx = self.conn.transaction()?;
        let rev = Self::revision_suivante(&tx)?;
        tx.execute(
            "INSERT INTO tampon (categorie_id, utc_ms, note, utc_origine_ms, cree_ms, rev) VALUES (?1, ?2, ?3, ?2, ?4, ?5)",
            params![categorie_id, utc_ms, note, maintenant_ms(), rev],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    pub fn modifier_tampon(&mut self, id: i64, utc_ms: i64, note: Option<&str>) -> Resultat<()> {
        let tx = self.conn.transaction()?;
        let rev = Self::revision_suivante(&tx)?;
        tx.execute("UPDATE tampon SET utc_ms = ?1, note = ?2, rev = ?3 WHERE id = ?4", params![utc_ms, note, rev, id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn supprimer_tampons(&mut self, ids: &[i64]) -> Resultat<()> {
        let tx = self.conn.transaction()?;
        let rev = Self::revision_suivante(&tx)?;
        for id in ids {
            tx.execute(
                "UPDATE tampon SET supprime_rev = ?1, rev = ?1 WHERE id = ?2 AND supprime_rev IS NULL",
                params![rev, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn tampon(&self, id: i64) -> Resultat<Tampon> {
        self.conn
            .query_row(
                "SELECT id, categorie_id, utc_ms, note, utc_origine_ms FROM tampon WHERE id = ?1 AND supprime_rev IS NULL",
                [id],
                |r| Ok(Tampon { id: r.get(0)?, categorie_id: r.get(1)?, utc_ms: r.get(2)?, note: r.get(3)?, utc_origine_ms: r.get(4)? }),
            )
            .optional()?
            .ok_or_else(|| Erreur::Introuvable(format!("tampon {id}")))
    }

    /// Les tampons d'une catégorie, du plus récent au plus ancien, éventuellement bornés (ms UTC, inclus).
    pub fn tampons(&self, categorie_id: i64, depuis: Option<i64>, jusqua: Option<i64>) -> Resultat<Vec<Tampon>> {
        let mut st = self.conn.prepare(
            "SELECT id, categorie_id, utc_ms, note, utc_origine_ms FROM tampon
             WHERE categorie_id = ?1 AND supprime_rev IS NULL AND utc_ms >= ?2 AND utc_ms <= ?3
             ORDER BY utc_ms DESC, id DESC",
        )?;
        let v = st
            .query_map(params![categorie_id, depuis.unwrap_or(i64::MIN), jusqua.unwrap_or(i64::MAX)], |r| {
                Ok(Tampon { id: r.get(0)?, categorie_id: r.get(1)?, utc_ms: r.get(2)?, note: r.get(3)?, utc_origine_ms: r.get(4)? })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn nombre_de_tampons(&self, categorie_id: i64) -> Resultat<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM tampon WHERE categorie_id = ?1 AND supprime_rev IS NULL",
            [categorie_id],
            |r| r.get(0),
        )?)
    }

    // ── Réglages ────────────────────────────────────────────────────────────────────────────────

    pub fn reglage(&self, cle: &str) -> Resultat<Option<String>> {
        Ok(self.conn.query_row("SELECT valeur FROM reglage WHERE cle = ?1", [cle], |r| r.get(0)).optional()?)
    }

    pub fn ecrire_reglage(&self, cle: &str, valeur: &str) -> Resultat<()> {
        self.conn.execute(
            "INSERT INTO reglage (cle, valeur) VALUES (?1, ?2) ON CONFLICT(cle) DO UPDATE SET valeur = excluded.valeur",
            params![cle, valeur],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_et_tampons() {
        let mut b = Base::en_memoire().unwrap();
        let a = b.creer_categorie("lecture").unwrap();
        let l = b.creer_categorie(" sport ").unwrap();
        assert_eq!(b.categories().unwrap().iter().map(|c| c.nom.as_str()).collect::<Vec<_>>(), ["lecture", "sport"]);
        b.ordonner_categories(&[l, a]).unwrap();
        assert_eq!(b.categories().unwrap()[0].id, l);

        let t1 = b.tamponner(a, 1_000, Some("Roman")).unwrap();
        let t2 = b.tamponner(a, 3_000, None).unwrap();
        b.tamponner(a, 2_000, Some("Café, à l'ombre\nsur deux lignes")).unwrap();
        let v = b.tampons(a, None, None).unwrap();
        assert_eq!(v.iter().map(|t| t.utc_ms).collect::<Vec<_>>(), [3_000, 2_000, 1_000]);
        assert_eq!(v[1].note.as_deref(), Some("Café, à l'ombre\nsur deux lignes"));
        assert_eq!(b.tampons(a, Some(1_500), Some(2_500)).unwrap().len(), 1);

        b.modifier_tampon(t1, 1_500, Some("Essai")).unwrap();
        assert_eq!(b.tampon(t1).unwrap().note.as_deref(), Some("Essai"));
        b.supprimer_tampons(&[t2]).unwrap();
        assert_eq!(b.nombre_de_tampons(a).unwrap(), 2);
        assert!(b.tampon(t2).is_err());

        b.supprimer_categorie(a).unwrap();
        assert_eq!(b.categories().unwrap().len(), 1);
        assert_eq!(b.nombre_de_tampons(a).unwrap(), 0);
    }

    #[test]
    fn revisions_croissantes_et_reglages() {
        let mut b = Base::en_memoire().unwrap();
        let r0 = b.revision().unwrap();
        let c = b.creer_categorie("x").unwrap();
        b.tamponner(c, 1, None).unwrap();
        assert_eq!(b.revision().unwrap(), r0 + 2);
        assert_eq!(b.reglage("langue").unwrap(), None);
        b.ecrire_reglage("langue", "fr").unwrap();
        b.ecrire_reglage("langue", "ga").unwrap();
        assert_eq!(b.reglage("langue").unwrap().as_deref(), Some("ga"));
    }
}
