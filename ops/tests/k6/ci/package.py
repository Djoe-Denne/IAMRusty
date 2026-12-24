"""Package verified CI debug binaries using existing Dockerfiles, without Cargo."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import nullcontext
from datetime import datetime, timezone
import gzip
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import threading
import zipfile

from artifacts import qualification_roles
from binaries import RECOVERY_ROLE, ROOT, Refused, command, elf, inventory, require, sha, strict_json, unpack

RECOVERY_DOCKERFILE = "ops/tests/k6/ci/Dockerfile.recovery"
RUNTIME_PATHS = {"iam": ["/app/iam-service", "/app/migration"], "oauth": ["/app/oauth-connect-service"],
                 "ext-authz": ["/app/ext-authz"]}


def runtime_paths(role, root=ROOT):
    if role == RECOVERY_ROLE:
        return ["/app/bin/" + name for name in inventory(root, role).values()] + ["/app/bin/aiforall-web"]
    return RUNTIME_PATHS[role]


def runtime_lock(root=ROOT):
    value = strict_json((Path(root) / "ops/tests/k6/ci/images.lock.json").read_bytes())
    require(value["schema"] == "aiforall.k6-runtime/v1" and value["platform"] == "linux/amd64"
            and value["producer_os"] == "ubuntu-24.04" and value["openssl_package"] == "libssl3t64",
            "RUNTIME_CONTRACT")
    require(re.fullmatch(r"ubuntu:24\.04@sha256:[a-f0-9]{64}", value["runtime"]), "RUNTIME_UNPINNED")
    return value


def unpack_web(archive, destination, selected):
    """Only copy the smoke-tested server and the closed Vite output tree."""
    receipt = selected.get("web", {})
    web_attempt = (selected.get("role_attempts") or {}).get("web", selected["run_attempt"])
    expected = f"k6-binaries-web-{selected['run_id']}-{web_attempt}"
    require(receipt.get("name") == expected and not archive.is_symlink() and archive.is_file()
            and archive.stat().st_size == receipt.get("size_in_bytes")
            and "sha256:" + sha(archive) == receipt.get("digest"), "WEB_ARTIFACT_IDENTITY")
    files = {}
    with zipfile.ZipFile(archive) as source:
        members = source.infolist()
        require(4 <= len(members) <= 256 and sum(m.file_size for m in members) <= 96 * 1024 ** 2,
                "WEB_ARTIFACT_LIMIT")
        for item in members:
            path = item.filename
            require(path not in files and item.orig_filename == path
                    and stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG)
                    and item.file_size > 0 and not item.flag_bits & 1, "WEB_ARTIFACT_MEMBER")
            if path == "source-revision":
                require(path not in files and item.file_size == 41
                        and source.read(item) == (selected["source_sha"] + "\n").encode("ascii"),
                        "WEB_SOURCE_REVISION")
                files[path] = selected["source_sha"]
                continue
            require(path in ("aiforall-web", "dist/index.html")
                    or re.fullmatch(r"dist/assets/[A-Za-z0-9_-]{1,160}\.(js|css|svg|woff2)", path),
                    "WEB_ARTIFACT_PATH")
            target = destination / path
            target.parent.mkdir(parents=True, exist_ok=True)
            with source.open(item) as src, target.open("xb") as out:
                shutil.copyfileobj(src, out, length=1024 * 1024)
            require(target.stat().st_size == item.file_size, "WEB_ARTIFACT_TRUNCATED")
            files[path] = sha(target)
    require({"source-revision", "aiforall-web", "dist/index.html"} <= files.keys()
            and any(name.endswith(".js") for name in files), "WEB_ARTIFACT_INCOMPLETE")
    binary = destination / "aiforall-web"
    binary.chmod(0o755)
    return {"artifact": receipt, "files": files, "elf": elf(binary)}


def prepare(acquired, source, context, harness=ROOT, environment=None):
    acquired, source, context, harness = (Path(path).resolve() for path in (acquired, source, context, harness))
    require(not context.exists(), "PACKAGING_CONTEXT_COLLISION")
    selected = strict_json((acquired / "selection.json").read_bytes())
    require(selected.get("schema") == "aiforall.k6-selection/v1", "SELECTION_SCHEMA")
    target_sha = command(["git", "rev-parse", "HEAD"], source)
    require(target_sha == selected["source_sha"], "TARGET_CHECKOUT_MISMATCH")
    sdk_sha = command(["git", "rev-parse", "HEAD:rustycog"], source)
    harness_sha = command(["git", "rev-parse", "HEAD"], harness)
    require(all(re.fullmatch(r"[a-f0-9]{40}", value) for value in (target_sha, sdk_sha, harness_sha)), "CHECKOUT_SHA")
    entrypoint = "services/IAMRusty/docker-entrypoint.sh"
    for name in ("Cargo.lock", "ops/deploy/build/targets.json", entrypoint):
        path = source / name
        require(path.is_file() and path.resolve() == path, "PACKAGING_SOURCE_FILE")
    context.mkdir(mode=0o700)
    release = context / "release"
    release.mkdir()
    records = {}
    base = {key: selected[key] for key in ("repository", "repository_id", "workflow_id", "run_id", "run_attempt", "source_sha")}
    base.update(sdk_sha=sdk_sha, cargo_lock_sha256=sha(source / "Cargo.lock"),
                inventory_sha256=sha(source / "ops/deploy/build/targets.json"))
    target_inventory = strict_json((source / "ops/deploy/build/targets.json").read_bytes())["variable"]["inventory"]["default"]["targets"]
    harness_inventory = strict_json((harness / "ops/deploy/build/targets.json").read_bytes())["variable"]["inventory"]["default"]["targets"]
    roles = qualification_roles(os.environ if environment is None else environment)
    require(set(selected["artifacts"]) == set(roles), "PACKAGING_BINARY_ROLES")
    role_specs = []
    for role in roles:
        outputs = inventory(source, role)
        dockerfile = RECOVERY_DOCKERFILE if role == RECOVERY_ROLE else target_inventory[role]["dockerfile"]
        expected_recipe = RECOVERY_DOCKERFILE if role == RECOVERY_ROLE else harness_inventory[role]["dockerfile"]
        require(outputs == inventory(harness, role) and dockerfile == expected_recipe, "HARNESS_TARGET_SEAM_MISMATCH")
        # Only these closed packaging recipes come from the trusted harness.
        require(dockerfile in ("services/IAMRusty/Dockerfile", "services/OAuthConnect/Dockerfile",
                                "ops/deploy/build/Dockerfile.ext-authz", RECOVERY_DOCKERFILE), "PACKAGING_DOCKERFILE")
        role_specs.append((role, outputs, dockerfile))
    role_attempts = selected.get("role_attempts") or {}
    with ThreadPoolExecutor(max_workers=len(role_specs) or 1) as pool:
        manifests = dict(zip(
            (role for role, _, _ in role_specs),
            pool.map(
                lambda spec: unpack(
                    acquired / (spec[0] + ".tar.gz"),
                    context / (spec[0] + "-verified"),
                    {**base, "run_attempt": role_attempts.get(spec[0], selected["run_attempt"]), "role": spec[0]},
                    spec[1],
                ),
                role_specs,
            ),
        ))
    for role, outputs, dockerfile in role_specs:
        directory = context / (role + "-verified")
        manifest = manifests[role]
        binaries = release
        if role == RECOVERY_ROLE:
            binaries = release / "recovery"
            binaries.mkdir()
        for name in outputs.values():
            dest = binaries / name
            require(not dest.exists(), "DUPLICATE_DELIVERY_BINARY")
            try:
                os.link(directory / name, dest)
            except OSError:
                shutil.copyfile(directory / name, dest)
            dest.chmod(0o755)
        target = context / dockerfile
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(harness / dockerfile, target)
        records[role] = {"manifest": manifest, "dockerfile": dockerfile,
                         "dockerfile_sha256": sha(target), "artifact": selected["artifacts"][role]}
    records[RECOVERY_ROLE]["web"] = unpack_web(acquired / "web.zip", release / "recovery", selected)
    shutil.copyfile(source / entrypoint, context / entrypoint)
    shutil.copyfile(harness / "ops/tests/k6/ci/Dockerfile.artifacts", context / "Dockerfile.artifacts")
    (context / ".dockerignore").write_text("**\n!release/\n!release/**\n!services/\n!services/IAMRusty/\n"
                                          "!services/IAMRusty/docker-entrypoint.sh\n", encoding="utf-8")
    for name, value in (("source-revision", target_sha), ("sdk-revision", sdk_sha), ("delivery-profile", "images")):
        (release / name).write_text(value + "\n", encoding="ascii")
    return {"schema": "aiforall.k6-images/v1", "harness_sha": harness_sha, "target_sha": target_sha,
            "sdk_sha": sdk_sha, "producer_run_id": selected["run_id"],
            "producer_attempt": selected["run_attempt"], "cargo_profile": "dev", "instrumentation": "none",
            "entrypoint_sha256": sha(context / entrypoint), "roles": records}


class Packager:
    def __init__(self, output):
        self.output = Path(output)
        self._lock = threading.Lock()
        self.known_images = set(command(["docker", "image", "ls", "--no-trunc", "--quiet"]).splitlines())
        self.owned_containers = set()
        self.removed = []
        self.registry = ROOT / ".tmp" / ("docker-resources-" + datetime.now(timezone.utc).strftime("%Y%m%d") + ".log")
        self.registry.parent.mkdir(exist_ok=True)

    def _guard(self):
        return getattr(self, "_lock", None) or nullcontext()

    def record(self, event, kind, identity, safe, **facts):
        require(re.fullmatch(r"(?:sha256:)?[a-f0-9]{64}", identity), "DOCKER_RECEIPT_ID")
        record = dict(timestamp=datetime.now(timezone.utc).isoformat(), event=event, kind=kind, id=identity,
                      safe_to_delete=safe, owner="k6-ci-packaging", run_id=os.environ["GITHUB_RUN_ID"],
                      run_attempt=os.environ["GITHUB_RUN_ATTEMPT"], **facts)
        with self._guard():
            with self.registry.open("a", encoding="utf-8") as stream:
                stream.write(json.dumps(record, sort_keys=True) + "\n")

    def observe_images(self):
        with self._guard():
            current = set(command(["docker", "image", "ls", "--no-trunc", "--quiet"]).splitlines())
            new_ids = sorted(current - self.known_images)
            self.known_images = current
        for identity in new_ids:
            self.record("created", "image", identity, "no", reason="active_delivery_or_runtime_base")

    def build(self, context, dockerfile, tag, args):
        iid = self.output / (tag.rsplit(":", 1)[-1] + "-" + tag.split("/", 1)[-1].split(":", 1)[0] + ".iid")
        argv = ["docker", "build", "--platform", "linux/amd64", "--iidfile", str(iid), "--tag", tag,
                "--file", str(Path(context) / dockerfile)]
        for name, value in args.items():
            argv += ["--build-arg", name + "=" + value]
        try:
            # Public closed build context, no secret inputs; retain Docker build
            # diagnostics in job logs, never in campaign result artifacts.
            result = subprocess.run([*argv, str(context)], timeout=900)
            require(result.returncode == 0, "IMAGE_PACKAGING_FAILED")
        finally:
            self.observe_images()
        identity = iid.read_text(encoding="ascii").strip()
        require(re.fullmatch(r"sha256:[a-f0-9]{64}", identity), "IMAGE_RECEIPT_MISSING")
        return identity

    def abi(self, image, paths):
        identity = command(["docker", "create", "--read-only", "--network", "none", "--cap-drop", "ALL",
                            "--security-opt", "no-new-privileges",
                            "--label", "aiforall.dev/k6-packaging-run=" + os.environ["GITHUB_RUN_ID"],
                            "--label", "aiforall.dev/k6-packaging-attempt=" + os.environ["GITHUB_RUN_ATTEMPT"],
                            "--entrypoint", "/bin/sh", image,
                            "-ec", 'for binary do ldd -v "$binary"; done', "abi-check", *paths])
        self.record("created", "container", identity, "no", purpose="networkless_ELF_resolution")
        with self._guard():
            self.owned_containers.add(identity)
        try:
            output = command(["docker", "start", "--attach", identity])
            require(not re.search(r"not found|undefined symbol", output, flags=re.I), "RUNTIME_ABI_UNRESOLVED")
            state = strict_json(command(["docker", "inspect", "--format", "{{json .State}}", identity]))
            require(not state["Running"] and state["ExitCode"] == 0, "RUNTIME_ABI_FAILED")
            return {"paths": paths, "resolution": "PASS", "ldd_sha256": hashlib_text(output)}
        finally:
            self.retire(identity)

    def retire(self, identity):
        with self._guard():
            require(identity in self.owned_containers, "FOREIGN_CONTAINER")
        state = strict_json(command(["docker", "inspect", "--format", "{{json .State}}", identity]))
        if state["Running"]:
            command(["docker", "stop", "--time", "10", identity])
        state = strict_json(command(["docker", "inspect", "--format", "{{json .State}}", identity]))
        require(not state["Running"], "PACKAGING_CONTAINER_RUNNING")
        self.record("stopped", "container", identity, "no")
        # Networkless, stateless probe owned by this run; remove only that ID.
        self.record("reclassified", "container", identity, "yes", reason="owned_stateless_probe_stopped")
        command(["docker", "rm", identity])
        self.record("removed", "container", identity, "yes")
        with self._guard():
            self.owned_containers.remove(identity)
            self.removed.append(identity)


def hashlib_text(text):
    import hashlib
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def save_images(tags, path):
    gzip_bin = shutil.which("gzip")
    with path.open("xb") as target:
        process = subprocess.Popen(["docker", "image", "save", *tags], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        compressor = None
        try:
            if gzip_bin:
                compressor = subprocess.Popen([gzip_bin, "-1", "-n"], stdin=process.stdout, stdout=target, stderr=subprocess.DEVNULL)
                process.stdout.close()
                require(compressor.wait(timeout=120) == 0 and process.wait(timeout=120) == 0, "IMAGE_EXPORT_FAILED")
            else:
                with gzip.GzipFile(fileobj=target, mode="wb", compresslevel=1, mtime=0) as compressed:
                    shutil.copyfileobj(process.stdout, compressed, 1024 * 1024)
                require(process.wait(timeout=120) == 0, "IMAGE_EXPORT_FAILED")
        finally:
            if not process.stdout.closed:
                process.stdout.close()
            for child in (compressor, process):
                if child is not None and child.poll() is None:
                    child.terminate()
                    child.wait(timeout=10)


def package(acquired, source, output, *, local_daemon=False):
    output = Path(output)
    require(output.is_absolute() and not output.exists(), "PACKAGING_OUTPUT_EXISTS")
    output.mkdir(mode=0o700)
    context = output / "context"
    provenance = prepare(acquired, source, context)
    lock = runtime_lock()
    provenance["runtime"] = lock["runtime"]
    suffix = "k6-" + os.environ["GITHUB_RUN_ID"] + "-" + os.environ["GITHUB_RUN_ATTEMPT"]
    require(re.fullmatch(r"k6-[1-9][0-9]*-[1-9][0-9]*", suffix), "PACKAGE_RUN_ID")
    packager = Packager(output)
    try:
        artifact_image = "local/k6-artifacts:" + suffix
        packager.build(context, "Dockerfile.artifacts", artifact_image, {"RUNTIME_IMAGE": lock["runtime"]})

        def build_and_verify(role, record):
            tag = "local/k6-" + role + ":" + suffix
            identity = packager.build(context, record["dockerfile"], tag,
                                      {"BUILD_IMAGE": artifact_image, "RUNTIME_IMAGE": lock["runtime"],
                                       "RUNTIME_OPENSSL_PACKAGE": lock["openssl_package"],
                                       "SOURCE_REVISION": provenance["target_sha"], "SDK_REVISION": provenance["sdk_sha"]})
            abi_receipt = packager.abi(tag, runtime_paths(role))
            return role, tag, identity, abi_receipt

        tags = []
        with ThreadPoolExecutor(max_workers=max(1, len(provenance["roles"]))) as pool:
            futures = [pool.submit(build_and_verify, role, record)
                       for role, record in provenance["roles"].items()]
            results = {role: (tag, identity, abi_receipt)
                       for role, tag, identity, abi_receipt in (f.result() for f in futures)}
        for role, record in provenance["roles"].items():
            tag, identity, abi_receipt = results[role]
            record.update(image_id=identity, tag=tag, abi=abi_receipt)
            tags.append(tag)
        if local_daemon:
            provenance["archive_mode"] = "local_daemon"
            provenance["archive_sha256"] = None
        else:
            archive = output / "images.tar.gz"
            save_images(tags, archive)
            provenance["archive_sha256"] = sha(archive)
        provenance["qualification"] = "PACKAGING_AND_ABI_ONLY_NOT_E2E"
    except Refused as error:
        provenance["failure"] = str(error)
        raise
    finally:
        for identity in list(packager.owned_containers):
            packager.retire(identity)
        require(not packager.owned_containers, "PACKAGING_CLEANUP_INCOMPLETE")
        provenance["cleanup"] = {"owned_running": 0, "removed_probes": packager.removed,
                                 "images": "retained_on_disposable_host_and_exported_on_success"}
        if packager.registry.exists():
            shutil.copyfile(packager.registry, output / "docker-resources.jsonl")
        (output / "provenance.json").write_text(json.dumps(provenance, sort_keys=True), encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--acquired", type=Path, required=True)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--local-daemon", action="store_true",
                        help="Keep verified images in the local Docker daemon without writing images.tar.gz")
    args = parser.parse_args()
    try:
        package(args.acquired, args.source, args.output, local_daemon=args.local_daemon)
    except Refused as error:
        raise SystemExit("Verified image packaging failed: " + str(error)) from None
    except Exception:
        raise SystemExit("Verified image packaging failed; no compilation fallback") from None
    print("Verified images exported and ELF dependencies resolved; not an E2E verdict")


if __name__ == "__main__":
    main()
