# Private project materials

**Proposed** — [ADR 0321](../adr/0321-private-project-materials.md).
Applies to the project content and processing paths of STORY-032.03 and STORY-035.

## Editor requests

`POST /manifesto/api/projects/{project_id}/private-content` uses the ordinary
browser gateway and a fresh operation proof. Require project Write at the
route, then current Read and Write on the authoritative project. Only a
non-public organization project in Draft or Active with confirmed protected
text is eligible. A material reference is `{record: UUID, revision: integer}`;
it identifies an immutable version and never grants access. The API never
accepts an issuer, actor, organization, kind of key or provider URL.

Use JSON, at most 8 KiB, with exactly one `action` and its declared fields.
All successful responses are HTTP 200 with `Cache-Control: no-store`.

- `save_draft` with `text` returns `saved` and `reference`. `read_draft`
  with `reference` returns `draft` and `text` only to its author.
- `post_message` with `text` and optional `attachment` (`name` and
  canonical standard Base64 `data`) returns `saved` and `reference`.
  `read_message` with `reference` returns `message`, `text` and the optional
  attachment, after validating every chunk against the encrypted manifest.
  Edits are new immutable records; a reference continues to identify its
  original content.
- `search` with a message `reference` and `query` returns `search` and
  `matched` for all requested terms. Query terms stay out of URLs and logs.
- `prepare_summary` with a message `reference` and `question` returns
  `saved` and the encrypted job's `reference`. `run_summary` with that
  reference reauthorizes the submitting actor, opens the source, index and
  embeddings, runs the local extractive model and returns `saved` with
  the answer's `reference`. `read_summary` returns `summary` and `text`.
  A request can be executed again with fresh authorization; this is a new
  use. No background worker or bearer credential is created by submission.

Text is limited to 1,024 UTF-8 bytes, 24 sentences and 128 terms per
message; a query or question is limited to 256 bytes. An attachment has a
single bounded filename and at most 3,072 decoded bytes, split into up to
four chunks. The private peer accepts at most eight related records in one
append. Reserve enough capacity for the entire set in the existing 64-record
snapshot envelope. Keep encryption and remote provider calls outside the
writer transaction. Validate the current generation at commit.

Reject malformed JSON and undeclared fields with 400, invalid contents with
422, insufficient permission with 403 and unavailable protection with 503.
Use closed error descriptions without submitted text, upstream payloads or
key material. Each new use, including a job prepared before withdrawal,
requires current authorization. Existing sessions cannot reopen a withdrawn
binding. Explicit recovery requires a successful provider check.

## Evidence

Backend k6 E2E: **required** for storage, separation, index lookup, local
processing, deferred execution, refusal, restoration and snapshot verification.
Use the isolated provider and independently inspect the writer. Keep the
Web control tests and integration tests separate from deployed proof.
Application snapshot verification and infrastructure backup evidence are
recorded separately.
