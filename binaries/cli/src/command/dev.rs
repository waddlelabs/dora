use super::{Executable, default_tracing};
use crate::{
    common::{
        connect_and_check_version, local_working_dir, long_context, resolve_dataflow, rpc,
        write_events_to,
    },
    session::DataflowSession,
    tcp::AsyncTcpConnection,
};
use dora_core::{
    descriptor::{CoreNodeKind, Descriptor, DescriptorExt, resolve_path},
    topics::{DORA_COORDINATOR_PORT_CONTROL_DEFAULT, LOCALHOST},
};
use dora_message::{
    cli_to_coordinator::{CliControlClient, LegacyControlRequest, StartRequest},
    common::LogMessage,
    id::{NodeId, OperatorId},
    tarpc,
};
use eyre::Context;
use notify::event::ModifyKind;
use notify::{Config, Event as NotifyEvent, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    time::{Duration, Instant},
};
use tracing::info;
use uuid::Uuid;

#[derive(Debug, clap::Args)]
/// Start a dataflow with live-reload: file changes automatically restart affected nodes.
pub struct Dev {
    /// Path to the dataflow descriptor file
    #[clap(value_name = "PATH")]
    dataflow: String,
    /// Assign a name to the dataflow
    #[clap(long)]
    name: Option<String>,
    /// Address of the dora coordinator
    #[clap(long, value_name = "IP", default_value_t = LOCALHOST)]
    coordinator_addr: IpAddr,
    /// Port number of the coordinator control server
    #[clap(long, value_name = "PORT", default_value_t = DORA_COORDINATOR_PORT_CONTROL_DEFAULT)]
    coordinator_port: u16,
    // Use UV to run nodes.
    #[clap(long, action)]
    uv: bool,
}

impl Executable for Dev {
    async fn execute(self) -> eyre::Result<()> {
        default_tracing()?;
        let coordinator_socket: SocketAddr =
            (self.coordinator_addr, self.coordinator_port).into();

        // Resolve and start the dataflow
        let dataflow_path = resolve_dataflow(self.dataflow)
            .await
            .context("could not resolve dataflow")?;
        let dataflow_descriptor =
            Descriptor::blocking_read(&dataflow_path).wrap_err("Failed to read yaml dataflow")?;
        let dataflow_session = DataflowSession::read_session(&dataflow_path)
            .context("failed to read DataflowSession")?;

        let client =
            connect_and_check_version(coordinator_socket.ip(), coordinator_socket.port())
                .await
                .wrap_err("failed to connect to dora coordinator")?;

        let local_working_dir =
            local_working_dir(&dataflow_path, &dataflow_descriptor, &client).await?;

        let dataflow_id = rpc(
            "start dataflow",
            client.start(
                tarpc::context::current(),
                StartRequest {
                    build_id: dataflow_session.build_id,
                    session_id: dataflow_session.session_id,
                    dataflow: dataflow_descriptor.clone(),
                    name: self.name,
                    local_working_dir,
                    uv: self.uv,
                    write_events_to: write_events_to(),
                },
            ),
        )
        .await?;

        eprintln!("[dora dev] dataflow started: {dataflow_id}");

        dev_loop(
            dataflow_descriptor,
            dataflow_path,
            dataflow_id,
            &client,
            coordinator_socket,
        )
        .await
    }
}

async fn dev_loop(
    mut dataflow: Descriptor,
    dataflow_path: PathBuf,
    dataflow_id: Uuid,
    client: &CliControlClient,
    coordinator_socket: SocketAddr,
) -> Result<(), eyre::ErrReport> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    let nodes = dataflow.resolve_aliases_and_set_defaults()?;

    let working_dir = dataflow_path
        .canonicalize()
        .context("failed to canonicalize dataflow path")?
        .parent()
        .ok_or_else(|| eyre::eyre!("canonicalized dataflow path has no parent"))?
        .to_owned();

    // Build lookup: source file path → (node_id, is_operator)
    let mut node_path_lookup: HashMap<PathBuf, WatchedNode> = HashMap::new();
    let mut watched_count = 0;

    for node in nodes.into_values() {
        match &node.kind {
            CoreNodeKind::Custom(cn) => {
                // Watch custom node source files (Python scripts, shell scripts, etc.)
                if let Ok(path) = resolve_path(&cn.path, &working_dir) {
                    if path.exists() {
                        node_path_lookup.insert(
                            path,
                            WatchedNode::CustomNode {
                                node_id: node.id.clone(),
                            },
                        );
                        watched_count += 1;
                    }
                }
                // Also try args as a source path (e.g., `source: python3, args: script.py`)
                if let Some(args) = &cn.args {
                    let first_arg = args.split_whitespace().next().unwrap_or("");
                    if let Ok(path) = resolve_path(first_arg, &working_dir) {
                        if path.exists() {
                            node_path_lookup.insert(
                                path,
                                WatchedNode::CustomNode {
                                    node_id: node.id.clone(),
                                },
                            );
                        }
                    }
                }
            }
            CoreNodeKind::Runtime(rn) => {
                // Watch Python operator source files (hot-reloadable)
                for op in rn.operators.iter() {
                    if let dora_core::descriptor::OperatorSource::Python(python_source) =
                        &op.config.source
                    {
                        if let Ok(path) = resolve_path(&python_source.source, &working_dir) {
                            if path.exists() {
                                node_path_lookup.insert(
                                    path,
                                    WatchedNode::Operator {
                                        node_id: node.id.clone(),
                                        operator_id: op.id.clone(),
                                    },
                                );
                                watched_count += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    // Also watch the YAML file itself
    let yaml_path = dataflow_path
        .canonicalize()
        .unwrap_or_else(|_| dataflow_path.clone());

    eprintln!(
        "[dora dev] watching dataflow.yaml + {watched_count} nodes"
    );

    // Set up file watcher with debounce
    let watcher_tx = tx.clone();
    let node_path_lookup_clone = node_path_lookup.clone();
    let yaml_path_clone = yaml_path.clone();

    let _watcher = {
        let notifier = move |event: Result<NotifyEvent, notify::Error>| {
            if let Ok(NotifyEvent {
                paths,
                kind: EventKind::Modify(ModifyKind::Data(_)),
                ..
            }) = event
            {
                for path in paths {
                    if path == yaml_path_clone {
                        let _ = watcher_tx.send(DevEvent::YamlChanged);
                    } else if let Some(watched) = node_path_lookup_clone.get(&path) {
                        let _ = watcher_tx.send(DevEvent::SourceChanged {
                            watched: watched.clone(),
                        });
                    }
                }
            }
        };

        let mut watcher = RecommendedWatcher::new(
            notifier,
            Config::default().with_poll_interval(Duration::from_secs(1)),
        )?;

        // Watch all source file paths
        for path in node_path_lookup.keys() {
            watcher.watch(path, RecursiveMode::NonRecursive)?;
        }
        // Watch the YAML file
        watcher.watch(&yaml_path, RecursiveMode::NonRecursive)?;

        watcher
    };

    // Set up Ctrl-C handler
    let ctrlc_tx = tx.clone();
    let mut ctrlc_sent = false;
    ctrlc::set_handler(move || {
        if ctrlc_sent {
            ctrlc_tx.send(DevEvent::Stop { force: true }).ok();
            std::process::abort();
        } else {
            if ctrlc_tx.send(DevEvent::Stop { force: false }).is_err() {
                // channel closed
            }
            ctrlc_sent = true;
        }
    })
    .wrap_err("failed to set ctrl-c handler")?;

    // Subscribe to log messages
    let mut log_session = AsyncTcpConnection {
        stream: tokio::net::TcpStream::connect(coordinator_socket)
            .await
            .wrap_err("failed to connect to dora coordinator")?,
    };
    log_session
        .send(
            &serde_json::to_vec(&LegacyControlRequest::LogSubscribe {
                dataflow_id,
                level: log::LevelFilter::Info,
            })
            .wrap_err("failed to serialize message")?,
        )
        .await
        .wrap_err("failed to send log subscribe request to coordinator")?;
    tokio::spawn(async move {
        while let Ok(raw) = log_session.receive().await {
            let parsed: eyre::Result<LogMessage> =
                serde_json::from_slice(&raw).context("failed to parse log message");
            if tx.send(DevEvent::Log(parsed)).is_err() {
                break;
            }
        }
    });

    // Debounce state: track last event time per source
    let mut last_restart: HashMap<NodeId, Instant> = HashMap::new();
    let debounce_duration = Duration::from_millis(500);

    // Main event loop
    loop {
        let event = match tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
            Err(_) => {
                // Periodic check: is the dataflow still running?
                let check_reply = rpc(
                    "check dataflow status",
                    client.check(tarpc::context::current(), dataflow_id),
                )
                .await?;
                match check_reply {
                    dora_message::coordinator_to_cli::CheckDataflowReply::Running { .. } => {
                        continue
                    }
                    dora_message::coordinator_to_cli::CheckDataflowReply::Stopped {
                        uuid,
                        result,
                    } => {
                        info!("[dora dev] dataflow {uuid} stopped");
                        return crate::common::handle_dataflow_result(result, Some(uuid));
                    }
                }
            }
            Ok(Some(event)) => event,
            Ok(None) => break Ok(()),
        };

        match event {
            DevEvent::SourceChanged { watched } => match watched {
                WatchedNode::CustomNode { node_id } => {
                    // Debounce
                    if let Some(last) = last_restart.get(&node_id) {
                        if last.elapsed() < debounce_duration {
                            continue;
                        }
                    }
                    last_restart.insert(node_id.clone(), Instant::now());

                    eprintln!("[dora dev] source changed → restarting {node_id}");
                    let start = Instant::now();
                    match rpc(
                        "restart node",
                        client.restart_node(tarpc::context::current(), dataflow_id, node_id.clone()),
                    )
                    .await
                    {
                        Ok(()) => {
                            eprintln!(
                                "[dora dev] {node_id} restarted ({:.1}s)",
                                start.elapsed().as_secs_f64()
                            );
                        }
                        Err(err) => {
                            eprintln!("[dora dev] failed to restart {node_id}: {err:#}");
                        }
                    }
                }
                WatchedNode::Operator {
                    node_id,
                    operator_id,
                } => {
                    // Debounce
                    if let Some(last) = last_restart.get(&node_id) {
                        if last.elapsed() < debounce_duration {
                            continue;
                        }
                    }
                    last_restart.insert(node_id.clone(), Instant::now());

                    eprintln!(
                        "[dora dev] operator source changed → reloading {node_id}/{operator_id}"
                    );
                    match rpc(
                        "reload operator",
                        client.reload(
                            tarpc::context::current(),
                            dataflow_id,
                            node_id.clone(),
                            Some(operator_id.clone()),
                        ),
                    )
                    .await
                    {
                        Ok(_uuid) => {
                            eprintln!("[dora dev] {node_id}/{operator_id} reloaded");
                        }
                        Err(err) => {
                            eprintln!(
                                "[dora dev] failed to reload {node_id}/{operator_id}: {err:#}"
                            );
                        }
                    }
                }
            },
            DevEvent::YamlChanged => {
                eprintln!("[dora dev] dataflow YAML changed, computing diff...");
                match Descriptor::blocking_read(&yaml_path) {
                    Ok(new_descriptor) => {
                        match super::dev_diff::diff(&dataflow, &new_descriptor) {
                            Ok(diff) if diff.is_empty() => {
                                eprintln!("[dora dev] no effective changes detected");
                            }
                            Ok(diff) => {
                                let added = diff.nodes_added.len() - diff.nodes_modified.len();
                                let removed = diff.nodes_removed.len();
                                let modified = diff.nodes_modified.len();
                                eprintln!(
                                    "[dora dev] YAML diff: +{added} -{removed} ~{modified} nodes{}",
                                    if diff.state_machines_changed { " (SM changed)" } else { "" }
                                );
                                let start = Instant::now();
                                match rpc(
                                    "update dataflow",
                                    client.update_dataflow(
                                        tarpc::context::current(),
                                        dataflow_id,
                                        diff.nodes_added,
                                        diff.nodes_removed,
                                        diff.nodes_modified,
                                        new_descriptor.clone(),
                                    ),
                                )
                                .await
                                {
                                    Ok(()) => {
                                        eprintln!(
                                            "[dora dev] topology updated ({:.1}s)",
                                            start.elapsed().as_secs_f64()
                                        );
                                        dataflow = new_descriptor;
                                    }
                                    Err(err) => {
                                        eprintln!("[dora dev] failed to update topology: {err:#}");
                                    }
                                }
                            }
                            Err(err) => {
                                eprintln!("[dora dev] failed to compute diff: {err:#}");
                            }
                        }
                    }
                    Err(err) => {
                        eprintln!("[dora dev] YAML parse error (keeping current): {err:#}");
                    }
                }
            }
            DevEvent::Stop { force } => {
                eprintln!("[dora dev] stopping dataflow...");
                let result = rpc(
                    "stop dataflow",
                    client.stop(long_context(), dataflow_id, None, force),
                )
                .await;
                match result {
                    Ok(reply) => {
                        info!("[dora dev] dataflow {} stopped", reply.uuid);
                        return crate::common::handle_dataflow_result(reply.result, Some(reply.uuid));
                    }
                    Err(err) => {
                        eprintln!("[dora dev] failed to stop: {err:#}");
                        break Ok(());
                    }
                }
            }
            DevEvent::Log(Ok(log_message)) => {
                crate::output::print_log_message(log_message, false, false);
            }
            DevEvent::Log(Err(err)) => {
                tracing::warn!("failed to parse log message: {:#?}", err);
            }
        }
    }
}

#[derive(Debug, Clone)]
enum WatchedNode {
    CustomNode { node_id: NodeId },
    Operator { node_id: NodeId, operator_id: OperatorId },
}

enum DevEvent {
    SourceChanged { watched: WatchedNode },
    YamlChanged,
    Stop { force: bool },
    Log(eyre::Result<LogMessage>),
}
