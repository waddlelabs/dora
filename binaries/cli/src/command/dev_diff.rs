use dora_core::descriptor::{Descriptor, DescriptorExt};
use dora_message::{
    descriptor::ResolvedNode,
    id::NodeId,
};
use std::collections::{BTreeMap, BTreeSet};

/// Represents the difference between two dataflow descriptors.
pub struct DataflowDiff {
    /// Nodes present in the new descriptor but not in the old one
    pub nodes_added: BTreeMap<NodeId, ResolvedNode>,
    /// Nodes present in the old descriptor but not in the new one
    pub nodes_removed: BTreeSet<NodeId>,
    /// Nodes present in both but with different configuration
    pub nodes_modified: BTreeSet<NodeId>,
    /// Whether state machine definitions changed
    pub state_machines_changed: bool,
}

impl DataflowDiff {
    pub fn is_empty(&self) -> bool {
        self.nodes_added.is_empty()
            && self.nodes_removed.is_empty()
            && self.nodes_modified.is_empty()
            && !self.state_machines_changed
    }
}

/// Compare two dataflow descriptors and produce a diff.
pub fn diff(old: &Descriptor, new: &Descriptor) -> eyre::Result<DataflowDiff> {
    let old_nodes = old.resolve_aliases_and_set_defaults()?;
    let new_nodes = new.resolve_aliases_and_set_defaults()?;

    let old_ids: BTreeSet<NodeId> = old_nodes.keys().cloned().collect();
    let new_ids: BTreeSet<NodeId> = new_nodes.keys().cloned().collect();

    let nodes_removed: BTreeSet<NodeId> = old_ids.difference(&new_ids).cloned().collect();

    let mut nodes_added: BTreeMap<NodeId, ResolvedNode> = BTreeMap::new();
    let mut nodes_modified: BTreeSet<NodeId> = BTreeSet::new();

    for (node_id, new_node) in &new_nodes {
        if !old_ids.contains(node_id) {
            nodes_added.insert(node_id.clone(), new_node.clone());
        } else {
            // Check if node configuration changed by comparing serialized form
            let old_node = &old_nodes[node_id];
            let old_json = serde_json::to_string(old_node).unwrap_or_default();
            let new_json = serde_json::to_string(new_node).unwrap_or_default();
            if old_json != new_json {
                nodes_modified.insert(node_id.clone());
                // Also include in added_nodes so the daemon has the updated node definition
                nodes_added.insert(node_id.clone(), new_node.clone());
            }
        }
    }

    // Check if state machines changed
    let old_sm = serde_json::to_string(&old.state_machines).unwrap_or_default();
    let new_sm = serde_json::to_string(&new.state_machines).unwrap_or_default();
    let state_machines_changed = old_sm != new_sm;

    Ok(DataflowDiff {
        nodes_added,
        nodes_removed,
        nodes_modified,
        state_machines_changed,
    })
}
