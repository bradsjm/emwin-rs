#!/usr/bin/env python3
"""Seal bulletin inputs and compare parser facts. Never update an approved baseline."""

import argparse
import gzip
import hashlib
import io
import json
import subprocess
import sys
import time
from collections import Counter
from datetime import UTC, datetime
from pathlib import Path
from tempfile import NamedTemporaryFile
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo


# The curated corpus always uses repository paths, independent of the working directory.
FIXTURES = Path(__file__).resolve().parents[1] / 'crates/emwin-parser/tests/fixtures'


def digest(data):
    """Identify the exact delivered bytes, including framing and whitespace."""
    return hashlib.sha256(data).hexdigest()


def captures(source):
    """Read delivered text and anchors from a NOAA text ZIP or a live archive tree."""
    if source.is_dir():
        for sidecar in sorted(source.rglob('*.JSON')):
            meta = json.loads(sidecar.read_bytes())
            name = meta['filename']
            if Path(name).suffix.lower() not in ('.txt', '.wmo'):
                continue
            data = sidecar.with_suffix(Path(name).suffix).read_bytes()
            if len(data) != meta['size'] or digest(data) != meta.get('content_sha256', digest(data)):
                raise ValueError(f'Payload size or SHA-256 mismatch: {sidecar}')
            yield name, datetime.fromtimestamp(meta['timestamp_utc'], UTC), data
    else:
        with ZipFile(source) as archive:
            for entry in archive.infolist():
                name = entry.filename
                stamp = name.split('_C_KWIN_')[1].split('_')[0]
                data = archive.read(entry)
                if name.upper().endswith('.ZIP'):
                    with ZipFile(io.BytesIO(data)) as inner:
                        member, = inner.infolist()
                        name, data = member.filename, inner.read(member)
                if Path(name).suffix.lower() not in ('.txt', '.wmo'):
                    raise ValueError(f'Unsupported file extension (expected .txt or .wmo): {name}')
                yield name, datetime.strptime(stamp, '%Y%m%d%H%M%S').replace(tzinfo=UTC), data


def seal(source, output, origin):
    """Keep separate deliveries even if they share identical payloads."""
    inputs = {}
    stored = set()
    # Publish only a closed, complete ZIP and never overwrite a prior capture.
    with NamedTemporaryFile(dir=output.parent) as pending:
        with ZipFile(pending, 'w') as pack:
            for name, stamp, data in captures(source):
                key = f'{len(inputs):06d}/{name}'
                sha = digest(data)
                inputs[key] = dict(filename=name, reference_time=stamp.isoformat(), source=origin, sha256=sha)
                # ZipInfo uses a fixed timestamp rather than the operator's local clock.
                if sha not in stored:
                    pack.writestr(ZipInfo(sha), data, ZIP_DEFLATED)
                    stored.add(sha)
            if not inputs:
                raise ValueError('Capture contains no .txt or .wmo bulletins.')
            pack.writestr(ZipInfo('manifest.json'), json.dumps(inputs, indent=2), ZIP_DEFLATED)
        output.hardlink_to(pending.name)
    print(output, len(inputs), digest(output.read_bytes()))


def verify(index):
    """Check retained inputs and both snapshots without depending on the current decoder."""
    packs = json.loads(index.read_bytes())
    if not packs:
        raise ValueError(f'Archive index contains no packs: {index}')
    for name, record in packs.items():
        path = Path('.bulletin-archive') / name
        with ZipFile(path.with_suffix('.zip')) as archive:
            manifest = archive.read('manifest.json')
        inputs = json.loads(manifest)
        times = [item['reference_time'] for item in inputs.values()]
        if (not inputs or len(inputs) != record['count'] or digest(manifest) != record['manifest_sha256']
                or (min(times), max(times)) != (record['first'], record['last'])
                or sorted({item['source'] for item in inputs.values()}) != record['source']):
            raise ValueError(f'Archive record mismatch: {path}')
        for key, suffix in [('pack', '.zip'), ('before', f".{record['before_revision']}.gz"),
                            ('after', '.approved.gz')]:
            file = path.with_suffix(suffix)
            if digest(file.read_bytes()) != record[key + '_sha256']:
                raise ValueError(f'Archive record mismatch: {file}')
        print(name, len(inputs))


def cases(pack):
    """Require an exact inventory and verify the bytes independently of the decoder."""
    if pack:
        with ZipFile(pack) as archive:
            manifest = json.loads(archive.read('manifest.json'))
            expected = {'manifest.json'} | {m['sha256'] for m in manifest.values()}
            if sorted(expected) != sorted(archive.namelist()):
                raise ValueError('Pack entries do not match manifest.json.')
            for key, meta in manifest.items():
                yield key, meta, archive.read(meta['sha256'])
    else:
        root = FIXTURES / 'products'
        manifest = json.loads((FIXTURES / 'manifest.json').read_bytes())
        actual = {p.relative_to(root).as_posix() for p in root.rglob('*') if p.is_file()}
        if actual != manifest.keys():
            raise ValueError(f'Fixture files do not match manifest.json: {sorted(actual ^ manifest.keys())}')
        for key, meta in manifest.items():
            yield key, meta, (root / key).read_bytes()


def replay(binary, pack):
    """Send one batch at a time to the same Rust entry point used by live ingestion."""
    from itertools import batched
    for batch in batched(cases(pack), 128):
        stream = bytearray()
        for key, meta, data in batch:
            if digest(data) != meta['sha256'] or not meta['source']:
                raise ValueError(f'SHA-256 mismatch or missing source in manifest: {key}')
            stream.extend(json.dumps([meta['filename'], meta['reference_time'], len(data)]).encode())
            stream.extend(b'\n')
            stream.extend(data)
        result = subprocess.run([binary], input=stream, stdout=subprocess.PIPE, check=True)
        for (key, meta, _), line in zip(batch, result.stdout.splitlines(), strict=True):
            yield key, {'input': meta, **json.loads(line)}


def differences(before, after, path):
    """Report changed semantic paths, including removed records and new false positives."""
    if isinstance(before, dict) and isinstance(after, dict):
        for key in sorted(before.keys() | after.keys()):
            if key not in before or key not in after:
                yield f'{path}.{key}: ' + ('added' if key in after else 'removed')
            else:
                yield from differences(before[key], after[key], f'{path}.{key}')
    elif isinstance(before, list) and isinstance(after, list):
        if len(before) != len(after):
            yield f'{path}.length: {len(before)} -> {len(after)}'
        for n, (old, new) in enumerate(zip(before, after)):
            yield from differences(old, new, f'{path}[{n}]')
    elif type(before) is not type(after) or before != after:
        yield f'{path}: {before!r} -> {after!r}'


def main():
    """Produce a separate candidate or fail on any unapproved difference."""
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    capture = commands.add_parser('seal')
    capture.add_argument('source', type=Path)
    capture.add_argument('output', type=Path)
    capture.add_argument('--origin', required=True)
    commands.add_parser('verify').add_argument('index', type=Path)
    for name in ('candidate', 'check'):
        command = commands.add_parser(name)
        command.add_argument('snapshot', type=Path)
        command.add_argument('--pack', type=Path)
        command.add_argument('--binary', type=Path, default=Path('target/debug/examples/bulletin_replay'))
    args = parser.parse_args()
    if args.command == 'seal':
        return seal(args.source, args.output, args.origin)
    if args.command == 'verify':
        return verify(args.index)
    start = time.monotonic()
    results = dict(replay(args.binary, args.pack))
    if not results:
        raise ValueError('Corpus contains no bulletin cases.')
    print(len(results), Counter(row['quality']['outcome'] for row in results.values()),
          f'{time.monotonic() - start:.2f}s')
    if args.command == 'candidate':
        with args.snapshot.open('xb') as output, gzip.GzipFile(filename='', mode='wb', fileobj=output, mtime=0) as stream:
            for key, record in results.items():
                stream.write(json.dumps([key, record], sort_keys=True, separators=(',', ':')).encode() + b'\n')
    else:
        with gzip.open(args.snapshot) as approved:
            baseline = dict(json.loads(line) for line in approved)
        changed = 0
        for diff in differences(baseline, results, 'case'):
            print(diff)
            changed += 1
        if changed:
            sys.exit(f"{changed} unapproved {'difference' if changed == 1 else 'differences'}")


if __name__ == '__main__':
    main()
