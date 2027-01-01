import hashlib
import json
from pathlib import Path
import re
import sys
import tomllib


def render(bundle, output, repository, version):
    manifest = json.loads((bundle / 'release-manifest.json').read_text())
    if (manifest['schema_version'] != 1 or manifest['channel'] != 'stable'
            or not re.fullmatch(r'\d+\.\d+\.\d+', version) or manifest['version'] != version
            or manifest['tag'] not in (None, f'v{version}') or manifest['package'] != 'rustle'
            or not re.fullmatch(r'[\w.-]+/[\w.-]+', repository)):
        raise ValueError('Unexpected release identity')
    homepage = f'https://github.com/{repository}'
    base = f'{homepage}/releases/download/v{version}'
    values = {
        'VERSION': version, 'HOME': homepage, 'BASE': base, 'REPOSITORY': repository,
    }
    for key, name in {'ARM': 'rustle-macos-arm64.dmg', 'INTEL': 'rustle-macos-x86_64.dmg',
                      'EXE': 'rustle-windows-x86_64.exe', 'MSI': f'rustle-{version}-windows-x86_64.msi',
                      'DEB': f'rustle_{version}_amd64.deb'}.items():
        digest = hashlib.sha256((bundle / name).read_bytes()).hexdigest()
        if [item['sha256'] for item in manifest['artifacts'] if item['name'] == name] != [digest]:
            raise ValueError(f'Invalid release asset: {name}')
        values[key] = digest
    templates = Path(__file__).parent / 'templates'
    output.mkdir(parents=True, exist_ok=True)
    (output / 'snap-deb.sha256').write_text(f"{values['DEB']}  rustle_{version}_amd64.deb\n")
    for template in templates.rglob('*'):
        if template.is_file():
            destination = output / template.relative_to(templates)
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(re.sub(r'@([A-Z_]+)@', lambda match: values[match[1]], template.read_text()))


if __name__ == '__main__':
    version = tomllib.loads(Path('Cargo.toml').read_text())['workspace']['package']['version']
    render(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3], version)
