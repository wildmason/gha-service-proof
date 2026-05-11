# gha-service-proof

`gha-service-proof` is a GitHub Actions service-container compatibility checker for offline CI. It turns `jobs.<job_id>.services` definitions, Docker service options, port mappings, health checks, and TCP readiness probes into deterministic receipts.

It is part of Wildmason's offline GitHub Actions proof-tool lane:

- `gha-workflow-proof` checks workflow structure.
- `gha-eventsmith` creates event/context fixtures.
- `gha-expression-proof` evaluates Actions expressions.
- `gha-cache-proof` models `actions/cache`.
- `gha-service-proof` models service-container networking and readiness.
- `gha-command-proof` checks runtime command and environment-file side effects.

## Install

```powershell
cargo install gha-service-proof --version 1.0.0 --locked
```

## Commands

### Check Workflow

Scan workflow YAML for service containers and emit a receipt:

```powershell
gha-service-proof check-workflow `
  --repo . `
  --workflow .github/workflows/ci.yml `
  --format json `
  --output target/service-proof.json
```

When `--workflow` is omitted, the command scans `.github/workflows/*.yml` and `.github/workflows/*.yaml`.

### Plan Services

Create a receipt from ci-forge-style service inputs without a workflow file:

```powershell
gha-service-proof plan `
  --job-id integration `
  --runs-on ubuntu-latest `
  --job-container node:20-bookworm-slim `
  --service postgres=postgres:16 `
  --env postgres.POSTGRES_PASSWORD=postgres `
  --port postgres=5432:5432 `
  --options "postgres=--health-cmd pg_isready --health-interval 10s --health-timeout 5s --health-retries 5" `
  --format markdown
```

### Probe Readiness

Record a TCP readiness check for a service endpoint:

```powershell
gha-service-proof probe `
  --service postgres `
  --host 127.0.0.1 `
  --port 5432 `
  --timeout-ms 10000 `
  --interval-ms 250 `
  --format json
```

## What It Checks

- Service containers require a Linux runner with Docker.
- Job-container networking uses the service label as the hostname.
- Host-runner jobs need service ports mapped to `localhost` / `127.0.0.1`.
- `ports` entries such as `8080:80`, `8080:80/udp`, and `8080/udp` are parsed into host/container mappings.
- Random host-port mappings are assigned deterministic synthetic ports for local receipts and still expose the `job.services.<service>.ports[<container>]` context expression.
- `options` are parsed for Docker health checks.
- `--network` in service options is rejected because GitHub Actions does not support it.
- Risky options such as `--privileged` and Docker socket mounts are warned.
- Service env values with secret-like names are redacted in receipts.
- Empty rendered `image` values are treated as disabled conditional services.
- Expressions in images, env, ports, volumes, options, command, entrypoint, and job containers are rendered through `gha-expression-proof`.

## GitHub Action

```yaml
- uses: wildmason/gha-service-proof@v1
  with:
    command: check-workflow
    repo: .
    workflow: .github/workflows/ci.yml
    format: json
    output: target/service-proof.json
```

The action installs the crate with Cargo unless `gha-service-proof` is already on `PATH`.

## Exit Behavior

The command exits nonzero when any check fails. With `--strict`, warnings also fail the command.

## Receipts

Receipts are available as `text`, `json`, or `markdown`. JSON receipts are intended for local runners and CI systems that want to attach service-container evidence to a larger workflow-run provenance record.
