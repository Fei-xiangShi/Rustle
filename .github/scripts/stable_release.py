import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def stable_version(tag):
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise SystemExit("Expected a stable vMAJOR.MINOR.PATCH tag")
    return tuple(map(int, tag[1:].split(".")))


def select_release(tag, releases):
    version = stable_version(tag)
    stable = [item for page in releases for item in page if not item["draft"] and not item["prerelease"]
              and re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", item["tag_name"])]
    if not stable or max(stable_version(item["tag_name"]) for item in stable) != version:
        raise SystemExit("Refusing a missing or superseded stable release")
    return next(item for item in stable if item["tag_name"] == tag)


def verify_manifest(manifest, tag, asset, digest):
    if (manifest["tag"] != tag or manifest["version"] != tag[1:] or manifest["channel"] != "stable"
            or manifest["package"] != "rustle" or manifest["schema_version"] != 1):
        raise SystemExit("Release manifest mismatch")
    matches = [item["sha256"] for item in manifest["artifacts"] if item["name"] == asset]
    if matches != [digest]:
        raise SystemExit("Missing, duplicate or mismatched release asset")


def main():
    tag = os.environ["RELEASE_TAG"]
    repository = os.environ["GITHUB_REPOSITORY"]
    asset = {"winget": f"rustle-{tag[1:]}-windows-x86_64.msi", "aur": "rustle-x86_64.AppImage"}[sys.argv[1]]
    releases = json.loads(subprocess.check_output([
        "gh", "api", "--paginate", "--slurp", f"repos/{repository}/releases?per_page=100",
    ]))
    release = select_release(tag, releases)
    with tempfile.TemporaryDirectory() as directory:
        subprocess.run(["gh", "release", "download", tag, "-R", repository, "-D", directory,
                        "-p", "release-manifest.json", "-p", asset], check=True)
        manifest = json.loads((Path(directory) / "release-manifest.json").read_bytes())
        digest = hashlib.sha256((Path(directory) / asset).read_bytes()).hexdigest()
    verify_manifest(manifest, tag, asset, digest)
    url = next(item["browser_download_url"] for item in release["assets"] if item["name"] == asset)
    if url != f"https://github.com/{repository}/releases/download/{tag}/{asset}":
        raise SystemExit("Unexpected release asset URL")
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        print(f"version={tag[1:]}\nurl={url}\nsha256={digest}", file=output)


if __name__ == "__main__":
    main()
