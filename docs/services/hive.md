# Hive

Hive owns organizations, membership, invitations, access decisions and
project key bindings. Start with [organization setup](../functional/organisation.md)
or [service configuration and request examples](../guides/enterprise-setup.md).

## Organization administration

Platform users enter through the gateway with a bound browser session and
fresh operation proof. Preserve the issuer and subject. Check the parent
`organization_id` on [nested routes](../guides/permissions.md).

- `POST /hive/api/organizations` requires a confirmed protection selection.
  The caller becomes owner. Creation records the mode and intent; key
  verification is separate.
- `GET /hive/api/organizations` lists the caller's organizations.
  `/hive/api/organizations/search` allows public discovery of eligible
  organizations. Only admitted rows consume page slots.
- Under `/hive/api/organizations/{organization_id}`, `GET` requires `Read`;
  `PUT` and `DELETE` require `Admin`. Pending directory enrollment prevents
  deletion. `/protection` exposes a redacted report and administrator
  actions. It cannot retrieve private project text.
- `/work-connections` manages local sign-in registrations.
  `/directory-provisioning` controls [managed enrollment and access](../contracts/controlled-directory-provisioning.md).
  Check the current writer grant and withdrawal status as well as OpenFGA
  where required. Enrollment closes local connection administration.

## Membership and invitations

Under the same organization path:

- Read `/members`, `/members/{user_id}`, `/roles` and `/roles/{role_id}`
  with `Read`. Add a member with `POST /members`; update or remove one
  with `PATCH` or `DELETE /members/{user_id}`. These changes require `Write`.
- To invite a person by email, use `POST /invitations` with the intended
  roles, message and expiry. `DELETE /invitations/{invitation_id}` cancels
  the invitation. Both require `Write`. The recipient signs in to accept
  at `POST /hive/api/invitations/{token}/accept`. Keep the invitation token
  out of logs and read responses.
- `POST /external-links` requires `Admin`; `POST /sync-jobs` requires
  `Write`. Use the separate directory provisioning API for managed sources.

The [router](../../services/Hive/http/src/lib.rs) defines route-level
requirements. `sentinel-sync` projects organization and member events from
`sentinel-sync-events` into OpenFGA. `Write` maps to membership, never
administration. A completed write may precede the projection. A confirmed
directory withdrawal also blocks independently granted access in that
organization. See [authorization](../functional/autorisation.md).
