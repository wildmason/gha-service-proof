# gha-service-proof 1.0 Specification

## Purpose

`gha-service-proof` models the public GitHub Actions service-container surface that offline runners need before executing integration workflows. It does not own Docker lifecycle. It emits receipts that describe what should be launched, how it is reachable, and how readiness was or should be proven.

## Commands

- `check-workflow`: discover or read workflow files, scan `jobs.<job_id>.services`, render expressions, and emit workflow service reports.
- `plan`: accept synthetic service definitions from a caller such as ci-forge and emit the same service plan shape without requiring a workflow file.
- `probe`: attempt a TCP connection to a service endpoint until timeout and emit a readiness receipt.

## Compatibility Model

- Service containers require Linux runners. GitHub-hosted workflows should use Ubuntu runners; self-hosted workflows need Linux plus Docker.
- If a job runs in a job container, service containers are reachable by service label on Docker's user-defined bridge network. Host port mappings are not required.
- If a job runs directly on the runner host, service containers are reachable through `localhost` or `127.0.0.1`, but only when ports are mapped to the Docker host.
- `ports` entries support `CONTAINER`, `CONTAINER/protocol`, `HOST:CONTAINER`, and `HOST:CONTAINER/protocol`.
- When host port is omitted, the receipt assigns a deterministic synthetic host port and records the GitHub context expression `job.services.<service>.ports[<container>]`.
- Empty rendered `image` disables the service.
- Service options are parsed with shell-style quoting. `--network` is a hard failure for service options.
- Health check flags are captured from `--health-cmd`, `--health-interval`, `--health-timeout`, `--health-retries`, `--health-start-period`, and `--no-healthcheck`.
- Env values are redacted when their keys contain `PASSWORD`, `PASS`, `SECRET`, `TOKEN`, or `CREDENTIAL`.

## Receipt Schema

The top-level JSON object contains:

- `schema_version`
- `tool`
- `checked_at`
- `mode`
- `runner_os`
- `summary`
- `services`
- `workflows`
- `probes`
- `checks`

Receipts are additive: callers should not depend on absence of new fields in later compatible releases.

## Non-goals

- Pulling images.
- Starting or stopping containers.
- Reimplementing Docker.
- Claiming byte-for-byte parity with private GitHub runner internals.

Container lifecycle belongs to a runner such as ci-forge. This tool owns the public workflow-facing semantics and receipt shape.
