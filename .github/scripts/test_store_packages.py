import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ElementTree

from store_release import validate_run

sys.path.insert(0, str(Path('packaging/stores').resolve()))
from render import render


class StorePackages(unittest.TestCase):
    def test_only_successful_upstream_stable_tag_runs_are_accepted(self):
        repository = 'example/Rustle'
        release = {'tag_name': 'v0.6.6', 'draft': False, 'prerelease': False}
        run = {'path': '.github/workflows/release.yml', 'event': 'push',
               'head_repository': {'full_name': repository}, 'head_branch': 'v0.6.6',
               'head_sha': 'abc', 'status': 'completed', 'conclusion': 'success'}
        self.assertEqual(validate_run(run, repository, release, 'abc'), '0.6.6')
        for change in [{'path': 'other.yml'}, {'event': 'workflow_dispatch'}, {'head_sha': 'def'},
                       {'head_repository': {'full_name': 'fork/Rustle'}}, {'head_branch': 'main'},
                       {'status': 'in_progress'}, {'conclusion': 'failure'}]:
            with self.subTest(change=change), self.assertRaises(SystemExit):
                validate_run(run | change, repository, release, 'abc')
        for change in [{'tag_name': 'v0.6.7'}, {'prerelease': True}, {'draft': True}]:
            with self.subTest(change=change), self.assertRaises(SystemExit):
                validate_run(run, repository, release | change, 'abc')

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.version = '0.6.6'
        self.repository = 'example/Rustle'
        self.assets = ['rustle-macos-arm64.dmg', 'rustle-macos-x86_64.dmg',
                       'rustle-windows-x86_64.exe', f'rustle-{self.version}-windows-x86_64.msi',
                       f'rustle_{self.version}_amd64.deb']
        artifacts = []
        for name in self.assets:
            (self.root / name).write_bytes(name.encode())
            artifacts.append({'name': name, 'sha256': hashlib.sha256(name.encode()).hexdigest()})
        self.manifest = {'schema_version': 1, 'channel': 'stable', 'package': 'rustle',
                         'version': self.version, 'tag': f'v{self.version}',
                         'artifacts': artifacts}

    def generate(self):
        (self.root / 'release-manifest.json').write_text(json.dumps(self.manifest))
        render(self.root, self.root, self.repository, self.version)

    def test_recipes(self):
        self.generate()
        scoop = json.loads((self.root / 'bucket/rustle.json').read_text())
        self.assertEqual(scoop['architecture']['64bit']['hash'], self.manifest['artifacts'][2]['sha256'])
        cask = (self.root / 'Casks/rustle.rb').read_text()
        for artifact in self.manifest['artifacts'][:2]:
            self.assertIn(artifact['sha256'], cask)
        ElementTree.parse(self.root / 'chocolatey/rustle.nuspec')
        self.assertIn(self.manifest['artifacts'][3]['sha256'],
                      (self.root / 'chocolatey/tools/chocolateyinstall.ps1').read_text())
        service = ElementTree.parse(self.root / 'obs/_service')
        self.assertEqual(service.findtext('.//param[@name="path"]'),
                         f'/{self.repository}/releases/download/v{self.version}/{self.assets[-1]}')
        digest = self.manifest['artifacts'][-1]['sha256']
        self.assertEqual((self.root / 'snap-deb.sha256').read_text(), f'{digest}  {self.assets[-1]}\n')
        self.assertEqual(service.findtext('.//param[@name="checksum"]'), digest)
        self.assertIn(digest, (self.root / 'obs/rustle.spec').read_text())
        for name in ['package.nix', 'local-flatpak-only/life.fxs.rustle.yml', 'snap/snapcraft.yaml']:
            self.assertIn(self.version, (self.root / name).read_text())
        self.assertFalse(list(self.root.rglob('*.tar.gz')))

    def test_reject_changed_or_ambiguous_inputs(self):
        self.manifest['channel'] = 'preview'
        with self.assertRaises(ValueError):
            self.generate()
        self.manifest['channel'] = 'stable'
        self.manifest['artifacts'].append(self.manifest['artifacts'][0])
        with self.assertRaises(ValueError):
            self.generate()
        self.manifest['artifacts'].pop()
        (self.root / self.assets[-1]).write_bytes(b'changed')
        with self.assertRaises(ValueError):
            self.generate()
