"""Resilient, digest-verified GitHub Actions coverage artifact downloader.

Replaces bursty multi-artifact `actions/download-artifact` calls in
`merge-coverage` with:
1. Per-shard highest-attempt deduplication (`lcov-<service>-<lane>-<shard>-a<N>`),
   avoiding downloading stale attempt-1 shards on reruns while preserving
   inherited successes from earlier attempts.
2. Bounded concurrency (`max_workers=2`) and bounded retry with backoff on
   transient GitHub backend 5xx/429/transport errors (such as
   `HTTP 500: Failed to generate URL to download artifact`).
3. Fail-closed API `sha256:` digest verification and closed ZIP member checks
   before extraction (no symlinks, no traversal, exact expected files).
"""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import json
import os
from pathlib import Path
import re
import stat
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile

COVERAGE_ARTIFACT_RE = re.compile(r"^(lcov-[a-z0-9-]+-(?:unit|tests)-[0-9]+)-a([1-9][0-9]*)$")
TRANSIENT_HTTP_CODES = frozenset((429, 500, 502, 503, 504))
MAX_ARTIFACT_BYTES = 256 * 1024 ** 2
RETRY_DELAYS = (2.0, 5.0, 10.0)


class _SafeArtifactRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        parsed = urllib.parse.urlsplit(newurl)
        if not (
            parsed.scheme == "https"
            and parsed.hostname
            and (
                parsed.hostname == "api.github.com"
                or parsed.hostname.endswith(".githubusercontent.com")
                or parsed.hostname.endswith(".blob.core.windows.net")
            )
        ):
            raise ValueError(f"Disallowed artifact redirect host: {parsed.hostname!r}")
        redirected = super().redirect_request(req, fp, code, msg, headers, newurl)
        if redirected is not None and parsed.hostname != "api.github.com":
            redirected.remove_header("Authorization")
            redirected.remove_header("Cookie")
        return redirected


def select_latest_coverage_artifacts(items: list[dict]) -> list[dict]:
    """Select the highest non-expired attempt per (service, lane, shard) partition."""
    by_partition: dict[str, tuple[int, dict]] = {}
    for item in items:
        if item.get("expired") is True:
            continue
        name = item.get("name", "")
        match = COVERAGE_ARTIFACT_RE.fullmatch(name)
        if not match:
            continue
        partition, attempt = match.group(1), int(match.group(2))
        existing = by_partition.get(partition)
        if existing is None or attempt > existing[0] or (
            attempt == existing[0] and int(item.get("id", 0)) > int(existing[1].get("id", 0))
        ):
            by_partition[partition] = (attempt, item)
    return [by_partition[key][1] for key in sorted(by_partition)]


def _open_with_retry(opener, request, *, timeout: int, sleep=time.sleep):
    for attempt in range(len(RETRY_DELAYS) + 1):
        try:
            return opener.open(request, timeout=timeout)
        except urllib.error.HTTPError as err:
            code = err.code
            err.close()
            if code in TRANSIENT_HTTP_CODES and attempt < len(RETRY_DELAYS):
                sleep(RETRY_DELAYS[attempt])
                continue
            raise RuntimeError(f"GitHub artifact API HTTP {code}") from None
        except (urllib.error.URLError, TimeoutError, ConnectionError) as err:
            if attempt < len(RETRY_DELAYS):
                sleep(RETRY_DELAYS[attempt])
                continue
            raise RuntimeError(f"GitHub artifact API transport error: {type(err).__name__}") from None
    raise RuntimeError("GitHub artifact API retries exhausted")


def _api_request(repository: str, token: str, suffix: str) -> urllib.request.Request:
    return urllib.request.Request(
        f"https://api.github.com/repos/{repository}/{suffix}",
        headers={
            "Authorization": f"Bearer {token}",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "aiforall-ci-coverage-download",
        },
    )


def list_run_artifacts(repository: str, token: str, run_id: str, *, opener=None, sleep=time.sleep) -> list[dict]:
    client = urllib.request.build_opener(_SafeArtifactRedirect()) if opener is None else opener
    items: list[dict] = []
    for page in range(1, 21):
        req = _api_request(repository, token, f"actions/runs/{run_id}/artifacts?per_page=100&page={page}")
        with _open_with_retry(client, req, timeout=30, sleep=sleep) as resp:
            raw = resp.read(4 * 1024 ** 2 + 1)
        if len(raw) > 4 * 1024 ** 2:
            raise RuntimeError("Oversized GitHub artifact list response")
        payload = json.loads(raw.decode("utf-8"))
        batch = payload.get("artifacts")
        total = payload.get("total_count")
        if not isinstance(batch, list) or type(total) is not int:
            raise RuntimeError("Unexpected GitHub artifact list schema")
        items.extend(batch)
        if len(items) >= total or not batch:
            break
    return items


def download_and_extract_artifact(
    repository: str,
    token: str,
    item: dict,
    destination: Path,
    *,
    opener=None,
    sleep=time.sleep,
) -> None:
    name = item["name"]
    match = COVERAGE_ARTIFACT_RE.fullmatch(name)
    if not match:
        raise ValueError(f"Unexpected coverage artifact name: {name!r}")
    partition = match.group(1)
    expected_digest = item.get("digest")
    if not isinstance(expected_digest, str) or not re.fullmatch(r"sha256:[a-f0-9]{64}", expected_digest):
        raise ValueError(f"Missing or invalid API digest for {name!r}")
    artifact_id = item.get("id")
    if type(artifact_id) is not int or artifact_id <= 0:
        raise ValueError(f"Invalid artifact ID for {name!r}")

    client = urllib.request.build_opener(_SafeArtifactRedirect()) if opener is None else opener
    req = _api_request(repository, token, f"actions/artifacts/{artifact_id}/zip")
    buf = io.BytesIO()
    digest = hashlib.sha256()
    with _open_with_retry(client, req, timeout=60, sleep=sleep) as resp:
        while chunk := resp.read(1024 * 1024):
            if buf.tell() + len(chunk) > MAX_ARTIFACT_BYTES:
                raise RuntimeError(f"Artifact {name!r} exceeds size limit")
            digest.update(chunk)
            buf.write(chunk)
    actual_digest = "sha256:" + digest.hexdigest()
    if actual_digest != expected_digest:
        raise RuntimeError(f"Digest mismatch for {name!r}: expected {expected_digest}, got {actual_digest}")

    buf.seek(0)
    expected_members = {f"{name}/{partition}.json", f"{name}/{partition}.info"}
    with zipfile.ZipFile(buf) as archive:
        infos = [info for info in archive.infolist() if not info.is_dir()]
        member_names = {info.filename for info in infos}
        if not member_names or not member_names.issubset(expected_members):
            raise RuntimeError(f"Unexpected archive members in {name!r}: {sorted(member_names)}")
        target_dir = destination / name
        target_dir.mkdir(parents=True, exist_ok=True)
        for info in infos:
            if (
                stat.S_IFMT(info.external_attr >> 16) not in (0, stat.S_IFREG)
                or info.flag_bits & 1
                or info.file_size > MAX_ARTIFACT_BYTES
            ):
                raise RuntimeError(f"Disallowed archive entry in {name!r}: {info.filename!r}")
            filename = Path(info.filename).name
            (target_dir / filename).write_bytes(archive.read(info))


def download_coverage_artifacts(
    repository: str,
    token: str,
    run_id: str,
    destination: Path,
    *,
    opener=None,
    sleep=time.sleep,
) -> list[str]:
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
        raise ValueError("Invalid repository name")
    if not token:
        raise ValueError("Missing GitHub token")
    if not re.fullmatch(r"[1-9][0-9]*", str(run_id)):
        raise ValueError("Invalid run ID")

    destination.mkdir(parents=True, exist_ok=True)
    all_items = list_run_artifacts(repository, token, str(run_id), opener=opener, sleep=sleep)
    selected = select_latest_coverage_artifacts(all_items)
    if not selected:
        return []
    with ThreadPoolExecutor(max_workers=2) as pool:
        futures = [
            pool.submit(
                download_and_extract_artifact,
                repository,
                token,
                item,
                destination,
                opener=opener,
                sleep=sleep,
            )
            for item in selected
        ]
        for future in futures:
            future.result()
    return [item["name"] for item in selected]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--path", type=Path, required=True)
    args = parser.parse_args()
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    token = os.environ.get("GH_TOKEN", "")
    downloaded = download_coverage_artifacts(repo, token, args.run_id, args.path)
    print(f"Downloaded and verified {len(downloaded)} latest coverage shard artifact(s).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
