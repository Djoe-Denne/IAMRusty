# ADR 0318: Password reset delivery coordination

- Status: Proposed. Canon: `docs/adr/0318-password-reset-delivery-coordination.md`.
- The IAM writer serializes issuance, delivery grants and recovery windows on
  one normalized-address row. Interim requests leave token, outbox and issuance
  state unchanged.
- Telegraph submits SMTP only after a durable grant for its event and attempt.
  Standalone uses a dedicated IAM capability over verified transport; monolith
  injects the same authority in process.
- A recorded unknown outcome closes the event and blocks new issuance for 120
  seconds. An orphan claim has a bounded lease and cannot be replayed.
- Fence old issuers and senders before activation; the ADR describes the
  compatibility and rollback boundaries.
