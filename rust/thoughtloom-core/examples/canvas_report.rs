//! Laedt den echten Store und zeigt, was der Kern liefert.
//!
//! Aufruf aus dem Projektwurzelverzeichnis (dort liegt `.thoughtloom-data/`):
//!
//! ```text
//! cargo run --manifest-path rust/thoughtloom-core/Cargo.toml --example canvas_report
//! cargo run --manifest-path rust/thoughtloom-core/Cargo.toml --example canvas_report -- /pfad/store.sqlite3 main
//! ```
//!
//! Der Store wird nur gelesen; es wird nichts geschrieben.

use std::path::PathBuf;

use thoughtloom_core::{CanvasSession, Database, Point, Viewport};

fn main() -> thoughtloom_core::Result<()> {
    let mut args = std::env::args().skip(1);
    let db_path = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(thoughtloom_core::DEFAULT_DB_REL_PATH));

    let db = Database::open(&db_path)?;
    println!("Store:       {}", db.path().display());
    println!("read_only:   {}", db.read_only());
    println!("user_version: {}", db.schema_version()?);

    let workspaces = db.workspaces()?;
    println!("Raeume:");
    for ws in &workspaces {
        println!("  - {} ({})", ws.id, ws.name);
    }

    let workspace = match args.next() {
        Some(ws) => ws,
        None => match busiest_workspace(&db)? {
            Some(ws) => ws,
            None => {
                println!("\nKein Raum mit Canvas-View gefunden.");
                return Ok(());
            }
        },
    };

    let snapshot = db.snapshot(&workspace)?;
    println!(
        "\nRaum {workspace}: {} Objekte, {} Kanten, {} Views, Canvas-View {:?}",
        snapshot.nodes.len(),
        snapshot.edges.len(),
        snapshot.views.len(),
        snapshot.canvas_view_id
    );

    let view = db.canvas_view(&workspace)?;
    println!(
        "Canvas-View {}/{:?}: {} platzierte Nodes, {} sichtbare Kanten",
        view.view_id,
        view.name,
        view.nodes.len(),
        view.edges.len()
    );
    println!(
        "Kamera: center=({:.2}, {:.2}) zoom={}",
        view.camera.center.x, view.camera.center.y, view.camera.zoom
    );

    let mut roles: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    let mut unbekannt = 0usize;
    for node in &view.nodes {
        *roles.entry(node.role().as_str()).or_default() += 1;
        match node.node.role_attr.as_deref() {
            Some(raw) if !thoughtloom_core::Role::is_known(raw) => unbekannt += 1,
            None => unbekannt += 1,
            _ => {}
        }
    }
    println!("Rollen: {roles:?} (unbekannt/fehlend: {unbekannt})");

    if let Some(bounds) = view.bounds() {
        println!(
            "Inhalt: x {:.0}..{:.0}, y {:.0}..{:.0}",
            bounds.min_x(),
            bounds.max_x(),
            bounds.min_y(),
            bounds.max_y()
        );
    }

    let viewport = Viewport::new(1920.0, 1080.0);
    let mut session = CanvasSession::from_view(view, viewport);
    session.fit_all(80.0);

    if let Some(edge) = session.edges().first() {
        println!(
            "Erste Kante {:?}: {} -> {} (beide Enden platziert: {})",
            edge.predicate,
            session.node_by_id(&edge.source).map(|n| n.id()).unwrap_or("?"),
            session.node_by_id(&edge.target).map(|n| n.id()).unwrap_or("?"),
            session.rank_of(&edge.source).is_some() && session.rank_of(&edge.target).is_some()
        );
    }
    let visible = session.visible_ranks(600.0);
    println!(
        "\nSitzung: {} Nodes, sichtbar bei zoom {:.3}: {} (mit 600 px Marge)",
        session.nodes().len(),
        session.camera().zoom,
        visible.len()
    );

    // Hit-Test in der Bildmitte gegen die erste sichtbare Node.
    if let Some(rank) = visible.first() {
        let node = session.node(*rank).expect("Rang aus dem Index");
        let screen = session.screen_at(node.rect.center());
        match session.hit_test(screen) {
            Some(hit) => println!(
                "Hit-Test in der Mitte von {} -> {} (Rolle {:?}, {}x{})",
                node.id(),
                session.node(hit).map(|n| n.id()).unwrap_or("?"),
                node.role(),
                node.rect.w,
                node.rect.h
            ),
            None => println!("Hit-Test in der Mitte von {} -> kein Treffer", node.id()),
        }
    }

    // Kamera um einen Pixelanker zoomen: der Weltanker bleibt stehen.
    session.set_zoom(0.5);
    let anchor = Point::new(viewport.width * 0.5, viewport.height * 0.5);
    let before = session.world_at(anchor);
    session.wheel(anchor, 120.0);
    let after = session.world_at(anchor);
    println!(
        "Zoom-Anker stabil: Abweichung {:.6} px (zoom jetzt {:.3})",
        before.distance(after) * session.camera().zoom,
        session.camera().zoom
    );

    session.record_pose();
    println!("Vorgemerkte Mutationen: {}", session.pending().len());
    Ok(())
}

/// Der Raum mit den meisten platzierten Nodes (die echte Last des Stores).
///
/// Raeume ohne View sind kein Fehler (dann 0 Nodes); echte Lesefehler
/// werden weitergereicht.
fn busiest_workspace(db: &Database) -> thoughtloom_core::Result<Option<String>> {
    let mut best: Option<(usize, String)> = None;
    for ws in db.workspaces()? {
        let nodes = match db.canvas_view(&ws.id) {
            Ok(view) => view.nodes.len(),
            Err(thoughtloom_core::CoreError::NoCanvasView(_)) => 0,
            Err(err) => return Err(err),
        };
        if best.as_ref().is_none_or(|(count, _)| nodes > *count) {
            best = Some((nodes, ws.id));
        }
    }
    Ok(best.map(|(_, id)| id))
}
