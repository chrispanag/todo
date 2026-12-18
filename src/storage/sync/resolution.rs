//! Three-way merge against the last accepted relay prefix. Compare values
//! because clocks and SQLite revisions are local to each device.
use super::{HashMap, HashSet, Placement, PortableTodo, State, Uuid};

impl State {
    pub(super) fn resolve(&self, local: &Self, remote: &Self) -> Self {
        let mut merged = remote.clone();
        let mut copies = Vec::new();
        // Sort by source ID so several recovery items have a stable order.
        let mut ids: Vec<_> = local.rows.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let ours = &local.rows[&id];
            let base = self.rows.get(&id);
            let theirs = remote.rows.get(&id);
            if Some(ours) == base || Some(ours) == theirs {
                continue;
            }
            if theirs == base {
                merged.rows.insert(id, ours.clone());
                continue;
            }

            // Both sides changed this UUID. A deletion keeps its tombstone.
            // Preserve a competing edit as a separate task, never an undo.
            let (source, copy) = match (ours, &remote.rows[&id]) {
                (Some(a), Some(b)) => {
                    let mut original = b.clone();
                    let conflict = merge_fields(base.and_then(Option::as_ref), a, &mut original);
                    merged.rows.insert(id, Some(original));
                    if !conflict {
                        continue;
                    }
                    (local, a)
                }
                (Some(a), None) => (local, a),
                (None, Some(b)) => {
                    merged.rows.insert(id, None);
                    (remote, b)
                }
                (None, None) => unreachable!("equal tombstones"),
            };
            let view = source.outline.iter().find(|p| p.id == id).unwrap().view;
            copies.push((view, copy.clone()));
        }
        merged.outline = self.merge_outline(local, remote, &merged.rows);
        for (view, mut copy) in copies {
            // Mint once on the resolving client. The normal queue persists
            // this ID across retries and sends it with its placement.
            copy.id = Uuid::new_v4();
            copy.title.push_str(" (conflict copy)");
            merged.outline.push(Placement {
                id: copy.id,
                view,
                parent: None,
            });
            merged.rows.insert(copy.id, Some(copy));
        }
        merged
    }

    fn merge_outline(
        &self,
        local: &Self,
        remote: &Self,
        rows: &HashMap<Uuid, Option<PortableTodo>>,
    ) -> Vec<Placement> {
        // An empty outline can match the initial baseline while carrying
        // tombstones for live rows on the other device. Check the full
        // state before treating either side as unchanged.
        if remote.outline == local.outline || local == self {
            return remote.outline.clone();
        }
        if remote == self {
            return local.outline.clone();
        }
        let index = |s: &State| {
            s.outline
                .iter()
                .map(|p| (p.id, *p))
                .collect::<HashMap<_, _>>()
        };
        let base = index(self);
        let mut places = index(remote);
        let mut local_links = Vec::new();
        for p in &local.outline {
            // Prefer a changed placement over an unchanged one. The accepted
            // placement wins if both picked different parents or lists.
            let accepted = places.get(&p.id);
            if accepted != Some(p) && (accepted.is_none() || accepted == base.get(&p.id)) {
                local_links.push(*p);
                places.insert(p.id, Placement { parent: None, ..*p });
            }
        }
        places.retain(|id, _| rows[id].is_some());
        // Remove links to a deleted or transferred parent. Add local links
        // after the accepted ones, so opposite nesting cannot form a cycle.
        let views: HashMap<_, _> = places.values().map(|p| (p.id, p.view)).collect();
        for p in places.values_mut() {
            p.parent = p.parent.filter(|id| views.get(id) == Some(&p.view));
        }
        for p in local_links {
            let Some(parent) = p.parent else {
                continue;
            };
            if !places.contains_key(&p.id) || views.get(&parent) != Some(&p.view) {
                continue;
            }
            let mut ancestor = Some(parent);
            while let Some(id) = ancestor {
                if id == p.id {
                    break;
                }
                ancestor = places[&id].parent;
            }
            if ancestor.is_none() {
                places.insert(p.id, p);
            }
        }

        self.merge_order(local, remote, &places)
    }

    fn merge_order(
        &self,
        local: &Self,
        remote: &Self,
        places: &HashMap<Uuid, Placement>,
    ) -> Vec<Placement> {
        // Keep insertions in their gaps between surviving rows. Both clients'
        // appends stay at the end even when one client moved the last row.
        let original: Vec<_> = self
            .outline
            .iter()
            .map(|p| p.id)
            .filter(|id| places.contains_key(id))
            .collect();
        let rank: HashMap<_, _> = original
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect();
        let mut added = HashSet::new();
        let mut gaps = vec![Vec::new(); original.len() + 1];
        let mut project = |s: &State| {
            let mut order = Vec::new();
            for p in &s.outline {
                if !places.contains_key(&p.id) {
                    continue;
                }
                if rank.contains_key(&p.id) {
                    order.push(p.id);
                } else if added.insert(p.id) {
                    gaps[order.len()].push(places[&p.id]);
                }
            }
            order
        };
        let mut order = project(remote);
        let ours = project(local);
        // The smallest spans containing the same IDs in all three orders
        // are independent. Keep both moves when their spans do not overlap.
        let (mut start, mut end) = (0, 0);
        for i in 0..original.len() {
            end = end.max(rank[&order[i]]).max(rank[&ours[i]]);
            if end == i {
                let span = start..=i;
                if order[span.clone()] == original[span.clone()] {
                    order[span.clone()].copy_from_slice(&ours[span]);
                }
                start = i + 1;
            }
        }
        let mut result = Vec::with_capacity(places.len());
        for (i, id) in order.into_iter().enumerate() {
            result.append(&mut gaps[i]);
            result.push(places[&id]);
        }
        result.append(&mut gaps[original.len()]);
        result
    }
}

// Return true if at least one field needs a recovery copy. Still apply all
// non-overlapping edits to the original, including clearing a deadline.
fn merge_fields(
    base: Option<&PortableTodo>,
    local: &PortableTodo,
    remote: &mut PortableTodo,
) -> bool {
    fn field<T: PartialEq + Clone>(base: Option<&T>, local: &T, remote: &mut T) -> bool {
        if local == remote || Some(local) == base {
            return false;
        }
        if Some(&*remote) == base {
            remote.clone_from(local);
            return false;
        }
        true
    }
    let mut conflict = field(base.map(|b| &b.title), &local.title, &mut remote.title);
    conflict |= field(
        base.map(|b| &b.description),
        &local.description,
        &mut remote.description,
    );
    conflict |= field(
        base.map(|b| &b.deadline),
        &local.deadline,
        &mut remote.deadline,
    );
    conflict |= field(base.map(|b| &b.done), &local.done, &mut remote.done);
    conflict
}
