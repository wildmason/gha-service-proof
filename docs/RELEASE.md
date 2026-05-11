# Release Checklist

1. Run local gates:

   ```powershell
   cargo fmt --check
   cargo test --locked
   cargo clippy --locked --all-targets --all-features -- -D warnings
   cargo doc --locked --no-deps
   cargo package --locked
   cargo publish --dry-run --locked
   ```

2. Run action manifest preflight:

   ```powershell
   cargo run --manifest-path ..\action-proof\Cargo.toml -- --repo-root . --manifest action.yml --strict
   ```

3. Run the example workflow smoke:

   ```powershell
   cargo run --locked -- check-workflow --repo examples --workflow examples\workflows\services.yml --format json --output target\service-proof.json
   ```

4. Commit, tag, and push:

   ```powershell
   git add .
   git commit -m "Initial gha-service-proof 1.0.0"
   git tag -a v1.0.0 -m "gha-service-proof v1.0.0"
   git tag -a v1 -m "gha-service-proof v1"
   git push origin main
   git push origin v1.0.0 v1
   ```

5. Publish:

   ```powershell
   cargo publish --locked
   ```

6. Verify post-release with `release-proof`, a fresh `cargo install`, docs.rs, main CI, tag CI, and released-action smoke.
