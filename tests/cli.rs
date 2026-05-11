use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;
use std::fs;
use std::net::TcpListener;
use std::thread;
use tempfile::tempdir;

#[test]
fn workflow_container_job_service_is_reachable_by_label() {
    let dir = tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join(".github/workflows")).unwrap();
    fs::write(
        repo.join(".github/workflows/services.yml"),
        r#"
name: Services
on: push
jobs:
  integration:
    runs-on: ubuntu-latest
    container: node:20-bookworm-slim
    services:
      postgres:
        image: postgres:16
        env:
          POSTGRES_PASSWORD: postgres
        options: >-
          --health-cmd pg_isready
          --health-interval 10s
          --health-timeout 5s
          --health-retries 5
    steps:
      - run: node client.js
"#,
    )
    .unwrap();

    let output = Command::cargo_bin("gha-service-proof")
        .unwrap()
        .args([
            "check-workflow",
            "--repo",
            repo.to_str().unwrap(),
            "--format",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let receipt: Value = serde_json::from_slice(&output).unwrap();
    let service = &receipt["services"][0];
    assert_eq!(service["service_id"], "postgres");
    assert_eq!(service["access"]["kind"], "job-container-network");
    assert_eq!(service["access"]["host"], "postgres");
    assert_eq!(
        service["options"]["health"]["command"],
        Value::String("pg_isready".to_owned())
    );
    assert_eq!(receipt["summary"]["failed"], 0);
}

#[test]
fn host_runner_service_without_ports_warns() {
    let dir = tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join(".github/workflows")).unwrap();
    fs::write(
        repo.join(".github/workflows/services.yml"),
        r#"
name: Services
on: push
jobs:
  integration:
    runs-on: ubuntu-latest
    services:
      redis:
        image: redis:7
"#,
    )
    .unwrap();

    let output = Command::cargo_bin("gha-service-proof")
        .unwrap()
        .args([
            "check-workflow",
            "--repo",
            repo.to_str().unwrap(),
            "--format",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let receipt: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(receipt["summary"]["failed"], 0);
    assert!(receipt["summary"]["warnings"].as_u64().unwrap() >= 1);
    assert!(
        receipt["checks"].as_array().unwrap().iter().any(|check| {
            check["id"] == "service.port.host-runner" && check["status"] == "warn"
        })
    );
}

#[test]
fn non_linux_runner_with_services_fails() {
    let dir = tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join(".github/workflows")).unwrap();
    fs::write(
        repo.join(".github/workflows/services.yml"),
        r#"
name: Services
on: push
jobs:
  integration:
    runs-on: windows-latest
    services:
      redis:
        image: redis:7
        ports:
          - "6379:6379"
"#,
    )
    .unwrap();

    Command::cargo_bin("gha-service-proof")
        .unwrap()
        .args([
            "check-workflow",
            "--repo",
            repo.to_str().unwrap(),
            "--runner-os",
            "windows",
            "--format",
            "json",
        ])
        .assert()
        .failure()
        .stdout(predicate::str::contains("service.runner-os"));
}

#[test]
fn unsupported_network_option_fails() {
    let dir = tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join(".github/workflows")).unwrap();
    fs::write(
        repo.join(".github/workflows/services.yml"),
        r#"
name: Services
on: push
jobs:
  integration:
    runs-on: ubuntu-latest
    services:
      redis:
        image: redis:7
        ports:
          - "6379:6379"
        options: --network host
"#,
    )
    .unwrap();

    Command::cargo_bin("gha-service-proof")
        .unwrap()
        .args(["check-workflow", "--repo", repo.to_str().unwrap()])
        .assert()
        .failure()
        .stdout(predicate::str::contains("--network is not supported"));
}

#[test]
fn plan_parses_random_ports_and_redacts_env() {
    let output = Command::cargo_bin("gha-service-proof")
        .unwrap()
        .args([
            "plan",
            "--job-id",
            "integration",
            "--runs-on",
            "ubuntu-latest",
            "--service",
            "redis=redis:7",
            "--port",
            "redis=6379",
            "--env",
            "redis.REDIS_PASSWORD=super-secret",
            "--format",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let receipt: Value = serde_json::from_slice(&output).unwrap();
    let service = &receipt["services"][0];
    assert_eq!(service["ports"][0]["container_port"], 6379);
    assert_eq!(service["ports"][0]["random_host_port"], true);
    assert!(service["ports"][0]["host_port"].as_u64().unwrap() >= 49152);
    assert_eq!(service["env"]["REDIS_PASSWORD"]["value"], "<redacted>");
    assert_eq!(service["env"]["REDIS_PASSWORD"]["redacted"], true);
}

#[test]
fn tcp_probe_reports_open_port() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let _ = listener.accept();
    });

    let output = Command::cargo_bin("gha-service-proof")
        .unwrap()
        .args([
            "probe",
            "--service",
            "local",
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--timeout-ms",
            "1000",
            "--interval-ms",
            "50",
            "--format",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    handle.join().unwrap();
    let receipt: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(receipt["probes"][0]["open"], true);
    assert_eq!(receipt["summary"]["failed"], 0);
}

#[test]
fn markdown_output_has_receipt_heading() {
    Command::cargo_bin("gha-service-proof")
        .unwrap()
        .args([
            "plan",
            "--service",
            "redis=redis:7",
            "--port",
            "redis=6379:6379",
            "--format",
            "markdown",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("# gha-service-proof Receipt"));
}
