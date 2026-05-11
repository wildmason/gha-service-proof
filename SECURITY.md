# Security

Please report security issues privately to Wildmason before public disclosure.

`gha-service-proof` does not start containers or contact registries. It reads workflow files, parses service definitions, optionally probes TCP endpoints requested by the caller, and emits receipts. Env values with secret-like keys are redacted in receipts, but callers should still avoid passing real secrets when a placeholder is sufficient.
