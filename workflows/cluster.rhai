// Cluster-Workflow: drei oder mehr ausgewaehlte Statements werden zu einem
// Cluster gebuendelt. Feuert bei geaenderter Auswahl; der Cluster-Knoten
// entsteht ueber dem Schwerpunkt der Auswahl und wird als "Cluster-Name?"
// gefragt — den Namen fuellt der User im Editor (der Workflow tippt nichts
// von selbst).
//
// Die Auswahl ist sein Trigger, nicht die neue Node.
//
// Global beschraenkt: die Handler feuern je Event hoechstens einmal.
fn on_selection_changed(event) {
    let oids = event.selection();
    if oids.len() < 3 {
        return;
    }
    // Nur Statements clustern — Fragen, Axiome und Definitionen bleiben
    // einzeln.
    for oid in oids {
        if get_role(oid) != "statement" {
            return;
        }
    }
    let sum_x = 0.0;
    let sum_y = 0.0;
    let count = 0.0;
    for oid in oids {
        let pos = get_position(oid);
        if pos.len() < 2 {
            continue;
        }
        sum_x += pos[0];
        sum_y += pos[1];
        count += 1.0;
    }
    if count == 0.0 {
        return;
    }
    let cluster = spawn_node("Cluster-Name?", "statement", sum_x / count, sum_y / count - 200.0);
    for oid in oids {
        spawn_edge(cluster, "sys:child", oid);
    }
}