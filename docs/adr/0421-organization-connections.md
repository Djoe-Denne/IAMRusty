# ADR-0421 — Let Hive authorize administration and IAM commit sign-in policy

- Status: **Proposed**. Implementation: **Unimplemented**.
- Date: 2026-12-12. Supersedes: none.
- Scope: [STORY-024.02](<../../obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-024.02 - Manage-organization-connections-and-explicit-account-links.md>) E1–E3.
- [Observable contract](../contracts/organization-connections.md)

## Context

An administrator must be able to test a replacement without disturbing the
working connection and stop new sign-ins while a browser is away at a provider.
The [boot registry](0411-idp-provider-slug-registry-fail-closed.md) establishes
which authorities are trusted, not which organization currently offers them.
At `9f5b7ce7`, [OAuthConnect](../../services/OAuthConnect/setup/src/mixed.rs)
builds clients at startup and [IAM's browser adapter](../../services/IAMRusty/http/src/browser_session/provider.rs)
starts GitHub, not an organization connection. Neither is a policy writer.

## Proposed decision

1. **Hive authorizes; IAM records.** Hive checks the exact principal's authority
   over the organization on each administrative operation. A typed, synchronous
   port calls IAM. IAM owns immutable connection identities, candidate tests,
   revisions, active policy and audit receipts. It serializes policy changes
   with browser admission, link confirmation and session issuance on its writer.
   No shared database, queue-based activation or remote call inside a transaction.
2. **Separate deployment from admission.** Operators provision immutable trust
   registrations. Administrators name, test and enable approved configurations
   for their organization. An admission generation invalidates obsolete attempts
   across replicas without reloading provider clients. Rollback never restores
   consumed proofs or changes the owner of an identity.
3. **Authenticate, associate and authorize separately.** Keep OAuthConnect v2
   for direct OIDC and the proposed [LDAP/SAML bridge](0419-enterprise-sign-in-bridge.md).
   IAM alone confirms links to a platform principal. Apply the approved
   [enterprise login exception](0413-oauthconnect-multi-instances-profils.md#enterprise-login-exception--2026-12-12);
   it does not permit email matching. Under [ADR-0420](0420-enterprise-provisioning-authority.md),
   provisioning remains independent. Hive enforces organization blocks regardless
   of sign-in method. Suspending sign-in is not a directory withdrawal.

## Trade-offs and approval

A Hive-only flag checked before an IAM write leaves a race; a bridge-only flag
misses direct OIDC. Restart-only administration cannot fence in-flight work.
The IAM writer adds storage, contention and a fail-closed dependency, but one
commit orders activation against finalization. Disable the feature at ingress
and suspend its policies to withdraw it; preserve links, history and tombstones.

The product owner confirmed two boundaries on 2026-12-12:

- Existing organization administrators manage operator-approved registrations
  for their own organization. They cannot establish new network trust.
- An opaque, revocable organization-issued sign-in reference lets its holder
  see enabled connection labels before authentication. It is not a membership
  credential and exposes no global organization search.

On 2026-12-13 the product owner selected immediate revocation for the first
LDAP sign-in slice. Hive authorizes reference administration and IAM rejects
in-flight attempts whose reference or admission generation was invalidated
before session issuance. See the [approved S01 admission lifecycle](../contracts/organization-connections.md#approved-s01-admission-lifecycle).
The rest of this ADR remains Proposed.

The proposed boundary also specifies separate Test and Signup callbacks and
concurrent enterprise attempts. It neither ratifies the other browser/bridge
proposals nor introduces organization-managed sessions, provider MFA credit,
provisioning wire formats or global logout.
