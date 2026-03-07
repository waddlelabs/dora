use crate::{
    adjust_shared_library_path,
    descriptor::{self, source_is_url},
    get_python_path,
};

use dora_message::{
    config::{Input, InputMapping, UserInputMapping},
    descriptor::{
        CoreNodeKind, DYNAMIC_SOURCE, OperatorSource, ResolvedNode, SHELL_SOURCE,
        StateMachineDescriptor, TriggerExpr,
    },
    id::{DataId, NodeId, OperatorId},
};
use eyre::{Context, bail, eyre};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
};
use tracing::info;

use super::{Descriptor, DescriptorExt, resolve_path};
const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn check_dataflow(
    dataflow: &Descriptor,
    working_dir: &Path,
    remote_daemon_id: Option<&[&str]>,
    coordinator_is_remote: bool,
) -> eyre::Result<()> {
    let nodes = dataflow.resolve_aliases_and_set_defaults()?;
    let mut has_python_operator = false;
    let mut errors: Vec<String> = Vec::new();

    // Collect state machine IDs as virtual node sources
    let mut sm_ids: BTreeSet<String> = BTreeSet::new();
    if let Some(machines) = &dataflow.state_machines {
        for machine in machines {
            // Check for duplicate SM ids
            if !sm_ids.insert(machine.id.clone()) {
                errors.push(format!(
                    "duplicate state machine id `{}`",
                    machine.id
                ));
            }
            // Check SM id doesn't collide with a real node id
            if nodes.contains_key(&NodeId::from(machine.id.clone())) {
                errors.push(format!(
                    "state machine id `{}` conflicts with a node id",
                    machine.id
                ));
            }
        }
    }

    // check that nodes and operators exist
    for node in nodes.values() {
        match &node.kind {
            descriptor::CoreNodeKind::Custom(custom) => match &custom.source {
                dora_message::descriptor::NodeSource::Local => match custom.path.as_str() {
                    SHELL_SOURCE => (),
                    DYNAMIC_SOURCE => (),
                    source => {
                        if source_is_url(source) {
                            info!("{source} is a URL."); // TODO: Implement url check.
                        } else if let Some(remote_daemon_id) = remote_daemon_id {
                            if let Some(deploy) = &node.deploy {
                                if let Some(machine) = &deploy.machine {
                                    if remote_daemon_id.contains(&machine.as_str())
                                        || coordinator_is_remote
                                    {
                                        info!("skipping path check for remote node `{}`", node.id);
                                    }
                                }
                            }
                        } else if custom.build.is_some() {
                            info!("skipping path check for node with build command");
                        } else if let Err(err) = resolve_path(source, working_dir) {
                            errors.push(format!("node `{}`: {err}", node.id));
                        };
                    }
                },
                dora_message::descriptor::NodeSource::GitBranch { .. } => {
                    info!("skipping check for node with git source");
                }
            },
            descriptor::CoreNodeKind::Runtime(runtime_node) => {
                for operator_definition in &runtime_node.operators {
                    match &operator_definition.config.source {
                        OperatorSource::SharedLibrary(path) => {
                            if source_is_url(path) {
                                info!("{path} is a URL."); // TODO: Implement url check.
                            } else if operator_definition.config.build.is_some() {
                                info!("skipping path check for operator with build command");
                            } else {
                                match adjust_shared_library_path(Path::new(&path)) {
                                    Ok(path) => {
                                        if !working_dir.join(&path).exists() {
                                            errors.push(format!(
                                                "node `{}`, operator `{}`: no shared library at `{}`",
                                                node.id,
                                                operator_definition.id,
                                                path.display()
                                            ));
                                        }
                                    }
                                    Err(err) => {
                                        errors.push(format!(
                                            "node `{}`, operator `{}`: {err}",
                                            node.id, operator_definition.id,
                                        ));
                                    }
                                }
                            }
                        }
                        OperatorSource::Python(python_source) => {
                            has_python_operator = true;
                            let path = &python_source.source;
                            if source_is_url(path) {
                                info!("{path} is a URL."); // TODO: Implement url check.
                            } else if !working_dir.join(path).exists() {
                                errors.push(format!(
                                    "node `{}`, operator `{}`: no Python library at `{path}`",
                                    node.id, operator_definition.id,
                                ));
                            }
                        }
                        OperatorSource::Wasm(path) => {
                            if source_is_url(path) {
                                info!("{path} is a URL."); // TODO: Implement url check.
                            } else if !working_dir.join(path).exists() {
                                errors.push(format!(
                                    "node `{}`, operator `{}`: no WASM library at `{path}`",
                                    node.id, operator_definition.id,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    // check that all inputs mappings point to an existing output
    for node in nodes.values() {
        match &node.kind {
            descriptor::CoreNodeKind::Custom(custom_node) => {
                for (input_id, input) in &custom_node.run_config.inputs {
                    if let Err(err) =
                        check_input(input, &nodes, &format!("{}/{input_id}", node.id), &sm_ids)
                    {
                        errors.push(format!("{err}"));
                    }
                }
            }
            descriptor::CoreNodeKind::Runtime(runtime_node) => {
                for operator_definition in &runtime_node.operators {
                    for (input_id, input) in &operator_definition.config.inputs {
                        if let Err(err) = check_input(
                            input,
                            &nodes,
                            &format!("{}/{}/{input_id}", operator_definition.id, node.id),
                            &sm_ids,
                        ) {
                            errors.push(format!("{err}"));
                        }
                    }
                }
            }
        };
    }

    // Check that nodes can resolve `send_stdout_as`
    for node in nodes.values() {
        if let Err(err) = node.send_stdout_as() {
            errors.push(format!(
                "node `{}`: could not resolve `send_stdout_as` configuration: {err}",
                node.id
            ));
        }
    }

    // Validate state machine definitions
    if let Some(machines) = &dataflow.state_machines {
        check_state_machines(machines, &nodes, &mut errors);
    }

    if has_python_operator {
        if let Err(err) = check_python_runtime() {
            errors.push(format!("{err}"));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        let error_list = errors
            .iter()
            .map(|e| format!("  - {e}"))
            .collect::<Vec<_>>()
            .join("\n");
        bail!(
            "found {} validation error(s):\n{}",
            errors.len(),
            error_list
        );
    }
}

pub trait ResolvedNodeExt {
    fn send_stdout_as(&self) -> eyre::Result<Option<String>>;
}

impl ResolvedNodeExt for ResolvedNode {
    fn send_stdout_as(&self) -> eyre::Result<Option<String>> {
        match &self.kind {
            // TODO: Split stdout between operators
            CoreNodeKind::Runtime(n) => {
                let count = n
                    .operators
                    .iter()
                    .filter(|op| op.config.send_stdout_as.is_some())
                    .count();
                if count == 1 && n.operators.len() > 1 {
                    tracing::warn!(
                        "All stdout from all operators of a runtime are going to be sent in the selected `send_stdout_as` operator."
                    )
                } else if count > 1 {
                    return Err(eyre!(
                        "More than one `send_stdout_as` entries for a runtime node. Please only use one `send_stdout_as` per runtime."
                    ));
                }
                Ok(n.operators.iter().find_map(|op| {
                    op.config
                        .send_stdout_as
                        .clone()
                        .map(|stdout| format!("{}/{}", op.id, stdout))
                }))
            }
            CoreNodeKind::Custom(n) => Ok(n.send_stdout_as.clone()),
        }
    }
}

fn check_input(
    input: &Input,
    nodes: &BTreeMap<NodeId, super::ResolvedNode>,
    input_id_str: &str,
    sm_ids: &BTreeSet<String>,
) -> Result<(), eyre::ErrReport> {
    match &input.mapping {
        InputMapping::Timer { interval: _ } => {}
        InputMapping::User(UserInputMapping { source, output: _ }) if sm_ids.contains(source.as_ref()) => {
            // SM virtual node — skip output validation (SM topics are dynamic)
        }
        InputMapping::User(UserInputMapping { source, output }) => {
            let source_node = nodes.values().find(|n| &n.id == source).ok_or_else(|| {
                eyre!("source node `{source}` mapped to input `{input_id_str}` does not exist",)
            })?;
            match &source_node.kind {
                CoreNodeKind::Custom(custom_node) => {
                    if !custom_node.run_config.outputs.contains(output) {
                        bail!(
                            "output `{source}/{output}` mapped to \
                            input `{input_id_str}` does not exist",
                        );
                    }
                }
                CoreNodeKind::Runtime(runtime) => {
                    let (operator_id, output) = output.split_once('/').unwrap_or_default();
                    let operator_id = OperatorId::from(operator_id.to_owned());
                    let output = DataId::from(output.to_owned());

                    let operator = runtime
                        .operators
                        .iter()
                        .find(|o| o.id == operator_id)
                        .ok_or_else(|| {
                            eyre!(
                                "source operator `{source}/{operator_id}` used \
                                for input `{input_id_str}` does not exist",
                            )
                        })?;

                    if !operator.config.outputs.contains(&output) {
                        bail!(
                            "output `{source}/{operator_id}/{output}` mapped to \
                            input `{input_id_str}` does not exist",
                        );
                    }
                }
            }
        }
    };
    Ok(())
}

fn check_state_machines(
    machines: &[StateMachineDescriptor],
    nodes: &BTreeMap<NodeId, super::ResolvedNode>,
    errors: &mut Vec<String>,
) {
    use std::collections::HashSet;

    let node_ids: BTreeSet<&str> = nodes.keys().map(|n| n.as_ref()).collect();
    let sm_ids: BTreeSet<String> = machines.iter().map(|m| m.id.clone()).collect();
    let mut all_managed_nodes: HashSet<(&str, &str)> = HashSet::new(); // (machine_id, node_id)

    for machine in machines {
        let machine_id = &machine.id;
        let state_ids: BTreeSet<&str> = machine.states.keys().map(|s| s.as_str()).collect();

        // initial_state must exist
        if !state_ids.contains(machine.initial_state.as_str()) {
            errors.push(format!(
                "state machine `{machine_id}`: initial_state `{}` does not exist in states",
                machine.initial_state
            ));
        }

        // Collect variable names for guard validation
        let variable_names: BTreeSet<&str> = machine
            .variables
            .as_ref()
            .map(|v| v.keys().map(|k| k.as_str()).collect())
            .unwrap_or_default();

        for (state_id, state) in &machine.states {
            // All node IDs in state.nodes must exist in the dataflow
            for node_name in &state.nodes {
                if !node_ids.contains(node_name.as_str()) {
                    errors.push(format!(
                        "state machine `{machine_id}`, state `{state_id}`: \
                         node `{node_name}` does not exist in dataflow nodes"
                    ));
                }
                // Check node is not managed by another machine
                if !all_managed_nodes.insert((machine_id, node_name)) {
                    // Already in this machine (duplicate) — that's fine (shared across states)
                } else {
                    // Check against other machines
                    for other in machines {
                        if other.id == *machine_id {
                            continue;
                        }
                        let other_manages = other
                            .states
                            .values()
                            .any(|s| s.nodes.iter().any(|n| n == node_name));
                        if other_manages {
                            errors.push(format!(
                                "node `{node_name}` is managed by both state machine \
                                 `{machine_id}` and `{}`",
                                other.id
                            ));
                        }
                    }
                }
            }

            // Validate transitions
            if let Some(transitions) = &state.transitions {
                for (i, t) in transitions.iter().enumerate() {
                    if !state_ids.contains(t.to.as_str()) {
                        errors.push(format!(
                            "state machine `{machine_id}`, state `{state_id}`, \
                             transition[{i}]: target state `{}` does not exist",
                            t.to
                        ));
                    }
                    validate_trigger(
                        &t.trigger,
                        &node_ids,
                        &variable_names,
                        &sm_ids,
                        machine_id,
                        state_id,
                        &format!("transition[{i}]"),
                        errors,
                    );
                    if let Some(guard) = &t.guard {
                        if !variable_names.contains(guard.variable.as_str()) {
                            errors.push(format!(
                                "state machine `{machine_id}`, state `{state_id}`, \
                                 transition[{i}]: guard references unknown variable `{}`",
                                guard.variable
                            ));
                        }
                    }
                    if let Some(actions) = &t.actions {
                        validate_actions(
                            actions,
                            &variable_names,
                            machine_id,
                            &format!("state `{state_id}`, transition[{i}]"),
                            errors,
                        );
                    }
                }
            }

            // Validate entry_triggers
            if let Some(entry_triggers) = &state.entry_triggers {
                for (i, et) in entry_triggers.iter().enumerate() {
                    validate_trigger(
                        &et.trigger,
                        &node_ids,
                        &variable_names,
                        &sm_ids,
                        machine_id,
                        state_id,
                        &format!("entry_trigger[{i}]"),
                        errors,
                    );
                    if let Some(from_states) = &et.from {
                        for from in from_states {
                            if !state_ids.contains(from.as_str()) {
                                errors.push(format!(
                                    "state machine `{machine_id}`, state `{state_id}`, \
                                     entry_trigger[{i}]: from state `{from}` does not exist"
                                ));
                            }
                        }
                    }
                    if let Some(actions) = &et.actions {
                        validate_actions(
                            actions,
                            &variable_names,
                            machine_id,
                            &format!("state `{state_id}`, entry_trigger[{i}]"),
                            errors,
                        );
                    }
                }
            }

            // Validate error_policy.transition_to
            if let Some(ep) = &state.error_policy {
                if let Some(to) = &ep.transition_to {
                    if !state_ids.contains(to.as_str()) {
                        errors.push(format!(
                            "state machine `{machine_id}`, state `{state_id}`: \
                             error_policy.transition_to `{to}` does not exist"
                        ));
                    }
                }
            }

            // Validate timeout.transition_to
            if let Some(timeout) = &state.timeout {
                if let Some(to) = &timeout.transition_to {
                    if !state_ids.contains(to.as_str()) {
                        errors.push(format!(
                            "state machine `{machine_id}`, state `{state_id}`: \
                             timeout.transition_to `{to}` does not exist"
                        ));
                    }
                }
            }

            // Validate on_enter
            if let Some(on_enter) = &state.on_enter {
                if let Some(reset_vars) = &on_enter.reset_vars {
                    for var in reset_vars {
                        if !variable_names.contains(var.as_str()) {
                            errors.push(format!(
                                "state machine `{machine_id}`, state `{state_id}`: \
                                 on_enter.reset_vars references unknown variable `{var}`"
                            ));
                        }
                    }
                }
                if let Some(actions) = &on_enter.actions {
                    validate_actions(
                        actions,
                        &variable_names,
                        machine_id,
                        &format!("state `{state_id}`, on_enter"),
                        errors,
                    );
                }
            }

            // Validate on_exit actions
            if let Some(on_exit) = &state.on_exit {
                validate_actions(
                    on_exit,
                    &variable_names,
                    machine_id,
                    &format!("state `{state_id}`, on_exit"),
                    errors,
                );
            }
        }

        // Validate machine-level timeout.transition_to
        if let Some(timeout) = &machine.timeout {
            if let Some(to) = &timeout.transition_to {
                if !state_ids.contains(to.as_str()) {
                    errors.push(format!(
                        "state machine `{machine_id}`: \
                         timeout.transition_to `{to}` does not exist"
                    ));
                }
            }
        }

        // Validate on_complete.actions
        if let Some(on_complete) = &machine.on_complete {
            if let Some(actions) = &on_complete.actions {
                validate_actions(
                    actions,
                    &variable_names,
                    machine_id,
                    "on_complete",
                    errors,
                );
            }
        }
    }
}

/// Validate a list of SmActions, checking that variable references exist.
fn validate_actions(
    actions: &[dora_message::descriptor::SmAction],
    variable_names: &BTreeSet<&str>,
    machine_id: &str,
    context: &str,
    errors: &mut Vec<String>,
) {
    use dora_message::descriptor::SmAction;

    for (i, action) in actions.iter().enumerate() {
        match action {
            SmAction::SetVariable(sv) => {
                if !variable_names.contains(sv.set_variable.name.as_str()) {
                    errors.push(format!(
                        "state machine `{machine_id}`, {context}, action[{i}]: \
                         set_variable references unknown variable `{}`",
                        sv.set_variable.name
                    ));
                }
            }
            SmAction::CaptureVariable(cv) => {
                if !variable_names.contains(cv.capture_variable.name.as_str()) {
                    errors.push(format!(
                        "state machine `{machine_id}`, {context}, action[{i}]: \
                         capture_variable references unknown variable `{}`",
                        cv.capture_variable.name
                    ));
                }
            }
            SmAction::EmitEvent(_) | SmAction::Log(_) | SmAction::CaptureInput(_) => {}
        }
    }
}

/// Recursively validate trigger expressions.
fn validate_trigger(
    trigger: &TriggerExpr,
    node_ids: &BTreeSet<&str>,
    variable_names: &BTreeSet<&str>,
    sm_ids: &BTreeSet<String>,
    machine_id: &str,
    state_id: &str,
    context: &str,
    errors: &mut Vec<String>,
) {
    match trigger {
        TriggerExpr::Completion(ct) => {
            if !node_ids.contains(ct.completion.as_str()) {
                errors.push(format!(
                    "state machine `{machine_id}`, state `{state_id}`, {context}: \
                     completion trigger references unknown node `{}`",
                    ct.completion
                ));
            }
        }
        TriggerExpr::Event(et) => {
            // source is "node-id/output_name" or "node-id" — validate node part
            let node_part = et
                .event
                .source
                .split('/')
                .next()
                .unwrap_or(&et.event.source);
            if !node_ids.contains(node_part)
                && !node_part.contains("system")
                && !sm_ids.contains(node_part)
            {
                errors.push(format!(
                    "state machine `{machine_id}`, state `{state_id}`, {context}: \
                     event trigger source node `{node_part}` does not exist"
                ));
            }
        }
        TriggerExpr::Variable(vt) => {
            if !variable_names.contains(vt.variable.variable.as_str()) {
                errors.push(format!(
                    "state machine `{machine_id}`, state `{state_id}`, {context}: \
                     variable trigger references unknown variable `{}`",
                    vt.variable.variable
                ));
            }
        }
        TriggerExpr::Timer(_) => {}
        TriggerExpr::All(at) => {
            for (i, child) in at.all.iter().enumerate() {
                validate_trigger(
                    child,
                    node_ids,
                    variable_names,
                    sm_ids,
                    machine_id,
                    state_id,
                    &format!("{context}.child[{i}]"),
                    errors,
                );
            }
        }
        TriggerExpr::Any(at) => {
            for (i, child) in at.any.iter().enumerate() {
                validate_trigger(
                    child,
                    node_ids,
                    variable_names,
                    sm_ids,
                    machine_id,
                    state_id,
                    &format!("{context}.child[{i}]"),
                    errors,
                );
            }
        }
    }
}

fn check_python_runtime() -> eyre::Result<()> {
    // Check if python dora-rs is installed and match cli version
    let reinstall_command =
        format!("Please reinstall it with: `pip install dora-rs=={VERSION} --force`");
    let mut command = Command::new(get_python_path().context("Could not get python binary")?);
    command.args([
        "-c",
        &format!(
            "
import dora;
assert dora.__version__=='{VERSION}',  'Python dora-rs should be {VERSION}, but current version is %s. {reinstall_command}' % (dora.__version__)
        "
        ),
    ]);
    let mut result = command
        .spawn()
        .wrap_err("Could not spawn python dora-rs command.")?;
    let status = result
        .wait()
        .wrap_err("Could not get exit status when checking python dora-rs")?;

    if !status.success() {
        bail!("Something went wrong with Python dora-rs. {reinstall_command}")
    }

    Ok(())
}
