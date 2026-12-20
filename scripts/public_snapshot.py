"""Audit indexed Git blobs, not working files. Optional export creates a new source tree only."""
import argparse
import json
import os
import re
import subprocess
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[1]
ROOT_FILES = set('AGENTS.md CLAUDE.md GEMINI.md CHANGELOG.md Cargo.lock Cargo.toml LICENSE.md README.md README.en.md THIRD_PARTY_NOTICES.md config.example.json rust-toolchain.toml rustfmt.toml .env.example .gitattributes .gitignore .ignore'.split())
SUBTREES = {'apps', 'crates', 'packages', 'docs', 'scripts', '.github', '.githooks'}
SAMPLES = {f'preview-samples/test.{ext}' for ext in ('docx', 'pdf', 'json', 'html')}
LEGACY = 'crates/ziagent-harness/fixtures/legacy-session-v4.jsonl'
DENY = {'.git', '.ziagent', '.dart_tool', '.gradle', '.idea', '.vscode', 'sessions', 'logs', 'blobs', 'workspaces', 'target', 'dist', 'build', 'node_modules', '__pycache__'}
SECRET = re.compile(rb'-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY-----|(?:gh[pousr]_|github_pat_|sk-(?:proj-)?)[a-zA-Z0-9_-]{28,}|AKIA[A-Z0-9]{16}|https?://[^\s/@:]+:[^\s/@]+@|(?i:["\']?(?:api[_-]?key|client_secret|access_token|storePassword)["\']?\s*[:=]\s*["\'][\w+/.=-]{18,}["\'])')


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT)


def check(name, data, oid, markers):
    path = PurePosixPath(name)
    parts = name.lower().split('/')
    leaf = parts[-1]
    if (path.is_absolute() or ':' in name or '\\' in name or '..' in parts or DENY.intersection(parts)
            or name not in ROOT_FILES | SAMPLES and path.parts[0] not in SUBTREES):
        return 'outside public source layout'
    if name == LEGACY and oid != '5b78fca7ea1ea0038eb18e97b3a93b33ddc1adfb':
        return 'legacy fixture changed; review before updating pin'
    if ((leaf.startswith('.env') and name != '.env.example')
            or leaf in {'config.json', 'provider_secrets.json', 'local.properties', 'key.properties', 'session.json', 'credentials.json'}
            or leaf.endswith(('.db', '.sqlite', '.sqlite3', '.log', '.p12', '.pfx', '.pem', '.jks', '.key', '.keystore', '.apk', '.aab', '.dll', '.so', '.exe', '.zip', '.bak'))
            or leaf.endswith('.jsonl') and name != LEGACY):
        return 'local data or binary'
    folded = name.encode().lower() + b'\n' + data.lower()
    if any(token in folded for token in markers):
        return 'local machine marker'
    if SECRET.search(data) or SECRET.search(data.replace(b'\0', b'')):
        return 'possible credential'
    if name == 'config.example.json':
        cfg = json.loads(data)
        if cfg.get('model') or cfg.get('providers') or cfg.get('models') or cfg.get('api_key'):
            return 'example must be unconfigured'
    if name == '.env.example' and any(s.strip() and not s.lstrip().startswith('#') for s in data.decode().splitlines()):
        return 'environment example contains active settings'
    if path.suffix == '.md' and re.search(rb'\b[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}\b', data, re.I):
        return 'possible session identifier'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--export', type=Path, help='new directory, never an existing checkout')
    parser.add_argument('--public', action='store_true', help='forbid local-only preview samples in public index')
    args = parser.parse_args()
    values = [str(ROOT), ROOT.as_posix(), str(Path.home()), os.getenv('COMPUTERNAME')]
    # Generic CI users ('runner', 'user') are common words in source, not a machine ID.
    user = os.getenv('USERNAME') or os.getenv('USER')
    if user and user.lower() not in {'runner', 'runneradmin', 'user', 'admin', 'administrator', 'developer', 'root'}:
        values.append(user)
    markers = {v.encode(enc).lower() for v in values if v and len(v) >= 4 for enc in ('utf-8', 'utf-16le')}
    files, errors = {}, []
    tree = git('write-tree').decode().strip()
    entries = git('ls-tree', '-r', '-z', tree).split(b'\0')[:-1]
    with subprocess.Popen(['git', 'cat-file', '--batch'], cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        for row in entries:
            meta, raw = row.split(b'\t', 1)
            mode, kind, oid = meta.decode().split()
            name = raw.decode('utf-8')
            if not args.public and name.startswith('preview-samples/') and name not in SAMPLES:
                continue
            if mode not in ('100644', '100755') or kind != 'blob':
                errors.append((name, 'non-regular file'))
                continue
            proc.stdin.write(oid.encode() + b'\n')
            proc.stdin.flush()
            length = int(proc.stdout.readline().split()[2])
            data = proc.stdout.read(length)
            if proc.stdout.read(1) != b'\n' or len(data) != length:
                raise RuntimeError('incomplete Git object')
            reason = check(name, data, oid, markers)
            if reason:
                errors.append((name, reason))
            files[name] = (data, mode)
        proc.stdin.close()
        if proc.wait():
            raise RuntimeError('git cat-file failed')
    for path in ('Cargo.toml', 'Cargo.lock', 'config.example.json', '.env.example', 'apps/mobile/pubspec.yaml', 'apps/desktop/pubspec.yaml', LEGACY):
        if path not in files:
            errors.append((path, 'required file missing'))
    if errors:
        for path, reason in errors:
            print(f'BLOCK: {path}: {reason}')
        raise SystemExit(1)
    if args.export:
        args.export.mkdir(exist_ok=False)
        for name, (data, mode) in files.items():
            dest = args.export / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
            if mode == '100755':
                dest.chmod(0o755)
    print(f'PASS: {len(files)} files; excluded={len(entries)-len(files)}; source tree={tree}')


if __name__ == '__main__':
    main()
