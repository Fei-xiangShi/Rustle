import json
import os
import subprocess
import sys

from stable_release import stable_version


def validate_run(run, repository, release, commit):
    tag = release['tag_name']
    stable_version(tag)
    if (run['path'] != '.github/workflows/release.yml' or run['event'] != 'push'
            or run['head_repository']['full_name'] != repository or run['head_branch'] != tag
            or run['head_sha'] != commit or run['status'] != 'completed'
            or run['conclusion'] != 'success' or release['draft'] or release['prerelease']):
        raise SystemExit('Expected a successful tag build for the latest published stable release')
    return tag[1:]


def main():
    repository = os.environ['GITHUB_REPOSITORY']
    run_id = sys.argv[1]
    if not run_id.isascii() or not run_id.isdecimal():
        raise SystemExit('Expected a numeric Release run ID')

    def api(path):
        return json.loads(subprocess.check_output(['gh', 'api', f'repos/{repository}/{path}']))

    run = api(f'actions/runs/{run_id}')
    release = api('releases/latest')
    stable_version(release['tag_name'])
    commit = api(f"commits/refs/tags/{release['tag_name']}")['sha']
    version = validate_run(run, repository, release, commit)
    with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as output:
        print(f'version={version}\nrun_id={run_id}\ncommit={commit}', file=output)


if __name__ == '__main__':
    main()
