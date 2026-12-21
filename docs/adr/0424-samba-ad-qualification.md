# 0424 — Qualify directory and integrated sign-in with Samba AD

Status: Proposed · 2026-12-21

## Context

The owner selected an isolated Samba AD domain as the Active Directory
target for STORY-025, STORY-028 and STORY-029. A Microsoft tenant and a
managed Windows device are outside this acceptance boundary. The deployed
test must still distinguish an existing work session from an automatic
redirect by a synthetic identity provider.

## Decision proposed

Keep the existing [bridge boundary](0419-enterprise-sign-in-bridge.md).
Select the Samba profile explicitly in the operator's AD registration.
Use verified LDAPS to a single controller. Bind the read-only search account
and selected user by `<GUID=…>`. Check the exact configured domain and
selected account in Who Am I, then check the authenticated **user** SID on
the same connection. Repeat the scoped, enabled-user lookup as the original
reader. Any ambiguity, failure or changed identity ends the attempt.

This is a vendor-specific contract. Samba 4.19.5
[returns a domain and account](https://github.com/samba-team/samba/blob/samba-4.19.5/source4/ldap_server/ldap_extended.c#L156-L198)
and [echoes the exact request OID](https://github.com/samba-team/samba/blob/samba-4.19.5/source4/ldap_server/ldap_extended.c#L227)
in `responseName`. Require this form only in the Samba profile. The original
profile requires the field to be absent as specified in
[RFC 4532](https://www.rfc-editor.org/rfc/rfc4532#section-2).
Its [RootDSE implementation](https://github.com/samba-team/samba/blob/samba-4.19.5/source4/dsdb/samdb/ldb_modules/rootdse.c)
emits the session token's SIDs in order, with
[the primary user at index zero](https://github.com/samba-team/samba/blob/samba-4.19.5/libcli/security/security_token.h#L31).
LDAP itself gives no ordering guarantee for a set of values. Require this
specific server behavior and a direct connection preserving the wire order.
Never search the set for a match: later values can represent groups or SID
history. Requalify server and client upgrades before enabling them. A
controller behind an attribute-transforming intermediary is unsupported.
Without an explicit Samba domain the existing braced GUID bind and
SID-valued Who Am I remain mandatory. Never negotiate between profiles.

Provisioning retains its independent reader, immutable GUID keys, primary
and direct membership checks and independently sealed projection under
[ADR 0420](0420-enterprise-provisioning-authority.md). Only the fixture
operator changes source data. The product reads complete generations.

For integrated sign-in, a managed test browser has a private domain ticket
before entering oodhive. The provider verifies Kerberos for its own HTTP
service and issues ordinary OIDC evidence. The gateway and IAM continue to
require the [browser proof](0417-browser-only-platform-user-access.md),
explicit linking, local factors and current authorization. No workstation
identity header, ticket or directory password becomes an oodhive credential.

## Consequences

The disposable AD shard needs a domain controller, a KDC and a provider
that supports integrated authentication. These are test dependencies.
Keep an independent OpenLDAP control and scripted negative cases. A
successful run qualifies the recorded Samba and browser combination only.
Microsoft AD DS, Windows device enrollment and Entra SSO require their own
interoperability evidence.
