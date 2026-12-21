# k6 E2E scenarios

For a standard API scenario, add a script and one entry in `catalog.json`. Use
`scenarioContract(id)` from `../lib/case-contract.js` (adjust the import to your
script's directory). The entry describes named checks and their roles, the
total HTTP requests, and the bounded runner timeout. The script defines the
actual assertions. Set one VU and one iteration, keep the `group` system tag,
use the contract's thresholds, and export its summary. Use `start()` and
`finish()` around the scenario body and `check()` in the body, setup or
teardown. The campaign runs every registered case in catalogue order.

Use real test APIs for fixtures. Record run-scoped ownership before or as each
write occurs. In normal runs, teardown removes owned data and checks the
result. If setup fails after a write, compensate before rethrowing; k6 does
not run teardown in that case. When compensation is not possible, run only
where the environment owner can dispose of the resulting isolated state.

## Run a scenario directly

On a prepared, authorized, isolated target, set `K6_ORIGIN`, `K6_RUN_ID` and
`K6_CAMPAIGN_FILE` from the current target's receipt. Set `K6_SUMMARY_PATH` to a
fresh private path. Configure trust for the preparation's test CA in the
platform or runner, without skipping TLS validation. The health scenario
uses the same code as CI:

```sh
k6 run --no-usage-report ops/tests/k6/scenarios/smoke/iam-health.js
```

The command does not start, prepare, or dispose of the lab. A direct scenario
result is not the full infrastructure and correlation verdict. Running a SAN
stimulus directly does not rotate or restore a certificate.

## Run the whole catalogue

An authorized repository writer can comment `/k6-e2e` on an internal PR.
The [hosted campaign](../ci/README.md#run-the-complete-campaign-on-a-pr) uses the
current PR merge's saved builds or fails before running the suite. It is
separate from automatic `master` E2E, Pages, and the ordinary PR checks.

The historical IAM stateless and provider-link pilots are not catalogue
entries. They require their own prepared targets and are not qualified by
this campaign. Do not discover them by globbing the scenario directory.
See the [scenario registration contract](../../../../docs/contracts/k6-scenario-registration.md).

### WorkConnect protocol pilot

`work-connect-browser` runs `pilots/work-connect.js` as a test relying
party in a separate Chromium container. The hosted parent provisions the
target. A direct Linux/WSL run requires an already provisioned isolated
target. Never point it at user accounts. Use a disposable endpoint
with verified TLS on `https://127.0.0.1:<port>`, the `northwind` and
`northwindsso` test connections, the synthetic `alex` LDAP entry and the
static SimpleSAMLphp fixture from `services/WorkConnect/tests/fixtures`.
Register the same-origin, inert, non-logging `/fixture/<slug>/callback`
page for each test client. Keep these registrations out of real deployments.

Set the normal run ID, origin, private summary path and campaign receipt.
The receipt has `version: 1`, `profile: work-connect-disposable`, `run_id`
and `origin`. `WORK_CONNECT_FIXTURE_FILE` points to a separate private
JSON file with the same `run_id`, synthetic `password` and client secrets
under their slugs. Use the pinned Chromium executable and set
`K6_EXPECTED_BROWSER_VERSION` to its pinned version. Run
`k6 run ops/tests/k6/scenarios/pilots/work-connect.js`.
Discard private files and the disposable target after the run. Never archive
inputs, traces or browser URLs. The checks cover cancellation, LDAP and
SAML return, discovery, signed evidence and subject separation. The
platform journey runs separately in `auth-work-ldap`.

For the [hosted LDAP journey](../ci/README.md#ldap-saml-and-native-oidc-session-qualification),
keep `auth-work-organizations` and the pilot in catalogue order. The parent
uses the run's actual organizations, directory and compiled Web bundle.
The browser must complete the candidate Test, explicit Link and TOTP setup
before the sign-in under test. Never supply a session, association, factor
or permission in the fixture. All organizations and accounts belong to the
disposable campaign and are discarded with it.

The [AD protocol and automatic OIDC case](../ci/README.md#parallel-kind-matrix-and-non-mutating-shard-aggregation)
uses its own isolated directory and browser. It provides synthetic controls
for an eligible AD response and a provider return without a password prompt.
Keep real Microsoft qualification separate. The [custody case](../ci/README.md#organization-protection-and-recovery)
requires both independent owners and a disposable key operator. These
scenarios depend on their hosted lifecycles; do not point them at a shared
directory, tenant or key service.
