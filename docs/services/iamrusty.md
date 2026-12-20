# IAMRusty

IAMRusty (`/iam`) owns personal accounts, verified links, browser sessions,
local factors and recovery. It does not write organization or project
OpenFGA tuples. Account events such as `user_signed_up`, `user_email_verified`
and `password_reset_requested` feed `telegraph-events`.

- [Browser admission](../platform/authn-jwt.md) uses an opaque session
  reference and fresh proof. Work authentication, signup, linking and
  [testing a connection](../functional/work-sign-in.md#manage-a-connection)
  are separate operations.
- [STANDARD password verification](../contracts/password-verifier.md) uses
  the account writer and an independent HMAC authority. Configure
  `[password_verifier]` for standalone IAM and the monolith. Follow the
  [rotation procedure](../contracts/password-verifier.md#rotation-and-retirement)
  separately from [Hive wrapping keys](../guides/enterprise-setup.md#register-a-hive-key).
- [Managed access](../contracts/enterprise-provisioning.md) uses the current
  association between the verified provider identity and the precise IAM
  account. A directory import cannot create this link.

## Docs

- Handbook : [../platform/authn-jwt.md](../platform/authn-jwt.md), [../functional/identite.md](../functional/identite.md)
- [`services/IAMRusty/README.md`](../../services/IAMRusty/README.md), [`services/IAMRusty/docs/`](../../services/IAMRusty/docs/), QA [`services/IAMRusty/qa/scenarii/`](../../services/IAMRusty/qa/scenarii/)
