//! Props that name another node. The target id is known only after the diff has
//! assigned ids, so SHOW_TARGET (size queries) and SPOT_TARGET (spotlights) are
//! resolved and diffed here.

use std::collections::HashMap;

use schnellui::template::ComponentRef;

use super::ops::{prop, Op};
use super::tree::{AndroidNode, QueryTarget, Value};

/// Sets SHOW_TARGET on every node with a query and SPOT_TARGET on every
/// Spotlight, and appends the ops that bring the host in line with `old`, the
/// previous resolved tree.
///
/// A parent query is target 0. A component query is the id of the nearest
/// ancestor with that reference, or no query when there is none. A spotlight
/// points at the first node in document order that carries its reference, in
/// any part of the tree, or at nothing when no node does.
pub(crate) fn resolve(old: Option<&AndroidNode>, new: &mut AndroidNode, ops: &mut Vec<Op>) {
    let mut before = HashMap::new();
    if let Some(old) = old {
        collect(old, &mut before);
    }
    let mut refs = HashMap::new();
    collect_refs(new, &mut refs);
    let mut ancestors = Vec::new();
    walk(new, &mut ancestors, &refs, &before, ops);
}

fn collect(node: &AndroidNode, out: &mut HashMap<(u32, u8), i32>) {
    for code in [prop::SHOW_TARGET, prop::SPOT_TARGET] {
        if let Some(Value::I32(target)) = node.props.get(&code) {
            out.insert((node.id, code), *target);
        }
    }
    for child in &node.children {
        collect(child, out);
    }
}

fn collect_refs(node: &AndroidNode, out: &mut HashMap<ComponentRef, u32>) {
    if let Some(reference) = node.component_ref {
        out.entry(reference).or_insert(node.id);
    }
    for child in &node.children {
        collect_refs(child, out);
    }
}

/// Makes `code` on `node` match `target` and records the op the host needs.
fn sync(
    node: &mut AndroidNode,
    code: u8,
    target: Option<i32>,
    before: &HashMap<(u32, u8), i32>,
    ops: &mut Vec<Op>,
) {
    match (before.get(&(node.id, code)).copied(), target) {
        (old, Some(new)) => {
            node.props.insert(code, Value::I32(new));
            if old != Some(new) {
                ops.push(Op::SetI32 {
                    id: node.id,
                    prop: code,
                    value: new,
                });
            }
        }
        (Some(_), None) => ops.push(Op::Clear {
            id: node.id,
            prop: code,
        }),
        (None, None) => {}
    }
}

fn walk(
    node: &mut AndroidNode,
    ancestors: &mut Vec<(ComponentRef, u32)>,
    refs: &HashMap<ComponentRef, u32>,
    before: &HashMap<(u32, u8), i32>,
    ops: &mut Vec<Op>,
) {
    let target = match node.query {
        None => None,
        Some(QueryTarget::Parent) => Some(0),
        Some(QueryTarget::Component(reference)) => ancestors
            .iter()
            .rev()
            .find(|(r, _)| *r == reference)
            .map(|(_, id)| *id as i32),
    };
    sync(node, prop::SHOW_TARGET, target, before, ops);
    if let Some(reference) = node.spotlight_target {
        let target = refs.get(&reference).map(|id| *id as i32);
        sync(node, prop::SPOT_TARGET, target, before, ops);
    }
    let pushed = node.component_ref.map(|r| ancestors.push((r, node.id)));
    for child in &mut node.children {
        walk(child, ancestors, refs, before, ops);
    }
    if pushed.is_some() {
        ancestors.pop();
    }
}
