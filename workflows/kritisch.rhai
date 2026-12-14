// Kritisch-Workflow: keine Behauptung bleibt ungeprueft. Feuert bei
// erstelltem Statement: Beweis-, Gegenargument- und Quellen-Frage in einer
// Spalte rechts daneben. Konflikt-Aufloesung und Question-zu-Statement-
// Uebergaenge brauchen Kanten-/Rollen-Hooks und sind hier nicht umgesetzt.
fn on_node_create(node) {
    if node.role != "statement" {
        return;
    }
    let checks = [
        ["Beweis?", "sys:because"],
        ["Gegenargument?", "sys:conflicts"],
        ["Quelle?", "sys:relates"],
    ];
    for i in 0..checks.len() {
        let x = node.x + 300.0;
        let y = node.y - 100.0 + i * 120.0;
        let check = spawn_node(checks[i][0], "question", x, y);
        spawn_edge(node.id, checks[i][1], check);
    }
}
