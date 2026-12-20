#!/usr/bin/env python3
"""Create a deterministic, checked public CRM export."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ALLOWLIST = (
    ".dockerignore", ".env.example", "Dockerfile", "Makefile", "README.md",
    "LICENSE", "INDEX_AGENT.md", ".github/workflows/ci.yml", "docker-compose.yml", "docs/API.md", "docs/ARQUITECTURA.md",
    "docs/IMPORTACION.md", "docs/MODELO_DATOS.md", "docs/MCP.md", "docs/OPEN-CORE-GOAL-PLAN.md",
    "docs/OPEN-SOURCE-MARKET-ANALYSIS.md", "docs/PRD.md", "docs/PUBLIC-EXPORT.md", "docs/PUBLIC-PRIVATE-REPOSITORY-TOPOLOGY.md",
    "docs/UI_UX.md", "code/api", "code/app", "scripts/export_public.py",
)
EXCLUDED_PARTS = {".git", "node_modules", "target", "dist", "test-results", "playwright-report", "__pycache__"}
EXCLUDED_NAMES = {"Cargo.lock", "package-lock.json", "yarn.lock"}
SECRET_PATTERNS = (
    re.compile(r"-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----"),
    re.compile(r"(?im)^(?:export\s+)?(?:API_KEY|API_TOKEN|AUTH_TOKEN|PASSWORD|SECRET|PRIVATE_KEY)=[^\s#]{12,}\s*$"),
    re.compile(r"\bgh[pousr]_[A-Za-z0-9_]{20,}\b"),
    re.compile(r"\bsk_(?:live|test)_[A-Za-z0-9]{10,}\b"),
    re.compile(r"\bpk_(?:live|test)_[A-Za-z0-9]{10,}\b"),
    re.compile(r"\bclerk_[A-Za-z0-9]{20,}\b"),
)
FORBIDDEN_NAMES = re.compile(r"(?i)(^|/)(secrets?|credentials?|private|backups?|dumps?|handoffs?)(/|$)|\.(?:pem|key|p12|pfx)$")


def run(*cmd: str) -> str:
    return subprocess.check_output(cmd, cwd=ROOT, text=True, stderr=subprocess.STDOUT).strip()


def files_for(entry: str) -> list[Path]:
    path = ROOT / entry
    if path.is_file():
        return [path]
    if not path.is_dir():
        raise SystemExit(f"allowlist entry does not exist: {entry}")
    return sorted(p for p in path.rglob("*") if p.is_file() and p.name not in EXCLUDED_NAMES and not (set(p.relative_to(ROOT).parts) & EXCLUDED_PARTS))


def scan(paths: list[Path]) -> list[str]:
    findings: list[str] = []
    for path in paths:
        rel = path.relative_to(ROOT).as_posix()
        if any(FORBIDDEN_NAMES.search(part) for part in Path(rel).parts):
            findings.append(f"forbidden filename: {rel}")
        try:
            text = path.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue
        for pattern in SECRET_PATTERNS:
            if pattern.search(text) and not rel.endswith(".env.example"):
                findings.append(f"secret pattern in: {rel}")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=ROOT / "artifacts/public-export")
    parser.add_argument("--tag", default="")
    parser.add_argument("--digest", default="")
    parser.add_argument("--scan-only", action="store_true")
    args = parser.parse_args()
    rels = sorted({p.relative_to(ROOT) for entry in ALLOWLIST for p in files_for(entry)})
    source_files = [ROOT / p for p in rels]
    findings = scan(source_files)
    if findings:
        print("PUBLIC EXPORT BLOCKED")
        print("\n".join(findings))
        return 2
    if args.scan_only:
        print(f"public export scan passed: {len(rels)} files")
        return 0
    commit = run("git", "rev-parse", "HEAD")
    tree = run("git", "rev-parse", "HEAD^{tree}")
    with tempfile.TemporaryDirectory(prefix="crm-public-export-") as temp:
        staging = Path(temp) / "crm-core"
        staging.mkdir()
        for rel in rels:
            dest = staging / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / rel, dest)
        manifest = {
            "format": 1, "project": "crm-core", "source_commit": commit,
            "source_tree": tree, "tag": args.tag or None, "image_digest": args.digest or None,
            "file_count": len(rels), "files": [
                {"path": rel.as_posix(), "sha256": hashlib.sha256((staging / rel).read_bytes()).hexdigest()}
                for rel in rels
            ],
        }
        (staging / "PUBLIC-EXPORT-MANIFEST.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        args.output.parent.mkdir(parents=True, exist_ok=True)
        if args.output.exists():
            shutil.rmtree(args.output)
        shutil.copytree(staging, args.output)
        archive = args.output.with_suffix(".tar.gz")
        with tarfile.open(archive, "w:gz", compresslevel=9) as tar:
            for path in sorted(args.output.rglob("*")):
                rel = path.relative_to(args.output.parent)
                info = tar.gettarinfo(path, arcname=rel.as_posix())
                info.uid = info.gid = 0; info.uname = info.gname = "root"; info.mtime = 0
                if path.is_file():
                    with path.open("rb") as handle: tar.addfile(info, handle)
                else: tar.addfile(info)
        print(f"public export passed: {len(rels)} files")
        print(f"manifest: {args.output / 'PUBLIC-EXPORT-MANIFEST.json'}")
        print(f"archive: {archive}")
        print(f"sha256: {hashlib.sha256(archive.read_bytes()).hexdigest()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
