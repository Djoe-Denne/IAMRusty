# ADR 0419: Translate enterprise sign-in to OIDC in WorkConnect

- Status: Proposed
- Implementation at the study revision: Unimplemented
- Date: 2026-12-12
- Scope: [STORY-024.01](../../obsidian/AI%20FOR%20ALL/projects/aiforall/product-backlog/tasks/story-024.01%20-%20Decide-the-enterprise-sign-in-boundary-owned-by-oodhive.md), E1 and E2
- Supersedes: none

## Context and evidence (E1)

The baseline is `7f04f28d4eb9f01133df74cca8823631550898c0`. An organization
needs a way to verify a connection without replacing a working one, to stop new
sign-ins for that connection alone, and to separate administration, identity
and access. A successful provider interaction proves none of the last two
decisions by itself.

**Observed in source, not a deployed result:**

- IAM owns the browser transaction. `OAuthUseCaseImpl::prepare_linked_login`
  in `services/IAMRusty/application/src/usecase/oauth.rs` goes through
  `OAuthService::process_callback` and checks a platform identity. The
  `b05_unlinked_github_does_not_sign_in_by_matching_email` and
  `refuses_conflicting_link` tests under `services/IAMRusty/tests/support`
  are precedents, not enterprise provider evidence. A platform account link
  does not create an organization-managed principal.
- OAuthConnect composes a boot catalogue in `setup/src/mixed.rs` and exposes
  the v2 operations through `http/src/lib.rs`. Its `infra/src/oidc.rs` and
  `infra/src/oidc/protocol.rs` already implement the relying party, including
  metadata validation, code exchange, nonce and signing-key checks. Use this
  path directly for an enterprise OIDC issuer. The `oidc_authentication` tests
  exercise a simulated peer. They do not prove compatibility with Dex.
- The browser path is narrower than the provider client. At this revision
  `services/IAMRusty/http/src/browser_session/provider.rs` starts `"github"`
  explicitly, `application/src/usecase/browser_session.rs` checks that exact
  provider on return, and `ops/tests/k6/ci/config/envoy.yaml` admits the
  corresponding GitHub callback. A new OIDC registration alone cannot
  establish a platform browser session. Bind a distinct enterprise operation
  to the selected organization and provider in STORY-024.02. Do not repurpose
  the GitHub identity namespace or count its existing Chromium case as proof.
- Neither a configured OIDC client nor IAM's callback implements an LDAP
  directory bind or a SAML service provider. Directory authentication needs
  a stable directory ID after a successful bind. SAML needs a correlated,
  signed, time-limited assertion with a persistent subject. Neither path can
  substitute an email address, login name or group for that identifier.
- [ADR 0305](0305-account-identity-trust-domain.md) assigns accounts and
  explicit links to IAM and memberships to Hive. [ADR 0314](0314-principal-authority-through-openfga.md)
  preserves issuer and subject through authorization. Admin test/activate,
  revoke and organization selection still need STORY-024.02. An immutable
  deployment catalogue is not that workflow. Group mapping and directory
  reconciliation belong to STORY-029–031.

## Options and consequences (E2)

**A. Direct adapters.** Each adapter would expose an oodhive authentication
contract. OIDC stays unchanged. LDAP needs an interactive form and SAML needs
an assertion consumer, neither of which fits the two existing profile types
in [ADR 0413](0413-oauthconnect-multi-instances-profils.md). This option
avoids a new issuer, a code exchange and issuer key rotation. It needs
protocol-specific integration, lifecycle tests and upgrades at the IAM
boundary. Co-locating adapters shares the cost and failure domain of XML
processing and directory waits; separate services can isolate those costs
but multiply deployment and upgrade work.

**B. WorkConnect, an oodhive-operated RustyCog bridge.** Keep one OIDC
relying party. Limit LDAP credentials and SAML parsing to the bridge. Its
own key signs short-lived identity evidence for OAuthConnect only. This
adds discovery, key distribution, client authentication, a shared one-use
transaction store and a network round trip. It needs its own monitoring,
rotation, migrations and upgrade qualification. A bridge outage affects
both translated protocols; a native enterprise OIDC login does not route
through it. Separate connection budgets limit contention but a shared
process, database or upstream boot dependency can still fail together.
Embedding in the monolith also shares the process failure domain.

Both options require maintained protocol libraries and real-peer tests.
Use [ldap3](https://docs.rs/ldap3/latest/ldap3/) with TLS,
[saml-rs](https://docs.rs/saml-rs/0.8.0/saml_rs/) with its typed SP and
recommended validation policy, and the workspace
[openidconnect](https://docs.rs/openidconnect/latest/openidconnect/) for
message and signature operations. The latter is not a complete issuer.
Qualify updates against the same peers on Windows and Linux; review changes
to XML signature coverage, TLS providers, metadata and key formats. No
additional third-party identity server is required in production.

## Proposed decision

Choose **B** for the requested service. Pay the additional issuer cost once
to avoid teaching IAM each protocol. Reuse the
[OIDC profile](../contracts/oauthconnect-multi-instances.md) for both the
bridge and direct enterprise OIDC. Keep account proof, linking, second
factor and platform sessions in IAM, including [browser admission](0417-browser-only-platform-user-access.md).
The [service contract](../contracts/work-connect.md) defines the limits of
the initial delivery. A bridge ID token is never a platform credential.

## Open decisions and qualification

The organization administration API, live configuration changes, adoption
of organization-managed trust domains, production key custody and rollover
windows require separate agreement. Microsoft AD DS, managed Windows SSO
and privileged Samba are outside the ordinary fixture run.

No latency, CPU, peak memory, availability or cost results were measured
at the study revision. A design comparison is not a benchmark. For a
matched comparison use the same commit, image digests, synthetic directory,
browser, host allocation, concurrency and request mix; run OpenLDAP and
SimpleSAMLphp independently and against the same directory, with Dex as
the direct OIDC control. Record cold startup separately from steady-state
latency, resource use and failures with one provider unavailable. No
equivalent runnable A exists at the baseline. Retain that gap rather than
attributing a simulated result to A or extrapolating from B.

## Implementation evidence after the study

The [service](../../services/WorkConnect/README.md) implements option B.
The [native protocol suite](../../services/WorkConnect/tests/protocols.rs)
ran on Windows against the SDK at `ac75533b` on the implementation branch
based on `4248bf9c`. Both cases passed. The first uses the real OAuthConnect
OIDC **client**, a TLS WorkConnect listener, PostgreSQL, OpenLDAP and a
SimpleSAMLphp IdP. It checks expiry, a second browser submission, concurrent
code redemption and distinct subjects. The second uses Dex for discovery,
key loading and authorization URL construction only. Image references and
digests are in the [fixture sources](../../services/WorkConnect/tests/fixtures).
The LDAP account and the static SAML identity are synthetic and independent.

The [Chromium pilot](../../ops/tests/k6/scenarios/pilots/work-connect.js)
has not run. Neither it nor the native client exercise IAM's browser
operation, real account linking, a shared directory behind the IdP, or
effective permissions. Gateway deployment, provider rotation, live rename,
administrative isolation and the matched load comparison remain unverified.
