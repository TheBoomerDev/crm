# Public export and release evidence

The public artifact is produced only from the allowlist embedded in
`scripts/export_public.py`. The script rejects forbidden path components and
secret-like values before writing anything. `--scan-only` is the CI gate.

```bash
python3 scripts/export_public.py --scan-only
python3 scripts/export_public.py --tag v0.2.0 --digest sha256:<measured-digest>
```

The export creates `artifacts/public-export/`, a
`PUBLIC-EXPORT-MANIFEST.json`, and a deterministic `artifacts/public-export.tar.gz`.
The manifest records the measured source commit/tree, optional release tag and
image digest, every exported file hash, and the file count. A missing tag or
image digest is recorded as `null`; the tool never invents release evidence.

## Release evidence and rollback

A release record must attach the generated manifest and archive SHA-256, then
record the exact public tag, source commit, and deployed image digest from the
registry or runtime. The export command's output is the local evidence for the
first two values; registry/runtime inspection supplies the digest.

Rollback points to the previously verified public tag and its recorded digest:

```text
rollback target: <previous verified tag>
source commit:   <commit from that tag>
image digest:    <digest recorded for that tag>
verification:    python3 scripts/export_public.py --tag <tag> --digest <digest>
```

Place release records in the private operations repository. Do not put
credentials, customer data, or private branch names in this repository.
