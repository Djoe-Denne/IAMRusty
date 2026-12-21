# Isolated service images and offline admission

STORY-040.04 E1 / STORY-040 E5, with the no-exec constraint from
STORY-040.06 E1/E3. This is an unsigned build definition and a synthetic
policy fixture. ADR 0511 remains proposed. No release, installed policy,
production settings or cluster access are implied.

## Offline checks

From the repository root, using the Python standard library:

```text
python -B -m unittest discover -s ops/tests -p test_production_images.py
python -B ops/deploy/production-images/admission.py
```

The second command prints workload security projections with `image: null`.
They omit Kubernetes resource envelopes, volume sources, credentials,
namespace and capacity settings. The tests inspect Bake JSON and Dockerfile
stages directly. Building, inspecting layers and proving runtime behavior
require separate authorization.

## Build boundary

Select [bake.json](../../ops/deploy/production-images/bake.json) alone,
with an approved, clean repository-root source export including the exact SDK
gitlink. Keep the existing `Dockerfile.build.dockerignore` filter in effect.
The [Bake groups](https://docs.docker.com/build/bake/reference/) are
`production-apps` and `production-migrations`. Both require explicit selection.
All outputs are Linux amd64, cache-only, without tags or a registry destination.
The developer, Kind and CI recipes retain their existing defaults.

- `production-artifacts` reuses `Dockerfile.build` with `workspace`, `release`
  and the existing controller feature. The [named context](https://docs.docker.com/build/bake/contexts/)
  replaces an empty `build-artifacts` stage. A missing producer leaves no
  executable to copy. Only the exact binary from the
  [inventory](../../ops/deploy/build/targets.json) enters each Rust image.
- Web uses the independent `runtime/web` compiler steps, including the Vite
  import-boundary input. Its executable and `dist` are the only Web outputs
  copied. Telegraph and the monolith also package communication resources.
  Supply service configuration through read-only mounts. Bundle public,
  internal and OpenBao trust **before** mounting `/app/trust/ca-bundle.crt`.
- Preserve UID/GID 1000, or 65534 for ext-authz and the monolith. Run the five
  dedicated migration images as separate Jobs with their own scoped database
  access. Each runs `/app/migration up` once per attempt. Require successful
  completion for every affected store before starting its application.
- The [ADR 0008](../adr/0008-apparatus-p4-k8s-isolation-outside-manifesto.md)
  P4 controller calls an external Cosign process during reconciliation. Its
  existing verification stays intact. The no-exec service profile excludes it.

### Input pins

On 2026-12-21 the [upstream supported list](https://github.com/GoogleContainerTools/distroless#what-images-are-available)
listed `cc-debian13:nonroot` and had retired Debian 12 builds. The
[CC runtime](https://github.com/GoogleContainerTools/distroless/blob/main/cc/README.md)
includes the [glibc, libssl and CA base](https://github.com/GoogleContainerTools/distroless/blob/main/base/README.md).
The [nonroot OCI index](https://gcr.io/v2/distroless/cc-debian13/manifests/sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd)
selects the [pinned amd64 manifest](https://gcr.io/v2/distroless/cc-debian13/manifests/sha256:c1d567fe26771fdc8e105374fd74518b8c0b0835854e50002155f8bf0c5b3136).
Review the raw SHA-256, platform, config and non-debug origin on each update.
The base defaults to UID 65532; the final stages explicitly preserve the
existing mount owners.

Builder references use official metadata for
[Rust](https://hub.docker.com/v2/namespaces/library/repositories/rust/tags/1.94-slim-bookworm),
[Debian](https://hub.docker.com/v2/namespaces/library/repositories/debian/tags/bookworm-slim),
[Node](https://hub.docker.com/v2/namespaces/library/repositories/node/tags/26.13.1-bookworm-slim)
and the [Dockerfile frontend](https://hub.docker.com/v2/namespaces/docker/repositories/dockerfile/tags/1).
Review [image overrides](https://docs.docker.com/build/concepts/context/#example-pin-or-override-images)
and [frontend selection](https://docs.docker.com/build/buildkit/frontend/) together.
These pins leave upstream package downloads and build reproducibility to
separate qualification.

## Admission and readiness

[admission.json](../../ops/deploy/production-images/admission.json) leaves
`releaseAuthority` unset. `matches_fixture` accepts only `.invalid` synthetic
inputs. It checks an exact, single-container projection with explicit
[security contexts](https://kubernetes.io/docs/tasks/configure-pod-container/security-context/),
read-only mounts, no automatic service-account token, no extra containers,
no command overrides, hooks or exec probes. Supply the issuer, certificate
identity and repository independently of the workload. Signature, chain,
log inclusion, SBOM and provenance results must all bind to the same digest.
All verifier results here are simulated. A future trusted
[Cosign verifier](https://docs.sigstore.dev/cosign/verifying/verify/) must
establish these claims independently and fail closed on missing evidence.

The Web process exposes its existing `/_web/health` check. Sentinel has no
HTTP listener. For TLS listeners, the fixture requires a
[Pod readiness gate](https://kubernetes.io/docs/concepts/workloads/pods/pod-lifecycle/#pod-readiness-gate):
probe the individual Pod IP with the service DNS name, trusted CA, required
client identity, expected path and status. Keep redirects disabled. Kubelet
[HTTPS probes skip certificate verification](https://kubernetes.io/docs/concepts/workloads/pods/probes/#http-probes).
The gate defaults closed; this fixture installs no condition writer.
`GET /check` on the [POST-only ext-authz route](../../workers/ext-authz/src/check.rs)
expects [Axum's 405](https://docs.rs/axum/0.8.9/axum/routing/method_routing/struct.MethodRouter.html#method.new)
as listener evidence only. Browser mode also pins the gateway client.
Preserve this restriction when qualifying the independent check.

## Release blockers

The offline checks on 2026-12-21 passed all 12 policy and packaging tests.
The native Lazaret test first reproduced a rewrite of a matching provisioned
trust anchor. After the correction, all 14 identity tests passed, including
checks that initial provisioning and rotation on writable paths still work.
These checks do not exercise a built image or a cluster admission controller.

Qualify actual linked libraries, image contents, startup, migrations,
read-only mounts, TLS rotation and readiness on an authorized isolated target.
Pre-provision the Lazaret issuer pair and the server certificate and key
on read-only mounts. The identity CA and client trust anchor share the
same certificate path, including in the monolith. `write_trust_anchor`
leaves an exact PEM match untouched. An absent or different anchor still
requires a write and must fail on an immutable mount. Verify actual startup
and monolith listener isolation independently.

Registry, signing authority, verification engine, policy rollout, dependency
gates (`cargo-deny` and `cargo-vet`), network and capacity settings, external
health evidence and backend k6 qualification remain separate gates.
Transport, Redis ACLs, KMS unseal, WORM and detection evidence are outside
this image contract.
