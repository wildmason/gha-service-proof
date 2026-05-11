use std::collections::BTreeMap;
use std::fs;

use anyhow::{Context, Result};
use camino::Utf8PathBuf;
use serde_yaml::{Mapping, Value as YamlValue};

use crate::engine::{
    CheckWorkflowOptions, JobPlanInput, ServiceInput, analyze_job, render_template,
};
use crate::model::{Check, CredentialsPlan, ReceiptSummary, WorkflowServiceReport};

pub fn check_workflows(options: &CheckWorkflowOptions) -> Result<Vec<WorkflowServiceReport>> {
    let workflows = discover_workflows(options)?;
    let mut reports = Vec::new();
    for workflow in workflows {
        reports.push(check_workflow(options, workflow)?);
    }
    Ok(reports)
}

fn discover_workflows(options: &CheckWorkflowOptions) -> Result<Vec<Utf8PathBuf>> {
    if !options.workflows.is_empty() {
        return Ok(options.workflows.clone());
    }

    let dir = options.repo_root.join(".github").join("workflows");
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut workflows = Vec::new();
    for item in fs::read_dir(&dir).with_context(|| format!("reading workflows dir {dir}"))? {
        let item = item?;
        let path = Utf8PathBuf::from_path_buf(item.path())
            .map_err(|_| anyhow::anyhow!("non-UTF-8 workflow path"))?;
        if matches!(path.extension(), Some("yml" | "yaml")) {
            workflows.push(path);
        }
    }
    workflows.sort();
    Ok(workflows)
}

fn check_workflow(
    options: &CheckWorkflowOptions,
    workflow: Utf8PathBuf,
) -> Result<WorkflowServiceReport> {
    let raw =
        fs::read_to_string(&workflow).with_context(|| format!("reading workflow {workflow}"))?;
    let yaml: YamlValue =
        serde_yaml::from_str(&raw).with_context(|| format!("parsing workflow {workflow}"))?;

    let mut checks = Vec::new();
    let mut jobs = Vec::new();
    let Some(jobs_mapping) = get_key(&yaml, "jobs").and_then(YamlValue::as_mapping) else {
        checks.push(
            Check::skip("workflow.jobs", "workflow has no jobs mapping").at(workflow.to_string()),
        );
        return Ok(report(workflow, jobs, checks));
    };

    for (job_key, job_value) in jobs_mapping {
        let job_id = yaml_string(job_key).unwrap_or_else(|| "<unknown>".to_owned());
        let Some(job_mapping) = job_value.as_mapping() else {
            checks.push(
                Check::fail("workflow.job", "job value must be a mapping")
                    .at(format!("{workflow}:jobs.{job_id}")),
            );
            continue;
        };

        let Some(services_mapping) = get_mapping(job_mapping, "services") else {
            continue;
        };

        let mut expression_receipts = Vec::new();
        let mut services = Vec::new();
        for (service_key, service_value) in services_mapping {
            let service_id = yaml_string(service_key).unwrap_or_else(|| "<unknown>".to_owned());
            services.push(parse_service(
                options,
                &workflow,
                &job_id,
                &service_id,
                service_value,
                &mut expression_receipts,
            ));
        }

        let (has_job_container, job_container_image) =
            parse_job_container(options, job_mapping, &mut expression_receipts);
        let runs_on = parse_runs_on(job_mapping);
        jobs.push(analyze_job(
            JobPlanInput {
                job_id: job_id.clone(),
                runs_on,
                has_job_container,
                job_container_image,
                services,
                expression_receipts,
                location: Some(format!("{workflow}:jobs.{job_id}")),
            },
            options.runner_os,
        ));
    }

    if jobs.is_empty() {
        checks.push(
            Check::skip(
                "workflow.services",
                "workflow contains no service containers",
            )
            .at(workflow.to_string()),
        );
    } else {
        let count = jobs.iter().map(|job| job.services.len()).sum::<usize>();
        checks.push(
            Check::pass(
                "workflow.services",
                format!("found {count} service container definition(s)"),
            )
            .at(workflow.to_string()),
        );
    }

    Ok(report(workflow, jobs, checks))
}

fn parse_service(
    options: &CheckWorkflowOptions,
    workflow: &Utf8PathBuf,
    job_id: &str,
    service_id: &str,
    value: &YamlValue,
    receipts: &mut Vec<gha_expression_proof::EvaluationReceipt>,
) -> ServiceInput {
    let location = Some(format!("{workflow}:jobs.{job_id}.services.{service_id}"));
    if let Some(image) = yaml_string(value) {
        let rendered = render_template(options, &image, receipts);
        return ServiceInput {
            service_id: service_id.to_owned(),
            image_template: image,
            image: rendered,
            env: BTreeMap::new(),
            credentials: CredentialsPlan::default(),
            ports: Vec::new(),
            volumes: Vec::new(),
            options: String::new(),
            command: None,
            entrypoint: None,
            location,
        };
    }

    let Some(mapping) = value.as_mapping() else {
        return ServiceInput {
            service_id: service_id.to_owned(),
            image_template: String::new(),
            image: String::new(),
            env: BTreeMap::new(),
            credentials: CredentialsPlan::default(),
            ports: Vec::new(),
            volumes: Vec::new(),
            options: String::new(),
            command: None,
            entrypoint: None,
            location,
        };
    };

    let image_template = string_input(mapping, "image").unwrap_or_default();
    let image = render_template(options, &image_template, receipts);
    let env = mapping_input(mapping, "env")
        .into_iter()
        .map(|(key, value)| (key, render_template(options, &value, receipts)))
        .collect();
    let ports = list_input(mapping, "ports")
        .into_iter()
        .map(|value| render_template(options, &value, receipts))
        .collect();
    let volumes = list_input(mapping, "volumes")
        .into_iter()
        .map(|value| render_template(options, &value, receipts))
        .collect();
    let options_raw = string_input(mapping, "options")
        .map(|value| render_template(options, &value, receipts))
        .unwrap_or_default();
    let command =
        string_input(mapping, "command").map(|value| render_template(options, &value, receipts));
    let entrypoint =
        string_input(mapping, "entrypoint").map(|value| render_template(options, &value, receipts));
    let credentials = credentials_input(mapping);

    ServiceInput {
        service_id: service_id.to_owned(),
        image_template,
        image,
        env,
        credentials,
        ports,
        volumes,
        options: options_raw,
        command,
        entrypoint,
        location,
    }
}

fn parse_job_container(
    options: &CheckWorkflowOptions,
    job_mapping: &Mapping,
    receipts: &mut Vec<gha_expression_proof::EvaluationReceipt>,
) -> (bool, Option<String>) {
    let Some(container) = get_key_in_mapping(job_mapping, "container") else {
        return (false, None);
    };
    if let Some(image) = yaml_string(container) {
        let rendered = render_template(options, &image, receipts);
        return (!rendered.trim().is_empty(), Some(rendered));
    }
    if let Some(mapping) = container.as_mapping() {
        if let Some(image) = string_input(mapping, "image") {
            let rendered = render_template(options, &image, receipts);
            return (!rendered.trim().is_empty(), Some(rendered));
        }
        return (true, None);
    }
    (true, None)
}

fn parse_runs_on(job_mapping: &Mapping) -> Vec<String> {
    let Some(value) = get_key_in_mapping(job_mapping, "runs-on") else {
        return Vec::new();
    };
    list_from_value(value)
}

fn report(
    workflow: Utf8PathBuf,
    jobs: Vec<crate::model::JobServiceReport>,
    checks: Vec<Check>,
) -> WorkflowServiceReport {
    let mut summary = ReceiptSummary::from_checks(&checks);
    for job in &jobs {
        summary.add(&job.summary);
    }
    WorkflowServiceReport {
        workflow,
        jobs,
        summary,
        checks,
    }
}

fn get_key<'a>(value: &'a YamlValue, key: &str) -> Option<&'a YamlValue> {
    value
        .as_mapping()
        .and_then(|mapping| get_key_in_mapping(mapping, key))
}

fn get_key_in_mapping<'a>(mapping: &'a Mapping, key: &str) -> Option<&'a YamlValue> {
    mapping
        .get(YamlValue::String(key.to_owned()))
        .or_else(|| match key {
            "on" => mapping.get(YamlValue::Bool(true)),
            _ => None,
        })
}

fn get_mapping<'a>(mapping: &'a Mapping, key: &str) -> Option<&'a Mapping> {
    get_key_in_mapping(mapping, key).and_then(YamlValue::as_mapping)
}

fn string_input(mapping: &Mapping, key: &str) -> Option<String> {
    get_key_in_mapping(mapping, key).and_then(yaml_string)
}

fn list_input(mapping: &Mapping, key: &str) -> Vec<String> {
    get_key_in_mapping(mapping, key)
        .map(list_from_value)
        .unwrap_or_default()
}

fn list_from_value(value: &YamlValue) -> Vec<String> {
    match value {
        YamlValue::Sequence(items) => items.iter().filter_map(yaml_string).collect(),
        _ => yaml_string(value).into_iter().collect(),
    }
}

fn mapping_input(mapping: &Mapping, key: &str) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    let Some(mapping) = get_mapping(mapping, key) else {
        return values;
    };
    for (key, value) in mapping {
        if let (Some(key), Some(value)) = (yaml_string(key), yaml_string(value)) {
            values.insert(key, value);
        }
    }
    values
}

fn credentials_input(mapping: &Mapping) -> CredentialsPlan {
    let Some(credentials) = get_mapping(mapping, "credentials") else {
        return CredentialsPlan::default();
    };
    CredentialsPlan {
        username_present: string_input(credentials, "username")
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false),
        password_present: string_input(credentials, "password")
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false),
    }
}

fn yaml_string(value: &YamlValue) -> Option<String> {
    match value {
        YamlValue::String(value) => Some(value.clone()),
        YamlValue::Number(value) => Some(value.to_string()),
        YamlValue::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}
