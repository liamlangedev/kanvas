// Konflikt-Workflow: eine neue Widerspruchs-Kante erzeugt eine
// Auflösungs-Frage zwischen den beiden Streitpunkten; eine geloeschte
// Widerspruchs-Kante streicht sie nicht weg, sondern laesst den Streit stehen
// (die Synthesis bleibt als Denkspur).
//
// Der Handler laeuft beim Anlegen **und** beim Loeschen: `event.kind()` sagt,
// was gerade passiert ist, `event.edge()` liefert `{from, to, role}`.
fn on_edge_created(event) {
    let edge = event.edge();
    if edge.role != "sys:conflicts" {
        return;
    }
    let from_pos = get_position(edge.from);
    let to_pos = get_position(edge.to);
    if from_pos.len() < 2 || to_pos.len() < 2 {
        return;
    }
    let mid_x = (from_pos[0] + to_pos[0]) / 2.0;
    let mid_y = (from_pos[1] + to_pos[1]) / 2.0 + 150.0;
    let resolution = spawn_node("Aufloesung?", "question", mid_x, mid_y);
    spawn_edge(edge.from, "sys:child", resolution);
    spawn_edge(edge.to, "sys:child", resolution);
}

fn on_edge_deleted(event) {
    let edge = event.edge();
    // Nur der Widerspruch hinterlaesst eine Spur; andere Kanten fallen still.
    if edge.role != "sys:conflicts" {
        return;
    }
    let from_pos = get_position(edge.from);
    let to_pos = get_position(edge.to);
    if from_pos.len() < 2 || to_pos.len() < 2 {
        return;
    }
    let mid_x = (from_pos[0] + to_pos[0]) / 2.0;
    let mid_y = (from_pos[1] + to_pos[1]) / 2.0 + 150.0;
    spawn_node("Streit offen", "question", mid_x, mid_y);
}