use anyhow::Result;

use crate::model::{CheckStatus, OutputFormat, ServiceProofReceipt};

pub fn render_receipt(receipt: &ServiceProofReceipt, format: OutputFormat) -> Result<String> {
    match format {
        OutputFormat::Text => Ok(render_text(receipt)),
        OutputFormat::Json => Ok(format!("{}\n", serde_json::to_string_pretty(receipt)?)),
        OutputFormat::Markdown => Ok(render_markdown(receipt)),
    }
}

fn render_text(receipt: &ServiceProofReceipt) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{} {} ({})\n",
        receipt.tool.name, receipt.tool.version, receipt.mode
    ));
    out.push_str(&format!(
        "summary: {} passed, {} warned, {} failed, {} skipped\n",
        receipt.summary.passed,
        receipt.summary.warnings,
        receipt.summary.failed,
        receipt.summary.skipped
    ));

    for service in &receipt.services {
        out.push_str(&format!(
            "\nservice {}: image={} access={:?} host={}\n",
            service.service_id, service.image, service.access.kind, service.access.host
        ));
        for port in &service.ports {
            out.push_str(&format!(
                "  port {} -> {:?}:{} {:?}\n",
                port.container_port, port.host_port, port.container_port, port.protocol
            ));
        }
        for check in &service.checks {
            out.push_str(&format!(
                "  {} {:<5} {}\n",
                status_symbol(check.status),
                status_word(check.status),
                check.message
            ));
        }
    }

    for workflow in &receipt.workflows {
        out.push_str(&format!("\nworkflow {}:\n", workflow.workflow));
        for job in &workflow.jobs {
            out.push_str(&format!(
                "  job {}: {} services, container={}\n",
                job.job_id,
                job.services.len(),
                job.has_job_container
            ));
        }
    }

    for probe in &receipt.probes {
        out.push_str(&format!(
            "\nprobe {} {}:{} open={} attempts={} elapsed={}ms\n",
            probe.service_id, probe.host, probe.port, probe.open, probe.attempts, probe.elapsed_ms
        ));
        for check in &probe.checks {
            out.push_str(&format!(
                "  {} {:<5} {}\n",
                status_symbol(check.status),
                status_word(check.status),
                check.message
            ));
        }
    }

    out
}

fn render_markdown(receipt: &ServiceProofReceipt) -> String {
    let mut out = String::new();
    out.push_str("# gha-service-proof Receipt\n\n");
    out.push_str(&format!(
        "- Tool: `{}` `{}`\n",
        receipt.tool.name, receipt.tool.version
    ));
    out.push_str(&format!("- Mode: `{}`\n", markdown_escape(&receipt.mode)));
    out.push_str(&format!("- Runner OS: `{:?}`\n", receipt.runner_os));
    out.push_str(&format!("- Checked at: `{}`\n", receipt.checked_at));
    out.push_str(&format!(
        "- Summary: **{} passed**, **{} warned**, **{} failed**, **{} skipped**\n\n",
        receipt.summary.passed,
        receipt.summary.warnings,
        receipt.summary.failed,
        receipt.summary.skipped
    ));

    if !receipt.services.is_empty() {
        out.push_str("## Services\n\n");
        out.push_str("| Job | Service | Image | Access | Host | Ports | Checks |\n");
        out.push_str("| --- | --- | --- | --- | --- | --- | --- |\n");
        for service in &receipt.services {
            let summary = service.summary();
            let ports = service
                .ports
                .iter()
                .map(|port| {
                    let host = port
                        .host_port
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "network".to_owned());
                    format!("{}->{}", host, port.container_port)
                })
                .collect::<Vec<_>>()
                .join("<br>");
            out.push_str(&format!(
                "| `{}` | `{}` | `{}` | `{:?}` | `{}` | {} | {}/{}/{}/{} |\n",
                markdown_escape(&service.job_id),
                markdown_escape(&service.service_id),
                markdown_escape(&service.image),
                service.access.kind,
                markdown_escape(&service.access.host),
                markdown_escape(&ports),
                summary.passed,
                summary.warnings,
                summary.failed,
                summary.skipped
            ));
        }
        out.push('\n');
    }

    if !receipt.workflows.is_empty() {
        out.push_str("## Workflows\n\n");
        for workflow in &receipt.workflows {
            out.push_str(&format!(
                "### `{}`\n\n{} jobs with service diagnostics.\n\n",
                workflow.workflow,
                workflow.jobs.len()
            ));
        }
    }

    if !receipt.probes.is_empty() {
        out.push_str("## Probes\n\n");
        out.push_str("| Service | Endpoint | Open | Attempts | Elapsed |\n");
        out.push_str("| --- | --- | --- | --- | --- |\n");
        for probe in &receipt.probes {
            out.push_str(&format!(
                "| `{}` | `{}:{}` | `{}` | `{}` | `{}ms` |\n",
                markdown_escape(&probe.service_id),
                markdown_escape(&probe.host),
                probe.port,
                probe.open,
                probe.attempts,
                probe.elapsed_ms
            ));
        }
    }

    out
}

fn status_symbol(status: CheckStatus) -> &'static str {
    match status {
        CheckStatus::Pass => "[PASS]",
        CheckStatus::Warn => "[WARN]",
        CheckStatus::Fail => "[FAIL]",
        CheckStatus::Skip => "[SKIP]",
    }
}

fn status_word(status: CheckStatus) -> &'static str {
    match status {
        CheckStatus::Pass => "pass",
        CheckStatus::Warn => "warn",
        CheckStatus::Fail => "fail",
        CheckStatus::Skip => "skip",
    }
}

fn markdown_escape(value: &str) -> String {
    value.replace('|', "\\|").replace('\n', "<br>")
}
