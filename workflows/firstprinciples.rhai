// First-Principles-Workflow: zerlege substanzielle Statements (>20 Zeichen,
// Byte-Heuristik) in 3 Annahmen (horizontal darunter, sys:part_of) plus
// Synthesis (darunter, Annahmen fliessen per sys:causes ein). Die
// Fundamental-Pruefung beim Editieren braucht Edit-Hooks und ist hier nicht
// umgesetzt.
fn on_node_create(node) {
    if node.role != "statement" {
        return;
    }
    if node.content.len() < 20 {
        return;
    }
    let assumptions = [];
    for i in 0..3 {
        let x = node.x - 300.0 + i * 300.0;
        let y = node.y + 200.0;
        let assumption = spawn_node("Annahme " + (i + 1).to_string(), "definition", x, y);
        spawn_edge(node.id, "sys:part_of", assumption);
        assumptions.push(assumption);
    }
    let synthesis = spawn_node("Synthesis (reason up)", "statement", node.x, node.y + 400.0);
    for assumption in assumptions {
        spawn_edge(assumption, "sys:causes", synthesis);
    }
}
