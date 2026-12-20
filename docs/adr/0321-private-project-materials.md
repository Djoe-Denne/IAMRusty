# ADR 0321 — Protect project materials and local processing with organization custody

- Status: **Proposed**
- Scope: STORY-032 E2/E4, STORY-032.03 E1/E2, STORY-035 E1
- References: [principal authority](0314-principal-authority-through-openfga.md),
  [browser admission](0417-browser-only-platform-user-access.md),
  [outbound overrides](0104-outbound-overrides-composition-root.md),
  [custody matrix](../contracts/organization-custody.md).

## Context

The earlier storage tests protected synthetic records. They did not
demonstrate a data owner reading messages or attachments, maintaining an
index, or running an authorized language-processing job after key withdrawal.
An account notification, a mailbox and a private project have different
readers. Sending private project data through Telegraph would mix those roles.

## Proposal

Keep the first content owner in Manifesto. An editor can append immutable
messages with small attachments, keep an author-only draft, search an
authorized message and request a local extractive summary. The organization
and owner revision come from the project. Every operation requires project
read and write authority, a current directory decision and a confirmed,
readable project record. Drafts, requests and answers also check the exact
issuer and subject. There is no browser-facing general record or key API.

Extend the existing Manifesto → Hive capability with atomic append and typed
read. Only the authenticated project peer can use them. A related set of
records commits together after all wrapping calls and an organization
generation check. The same envelope format binds each record to its purpose,
organization, project and parent revision. Preserve administration, rotation,
backup, recovery and refusal in the same inventory. No independent key cache.

Processing is opt-in. The local processor uses sparse term vectors and a
sentence similarity graph inspired by [TextRank](https://aclanthology.org/W04-3252/)
to rank sentences against the request. This
provides a bounded extractive model without a remote model, model download,
provider credentials or shared vector cache. Hold only the opaque request
reference between submission and execution. Resolve access again when
execution starts; persist each result under the same organization policy.
The [wire contract](../contracts/private-project-materials.md) describes the
admitted operations and their limits.

## Consequences

Each protected record requires fresh provider access. This increases the
cost of a message with an attachment. Bound payloads, record counts and
processing work explicitly and fail closed on unsupported requests.
Independent mailboxes, arbitrary object stores, large-file streaming,
external model inference and production scheduler integrations would require
their own authorization and recovery contracts. This decision does not
approve those surfaces or change the epic's acceptance criteria.
