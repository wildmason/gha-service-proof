# Rule Notes

## Hard Failures

- `service.runner-os`: services require a Linux runner.
- `service.runs-on`: workflows targeting Windows or macOS runners cannot use services.
- `service.label`: labels must be non-empty and contain no whitespace.
- `service.port.parse`: ports must be valid `CONTAINER` or `HOST:CONTAINER` mappings with optional `/tcp` or `/udp`.
- `service.volume.parse`: volume destinations must be absolute container paths.
- `service.options.network`: `--network` is not supported in GitHub Actions service options.
- `service.options.health-retries`: `--health-retries` must be an integer.
- `service.probe.open`: TCP probe did not connect before timeout.

## Warnings

- `service.job.container`: host-runner jobs need host port mappings.
- `service.image.pin`: untagged, `latest`, or non-digest images are not pinned.
- `service.port.host-runner`: host-runner services without ports are not reachable through localhost.
- `service.health`: no health command, or health checks explicitly disabled.
- `service.options.risky`: broad container isolation flags.
- `service.options.docker-sock`: Docker socket mounted into the service.
- `service.runs-on`: runner label is expression-based or ambiguous.

## Skips

- `service.image.empty`: empty rendered image disables a conditional service.
- `workflow.services`: workflow contains no service containers.
