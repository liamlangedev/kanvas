// Brainstorm-Workflow: divergentes Denken.
// Feuert bei erstellter Question: 5 Ideen-Slots im flachen Bogen darunter,
// per sys:child verbunden. Auswahl-Clustern und Varianten brauchen
// Selektions-Hooks und sind hier nicht umgesetzt.
fn on_node_create(node) {
    if node.role != "question" {
        return;
    }
    // Bogen: x in -400er-Schritten, y haengt mit Dip in der Mitte durch.
    for i in 0..5 {
        let k = i - 2;
        let x = node.x + k * 200.0;
        let y = node.y + 100.0 + 120.0 * (1.0 - (k * k) / 4.0);
        let idea = spawn_node("Idee " + (i + 1).to_string(), "statement", x, y);
        spawn_edge(node.id, "sys:child", idea);
    }
}
