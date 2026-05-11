use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use camino::Utf8PathBuf;
use chrono::Utc;
use gha_expression_proof::{EvaluationOptions, JobStatus};
use serde_json::{Map, Value};

use crate::model::{
    Check, CheckStatus, CredentialsPlan, DockerOptionsPlan, JobServiceReport, PortMapping,
    PortProtocol, ProbeReport, ReceiptSummary, RedactedValue, RunnerOs, SCHEMA_VERSION,
    ServiceAccess, ServiceAccessKind, ServicePlan, ServiceProofReceipt, ToolInfo, VolumeMount,
    WorkflowServiceReport,
};
use crate::{TOOL_NAME, TOOL_VERSION};

#[derive(Debug, Clone)]
pub struct CheckWorkflowOptions {
    pub repo_root: Utf8PathBuf,
    pub workflows: Vec<Utf8PathBuf>,
    pub runner_os: RunnerOs,
    pub context: Value,
}

#[derive(Debug, Clone)]
pub struct PlanOptions {
    pub runner_os: RunnerOs,
    pub job_id: String,
    pub runs_on: Vec<String>,
    pub job_container: Option<String>,
    pub services: Vec<SyntheticService>,
}

#[derive(Debug, Clone)]
pub struct SyntheticService {
    pub id: String,
    pub image: String,
    pub env: Vec<(String, String)>,
    pub ports: Vec<String>,
    pub volumes: Vec<String>,
    pub options: Option<String>,
    pub command: Option<String>,
    pub entrypoint: Option<String>,
    pub credentials: CredentialsPlan,
}

#[derive(Debug, Clone)]
pub struct ProbeOptions {
    pub runner_os: RunnerOs,
    pub service_id: String,
    pub host: String,
    pub port: u16,
    pub timeout_ms: u64,
    pub interval_ms: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct JobPlanInput {
    pub job_id: String,
    pub runs_on: Vec<String>,
    pub has_job_container: bool,
    pub job_container_image: Option<String>,
    pub services: Vec<ServiceInput>,
    pub expression_receipts: Vec<gha_expression_proof::EvaluationReceipt>,
    pub location: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ServiceInput {
    pub service_id: String,
    pub image_template: String,
    pub image: String,
    pub env: BTreeMap<String, String>,
    pub credentials: CredentialsPlan,
    pub ports: Vec<String>,
    pub volumes: Vec<String>,
    pub options: String,
    pub command: Option<String>,
    pub entrypoint: Option<String>,
    pub location: Option<String>,
}

pub fn check_workflows(options: &CheckWorkflowOptions) -> Result<ServiceProofReceipt> {
    let workflows = crate::workflow::check_workflows(options)?;
    let services = workflows
        .iter()
        .flat_map(|workflow| workflow.jobs.iter())
        .flat_map(|job| job.services.iter().cloned())
        .collect::<Vec<_>>();
    Ok(receipt(
        "check-workflow",
        options.runner_os,
        services,
        workflows,
        Vec::new(),
    ))
}

pub fn plan_services(options: &PlanOptions) -> Result<ServiceProofReceipt> {
    let services = options
        .services
        .iter()
        .map(|service| ServiceInput {
            service_id: service.id.clone(),
            image_template: service.image.clone(),
            image: service.image.clone(),
            env: service.env.iter().cloned().collect(),
            credentials: service.credentials.clone(),
            ports: service.ports.clone(),
            volumes: service.volumes.clone(),
            options: service.options.clone().unwrap_or_default(),
            command: service.command.clone(),
            entrypoint: service.entrypoint.clone(),
            location: None,
        })
        .collect();
    let job = analyze_job(
        JobPlanInput {
            job_id: options.job_id.clone(),
            runs_on: options.runs_on.clone(),
            has_job_container: options.job_container.is_some(),
            job_container_image: options.job_container.clone(),
            services,
            expression_receipts: Vec::new(),
            location: None,
        },
        options.runner_os,
    );
    Ok(receipt(
        "plan",
        options.runner_os,
        job.services.clone(),
        Vec::new(),
        Vec::new(),
    ))
}

pub fn probe_service(options: &ProbeOptions) -> Result<ServiceProofReceipt> {
    let start = Instant::now();
    let timeout = Duration::from_millis(options.timeout_ms);
    let interval = Duration::from_millis(options.interval_ms.max(1));
    let mut attempts = 0usize;
    let mut open = false;
    let mut checks = Vec::new();

    let addrs = (options.host.as_str(), options.port)
        .to_socket_addrs()
        .with_context(|| format!("resolving {}:{}", options.host, options.port))?
        .collect::<Vec<_>>();

    if addrs.is_empty() {
        checks.push(Check::fail(
            "service.probe.resolve",
            "endpoint resolved to no socket addresses",
        ));
    } else {
        checks.push(Check::pass(
            "service.probe.resolve",
            format!("resolved {} socket addresses", addrs.len()),
        ));
    }

    while start.elapsed() <= timeout && !addrs.is_empty() {
        attempts += 1;
        if try_connect(&addrs, interval.min(Duration::from_millis(250))) {
            open = true;
            break;
        }
        if start.elapsed() + interval > timeout {
            break;
        }
        thread::sleep(interval);
    }

    if open {
        checks.push(Check::pass(
            "service.probe.open",
            format!(
                "{}:{} accepted a TCP connection after {} attempt(s)",
                options.host, options.port, attempts
            ),
        ));
    } else {
        checks.push(Check::fail(
            "service.probe.open",
            format!(
                "{}:{} did not accept a TCP connection within {}ms",
                options.host, options.port, options.timeout_ms
            ),
        ));
    }

    let probe = ProbeReport {
        service_id: options.service_id.clone(),
        host: options.host.clone(),
        port: options.port,
        timeout_ms: options.timeout_ms,
        interval_ms: options.interval_ms,
        attempts,
        open,
        elapsed_ms: start.elapsed().as_millis(),
        checks,
    };

    Ok(receipt(
        "probe",
        options.runner_os,
        Vec::new(),
        Vec::new(),
        vec![probe],
    ))
}

fn try_connect(addrs: &[SocketAddr], timeout: Duration) -> bool {
    addrs
        .iter()
        .any(|addr| TcpStream::connect_timeout(addr, timeout).is_ok())
}

pub(crate) fn analyze_job(input: JobPlanInput, runner_os: RunnerOs) -> JobServiceReport {
    let mut checks = Vec::new();
    if input.services.is_empty() {
        checks.push(Check::skip("service.job.services", "job has no services"));
    } else {
        checks.push(Check::pass(
            "service.job.services",
            format!("job defines {} service(s)", input.services.len()),
        ));
    }

    if input.has_job_container {
        checks.push(Check::pass(
            "service.job.container",
            "job runs in a container; services are reachable by label on the Docker network",
        ));
    } else if input.services.is_empty() {
        checks.push(Check::skip(
            "service.job.container",
            "no service networking needed",
        ));
    } else {
        checks.push(Check::warn(
            "service.job.container",
            "job runs on the host runner; service access requires host port mappings",
        ));
    }

    checks.extend(linux_runner_checks(
        runner_os,
        &input.runs_on,
        input.location.as_deref(),
        !input.services.is_empty(),
    ));

    let services = input
        .services
        .into_iter()
        .map(|service| analyze_service(&input.job_id, input.has_job_container, service))
        .collect::<Vec<_>>();

    let mut summary = ReceiptSummary::from_checks(&checks);
    for service in &services {
        summary.add(&service.summary());
    }
    for receipt in &input.expression_receipts {
        summary.add(&ReceiptSummary {
            passed: receipt.summary.passed,
            warnings: receipt.summary.warnings,
            failed: receipt.summary.failed,
            skipped: receipt.summary.skipped,
        });
    }

    JobServiceReport {
        job_id: input.job_id,
        runs_on: input.runs_on,
        has_job_container: input.has_job_container,
        job_container_image: input.job_container_image,
        services,
        expression_receipts: input.expression_receipts,
        summary,
        checks,
    }
}

fn analyze_service(job_id: &str, has_job_container: bool, input: ServiceInput) -> ServicePlan {
    let mut checks = Vec::new();
    let enabled = !input.image.trim().is_empty();
    let location = input.location.clone();

    if enabled {
        checks.push(Check::pass(
            "service.image",
            format!("service image is {}", input.image),
        ));
        checks.push(image_pin_check(&input.image));
    } else {
        checks.push(Check::skip(
            "service.image.empty",
            "empty service image disables the service",
        ));
    }

    if valid_label(&input.service_id) {
        checks.push(Check::pass(
            "service.label",
            format!(
                "service label {} can be used as a hostname",
                input.service_id
            ),
        ));
    } else {
        checks.push(Check::fail(
            "service.label",
            "service label must be non-empty and contain no whitespace",
        ));
    }

    let mut ports = Vec::new();
    for raw in &input.ports {
        match parse_port(&input.service_id, raw) {
            Ok(port) => {
                checks.push(Check::pass(
                    "service.port.parse",
                    format!("parsed service port {}", raw),
                ));
                ports.push(port);
            }
            Err(message) => checks.push(Check::fail("service.port.parse", message)),
        }
    }

    let access = if !enabled {
        ServiceAccess {
            kind: ServiceAccessKind::Disabled,
            host: String::new(),
            notes: vec!["service image rendered to an empty string".to_owned()],
        }
    } else if has_job_container {
        checks.push(Check::pass(
            "service.network.job-container",
            "job-container steps can reach the service by its label hostname",
        ));
        ServiceAccess {
            kind: ServiceAccessKind::JobContainerNetwork,
            host: input.service_id.clone(),
            notes: vec![
                "ports do not need host mappings for job-container access".to_owned(),
                format!(
                    "container steps can use {}:<container-port>",
                    input.service_id
                ),
            ],
        }
    } else {
        if ports.is_empty() {
            checks.push(Check::warn(
                "service.port.host-runner",
                "host-runner jobs need service ports mapped to localhost",
            ));
        } else {
            checks.push(Check::pass(
                "service.port.host-runner",
                "host-runner job has service port mappings",
            ));
        }
        ServiceAccess {
            kind: ServiceAccessKind::RunnerHostPort,
            host: "127.0.0.1".to_owned(),
            notes: vec![
                "host-runner steps should use localhost or 127.0.0.1".to_owned(),
                "random host ports are exposed through the job.services context".to_owned(),
            ],
        }
    };

    let options = parse_options(&input.options, &mut checks);
    if enabled {
        if options.health.command.is_some() {
            checks.push(Check::pass(
                "service.health",
                "service defines Docker health check options",
            ));
        } else if options.health.disabled {
            checks.push(Check::warn(
                "service.health",
                "service explicitly disables Docker health checks",
            ));
        } else {
            checks.push(Check::warn(
                "service.health",
                "service has no Docker health check command; readiness depends on runner timeout behavior",
            ));
        }
    }

    let volumes = input
        .volumes
        .iter()
        .filter_map(|raw| match parse_volume(raw) {
            Ok(volume) => {
                checks.push(Check::pass(
                    "service.volume.parse",
                    format!("parsed service volume {}", raw),
                ));
                Some(volume)
            }
            Err(message) => {
                checks.push(Check::fail("service.volume.parse", message));
                None
            }
        })
        .collect::<Vec<_>>();

    let env = input
        .env
        .into_iter()
        .map(|(key, value)| {
            let redacted = is_sensitive_key(&key);
            (
                key,
                RedactedValue {
                    value: if redacted {
                        "<redacted>".to_owned()
                    } else {
                        value
                    },
                    redacted,
                },
            )
        })
        .collect::<BTreeMap<_, _>>();

    ServicePlan {
        job_id: job_id.to_owned(),
        service_id: input.service_id.clone(),
        enabled,
        image: input.image,
        image_template: input.image_template,
        hostname: input.service_id,
        access,
        ports,
        env,
        credentials: input.credentials,
        volumes,
        options,
        command: input.command,
        entrypoint: input.entrypoint,
        checks: checks
            .into_iter()
            .map(|check| {
                if let Some(location) = &location {
                    if check.location.is_none() {
                        return check.at(location.clone());
                    }
                }
                check
            })
            .collect(),
    }
}

fn linux_runner_checks(
    runner_os: RunnerOs,
    runs_on: &[String],
    location: Option<&str>,
    has_services: bool,
) -> Vec<Check> {
    if !has_services {
        return Vec::new();
    }

    let mut checks = Vec::new();
    if runner_os == RunnerOs::Linux {
        checks.push(Check::pass(
            "service.runner-os",
            "configured runner OS is Linux",
        ));
    } else {
        checks.push(Check::fail(
            "service.runner-os",
            format!(
                "service containers require a Linux runner; configured runner OS is {}",
                runner_os.gha_name()
            ),
        ));
    }

    let lowered = runs_on
        .iter()
        .map(|value| value.to_ascii_lowercase())
        .collect::<Vec<_>>();
    if lowered.iter().any(|value| {
        value.contains("ubuntu") || value.contains("linux") || value.contains("self-hosted")
    }) {
        checks.push(Check::pass(
            "service.runs-on",
            "runs-on appears compatible with Linux service containers",
        ));
    } else if lowered
        .iter()
        .any(|value| value.contains("windows") || value.contains("macos"))
    {
        checks.push(Check::fail(
            "service.runs-on",
            "workflow runs-on targets a non-Linux runner while using services",
        ));
    } else if runs_on.iter().any(|value| value.contains("${{")) {
        checks.push(Check::warn(
            "service.runs-on",
            "runs-on contains expressions; Linux compatibility cannot be proven statically",
        ));
    } else {
        checks.push(Check::warn(
            "service.runs-on",
            "runs-on does not clearly identify a Linux runner",
        ));
    }

    if let Some(location) = location {
        checks.into_iter().map(|check| check.at(location)).collect()
    } else {
        checks
    }
}

fn image_pin_check(image: &str) -> Check {
    if image.contains("@sha256:") {
        return Check::pass("service.image.pin", "service image is pinned by digest");
    }
    let last = image.rsplit('/').next().unwrap_or(image);
    if let Some((_, tag)) = last.rsplit_once(':') {
        if !tag.eq_ignore_ascii_case("latest") && !tag.trim().is_empty() {
            return Check::pass("service.image.pin", "service image has an explicit tag");
        }
    }
    Check::warn(
        "service.image.pin",
        "service image is not pinned by digest or explicit non-latest tag",
    )
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && !label.chars().any(char::is_whitespace)
}

fn parse_port(service_id: &str, raw: &str) -> std::result::Result<PortMapping, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("port mapping cannot be empty".to_owned());
    }

    let (body, protocol) = if let Some((body, protocol)) = trimmed.rsplit_once('/') {
        let protocol = match protocol.to_ascii_lowercase().as_str() {
            "tcp" => PortProtocol::Tcp,
            "udp" => PortProtocol::Udp,
            other => return Err(format!("unsupported port protocol {other}")),
        };
        (body, protocol)
    } else {
        (trimmed, PortProtocol::Tcp)
    };

    let parts = body.split(':').collect::<Vec<_>>();
    let (host_port, container_port, random_host_port) = match parts.as_slice() {
        [container] => {
            let container_port = parse_u16(container, "container port")?;
            (
                Some(synthetic_host_port(service_id, container_port)),
                container_port,
                true,
            )
        }
        [host, container] => (
            Some(parse_u16(host, "host port")?),
            parse_u16(container, "container port")?,
            false,
        ),
        _ => {
            return Err(format!(
                "unsupported port mapping {}; expected CONTAINER or HOST:CONTAINER",
                raw
            ));
        }
    };

    Ok(PortMapping {
        input: trimmed.to_owned(),
        host_port,
        container_port,
        protocol,
        random_host_port,
        context_expression: format!("job.services.{service_id}.ports[{container_port}]"),
    })
}

fn parse_u16(raw: &str, label: &str) -> std::result::Result<u16, String> {
    raw.parse::<u16>()
        .map_err(|_| format!("{label} must be an integer from 0 to 65535"))
}

fn synthetic_host_port(service_id: &str, container_port: u16) -> u16 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in service_id
        .as_bytes()
        .iter()
        .chain(container_port.to_string().as_bytes())
    {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    49152 + (hash % 12000) as u16
}

fn parse_options(raw: &str, checks: &mut Vec<Check>) -> DockerOptionsPlan {
    let tokens = if raw.trim().is_empty() {
        Vec::new()
    } else {
        match shell_words::split(raw) {
            Ok(tokens) => tokens,
            Err(error) => {
                checks.push(Check::fail(
                    "service.options.parse",
                    format!("could not parse Docker options: {error}"),
                ));
                Vec::new()
            }
        }
    };

    let mut plan = DockerOptionsPlan {
        raw: raw.to_owned(),
        tokens: tokens.clone(),
        ..DockerOptionsPlan::default()
    };

    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        let (flag, inline_value) = token
            .split_once('=')
            .map(|(flag, value)| (flag, Some(value.to_owned())))
            .unwrap_or((token.as_str(), None));
        match flag {
            "--network" => {
                plan.unsupported_flags.push(flag.to_owned());
                checks.push(Check::fail(
                    "service.options.network",
                    "--network is not supported for GitHub Actions service container options",
                ));
                if inline_value.is_none() {
                    index += 1;
                }
            }
            "--health-cmd" => {
                if let Some(value) = option_value(&tokens, &mut index, inline_value) {
                    plan.health.command = Some(value);
                }
            }
            "--health-interval" => {
                if let Some(value) = option_value(&tokens, &mut index, inline_value) {
                    plan.health.interval = Some(value);
                }
            }
            "--health-timeout" => {
                if let Some(value) = option_value(&tokens, &mut index, inline_value) {
                    plan.health.timeout = Some(value);
                }
            }
            "--health-retries" => {
                if let Some(value) = option_value(&tokens, &mut index, inline_value) {
                    match value.parse::<u32>() {
                        Ok(value) => plan.health.retries = Some(value),
                        Err(_) => checks.push(Check::fail(
                            "service.options.health-retries",
                            "--health-retries must be an integer",
                        )),
                    }
                }
            }
            "--health-start-period" => {
                if let Some(value) = option_value(&tokens, &mut index, inline_value) {
                    plan.health.start_period = Some(value);
                }
            }
            "--no-healthcheck" => {
                plan.health.disabled = true;
            }
            "--privileged" | "--pid=host" | "--ipc=host" => {
                plan.risky_flags.push(token.clone());
                checks.push(Check::warn(
                    "service.options.risky",
                    format!("{token} broadens service container isolation"),
                ));
            }
            "--volume" | "-v" => {
                if let Some(value) = option_value(&tokens, &mut index, inline_value) {
                    if value.contains("/var/run/docker.sock") {
                        plan.risky_flags.push(format!("{flag} {value}"));
                        checks.push(Check::warn(
                            "service.options.docker-sock",
                            "mounting the Docker socket gives the service host-level control",
                        ));
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }

    if plan.unsupported_flags.is_empty() {
        checks.push(Check::pass(
            "service.options.supported",
            "service options contain no unsupported Docker flags",
        ));
    }

    plan
}

fn option_value(tokens: &[String], index: &mut usize, inline: Option<String>) -> Option<String> {
    if let Some(value) = inline {
        return Some(value);
    }
    if *index + 1 < tokens.len() {
        *index += 1;
        Some(tokens[*index].clone())
    } else {
        None
    }
}

fn parse_volume(raw: &str) -> std::result::Result<VolumeMount, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("volume cannot be empty".to_owned());
    }
    let parts = trimmed.split(':').collect::<Vec<_>>();
    let volume = match parts.as_slice() {
        [destination] => VolumeMount {
            input: trimmed.to_owned(),
            source: None,
            destination: (*destination).to_owned(),
            mode: None,
        },
        [source, destination] => VolumeMount {
            input: trimmed.to_owned(),
            source: Some((*source).to_owned()),
            destination: (*destination).to_owned(),
            mode: None,
        },
        [source, destination, mode] => VolumeMount {
            input: trimmed.to_owned(),
            source: Some((*source).to_owned()),
            destination: (*destination).to_owned(),
            mode: Some((*mode).to_owned()),
        },
        _ => return Err(format!("unsupported volume specification {raw}")),
    };
    if !volume.destination.starts_with('/') {
        return Err(format!(
            "volume destination {} must be an absolute container path",
            volume.destination
        ));
    }
    Ok(volume)
}

fn is_sensitive_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    ["PASSWORD", "PASS", "SECRET", "TOKEN", "CREDENTIAL"]
        .iter()
        .any(|needle| upper.contains(needle))
}

pub(crate) fn context_with_defaults(options: &CheckWorkflowOptions) -> Value {
    let mut root = match options.context.clone() {
        Value::Object(object) => object,
        _ => Map::new(),
    };

    root.entry("runner".to_owned()).or_insert_with(|| {
        let mut runner = Map::new();
        runner.insert(
            "os".to_owned(),
            Value::String(options.runner_os.gha_name().to_owned()),
        );
        Value::Object(runner)
    });

    root.entry("github".to_owned()).or_insert_with(|| {
        let mut github = Map::new();
        github.insert(
            "ref".to_owned(),
            Value::String("refs/heads/main".to_owned()),
        );
        github.insert("ref_name".to_owned(), Value::String("main".to_owned()));
        github.insert("event_name".to_owned(), Value::String("push".to_owned()));
        Value::Object(github)
    });

    Value::Object(root)
}

pub(crate) fn render_template(
    options: &CheckWorkflowOptions,
    value: &str,
    receipts: &mut Vec<gha_expression_proof::EvaluationReceipt>,
) -> String {
    if !value.contains("${{") {
        return value.to_owned();
    }
    let receipt = gha_expression_proof::evaluate_template(
        value,
        &EvaluationOptions {
            context: context_with_defaults(options),
            workspace: Some(options.repo_root.clone()),
            if_condition: false,
            job_status: JobStatus::Success,
        },
    );
    let rendered = receipt.rendered.clone().unwrap_or_else(|| value.to_owned());
    receipts.push(receipt);
    rendered
}

fn receipt(
    mode: &str,
    runner_os: RunnerOs,
    services: Vec<ServicePlan>,
    workflows: Vec<WorkflowServiceReport>,
    probes: Vec<ProbeReport>,
) -> ServiceProofReceipt {
    let mut summary = ReceiptSummary::default();
    let mut checks = Vec::new();

    if workflows.is_empty() {
        for service in &services {
            summary.add(&service.summary());
            checks.extend(service.checks.clone());
        }
    } else {
        for workflow in &workflows {
            summary.add(&workflow.summary);
            checks.extend(workflow.checks.clone());
            for job in &workflow.jobs {
                checks.extend(job.checks.clone());
                for service in &job.services {
                    checks.extend(service.checks.clone());
                }
            }
        }
    }

    for probe in &probes {
        summary.add(&probe.summary());
        checks.extend(probe.checks.clone());
    }

    if checks.is_empty() {
        checks.push(Check {
            id: "service.none".to_owned(),
            status: CheckStatus::Skip,
            message: "no service checks were produced".to_owned(),
            location: None,
        });
        summary = ReceiptSummary::from_checks(&checks);
    }

    ServiceProofReceipt {
        schema_version: SCHEMA_VERSION,
        tool: ToolInfo {
            name: TOOL_NAME.to_owned(),
            version: TOOL_VERSION.to_owned(),
        },
        checked_at: Utc::now(),
        mode: mode.to_owned(),
        runner_os,
        summary,
        services,
        workflows,
        probes,
        checks,
    }
}
