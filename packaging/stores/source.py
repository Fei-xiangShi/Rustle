import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib


def vendor(root):
    def cargo(*args):
        return subprocess.check_output(['cargo', *args], cwd=root, text=True)

    metadata = json.loads(cargo('metadata', '--locked', '--format-version', '1'))
    packages = metadata['packages']
    registry = next(pkg for pkg in packages if pkg['name'] == 'dpi' and
                    (pkg['source'] or '').startswith('registry+'))
    winit = [pkg for pkg in packages if '/winit.git?' in (pkg['source'] or '')]
    manifest = root / 'Cargo.toml'
    lock = root / 'Cargo.lock'
    original, locked = manifest.read_bytes(), lock.read_bytes()
    duplicate = root / 'registry-dpi'
    shutil.copytree(Path(registry['manifest_path']).parent, duplicate,
                    ignore=shutil.ignore_patterns('.cargo-ok'))
    with manifest.open('a') as output:
        output.write('\n[patch.crates-io.dpi]\npath = "registry-dpi"\n')
    config = cargo('vendor', '--offline', '--versioned-dirs', 'vendor')
    manifest.write_bytes(original)
    lock.write_bytes(locked)
    private = root / 'vendor-winit'
    private.mkdir()
    for package in winit:
        name = f"{package['name']}-{package['version']}"
        (root / 'vendor' / name).rename(private / name)
    sources = tomllib.loads(config)['source']
    for key, entry in sources.items():
        if '/winit.git?' in key:
            entry['replace-with'] = 'winit-sources'
    sources['winit-sources'] = {'directory': 'vendor-winit'}
    checksum = next(pkg['checksum'] for pkg in tomllib.loads(locked.decode())['package']
                    if pkg['name'] == 'dpi' and pkg['source'] == registry['source'])
    files = {str(path.relative_to(duplicate)): hashlib.sha256(path.read_bytes()).hexdigest()
             for path in duplicate.rglob('*') if path.is_file()}
    (duplicate / '.cargo-checksum.json').write_text(json.dumps({'files': files, 'package': checksum}))
    duplicate.rename(root / 'vendor' / f"dpi-{registry['version']}")
    (root / '.cargo').mkdir()
    with (root / '.cargo/config.toml').open('w') as output:
        for key, entry in sources.items():
            print(f'[source.{json.dumps(key)}]', file=output)
            for field, value in entry.items():
                print(f'{field} = {json.dumps(value)}', file=output)
    with tempfile.TemporaryDirectory() as empty:
        subprocess.run(['cargo', 'metadata', '--frozen', '--format-version', '1'], cwd=root,
                       env={**os.environ, 'CARGO_HOME': empty}, stdout=subprocess.DEVNULL, check=True)


if __name__ == '__main__':
    output = Path(sys.argv[1]).resolve()
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as work:
        version = tomllib.loads(Path('Cargo.toml').read_text())['workspace']['package']['version']
        root = Path(work) / f'rustle-{version}'
        root.mkdir()
        for filename in subprocess.check_output(['git', 'ls-files', '-z', '--', 'apps', 'assets',
                'crates', 'packaging/linux', 'Cargo.*', 'LICENSE', 'README*', 'rust-toolchain.toml',
                'wix', '.github/workflows/release.yml'], text=True).split('\0'):
            if filename:
                (root / filename).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(filename, root / filename)
        if not (root / 'packaging/linux/install.sh').is_file():
            raise SystemExit('Include packaging/linux/install.sh in the release checkout')
        vendor(root)
        subprocess.run(['tar', '--sort=name', '--mtime=@0', '--owner=0', '--group=0', '-czf',
                        output / f'{root.name}.tar.gz', root.name], cwd=work, check=True)
