import sys
from pathlib import Path


def downloads(version):
    rows = [
        ('Windows', 'x64', 'EXE', 'rustle-windows-x86_64.exe'),
        ('Windows', 'x64', 'MSI', f'rustle-{version}-windows-x86_64.msi'),
        ('macOS', 'Apple Silicon', 'DMG', 'rustle-macos-arm64.dmg'),
        ('macOS', 'Intel', 'DMG', 'rustle-macos-x86_64.dmg'),
        ('Linux', 'x86_64', 'AppImage', 'rustle-x86_64.AppImage'),
    ]
    if '-' not in version:
        rows.append(('Debian / Ubuntu', 'amd64', 'DEB', f'rustle_{version}_amd64.deb'))
    return rows


def products(version):
    return {row[-1] for row in downloads(version)} | {'rustle-x86_64.AppImage.zsync'}


def notes(repository, tag):
    base = f'https://github.com/{repository}/releases/download/{tag}'
    lines = ['## Downloads / 下载', '', '| Platform | CPU | Download |', '| --- | --- | --- |']
    for platform, arch, label, filename in downloads(tag.removeprefix('v')):
        lines.append(f'| {platform} | {arch} | [{label}]({base}/{filename}) |')
    lines.extend(['', f'[SHA-256]({base}/SHA256SUMS.txt) · [Manifest]({base}/release-manifest.json) · '
                  f'[Signature]({base}/release-manifest.json.sig)'])
    return '\n'.join(lines)


if __name__ == '__main__':
    repository, tag = sys.argv[1:]
    expected = products(tag.removeprefix('v')) | {
        'SHA256SUMS.txt', 'release-manifest.json', 'release-manifest.json.sig', 'release-metadata.json'}
    if {path.name for path in Path.cwd().iterdir()} != expected:
        raise SystemExit('Unexpected signed release contents')
    print(notes(repository, tag))
