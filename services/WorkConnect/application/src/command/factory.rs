//! Assemble one registry for the connection catalogue and provisioning writer.

use super::directory::{DirectoryCommand, DirectoryHandler};
use super::{
    provisioning::ProvisioningHandler, ApplyProvisioningCommand, BeginAuthorizationCommand,
    BeginAuthorizationCommandHandler, BridgeErrorMapper, ClaimSourceCommand,
    CompleteAuthenticationCommand, CompleteAuthenticationCommandHandler, DrainNextCommand,
    RedeemAuthorizationCodeCommand, RedeemAuthorizationCodeCommandHandler, ScimCommand,
    StageSnapshotCommand,
};
use crate::Bridge;
use async_trait::async_trait;
use rustycog::{
    command::{
        CommandMetrics, CommandRegistry, CommandRegistryBuilder, LoggingMetricsCollector,
        MetricsCollector, RegistryConfig,
    },
    config::CommandConfig,
};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    sync::{Arc, Mutex, MutexGuard},
};
use work_connect_domain::port::repository::ProvisioningRepository;
use work_connect_domain::provisioning::administration::DirectoryOperations;

/// Bounded in-process aggregates over the framework command-metrics stream.
///
/// Only the three sign-in command types are aggregated, keyed
/// solely by command type and success, so the series count stays at six
/// counters plus three duration aggregates. Error detail, connection
/// identity and all request data are deliberately excluded: the framework
/// `CommandMetrics` carries none of the latter, and `error_type` is never
/// rendered. Recording must never break command execution, so a poisoned
/// lock is recovered and additions saturate.
#[derive(Default)]
pub struct WorkConnectMetrics {
    commands: Mutex<BTreeMap<(&'static str, bool), u64>>,
    durations_ms: Mutex<BTreeMap<&'static str, (u64, u64)>>,
}

impl WorkConnectMetrics {
    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn known(command_type: &str) -> Option<&'static str> {
        match command_type {
            BeginAuthorizationCommand::KEY => Some(BeginAuthorizationCommand::KEY),
            CompleteAuthenticationCommand::KEY => Some(CompleteAuthenticationCommand::KEY),
            RedeemAuthorizationCodeCommand::KEY => Some(RedeemAuthorizationCodeCommand::KEY),
            _ => None,
        }
    }

    fn record(&self, metrics: &CommandMetrics) {
        let Some(command_type) = Self::known(&metrics.command_type) else {
            return;
        };
        let mut commands = Self::lock(&self.commands);
        let count = commands.entry((command_type, metrics.success)).or_default();
        *count = count.saturating_add(1);
        drop(commands);
        let mut durations = Self::lock(&self.durations_ms);
        let entry = durations.entry(command_type).or_default();
        entry.0 = entry.0.saturating_add(metrics.duration_ms);
        entry.1 = entry.1.saturating_add(1);
        drop(durations);
    }

    /// Render the aggregates in Prometheus text exposition format.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::from(
            "# HELP work_connect_commands_total Completed WorkConnect commands by type and outcome.\n\
             # TYPE work_connect_commands_total counter\n",
        );
        for ((command_type, success), count) in Self::lock(&self.commands).iter() {
            let outcome = if *success { "success" } else { "failure" };
            let _ = writeln!(
                out,
                "work_connect_commands_total{{command_type=\"{command_type}\",outcome=\"{outcome}\"}} {count}"
            );
        }
        out.push_str(
            "# HELP work_connect_command_duration_milliseconds_sum Sum of WorkConnect command durations in milliseconds.\n\
             # TYPE work_connect_command_duration_milliseconds_sum counter\n",
        );
        for (command_type, (sum, _count)) in Self::lock(&self.durations_ms).iter() {
            let _ = writeln!(
                out,
                "work_connect_command_duration_milliseconds_sum{{command_type=\"{command_type}\"}} {sum}"
            );
        }
        out.push_str(
            "# HELP work_connect_command_duration_milliseconds_count WorkConnect commands included in the duration sum.\n\
             # TYPE work_connect_command_duration_milliseconds_count counter\n",
        );
        for (command_type, (_sum, count)) in Self::lock(&self.durations_ms).iter() {
            let _ = writeln!(
                out,
                "work_connect_command_duration_milliseconds_count{{command_type=\"{command_type}\"}} {count}"
            );
        }
        out
    }
}

#[async_trait]
impl MetricsCollector for WorkConnectMetrics {
    async fn record_metrics(&self, metrics: CommandMetrics) {
        // Preserve the framework logging signal exactly, then aggregate.
        LoggingMetricsCollector
            .record_metrics(metrics.clone())
            .await;
        self.record(&metrics);
    }
}

/// Factory for the service's one-shot command handlers.
pub struct CommandRegistryFactory;

impl CommandRegistryFactory {
    /// The sign-in handlers resolve connections from the boot-time catalogue.
    /// Provisioning uses the writer independently when supplied.
    ///
    /// Returns the registry together with its metrics aggregates handle.
    #[must_use]
    pub fn create_work_connect_registry(
        connections: BTreeMap<String, Bridge>,
        writer: Option<Arc<dyn ProvisioningRepository>>,
        directory: Option<Arc<dyn DirectoryOperations>>,
        config: &CommandConfig,
    ) -> (CommandRegistry, Arc<WorkConnectMetrics>) {
        let connections = Arc::new(connections);
        let mapper = Arc::new(BridgeErrorMapper);
        let metrics = Arc::new(WorkConnectMetrics::default());
        let registry = CommandRegistryBuilder::with_config_and_metrics(
            RegistryConfig::from_retry_config(&config.retry),
            metrics.clone(),
        )
        .register::<BeginAuthorizationCommand, _>(
            BeginAuthorizationCommand::KEY.into(),
            Arc::new(BeginAuthorizationCommandHandler(connections.clone())),
            mapper.clone(),
        )
        .register::<CompleteAuthenticationCommand, _>(
            CompleteAuthenticationCommand::KEY.into(),
            Arc::new(CompleteAuthenticationCommandHandler(connections.clone())),
            mapper.clone(),
        )
        .register::<RedeemAuthorizationCodeCommand, _>(
            RedeemAuthorizationCodeCommand::KEY.into(),
            Arc::new(RedeemAuthorizationCodeCommandHandler(connections)),
            mapper.clone(),
        );
        let registry = match directory {
            Some(control) => registry.register::<DirectoryCommand, _>(
                DirectoryCommand::KEY.into(),
                Arc::new(DirectoryHandler(control)),
                mapper.clone(),
            ),
            None => registry,
        };
        let registry = match writer {
            Some(writer) => {
                let provisioning = Arc::new(ProvisioningHandler(writer));
                registry
                    .register::<ScimCommand, _>(
                        ScimCommand::KEY.into(),
                        provisioning.clone(),
                        mapper.clone(),
                    )
                    .register::<ClaimSourceCommand, _>(
                        ClaimSourceCommand::KEY.into(),
                        provisioning.clone(),
                        mapper.clone(),
                    )
                    .register::<StageSnapshotCommand, _>(
                        StageSnapshotCommand::KEY.into(),
                        provisioning.clone(),
                        mapper.clone(),
                    )
                    .register::<ApplyProvisioningCommand, _>(
                        ApplyProvisioningCommand::KEY.into(),
                        provisioning.clone(),
                        mapper.clone(),
                    )
                    .register::<DrainNextCommand, _>(
                        DrainNextCommand::KEY.into(),
                        provisioning,
                        mapper,
                    )
            }
            None => registry,
        };
        (registry.build(), metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandMetrics, MetricsCollector, WorkConnectMetrics};
    use crate::command::BeginAuthorizationCommand;

    fn sample(command_type: &str, success: bool, duration_ms: u64) -> CommandMetrics {
        CommandMetrics {
            command_type: command_type.into(),
            duration_ms,
            success,
            retry_attempts: 0,
            error_type: Some("SENTINEL-SECRET-DETAIL".into()),
        }
    }

    #[tokio::test]
    async fn aggregates_only_known_commands_without_error_detail() {
        let metrics = WorkConnectMetrics::default();
        metrics
            .record_metrics(sample(BeginAuthorizationCommand::KEY, true, 12))
            .await;
        metrics
            .record_metrics(sample(BeginAuthorizationCommand::KEY, false, 3))
            .await;
        metrics
            .record_metrics(sample("unknown_command", true, 99))
            .await;
        let rendered = metrics.render();
        assert!(rendered.contains(
            "work_connect_commands_total{command_type=\"begin_authorization\",outcome=\"success\"} 1\n"
        ));
        assert!(rendered.contains(
            "work_connect_commands_total{command_type=\"begin_authorization\",outcome=\"failure\"} 1\n"
        ));
        assert!(rendered.contains(
            "work_connect_command_duration_milliseconds_sum{command_type=\"begin_authorization\"} 15\n"
        ));
        assert!(rendered.contains(
            "work_connect_command_duration_milliseconds_count{command_type=\"begin_authorization\"} 2\n"
        ));
        assert!(!rendered.contains("unknown_command"));
        assert!(!rendered.contains("SENTINEL"));
    }

    #[test]
    fn empty_aggregates_render_headers_only() {
        let rendered = WorkConnectMetrics::default().render();
        assert!(rendered.starts_with("# HELP work_connect_commands_total"));
        assert!(!rendered.contains("work_connect_commands_total{"));
    }
}
