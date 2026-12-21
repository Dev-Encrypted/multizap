#!/usr/bin/env python3
"""Regenerate the crate inventory in THIRD-PARTY-NOTICES.md.

Reads `cargo metadata --locked --format-version 1` (run here, or the JSON in
the file given with --metadata) and rewrites the table between the
`crates:begin` and `crates:end` markers of THIRD-PARTY-NOTICES.md: every crate
that can end up in the binary, with its version, its license expression and
where it comes from. Dependencies are followed only through normal edges, so
build scripts' tools and dev-dependencies are left out; crates for every
target platform are listed, since one lock file serves all of them.

With --check nothing is written; the exit status says whether the file is
current. Run it after any change to Cargo.lock.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
NOTICES = ROOT / 'THIRD-PARTY-NOTICES.md'
BEGIN = '<!-- crates:begin -->'
END = '<!-- crates:end -->'


def load(path):
    if path:
        return json.loads(Path(path).read_text(encoding='utf-8'))
    out = subprocess.run(
        ['cargo', 'metadata', '--locked', '--format-version', '1'],
        cwd=ROOT, check=True, capture_output=True, text=True, encoding='utf-8',
    )
    return json.loads(out.stdout)


def shipped(metadata):
    """The packages reachable from the root through normal dependency edges."""
    packages = {p['id']: p for p in metadata['packages']}
    nodes = {n['id']: n for n in metadata['resolve']['nodes']}
    root = metadata['resolve']['root']
    seen, todo = set(), [root]
    while todo:
        current = todo.pop()
        for dep in nodes[current]['deps']:
            normal = any(kind['kind'] is None for kind in dep['dep_kinds'])
            if normal and dep['pkg'] not in seen:
                seen.add(dep['pkg'])
                todo.append(dep['pkg'])
    seen.discard(root)
    return sorted((packages[i] for i in seen), key=lambda p: (p['name'], p['version']))


def origin(package):
    source = package.get('source') or 'path'
    if source.startswith('registry+'):
        return 'crates.io'
    if source.startswith('git+'):
        # git+https://host/owner/repo?rev=...#commit
        return source[4:].split('?')[0].split('#')[0]
    return source


def row(package):
    license = package.get('license') or (
        'see ' + package['license_file'] if package.get('license_file') else 'not declared'
    )
    cells = [package['name'], package['version'], license.replace('|', '/'), origin(package)]
    return '| ' + ' | '.join(cells) + ' |'


def table(packages):
    lines = [
        f'{len(packages)} crates, from `Cargo.lock`:',
        '',
        '| Crate | Version | License | Source |',
        '| --- | --- | --- | --- |',
    ]
    lines.extend(row(p) for p in packages)
    return '\n'.join(lines)


def render(text, packages):
    start, end = text.index(BEGIN) + len(BEGIN), text.index(END)
    return text[:start] + '\n\n' + table(packages) + '\n\n' + text[end:]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('--metadata', help='read cargo metadata JSON from this file')
    parser.add_argument('--check', action='store_true', help='fail when the file is out of date')
    args = parser.parse_args()
    current = NOTICES.read_text(encoding='utf-8')
    updated = render(current, shipped(load(args.metadata)))
    if args.check:
        if updated != current:
            sys.exit('THIRD-PARTY-NOTICES.md is out of date: run scripts/third-party-crates.py')
        return
    NOTICES.write_text(updated, encoding='utf-8', newline='')


if __name__ == '__main__':
    main()
