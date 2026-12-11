# ADR-0417 — Browser-only platform user access

- Status: **Accepted** for the public access model.
- Date: 2026-12-10.
- Supersedes the public non-browser compatibility decision in
  [ADR-0415](0415-iam-browser-session-proof-binding.md).

[ADR-0418](0418-retire-platform-user-bearer-authentication.md) replaces the
compatibility allowance with retirement from all supported profiles and tests.
The decisions below describe the preceding browser-profile cutover.

## Context

The product has no public non-browser client API at present. Desktop and mobile
users use a browser. The previous additive delivery allowed platform access JWTs
and JSON refresh in parallel with bound browser sessions. That compatibility
path is not part of the current public access model.

## Decision

- Serve platform users through the bound browser session: an opaque cookie
  reference and a fresh proof for the operation. HTTP endpoints used by the
  browser remain part of the product.
- In the browser-serving mesh profile, IAM does not register legacy platform
  credential issuance, refresh and provider relink routes. The shared OAuth
  callbacks retain their browser-bound operations and refuse transactions
  without a browser binding before provider exchange or issuance. In-flight
  legacy relink transactions cannot enter their old callback after cutover.
- The browser admission worker refuses platform access JWTs without emitting an
  upstream principal. This applies across IAM, Hive, Manifesto and Telegraph.
  Keep the service ports behind the gateway. A direct JWT-capable service
  listener or profile with browser admission disabled is not a public platform
  user entry point.
- Keep workload credentials, organization and external issuers, provider
  protocol artifacts, pending registration credentials and signed browser
  proofs in their own trust domains. This decision does not remove all uses of
  JWTs or delete legacy protocol code needed by isolated fixtures.

## Verification

With the browser-serving configuration, verify that a valid platform access
JWT cannot enter a protected companion service and that the legacy issuance
and refresh routes do not execute. Verify browser proof admission and browser
signup, sign-in, OAuth and recovery in the same deployed configuration.

For STORY-003 E3, verify that a previous browser session cannot renew after
the reset commit or obtain new protected access at or after five seconds, even
when the subscriber remains on the pre-reset state. Temporary refusal is
required if neither the subscriber nor IAM can give a sufficiently fresh
decision. Legacy JWT revocation results are historical evidence, not proof of
browser-session revocation.

See the [access model history](../history/platform-user-access.md).
