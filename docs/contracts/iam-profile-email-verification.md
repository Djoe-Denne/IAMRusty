# IAM saved-address ownership verification (STORY-008)

This backend slice records ownership proof for an existing saved address.
It does not change sign-in eligibility, signup verification, password recovery,
OAuth linking, primary designation, or which addresses are saved on an account.
The [account protection journey](browser-account-protection.md) includes the
profile address list and same-tab continuation through ordinary sign-in.

## API

All routes below are relative to `/iam` and require an authenticated platform
user through the browser gateway. Each request uses the displayed account's
key and a fresh exact resource challenge. IAM derives the owner server-side.

- `GET /api/me/email-addresses` returns `200` and an array of the account's
  `{id,email,is_primary,is_verified}` entries. The status combines legacy
  verification with profile ownership proof for the current exact saved row.
  `/api/me` and the legacy flag are unchanged.
- `POST /api/me/email-verification/request` takes `{"address_id":"<uuid>"}`.
  `202` means the verification message was queued to the stored address, not
  that SMTP delivered it. Missing, foreign and already verified rows all
  produce `404`. Another explicit request inside the 60-second cooldown for
  that address gets `429` and does not extend the cooldown. An accepted
  replacement invalidates the previous link for that address only.
- `POST /api/me/email-verification/confirm` takes `{"token":"<capability>"}`.
  `204` means the link was consumed and proof recorded atomically. Unknown,
  expired, used, superseded, changed-address and wrong-account links all
  produce the same empty `404`. Failure cannot consume a link, send mail or
  establish a session. A GET is never a confirmation.

## Delivery

`IAM_PROFILE_EMAIL_VERIFICATION__LANDING_URL` must be an explicitly configured
absolute HTTPS URL without userinfo, query or fragment. If unset, issuance
returns `503`; IAM does not infer an origin from a request. The message link
adds the opaque random capability as its entire fragment, with no account or
address in the URL. Set the destination to the trusted Web origin followed
by `/account/settings`. The page strips the fragment before routing and
submits it only after explicit confirmation. An explicit sign-in handoff
retains the proof in same-tab session storage so it can return across
provider navigation; the provider receives no proof. Closing the prompt or
confirming clears it. The link expires after 24 hours and must not be logged.

IAM stores only a digest in the capability record. The raw fragment is present
in the private outbox and mail transport as part of the delivery URL. Make the
additive `profile_email_verification_requested` v1 route available to
Telegraph before enabling issuance. Outbox and SMTP are asynchronous; the
contract does not promise exactly one transport attempt. A message delayed
past expiration or supersession carries an unusable link.
