//! Medienimport: kopiert Bild-Bytes unter
//! `.thoughtloom-data/media/<sha256>.<ext>` (absolut: `store.parent/media/...`,
//! Referenz im Store: `media/<sha256>.<ext>`) und legt dazu ein
//! `kind=image`-Objekt plus Placement ueber die bestehenden
//! [`StoreWriter`]-APIs an ([`Mutation::SpawnObject`] via
//! [`StoreWriter::apply`], Canvas-View-Aufloesung wie
//! [`Database::canvas_view_id`]: `canvas` bevorzugt, sonst die aelteste lebende
//! View). Der Dateiname (`content`) ist der Quelldateiname; die Referenz steht
//! in **beiden** Textattributen `media` (bestehende Konvention:
//! [`Node::media`](thoughtloom_core::Node::media), [`MEDIA_ATTR`]) und `media_path`
//! (Phase-6.1-Vertrag, [`MEDIA_PATH_ATTR`]).
//!
//! * Formate: PNG, JPG/JPEG, GIF, WEBP, BMP. Geprueft wird nur der Kopf,
//!   nicht dekodiert ([`looks_like_image`]). **Kein SVG** — `image` (der
//!   Dekodierer der Anzeige) kann SVG nicht lesen, ein importiertes SVG
//!   waere nie sichtbar geworden.
//! * Deduplikation per SHA-256 ueber die Dateibytes: existiert die Zieldatei,
//!   wird nicht erneut kopiert (zwei Objekte teilen sich dann die Referenz).
//! * Fehlende Pfade, Verzeichnisse und fremde Suffixe sind explizite Fehler
//!   ([`CoreError::InvalidMutation`]); unbekannte Koepfe ebenfalls.
//! * Nur Import: die Anzeige liegt in [`crate::image`] (Dekodierung,
//!   GPU-Texture, Bildpass in [`crate::gpu`]). Ein `kind=image`-Zettel zeigt
//!   das Bild im vollen LOD; im Block-LOD bleibt der Rollenblock.

use std::path::{Path, PathBuf};

use thoughtloom_core::{CoreError, Database, Mutation, NodeKind, ObjectId, StoreWriter};
use sha2::{Digest, Sha256};

/// Attributschluessel der Medienreferenz (bestehende Konvention, vgl.
/// [`Node::media`](thoughtloom_core::Node::media)).
pub const MEDIA_ATTR: &str = "media";

/// Attributschluessel des Phase-6.1-Vertrags (gleicher Wert wie [`MEDIA_ATTR`]).
pub const MEDIA_PATH_ATTR: &str = "media_path";

/// Medienverzeichnis relativ zum Store-Verzeichnis (`store.parent/media`).
pub const MEDIA_DIR: &str = "media";

/// PNG-Magie (erste 8 Bytes).
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Akzeptierte Suffixe (kleingeschrieben, ohne Punkt).
///
/// Dieselbe Menge, die [`crate::image`] dekodieren kann: PNG, JPG/JPEG, GIF,
/// BMP, WebP. **Kein SVG** — `image` kann SVG nicht dekodieren, ein
/// importiertes SVG haette also nie ein Bild ergeben.
const IMAGE_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];

/// `true`, wenn der Suffix ein Bildsuffix ist (ohne FS-Zugriff).
pub fn is_image_file(path: impl AsRef<Path>) -> bool {
    extension_of(path.as_ref()).is_some_and(|ext| IMAGE_EXTS.contains(&ext.as_str()))
}

/// Referenz (`media/<sha256>.<ext>`) zu Hash und Extension.
pub fn media_rel_for_hash(hash_hex: &str, ext: &str) -> String {
    format!("{MEDIA_DIR}/{hash_hex}.{ext}")
}

/// Verzeichnis, unter dem die Medienreferenzen eines Stores liegen
/// (`store.parent`, weil die Referenzen `media/<sha256>.<ext>` relativ zum
/// Store-Verzeichnis sind). Die eine Regel fuer Import und Anzeige.
///
/// Nimmt den blanken Storepfad, nicht den [`StoreWriter`]: der Renderpfad darf
/// keine zweite Schreibverbindung zum Store oeffnen.
pub fn media_root(store_path: &Path) -> Option<PathBuf> {
    store_path.parent().map(Path::to_path_buf)
}

/// Importiert ein Bild als `kind=image`-Objekt plus Placement.
///
/// `x`/`y` ist die obere linke Ecke (Canvas-Konvention). Gibt die neue
/// Objekt-ID zurueck (uuid4 wie im Store).
///
/// Fehler: [`CoreError::InvalidMutation`] bei fehlendem Pfad, Verzeichnis,
/// fremdem Suffix oder unlesbarem Kopf; [`CoreError::UnknownWorkspace`] bei
/// unbekanntem Raum; [`CoreError::NoCanvasView`] ohne lebende View.
pub fn import_image(
    path: impl AsRef<Path>,
    writer: &mut StoreWriter,
    workspace: &str,
    x: f64,
    y: f64,
) -> Result<ObjectId, CoreError> {
    if !x.is_finite() || !y.is_finite() {
        return Err(CoreError::InvalidMutation(
            "import_image: x/y ist nicht endlich".to_string(),
        ));
    }
    let path = path.as_ref();
    if !path.is_file() {
        return Err(CoreError::InvalidMutation(format!(
            "import_image: {} fehlt oder ist kein lesbares Bild",
            path.display()
        )));
    }
    let Some(ext) = extension_of(path) else {
        return Err(CoreError::InvalidMutation(format!(
            "import_image: {} hat keinen Bild-Suffix",
            path.display()
        )));
    };
    if !IMAGE_EXTS.contains(&ext.as_str()) {
        return Err(CoreError::InvalidMutation(format!(
            "import_image: {} ist kein Bildformat (.{ext})",
            path.display()
        )));
    }
    let bytes = std::fs::read(path)?;
    if !looks_like_image(&bytes) {
        return Err(CoreError::InvalidMutation(format!(
            "import_image: {} hat keinen bekannten Bild-Kopf",
            path.display()
        )));
    }
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let hash_hex = format!("{:x}", hasher.finalize());
    let rel = media_rel_for_hash(&hash_hex, &ext);

    let store_dir = media_root(writer.path()).ok_or_else(|| {
        CoreError::InvalidMutation("import_image: Store-Pfad ohne Verzeichnis".to_string())
    })?;
    let dst = store_dir.join(&rel);
    if !dst.is_file() {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Erst hier kopieren (Dedup per Hash: vorhandene Datei bleibt).
        // `copy` statt `rename`: die Quelle bleibt erhalten.
        std::fs::copy(path, &dst)?;
    }

    // Canvas-View wie `Database::canvas_view_id` (`canvas` bevorzugt, sonst die
    // aelteste lebende View). `Database` lesen, schreiben nur via `apply`.
    let db = Database::open(writer.path())?;
    db.workspace(workspace)?;
    let Some(view) = db.canvas_view_id(workspace)? else {
        return Err(CoreError::NoCanvasView(workspace.to_string()));
    };
    let content = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| rel.clone());
    let id = uuid::Uuid::new_v4().to_string();
    writer.apply(&[Mutation::SpawnObject {
        view,
        workspace: workspace.to_string(),
        id: id.clone(),
        kind: NodeKind::image(),
        content,
        attrs: vec![
            (MEDIA_ATTR.to_string(), rel.clone()),
            (MEDIA_PATH_ATTR.to_string(), rel),
        ],
        x,
        y,
        w: 0.0,
        h: 0.0,
        ord: 0.0,
    }])?;
    Ok(id)
}

/// Kleingeschriebene Extension ohne Punkt; `None` ohne Extension.
fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_lowercase())
        .filter(|ext| !ext.is_empty())
}

/// Minimaler Kopf-Check, ohne Dekodieren: PNG-Magie, JPEG-SOI (`FF D8 FF`),
/// `GIF87a`/`GIF89a`, RIFF/WEBP, BMP-`BM`.
///
/// ponytail: nur Kopfbytes, kein Dekodierer — ein falsch beschrifteter Kopf
/// kommt durch. Reicht, weil der Import die Datei ohnehin nur kopiert und
/// keine Bytes interpretiert; die Anzeige ([`crate::image`]) dekodiert und
/// meldet einen unlesbaren Kopf dort einmal.
fn looks_like_image(bytes: &[u8]) -> bool {
    if bytes.starts_with(&PNG_MAGIC) {
        return true;
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return true;
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return true;
    }
    // RIFF-Container: `RIFF<4 Byte Groesse>WEBP`.
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return true;
    }
    bytes.starts_with(b"BM")
}

#[cfg(test)]
mod tests {
    use super::*;
    use thoughtloom_core::Database;
    use rusqlite::{params, Connection};
    use std::collections::HashSet;

    /// 1x1-PNG (rot): gueltiger Kopf, kleine Bytes, stabiler SHA-256.
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x05, 0xFE, 0xD4, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    const TEST_SCHEMA: &str = "
        CREATE TABLE workspaces (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, created TEXT NOT NULL
        );
        CREATE TABLE objects (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, kind TEXT NOT NULL,
            content TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE attributes (
            object_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
            type TEXT NOT NULL, PRIMARY KEY(object_id, key),
            FOREIGN KEY(object_id) REFERENCES objects(id)
        );
        CREATE TABLE relations (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, source TEXT NOT NULL,
            predicate TEXT NOT NULL, target TEXT NOT NULL, created TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0, cascaded INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE views (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, name TEXT NOT NULL,
            config TEXT NOT NULL, created TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE placements (
            view_id TEXT NOT NULL, object_id TEXT NOT NULL, x REAL NOT NULL,
            y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL, z INTEGER NOT NULL,
            ord REAL NOT NULL, collapsed INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(view_id, object_id)
        );
        CREATE TABLE events (
            id INTEGER PRIMARY KEY AUTOINCREMENT, workspace TEXT NOT NULL,
            action TEXT NOT NULL, payload TEXT NOT NULL, created TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE search_fts USING fts5(
            content, workspace, object_id UNINDEXED, tokenize='unicode61'
        );
        PRAGMA user_version=6;
    ";

    struct TempStore {
        dir: PathBuf,
        path: PathBuf,
    }

    impl TempStore {
        fn new() -> TempStore {
            let dir = std::env::temp_dir().join(format!("thoughtloom-media-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("store.sqlite3");
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(TEST_SCHEMA).unwrap();
            conn.execute(
                "INSERT INTO workspaces VALUES('ws', 'Raum', '2026-01-01T00:00:00')",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO views VALUES('view-1', 'ws', 'canvas', '{}', '2026-01-01T00:00:00', 0)",
                params![],
            )
            .unwrap();
            conn.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
            drop(conn);
            TempStore { dir, path }
        }

        fn writer(&self) -> StoreWriter {
            StoreWriter::open(&self.path).unwrap()
        }

        fn db(&self) -> Database {
            Database::open(&self.path).unwrap()
        }

        fn media_files(&self) -> HashSet<PathBuf> {
            let dir = self.dir.join(MEDIA_DIR);
            let mut out = HashSet::new();
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    out.insert(entry.path());
                }
            }
            out
        }
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn write_png(dir: &Path, name: &str) -> PathBuf {
        let src = dir.join(name);
        std::fs::write(&src, TINY_PNG).unwrap();
        src
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        format!("{:x}", hasher.finalize())
    }

    #[test]
    fn import_legt_sha256_datei_und_bildnode_mit_media_path_an() {
        let store = TempStore::new();
        let src = write_png(&store.dir, "bild.png");
        let mut writer = store.writer();
        let id = import_image(&src, &mut writer, "ws", 100.0, 200.0).unwrap();
        assert!(!id.is_empty());
        drop(writer);

        let rel = media_rel_for_hash(&sha256_hex(TINY_PNG), "png");
        assert_eq!(rel, format!("{MEDIA_DIR}/{}.png", sha256_hex(TINY_PNG)));
        let dst = store.dir.join(&rel);
        assert!(dst.is_file(), "SHA-256-Datei fehlt: {}", dst.display());
        assert_eq!(std::fs::read(&dst).unwrap(), TINY_PNG);

        let db = store.db();
        let node = db.node(&id).unwrap().unwrap();
        assert_eq!(node.kind.as_str(), "image");
        assert_eq!(node.content, "bild.png");
        assert_eq!(node.attr(MEDIA_ATTR), Some(rel.as_str()));
        assert_eq!(node.attr(MEDIA_PATH_ATTR), Some(rel.as_str()));
        let placement = db.placement("view-1", &id).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (100.0, 200.0));
    }

    #[test]
    fn import_dedupliziert_per_hash() {
        let store = TempStore::new();
        let src = write_png(&store.dir, "bild.png");
        let mut writer = store.writer();
        let first = import_image(&src, &mut writer, "ws", 0.0, 0.0).unwrap();
        let files_before = store.media_files();
        let second = import_image(&src, &mut writer, "ws", 50.0, 60.0).unwrap();
        drop(writer);

        assert_ne!(first, second, "zwei Objekte, eine Datei");
        assert_eq!(store.media_files(), files_before);
        assert_eq!(store.media_files().len(), 1);

        let db = store.db();
        let rel_first = db.node(&first).unwrap().unwrap();
        let rel_second = db.node(&second).unwrap().unwrap();
        assert_eq!(rel_first.attr(MEDIA_PATH_ATTR), rel_second.attr(MEDIA_PATH_ATTR));
    }

    #[test]
    fn import_weist_fehlende_und_fremde_eingaben_ab() {
        let store = TempStore::new();
        let mut writer = store.writer();
        assert!(matches!(
            import_image(store.dir.join("fehlt.png"), &mut writer, "ws", 0.0, 0.0),
            Err(CoreError::InvalidMutation(_))
        ));
        assert!(matches!(
            import_image(&store.dir, &mut writer, "ws", 0.0, 0.0),
            Err(CoreError::InvalidMutation(_))
        ));
        let txt = store.dir.join("text.txt");
        std::fs::write(&txt, b"text").unwrap();
        assert!(!is_image_file(&txt));
        assert!(matches!(
            import_image(&txt, &mut writer, "ws", 0.0, 0.0),
            Err(CoreError::InvalidMutation(_))
        ));
        let bad = store.dir.join("fake.png");
        std::fs::write(&bad, vec![0u8; 64]).unwrap();
        assert!(matches!(
            import_image(&bad, &mut writer, "ws", 0.0, 0.0),
            Err(CoreError::InvalidMutation(_))
        ));
    }

    /// Kopfdaten der drei nachgeruesteten Formate — nur so viele Bytes, wie
    /// der Kopf-Check liest (der Import dekodiert nichts).
    const GIF_HEAD: &[u8] = b"GIF89a\x01\x00\x01\x00";
    const WEBP_HEAD: &[u8] = b"RIFF\x1a\x00\x00\x00WEBPVP8 ";
    const BMP_HEAD: &[u8] = b"BM\x3a\x00\x00\x00";

    #[test]
    fn import_nimmt_gif_webp_und_bmp_an() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let mut ids = Vec::new();
        for (name, bytes) in [
            ("bild.gif", GIF_HEAD),
            ("bild.webp", WEBP_HEAD),
            ("bild.bmp", BMP_HEAD),
        ] {
            let src = store.dir.join(name);
            std::fs::write(&src, bytes).unwrap();
            assert!(is_image_file(&src), "{name} gilt nicht als Bild");
            ids.push((
                name,
                bytes,
                import_image(&src, &mut writer, "ws", 0.0, 0.0).unwrap(),
            ));
        }
        drop(writer);

        let db = store.db();
        for (name, bytes, id) in ids {
            let ext = name.rsplit('.').next().unwrap();
            let rel = media_rel_for_hash(&sha256_hex(bytes), ext);
            let node = db.node(&id).unwrap().unwrap();
            assert_eq!(node.kind.as_str(), "image", "{name}");
            assert_eq!(node.attr(MEDIA_PATH_ATTR), Some(rel.as_str()), "{name}");
            assert!(store.dir.join(&rel).is_file(), "{name}: Datei fehlt");
        }
    }

    /// SVG ist kein Bildformat mehr: `image` kann es nicht dekodieren, also
    /// nimmt auch der Import es nicht an (Import und Anzeige dieselbe Liste).
    #[test]
    fn svg_gilt_nicht_mehr_als_bild() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let svg = store.dir.join("bild.svg");
        std::fs::write(
            &svg,
            b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        )
        .unwrap();
        assert!(!is_image_file(&svg));
        assert!(matches!(
            import_image(&svg, &mut writer, "ws", 0.0, 0.0),
            Err(CoreError::InvalidMutation(_))
        ));
    }
}
