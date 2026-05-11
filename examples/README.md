# Examples

`workflows/services.yml` demonstrates two service-container shapes:

- `container-job` runs in a job container and reaches PostgreSQL by hostname `postgres`.
- `host-job` runs directly on the runner and maps Redis to localhost.

Run:

```powershell
cargo run -- check-workflow --repo examples --workflow examples\workflows\services.yml --format json
```
