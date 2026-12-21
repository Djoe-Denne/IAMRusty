# Organization provisioning over SCIM 2.0

STORY-029 E1–4, STORY-029.03 E1–2 and the SCIM input of STORY-031.01.
See the [authority contract](enterprise-provisioning.md) and
[ADR 0422](../adr/0422-scim-directory-pushes.md).

## Service-provider profile

The private HTTPS base is `/work-connect/scim/v2`. Each provisioner uses
its own random workload token, delivered out of band and stored at a
dedicated secret mount. A token selects one exact organization, population,
source, scope fingerprint, epoch and configuration revision. The serving
registration must match the writer's enabled SCIM binding on **every**
request. No bearer belonging to a platform user, sign-in client secret,
cookie, actor header, payload or URL can select the organization. Keep this
path outside the public browser gateway. Revoke a workload by disabling its
binding or removing its registration across all replicas.

The private HTTP adapter accepts at most **65,536 bytes** per mutation,
including JSON whitespace. A larger body is invalid and must leave the
resource and its version unchanged. Split large group updates into bounded
operations using each preceding result's version. The browser gateway's
16 KiB default does not apply to this private endpoint.

- Use `application/scim+json`. POST `Users` or `Groups` with the corresponding
  core schema. The provider assigns a random, immutable UUID. `userName` is
  a non-empty, case-insensitive ASCII login within that tenant. A group
  requires `displayName`. Optional `externalId` and user `displayName` are
  descriptive. Explicit `active: false` records a withdrawal. The provider
  accepts only direct group members identified by the returned user IDs.
- GET an individual resource to learn its current version. PUT replaces a
  resource, PATCH updates selected attributes, DELETE removes it. Group
  membership supports full replacement, addition and filtered removal by
  `members[value eq "<uuid>"]`. PATCH validates each intermediate value,
  including case-insensitive login uniqueness, even when a later operation
  overwrites it. A failed operation leaves the resource, ETag, publication
  and idempotency journal unchanged.
  Nested groups, password attributes, cross-population references, ambiguous
  operations, unsupported extensions and unbounded bulk requests are refused.
- Send a fresh UUID `Idempotency-Key` for every logical write. Repeat the
  same request and key after an uncertain response. Conflicting reuse returns
  `409`. PUT, PATCH and DELETE also require the exact ETag from a current GET.
  A stale precondition returns `412`; refetch and reconcile before issuing a
  new command. Clients that cannot supply these preconditions are unsupported.
  A prior success can be acknowledged without republishing it. Old operations
  cannot recreate deleted resources or roll back newer group changes.
- A read or push cannot sign anyone in, establish account ownership or grant
  rights. `active: true` cannot clear a block. Administrative recovery still
  follows ADR 0420. Operational errors contain no credentials, request data
  or identity information from other organizations.

References: [RFC 7643, identifiers and schema](https://www.rfc-editor.org/rfc/rfc7643.html#section-3.1)
and [RFC 7644, protocol](https://www.rfc-editor.org/rfc/rfc7644.html#section-3).

**Backend k6 E2E: required** for both technical examples. Use an independently
authenticated provisioning client against the deployed private route, two
authorized populations and a real writer. Check create, rename, membership,
atomic refusal, removal, duplicates, stale edits, and durable withdrawal.
Native HTTP and PostgreSQL evidence is separate from deployed acceptance.
