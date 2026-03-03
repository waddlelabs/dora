#![warn(missing_docs)]

use crate::{
    config::{CommunicationConfig, Input, InputMapping, NodeRunConfig},
    id::{DataId, NodeId, OperatorId},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with_expand_env::with_expand_envs;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::PathBuf,
};

pub const SHELL_SOURCE: &str = "shell";
/// Set the [`Node::path`] field to this value to treat the node as a
/// [_dynamic node_](https://docs.rs/dora-node-api/latest/dora_node_api/).
pub const DYNAMIC_SOURCE: &str = "dynamic";

/// # Dataflow Specification
///
/// The main configuration structure for defining a Dora dataflow. Dataflows are
/// specified through YAML files that describe the nodes, their connections, and
/// execution parameters.
///
/// ## Structure
///
/// A dataflow consists of:
/// - **Nodes**: The computational units that process data
/// - **Communication**: Optional communication configuration
/// - **Deployment**: Optional deployment configuration (unstable)
/// - **Debug options**: Optional development and debugging settings (unstable)
///
/// ## Example
///
/// ```yaml
/// nodes:
///  - id: webcam
///     operator:
///       python: webcam.py
///       inputs:
///         tick: dora/timer/millis/100
///       outputs:
///         - image
///   - id: plot
///     operator:
///       python: plot.py
///       inputs:
///         image: webcam/image
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "dora-rs specification")]
pub struct Descriptor {
    /// List of nodes in the dataflow
    ///
    /// This is the most important field of the dataflow specification.
    /// Each node must be identified by a unique `id`:
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: foo
    ///     path: path/to/the/executable
    ///     # ... (see below)
    ///   - id: bar
    ///     path: path/to/another/executable
    ///     # ... (see below)
    /// ```
    ///
    /// For each node, you need to specify the `path` of the executable or script that Dora should run when starting the node.
    /// Most of the other node fields are optional, but you typically want to specify at least some `inputs` and/or `outputs`.
    pub nodes: Vec<Node>,

    /// Global Environment variables inherited by all nodes (optional)
    ///
    /// ## Example
    ///
    /// ```yaml
    /// env:
    ///     MY_VAR: "my_var"
    ///
    /// nodes:
    ///   - id: foo
    ///     path: path/to/the/executable
    ///     # ... (see below)
    ///   - id: bar
    ///     path: path/to/another/executable
    ///     # ... (see below)
    /// ```
    ///
    /// Note that, If there is an env at the node level, Node level env will have more priority than the global env
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, EnvValue>>,

    /// Communication configuration (optional, uses defaults)
    #[schemars(skip)]
    #[serde(default)]
    pub communication: CommunicationConfig,

    /// Deployment configuration (optional, unstable)
    #[schemars(skip)]
    #[serde(rename = "_unstable_deploy")]
    pub deploy: Option<Deploy>,

    /// Debug options (optional, unstable)
    #[schemars(skip)]
    #[serde(default, rename = "_unstable_debug")]
    pub debug: Debug,

    /// State machine definitions (optional)
    ///
    /// State machines group nodes into named execution phases (states) and define
    /// transition rules between them. Nodes not referenced by any state machine
    /// run unconditionally alongside the state machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_machines: Option<Vec<StateMachineDescriptor>>,
}

/// Specifies when a node should be restarted.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RestartPolicy {
    /// Never restart the node (default)
    #[default]
    Never,
    /// Restart the node if it exits with a non-zero exit code.
    OnFailure,
    /// Always restart the node when it exits, regardless of exit code.
    ///
    /// The node will not be restarted on the following conditions:
    ///
    /// - The node was stopped by the user (e.g., via `dora stop`).
    /// - All inputs to the node have been closed and the node finished with a non-zero exit code.
    Always,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Deploy {
    /// Target machine for deployment
    pub machine: Option<String>,
    /// Working directory for the deployment
    pub working_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Debug {
    /// Whether to publish all messages to Zenoh for debugging
    #[serde(default)]
    pub publish_all_messages_to_zenoh: bool,
}

/// # Dora Node Configuration
///
/// A node represents a computational unit in a Dora dataflow. Each node runs as a
/// separate process and can communicate with other nodes through inputs and outputs.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// Unique node identifier. Must not contain `/` characters.
    ///
    /// Node IDs can be arbitrary strings with the following limitations:
    ///
    /// - They must not contain any `/` characters (slashes).
    /// - We do not recommend using whitespace characters (e.g. spaces) in IDs
    ///
    /// Each node must have an ID field.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: camera_node
    ///   - id: some_other_node
    /// ```
    pub id: NodeId,

    /// Human-readable node name for documentation.
    ///
    /// This optional field can be used to define a more descriptive name in addition to a short
    /// [`id`](Self::id).
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: camera_node
    ///     name: "Camera Input Handler"
    pub name: Option<String>,

    /// Detailed description of the node's functionality.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: camera_node
    ///     description: "Captures video frames from webcam"
    /// ```
    pub description: Option<String>,

    /// Path to executable or script that should be run.
    ///
    /// Specifies the path of the executable or script that Dora should run when starting the
    /// dataflow.
    /// This can point to a normal executable (e.g. when using a compiled language such as Rust) or
    /// a Python script.
    ///
    /// Dora will automatically append a `.exe` extension on Windows systems when the specified
    /// file name has no extension.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: rust-example
    ///     path: target/release/rust-node
    ///   - id: python-example
    ///     path: ./receive_data.py
    /// ```
    ///
    /// ## URL as Path
    ///
    /// The `path` field can also point to a URL instead of a local path.
    /// In this case, Dora will download the given file when starting the dataflow.
    ///
    /// Note that this is quite an old feature and using this functionality is **not recommended**
    /// anymore. Instead, we recommend using a [`git`][Self::git] and/or [`build`](Self::build)
    /// key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    /// Command-line arguments passed to the executable.
    ///
    /// The command-line arguments that should be passed to the executable/script specified in `path`.
    /// The arguments should be separated by space.
    /// This field is optional and defaults to an empty argument list.
    ///
    /// ## Example
    /// ```yaml
    /// nodes:
    ///   - id: example
    ///     path: example-node
    ///     args: -v --some-flag foo
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,

    /// Environment variables for node builds and execution.
    ///
    /// Key-value map of environment variables that should be set for both the
    /// [`build`](Self::build) operation and the node execution (i.e. when the node is spawned
    /// through [`path`](Self::path)).
    ///
    /// Supports strings, numbers, and booleans.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: example-node
    ///     path: path/to/node
    ///     env:
    ///       DEBUG: true
    ///       PORT: 8080
    ///       API_KEY: "secret-key"
    /// ```
    pub env: Option<BTreeMap<String, EnvValue>>,

    /// Multiple operators running in a shared runtime process.
    ///
    /// Operators are an experimental, lightweight alternative to nodes.
    /// Instead of running as a separate process, operators are linked into a runtime process.
    /// This allows running multiple operators to share a single address space (not supported for
    /// Python currently).
    ///
    /// Operators are defined as part of the node list, as children of a runtime node.
    /// A runtime node is a special node that specifies no [`path`](Self::path) field, but contains
    /// an `operators` field instead.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: runtime-node
    ///     operators:
    ///       - id: processor
    ///         python: process.py
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operators: Option<RuntimeNode>,

    /// Single operator configuration.
    ///
    /// This is a convenience field for defining runtime nodes that contain only a single operator.
    /// This field is an alternative to the [`operators`](Self::operators) field, which can be used
    /// if there is only a single operator defined for the runtime node.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: runtime-node
    ///     operator:
    ///       id: processor
    ///       python: script.py
    ///       outputs: [data]
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<SingleOperatorDefinition>,

    /// Legacy node configuration (deprecated).
    ///
    /// Please use the top-level [`path`](Self::path), [`args`](Self::args), etc. fields instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<CustomNode>,

    /// Output data identifiers produced by this node.
    ///
    /// List of output identifiers that the node sends.
    /// Must contain all `output_id` values that the node uses when sending output, e.g. through the
    /// [`send_output`](https://docs.rs/dora-node-api/latest/dora_node_api/struct.DoraNode.html#method.send_output)
    /// function.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: example-node
    ///     outputs:
    ///       - processed_image
    ///       - metadata
    /// ```
    #[serde(default)]
    pub outputs: BTreeSet<DataId>,

    /// Input data connections from other nodes.
    ///
    /// Defines the inputs that this node is subscribing to.
    ///
    /// The `inputs` field should be a key-value map of the following format:
    ///
    /// `input_id: source_node_id/source_node_output_id`
    ///
    /// The components are defined as follows:
    ///
    ///   - `input_id` is the local identifier that should be used for this input.
    ///
    ///     This will map to the `id` field of
    ///     [`Event::Input`](https://docs.rs/dora-node-api/latest/dora_node_api/enum.Event.html#variant.Input)
    ///     events sent to the node event loop.
    ///   - `source_node_id` should be the `id` field of the node that sends the output that we want
    ///     to subscribe to
    ///   - `source_node_output_id` should be the identifier of the output that that we want
    ///     to subscribe to
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: example-node
    ///     outputs:
    ///       - one
    ///       - two
    ///   - id: receiver
    ///     inputs:
    ///         my_input: example-node/two
    /// ```
    #[serde(default)]
    pub inputs: BTreeMap<DataId, Input>,

    /// Redirect stdout/stderr to a data output.
    ///
    /// This field can be used to send all stdout and stderr output of the node as a Dora output.
    /// Each output line is sent as a separate message.
    ///
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: example
    ///     send_stdout_as: stdout_output
    ///   - id: logger
    ///     inputs:
    ///         example_output: example/stdout_output
    /// ```
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_stdout_as: Option<String>,

    /// Build commands executed during `dora build`. Each line runs separately.
    ///
    /// The `build` key specifies the command that should be invoked for building the node.
    /// The key expects a single- or multi-line string.
    ///
    /// Each line is run as a separate command.
    /// Spaces are used to separate arguments.
    ///
    /// Note that all the environment variables specified in the [`env`](Self::env) field are also
    /// applied to the build commands.
    ///
    /// ## Special treatment of `pip`
    ///
    /// Build lines that start with `pip` or `pip3` are treated in a special way:
    /// If the `--uv` argument is passed to the `dora build` command, all `pip`/`pip3` commands are
    /// run through the [`uv` package manager](https://docs.astral.sh/uv/).
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    /// - id: build-example
    ///   build: cargo build -p receive_data --release
    ///   path: target/release/receive_data
    /// - id: multi-line-example
    ///   build: |
    ///       pip install requirements.txt
    ///       pip install -e some/local/package
    ///   path: package
    /// ```
    ///
    /// In the above example, the `pip` commands will be replaced by `uv pip` when run through
    /// `dora build --uv`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,

    /// Git repository URL for downloading nodes.
    ///
    /// The `git` key allows downloading nodes (i.e. their source code) from git repositories.
    /// This can be especially useful for distributed dataflows.
    ///
    /// When a `git` key is specified, `dora build` automatically clones the specified repository
    /// (or reuse an existing clone).
    /// Then it checks out the specified [`branch`](Self::branch), [`tag`](Self::tag), or
    /// [`rev`](Self::rev), or the default branch if none of them are specified.
    /// Afterwards it runs the [`build`](Self::build) command if specified.
    ///
    /// Note that the git clone directory is set as working directory for both the
    /// [`build`](Self::build) command and the specified [`path`](Self::path).
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: rust-node
    ///     git: https://github.com/dora-rs/dora.git
    ///     build: cargo build -p rust-dataflow-example-node
    ///     path: target/debug/rust-dataflow-example-node
    /// ```
    ///
    /// In the above example, `dora build` will first clone the specified `git` repository and then
    /// run the specified `build` inside the local clone directory.
    /// When `dora run` or `dora start` is invoked, the working directory will be the git clone
    /// directory too. So a relative `path` will start from the clone directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<String>,

    /// Git branch to checkout after cloning.
    ///
    /// The `branch` field is only allowed in combination with the [`git`](#git) field.
    /// It specifies the branch that should be checked out after cloning.
    /// Only one of `branch`, `tag`, or `rev` can be specified.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: rust-node
    ///     git: https://github.com/dora-rs/dora.git
    ///     branch: some-branch-name
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,

    /// Git tag to checkout after cloning.
    ///
    /// The `tag` field is only allowed in combination with the [`git`](#git) field.
    /// It specifies the git tag that should be checked out after cloning.
    /// Only one of `branch`, `tag`, or `rev` can be specified.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: rust-node
    ///     git: https://github.com/dora-rs/dora.git
    ///     tag: v0.3.0
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,

    /// Git revision (e.g. commit hash) to checkout after cloning.
    ///
    /// The `rev` field is only allowed in combination with the [`git`](#git) field.
    /// It specifies the git revision (e.g. a commit hash) that should be checked out after cloning.
    /// Only one of `branch`, `tag`, or `rev` can be specified.
    ///
    /// ## Example
    ///
    /// ```yaml
    /// nodes:
    ///   - id: rust-node
    ///     git: https://github.com/dora-rs/dora.git
    ///     rev: 64ab0d7c
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,

    /// Whether this node should be restarted on exit or error.
    ///
    /// Defaults to `RestartPolicy::Never`.
    #[serde(default)]
    pub restart_policy: RestartPolicy,

    /// Unstable machine deployment configuration
    #[schemars(skip)]
    #[serde(rename = "_unstable_deploy")]
    pub deploy: Option<Deploy>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedNode {
    pub id: NodeId,
    pub name: Option<String>,
    pub description: Option<String>,
    pub env: Option<BTreeMap<String, EnvValue>>,

    #[serde(default)]
    pub deploy: Option<Deploy>,

    #[serde(flatten)]
    pub kind: CoreNodeKind,
}

impl ResolvedNode {
    pub fn has_git_source(&self) -> bool {
        self.kind
            .as_custom()
            .map(|n| n.source.is_git())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(clippy::large_enum_variant)]
pub enum CoreNodeKind {
    /// Dora runtime node
    #[serde(rename = "operators")]
    Runtime(RuntimeNode),
    Custom(CustomNode),
}

impl CoreNodeKind {
    pub fn as_custom(&self) -> Option<&CustomNode> {
        match self {
            CoreNodeKind::Runtime(_) => None,
            CoreNodeKind::Custom(custom_node) => Some(custom_node),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct RuntimeNode {
    /// List of operators running in this runtime
    pub operators: Vec<OperatorDefinition>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct OperatorDefinition {
    /// Unique operator identifier within the runtime
    pub id: OperatorId,
    #[serde(flatten)]
    pub config: OperatorConfig,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct SingleOperatorDefinition {
    /// Operator identifier (optional for single operators)
    pub id: Option<OperatorId>,
    #[serde(flatten)]
    pub config: OperatorConfig,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct OperatorConfig {
    /// Human-readable operator name
    pub name: Option<String>,
    /// Detailed description of the operator
    pub description: Option<String>,

    /// Input data connections
    #[serde(default)]
    pub inputs: BTreeMap<DataId, Input>,
    /// Output data identifiers
    #[serde(default)]
    pub outputs: BTreeSet<DataId>,

    /// Operator source configuration (Python, shared library, etc.)
    #[serde(flatten)]
    pub source: OperatorSource,

    /// Build commands for this operator
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// Redirect stdout to data output
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_stdout_as: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[serde(rename_all = "kebab-case")]
pub enum OperatorSource {
    SharedLibrary(String),
    Python(PythonSource),
    #[schemars(skip)]
    Wasm(String),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(from = "PythonSourceDef", into = "PythonSourceDef")]
pub struct PythonSource {
    pub source: String,
    pub conda_env: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PythonSourceDef {
    SourceOnly(String),
    WithOptions {
        source: String,
        conda_env: Option<String>,
    },
}

impl From<PythonSource> for PythonSourceDef {
    fn from(input: PythonSource) -> Self {
        match input {
            PythonSource {
                source,
                conda_env: None,
            } => Self::SourceOnly(source),
            PythonSource { source, conda_env } => Self::WithOptions { source, conda_env },
        }
    }
}

impl From<PythonSourceDef> for PythonSource {
    fn from(value: PythonSourceDef) -> Self {
        match value {
            PythonSourceDef::SourceOnly(source) => Self {
                source,
                conda_env: None,
            },
            PythonSourceDef::WithOptions { source, conda_env } => Self { source, conda_env },
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct PythonOperatorConfig {
    pub path: PathBuf,
    #[serde(default)]
    pub inputs: BTreeMap<DataId, InputMapping>,
    #[serde(default)]
    pub outputs: BTreeSet<DataId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CustomNode {
    /// Path of the source code
    ///
    /// If you want to use a specific `conda` environment.
    /// Provide the python path within the source.
    ///
    /// source: /home/peter/miniconda3/bin/python
    ///
    /// args: some_node.py
    ///
    /// Source can match any executable in PATH.
    pub path: String,
    pub source: NodeSource,
    /// Args for the executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    /// Environment variables for the custom nodes
    ///
    /// Deprecated, use outer-level `env` field instead.
    pub envs: Option<BTreeMap<String, EnvValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// Send stdout and stderr to another node
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_stdout_as: Option<String>,

    #[serde(default)]
    pub restart_policy: RestartPolicy,

    #[serde(flatten)]
    pub run_config: NodeRunConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub enum NodeSource {
    Local,
    GitBranch {
        repo: String,
        rev: Option<GitRepoRev>,
    },
}

impl NodeSource {
    pub fn is_git(&self) -> bool {
        matches!(self, Self::GitBranch { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub enum ResolvedNodeSource {
    Local,
    GitCommit { repo: String, commit_hash: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub enum GitRepoRev {
    Branch(String),
    Tag(String),
    Rev(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum EnvValue {
    #[serde(deserialize_with = "with_expand_envs")]
    Bool(bool),
    #[serde(deserialize_with = "with_expand_envs")]
    Integer(i64),
    #[serde(deserialize_with = "with_expand_envs")]
    Float(f64),
    #[serde(deserialize_with = "with_expand_envs")]
    String(String),
}

impl fmt::Display for EnvValue {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        match self {
            EnvValue::Bool(bool) => fmt.write_str(&bool.to_string()),
            EnvValue::Integer(i64) => fmt.write_str(&i64.to_string()),
            EnvValue::Float(f64) => fmt.write_str(&f64.to_string()),
            EnvValue::String(str) => fmt.write_str(str),
        }
    }
}

// ---------------------------------------------------------------------------
// State machine descriptor types
// ---------------------------------------------------------------------------

/// Supported time units for durations in state machine configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TimeUnit {
    /// Nanoseconds
    #[serde(rename = "ns")]
    Nanoseconds,
    /// Microseconds
    #[serde(rename = "us")]
    Microseconds,
    /// Milliseconds
    #[serde(rename = "ms")]
    Milliseconds,
    /// Seconds
    #[serde(rename = "s")]
    Seconds,
    /// Minutes
    #[serde(rename = "min")]
    Minutes,
}

/// A positive-valued duration used for timers, delays, and timeouts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SmDuration {
    /// Numeric value (must be positive)
    pub value: f64,
    /// Time unit
    pub unit: TimeUnit,
}

impl SmDuration {
    /// Convert to a `std::time::Duration`.
    pub fn to_std_duration(&self) -> std::time::Duration {
        let nanos = match self.unit {
            TimeUnit::Nanoseconds => self.value,
            TimeUnit::Microseconds => self.value * 1_000.0,
            TimeUnit::Milliseconds => self.value * 1_000_000.0,
            TimeUnit::Seconds => self.value * 1_000_000_000.0,
            TimeUnit::Minutes => self.value * 60_000_000_000.0,
        };
        std::time::Duration::from_nanos(nanos as u64)
    }
}

/// Comparison operators for evaluating state machine variable conditions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum CompareOp {
    /// Equal
    #[serde(rename = "==")]
    Eq,
    /// Not equal
    #[serde(rename = "!=")]
    Ne,
    /// Less than
    #[serde(rename = "<")]
    Lt,
    /// Less than or equal
    #[serde(rename = "<=")]
    Le,
    /// Greater than
    #[serde(rename = ">")]
    Gt,
    /// Greater than or equal
    #[serde(rename = ">=")]
    Ge,
    /// String contains substring
    #[serde(rename = "contains")]
    Contains,
    /// String matches regex pattern
    #[serde(rename = "matches")]
    Matches,
}

/// A condition evaluated against a named state machine variable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VariableCondition {
    /// Variable name (must exist in the state machine's `variables` map)
    pub variable: String,
    /// Comparison operator
    pub op: CompareOp,
    /// Value to compare against
    pub value: EnvValue,
}

/// A condition satisfied when a specific node output event arrives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EventCondition {
    /// Source in the form `node-id/output_name` or just `node-id`
    pub source: String,
    /// Optional filter expression applied to the event payload
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
}

/// A trigger expression describing when a transition becomes active.
///
/// Serialized as a single-key YAML map (e.g., `{timer: {value: 5, unit: s}}`).
/// Uses untagged serde representation since serde_yaml 0.9+ uses YAML tags
/// for externally-tagged enums, but we need map-based deserialization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum TriggerExpr {
    /// Fires after the given duration elapses from state entry
    Timer(TimerTrigger),
    /// Fires when a node publishes a matching output event
    Event(EventTrigger),
    /// Fires when a state machine variable satisfies the condition
    Variable(VariableTrigger),
    /// Fires when the named node completes (exits successfully)
    Completion(CompletionTrigger),
    /// Fires when ALL child triggers have fired (logical AND)
    All(AllTrigger),
    /// Fires when ANY child trigger fires (logical OR)
    Any(AnyTrigger),
}

/// Wrapper for timer trigger
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TimerTrigger {
    /// Duration after which this trigger fires
    pub timer: SmDuration,
}

/// Wrapper for event trigger
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EventTrigger {
    /// Event condition
    pub event: EventCondition,
}

/// Wrapper for variable trigger
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VariableTrigger {
    /// Variable condition
    pub variable: VariableCondition,
}

/// Wrapper for completion trigger
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CompletionTrigger {
    /// Node ID whose completion fires this trigger
    pub completion: String,
}

/// Wrapper for all (AND) combinator trigger
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AllTrigger {
    /// Child triggers that must all fire
    pub all: Vec<TriggerExpr>,
}

/// Wrapper for any (OR) combinator trigger
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AnyTrigger {
    /// Child triggers where any one firing is sufficient
    pub any: Vec<TriggerExpr>,
}

/// Side-effect action executed on state entry, exit, or transitions.
///
/// Serialized as a single-key YAML map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum SmAction {
    /// Update a state machine variable
    SetVariable(SetVariableAction),
    /// Publish an event to the dataflow bus
    EmitEvent(EmitEventAction),
    /// Emit a log message at INFO level
    Log(LogAction),
    /// Capture a JSON scalar from event data into an SM variable
    CaptureVariable(CaptureVariableAction),
    /// Stash event data and replay it as an input to newly spawned nodes
    CaptureInput(CaptureInputAction),
}

/// Action to update a state machine variable
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetVariableAction {
    /// Variable update details
    pub set_variable: SetVariablePayload,
}

/// Payload for SetVariable action
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetVariablePayload {
    /// Variable name
    pub name: String,
    /// New value
    pub value: EnvValue,
}

/// Action to emit an event to the dataflow bus
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EmitEventAction {
    /// Event emission details
    pub emit_event: EmitEventPayload,
}

/// Payload for EmitEvent action
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EmitEventPayload {
    /// Topic string
    pub topic: String,
    /// Optional arbitrary payload
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
}

/// Action to emit a log message
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LogAction {
    /// Log message
    pub log: String,
}

/// Capture a JSON scalar from event data into an SM variable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CaptureVariableAction {
    /// Variable capture details
    pub capture_variable: CaptureVariablePayload,
}

/// Payload for CaptureVariable action
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CaptureVariablePayload {
    /// SM variable name to store into
    pub name: String,
    /// JSON path: "$[0]", "$.field"
    pub from: String,
}

/// Stash the triggering event's full Arrow buffer and replay it as an input
/// to nodes in the next state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CaptureInputAction {
    /// Input capture details
    pub capture_input: CaptureInputPayload,
}

/// Payload for CaptureInput action
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CaptureInputPayload {
    /// Input ID that receiving nodes will see
    pub input_id: String,
}

/// Entry hook executed when a state is entered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OnEnter {
    /// Optional delay before activating the state's nodes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay: Option<SmDuration>,
    /// Ordered list of side effects to run on entry
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<SmAction>>,
    /// Variables to reset to their initial values before entry actions run
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_vars: Option<Vec<String>>,
}

/// Defines a transition from the current state to a target state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TransitionDescriptor {
    /// Target state ID
    pub to: String,
    /// Condition(s) that must hold for this transition to fire
    pub trigger: TriggerExpr,
    /// Optional secondary guard condition
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<VariableCondition>,
    /// Evaluation priority (higher values checked first)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
    /// Side effects executed when this transition fires
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<SmAction>>,
}

/// A target-centric entry trigger: conditions from any state that cause
/// the machine to jump directly into this state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EntryTrigger {
    /// The trigger condition
    pub trigger: TriggerExpr,
    /// Restrict which source states this trigger applies from (omit for any)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Vec<String>>,
    /// Evaluation priority
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
    /// Side effects executed when this entry trigger fires
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<SmAction>>,
}

/// Retry policy for error recovery within a state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RetryPolicy {
    /// Maximum number of retry attempts
    pub max_attempts: u32,
    /// Optional backoff duration between retries
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff: Option<SmDuration>,
}

/// Fault-tolerance policy for nodes running in a state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ErrorPolicy {
    /// Retry configuration
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryPolicy>,
    /// State to transition to after retries are exhausted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_to: Option<String>,
    /// Side effects executed on error
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<SmAction>>,
}

/// Timeout configuration for detecting stuck states or machines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SmTimeout {
    /// Duration after which the timeout fires
    pub duration: SmDuration,
    /// State to transition to when the timeout fires
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_to: Option<String>,
    /// Side effects executed when the timeout fires
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<SmAction>>,
}

/// Behaviour when the machine reaches a terminal state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OnComplete {
    /// If true, restart the machine from initial_state
    #[serde(default)]
    pub r#loop: bool,
    /// Side effects executed on completion
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<SmAction>>,
}

/// A named execution phase within a state machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StateDescriptor {
    /// State identifier (automatically set from the map key)
    pub id: String,
    /// Human-readable name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Description of what this state does
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// IDs of nodes active while in this state
    #[serde(default)]
    pub nodes: Vec<String>,
    /// Entry hook
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_enter: Option<OnEnter>,
    /// Exit actions run before leaving this state
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_exit: Option<Vec<SmAction>>,
    /// Outgoing transitions evaluated in descending priority order
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transitions: Option<Vec<TransitionDescriptor>>,
    /// Target-centric entry triggers (e.g., emergency stop)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_triggers: Option<Vec<EntryTrigger>>,
    /// Fault-tolerance policy
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_policy: Option<ErrorPolicy>,
    /// Stuck-state detection timeout
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<SmTimeout>,
}

/// A state machine that groups dataflow nodes into sequenced execution phases.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StateMachineDescriptor {
    /// Unique identifier for this state machine
    pub id: String,
    /// Human-readable name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Description
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The state entered when the machine starts
    pub initial_state: String,
    /// All states keyed by identifier
    pub states: BTreeMap<String, StateDescriptor>,
    /// Mutable variable store with initial values
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variables: Option<BTreeMap<String, EnvValue>>,
    /// Behaviour when the machine reaches a terminal state
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_complete: Option<OnComplete>,
    /// Hard upper bound on total machine runtime
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<SmTimeout>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_state_machine_yaml() {
        let yaml = include_str!("../../../examples/state-machines/dataflow.yaml");
        let descriptor: Descriptor = serde_yaml::from_str(yaml).unwrap();

        // Verify state machines parsed
        let machines = descriptor.state_machines.as_ref().unwrap();
        assert_eq!(machines.len(), 1);

        let sm = &machines[0];
        assert_eq!(sm.id, "object-search");
        assert_eq!(sm.initial_state, "warmup");
        assert_eq!(sm.states.len(), 6);

        // Verify states
        assert!(sm.states.contains_key("warmup"));
        assert!(sm.states.contains_key("detect_person"));
        assert!(sm.states.contains_key("verify_person"));
        assert!(sm.states.contains_key("search_object"));
        assert!(sm.states.contains_key("done"));
        assert!(sm.states.contains_key("error_recovery"));

        // Verify warmup state — timer trigger
        let warmup = &sm.states["warmup"];
        assert_eq!(warmup.nodes, vec!["webcam"]);
        let warmup_tr = &warmup.transitions.as_ref().unwrap()[0];
        assert_eq!(warmup_tr.to, "detect_person");
        assert!(matches!(
            warmup_tr.trigger,
            TriggerExpr::Timer(TimerTrigger { .. })
        ));

        // Verify detect_person state — event trigger
        let detect = &sm.states["detect_person"];
        assert_eq!(detect.nodes, vec!["webcam", "detector"]);
        let detect_tr = &detect.transitions.as_ref().unwrap()[0];
        assert_eq!(detect_tr.to, "verify_person");
        assert!(matches!(
            detect_tr.trigger,
            TriggerExpr::Event(EventTrigger { .. })
        ));

        // Verify verify_person state — completion trigger
        let verify = &sm.states["verify_person"];
        assert_eq!(verify.nodes, vec!["webcam", "detector", "verifier"]);
        let verify_tr = &verify.transitions.as_ref().unwrap()[0];
        assert_eq!(verify_tr.to, "search_object");
        assert!(matches!(
            verify_tr.trigger,
            TriggerExpr::Completion(CompletionTrigger { .. })
        ));

        // Verify variables
        let vars = sm.variables.as_ref().unwrap();
        assert_eq!(vars["retry_count"], EnvValue::Integer(0));
        assert_eq!(vars["person_confirmed"], EnvValue::Bool(false));

        // Verify on_complete
        let on_complete = sm.on_complete.as_ref().unwrap();
        assert!(!on_complete.r#loop);

        // Verify machine timeout
        let timeout = sm.timeout.as_ref().unwrap();
        assert_eq!(timeout.duration.value, 2.0);
        assert_eq!(timeout.duration.unit, TimeUnit::Minutes);
        assert_eq!(timeout.transition_to.as_deref(), Some("error_recovery"));

        // Verify error_recovery entry triggers
        let error_recovery = &sm.states["error_recovery"];
        let entry_triggers = error_recovery.entry_triggers.as_ref().unwrap();
        assert_eq!(entry_triggers.len(), 1);
        assert_eq!(entry_triggers[0].priority, Some(100));
        assert_eq!(
            entry_triggers[0].from.as_ref().unwrap(),
            &vec![
                "detect_person".to_string(),
                "verify_person".to_string(),
                "search_object".to_string()
            ]
        );

        // Verify nodes also parsed (webcam, detector, verifier, plot)
        assert_eq!(descriptor.nodes.len(), 4);
    }

    #[test]
    fn test_backward_compat_no_state_machines() {
        let yaml = r#"
nodes:
  - id: test-node
    path: test-path
    outputs:
      - data
"#;
        let descriptor: Descriptor = serde_yaml::from_str(yaml).unwrap();
        assert!(descriptor.state_machines.is_none());
        assert_eq!(descriptor.nodes.len(), 1);
    }

    #[test]
    fn test_trigger_variants_roundtrip() {
        let timer = TriggerExpr::Timer(TimerTrigger {
            timer: SmDuration {
                value: 5.0,
                unit: TimeUnit::Seconds,
            },
        });
        let yaml = serde_yaml::to_string(&timer).unwrap();
        let parsed: TriggerExpr = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(timer, parsed);

        let event = TriggerExpr::Event(EventTrigger {
            event: EventCondition {
                source: "node/output".into(),
                filter: Some("$.field == true".into()),
            },
        });
        let yaml = serde_yaml::to_string(&event).unwrap();
        let parsed: TriggerExpr = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(event, parsed);

        let completion = TriggerExpr::Completion(CompletionTrigger {
            completion: "robot-arm".into(),
        });
        let yaml = serde_yaml::to_string(&completion).unwrap();
        let parsed: TriggerExpr = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(completion, parsed);

        let all = TriggerExpr::All(AllTrigger {
            all: vec![
                TriggerExpr::Completion(CompletionTrigger {
                    completion: "node1".into(),
                }),
                TriggerExpr::Timer(TimerTrigger {
                    timer: SmDuration {
                        value: 1.0,
                        unit: TimeUnit::Milliseconds,
                    },
                }),
            ],
        });
        let yaml = serde_yaml::to_string(&all).unwrap();
        let parsed: TriggerExpr = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(all, parsed);
    }

    #[test]
    fn test_sm_duration_conversion() {
        let d = SmDuration {
            value: 5.0,
            unit: TimeUnit::Seconds,
        };
        assert_eq!(d.to_std_duration(), std::time::Duration::from_secs(5));

        let d = SmDuration {
            value: 100.0,
            unit: TimeUnit::Milliseconds,
        };
        assert_eq!(d.to_std_duration(), std::time::Duration::from_millis(100));

        let d = SmDuration {
            value: 2.0,
            unit: TimeUnit::Minutes,
        };
        assert_eq!(d.to_std_duration(), std::time::Duration::from_secs(120));
    }

    #[test]
    fn test_compare_op_serde() {
        let ops = vec![
            (CompareOp::Eq, "\"==\""),
            (CompareOp::Ne, "\"!=\""),
            (CompareOp::Lt, "\"<\""),
            (CompareOp::Le, "\"<=\""),
            (CompareOp::Gt, "\">\""),
            (CompareOp::Ge, "\">=\""),
            (CompareOp::Contains, "\"contains\""),
            (CompareOp::Matches, "\"matches\""),
        ];
        for (op, expected_json) in ops {
            let json = serde_json::to_string(&op).unwrap();
            assert_eq!(json, expected_json);
            let parsed: CompareOp = serde_json::from_str(&json).unwrap();
            assert_eq!(op, parsed);
        }
    }

    #[test]
    fn test_action_serde() {
        let log_action = SmAction::Log(LogAction {
            log: "hello".into(),
        });
        let yaml = serde_yaml::to_string(&log_action).unwrap();
        let parsed: SmAction = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(log_action, parsed);

        let set_var = SmAction::SetVariable(SetVariableAction {
            set_variable: SetVariablePayload {
                name: "count".into(),
                value: EnvValue::Integer(5),
            },
        });
        let yaml = serde_yaml::to_string(&set_var).unwrap();
        let parsed: SmAction = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(set_var, parsed);
    }

    #[test]
    fn test_entry_triggers_parse() {
        let yaml = r#"
state_machines:
  - id: test-sm
    initial_state: a
    states:
      a:
        id: a
        nodes: [node1]
      b:
        id: b
        nodes: [node2]
        entry_triggers:
          - trigger:
              event:
                source: system/emergency_stop
            priority: 100
            actions:
              - log: E-STOP received
nodes:
  - id: node1
    path: test
  - id: node2
    path: test
"#;
        let descriptor: Descriptor = serde_yaml::from_str(yaml).unwrap();
        let sm = &descriptor.state_machines.as_ref().unwrap()[0];
        let state_b = &sm.states["b"];
        let triggers = state_b.entry_triggers.as_ref().unwrap();
        assert_eq!(triggers.len(), 1);
        assert_eq!(triggers[0].priority, Some(100));
    }

    #[test]
    fn test_error_policy_parse() {
        let yaml = r#"
retry:
  max_attempts: 3
  backoff:
    value: 1
    unit: s
transition_to: error_state
actions:
  - log: error occurred
"#;
        let policy: ErrorPolicy = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(policy.retry.as_ref().unwrap().max_attempts, 3);
        assert_eq!(policy.transition_to.as_deref(), Some("error_state"));
    }
}
