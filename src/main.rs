use anyhow::{Context, Result, bail, ensure};
use camino::Utf8PathBuf;
use clap::{Args, Parser, Subcommand};
use gha_service_proof::{
    CheckWorkflowOptions, OutputFormat, PlanOptions, ProbeOptions, RunnerOs, SyntheticService,
    check_workflows, plan_services, probe_service, render_receipt,
};
use serde_json::{Map, Value};
use std::fs;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Check GitHub Actions service-container compatibility with receipts"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,

    #[arg(long, global = true, value_enum, default_value = "text")]
    format: OutputFormat,

    #[arg(long, global = true, value_name = "PATH")]
    output: Option<Utf8PathBuf>,

    #[arg(long, global = true)]
    strict: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
    CheckWorkflow(CheckWorkflowArgs),
    Plan(PlanArgs),
    Probe(ProbeArgs),
}

#[derive(Debug, Args)]
struct CheckWorkflowArgs {
    #[arg(long, value_name = "DIR", default_value = ".")]
    repo: Utf8PathBuf,

    #[arg(long, value_name = "PATH")]
    workflow: Vec<Utf8PathBuf>,

    #[arg(long, value_enum, default_value = "linux")]
    runner_os: RunnerOs,

    #[arg(long, value_name = "PATH")]
    context: Option<Utf8PathBuf>,

    #[arg(long = "context-file", value_name = "NAME=PATH")]
    context_files: Vec<String>,

    #[arg(long = "context-json", value_name = "NAME=JSON")]
    context_json: Vec<String>,
}

#[derive(Debug, Args)]
struct PlanArgs {
    #[arg(long, value_name = "JOB", default_value = "service-job")]
    job_id: String,

    #[arg(long = "runs-on", value_name = "LABEL")]
    runs_on: Vec<String>,

    #[arg(long, value_enum, default_value = "linux")]
    runner_os: RunnerOs,

    #[arg(long = "job-container", value_name = "IMAGE")]
    job_container: Option<String>,

    #[arg(long = "service", value_name = "NAME=IMAGE")]
    services: Vec<String>,

    #[arg(long = "env", value_name = "SERVICE.KEY=VALUE")]
    env: Vec<String>,

    #[arg(long = "port", value_name = "SERVICE=PORT")]
    ports: Vec<String>,

    #[arg(long = "volume", value_name = "SERVICE=VOLUME")]
    volumes: Vec<String>,

    #[arg(long = "options", value_name = "SERVICE=OPTIONS")]
    options: Vec<String>,

    #[arg(long = "command", value_name = "SERVICE=COMMAND")]
    commands: Vec<String>,

    #[arg(long = "entrypoint", value_name = "SERVICE=ENTRYPOINT")]
    entrypoints: Vec<String>,

    #[arg(long = "credential", value_name = "SERVICE.username|password=VALUE")]
    credentials: Vec<String>,
}

#[derive(Debug, Args)]
struct ProbeArgs {
    #[arg(long, value_name = "SERVICE")]
    service: String,

    #[arg(long, value_name = "HOST", default_value = "127.0.0.1")]
    host: String,

    #[arg(long, value_name = "PORT")]
    port: u16,

    #[arg(long, value_enum, default_value = "linux")]
    runner_os: RunnerOs,

    #[arg(long, default_value_t = 10_000)]
    timeout_ms: u64,

    #[arg(long, default_value_t = 250)]
    interval_ms: u64,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let receipt = match &cli.command {
        Command::CheckWorkflow(args) => {
            ensure!(args.repo.is_dir(), "--repo must be an existing directory");
            check_workflows(&CheckWorkflowOptions {
                repo_root: args.repo.clone(),
                workflows: args.workflow.clone(),
                runner_os: args.runner_os,
                context: load_context(args)?,
            })?
        }
        Command::Plan(args) => plan_services(&PlanOptions {
            runner_os: args.runner_os,
            job_id: args.job_id.clone(),
            runs_on: expand_lines(&args.runs_on),
            job_container: args.job_container.clone(),
            services: parse_services(args)?,
        })?,
        Command::Probe(args) => probe_service(&ProbeOptions {
            runner_os: args.runner_os,
            service_id: args.service.clone(),
            host: args.host.clone(),
            port: args.port,
            timeout_ms: args.timeout_ms,
            interval_ms: args.interval_ms,
        })?,
    };

    let rendered = render_receipt(&receipt, cli.format)?;
    if let Some(output) = cli.output {
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {parent}"))?;
        }
        fs::write(&output, rendered).with_context(|| format!("writing {output}"))?;
    } else {
        print!("{rendered}");
    }

    if receipt.summary.failed > 0 || (cli.strict && receipt.summary.warnings > 0) {
        bail!("service proof failed");
    }

    Ok(())
}

fn load_context(args: &CheckWorkflowArgs) -> Result<Value> {
    let mut root = Map::new();
    if let Some(path) = &args.context {
        let value: Value = serde_json::from_str(
            &fs::read_to_string(path).with_context(|| format!("reading context {path}"))?,
        )
        .with_context(|| format!("parsing context {path}"))?;
        let Value::Object(object) = value else {
            bail!("--context must contain a JSON object");
        };
        root.extend(object);
    }

    for pair in &args.context_files {
        let (name, path) = split_pair(pair)?;
        let value: Value = serde_json::from_str(
            &fs::read_to_string(&path).with_context(|| format!("reading context file {path}"))?,
        )
        .with_context(|| format!("parsing context file {path}"))?;
        root.insert(name, value);
    }
    for pair in &args.context_json {
        let (name, raw) = split_pair(pair)?;
        let value =
            serde_json::from_str(&raw).with_context(|| format!("parsing JSON for {name}"))?;
        root.insert(name, value);
    }

    Ok(Value::Object(root))
}

fn parse_services(args: &PlanArgs) -> Result<Vec<SyntheticService>> {
    let mut services = args
        .services
        .iter()
        .map(|raw| {
            let (id, image) = split_pair(raw)?;
            ensure!(!id.contains('.'), "service name cannot contain '.'");
            Ok((
                id.clone(),
                SyntheticService {
                    id,
                    image,
                    env: Vec::new(),
                    ports: Vec::new(),
                    volumes: Vec::new(),
                    options: None,
                    command: None,
                    entrypoint: None,
                    credentials: Default::default(),
                },
            ))
        })
        .collect::<Result<std::collections::BTreeMap<_, _>>>()?;

    for raw in &args.env {
        let (service_key, value) = split_pair(raw)?;
        let (service, key) = split_service_key(&service_key)?;
        let Some(entry) = services.get_mut(&service) else {
            bail!("--env references unknown service {service}");
        };
        entry.env.push((key, value));
    }

    for raw in &args.ports {
        let (service, port) = split_pair(raw)?;
        let Some(entry) = services.get_mut(&service) else {
            bail!("--port references unknown service {service}");
        };
        entry.ports.extend(expand_lines(&[port]));
    }

    for raw in &args.volumes {
        let (service, volume) = split_pair(raw)?;
        let Some(entry) = services.get_mut(&service) else {
            bail!("--volume references unknown service {service}");
        };
        entry.volumes.extend(expand_lines(&[volume]));
    }

    for raw in &args.options {
        let (service, value) = split_pair(raw)?;
        let Some(entry) = services.get_mut(&service) else {
            bail!("--options references unknown service {service}");
        };
        entry.options = Some(value);
    }

    for raw in &args.commands {
        let (service, value) = split_pair(raw)?;
        let Some(entry) = services.get_mut(&service) else {
            bail!("--command references unknown service {service}");
        };
        entry.command = Some(value);
    }

    for raw in &args.entrypoints {
        let (service, value) = split_pair(raw)?;
        let Some(entry) = services.get_mut(&service) else {
            bail!("--entrypoint references unknown service {service}");
        };
        entry.entrypoint = Some(value);
    }

    for raw in &args.credentials {
        let (service_key, value) = split_pair(raw)?;
        let (service, key) = split_service_key(&service_key)?;
        let Some(entry) = services.get_mut(&service) else {
            bail!("--credential references unknown service {service}");
        };
        match key.as_str() {
            "username" => entry.credentials.username_present = !value.trim().is_empty(),
            "password" => entry.credentials.password_present = !value.trim().is_empty(),
            _ => bail!("credential key must be username or password"),
        }
    }

    Ok(services.into_values().collect())
}

fn split_pair(raw: &str) -> Result<(String, String)> {
    let Some((key, value)) = raw.split_once('=') else {
        bail!("expected NAME=VALUE, got {raw}");
    };
    ensure!(!key.trim().is_empty(), "name cannot be empty");
    Ok((key.trim().to_owned(), value.to_owned()))
}

fn split_service_key(raw: &str) -> Result<(String, String)> {
    let Some((service, key)) = raw.split_once('.') else {
        bail!("expected SERVICE.KEY, got {raw}");
    };
    ensure!(!service.trim().is_empty(), "service cannot be empty");
    ensure!(!key.trim().is_empty(), "key cannot be empty");
    Ok((service.trim().to_owned(), key.trim().to_owned()))
}

fn expand_lines(values: &[String]) -> Vec<String> {
    values
        .iter()
        .flat_map(|value| value.lines())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}
