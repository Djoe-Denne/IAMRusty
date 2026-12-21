---
title: >-
  Organization setup, KMS references and project recovery
category: concepts
tags: [organizations, security, architecture]
sources:
  - docs/contracts/private-project-materials.md
  - docs/functional/projet.md
  - docs/services/manifesto.md
  - docs/functional/organisation.md
  - docs/guides/enterprise-setup.md
  - docs/contracts/organization-custody.md
  - docs/contracts/enterprise-delivery.md
  - services/Hive/domain/src/service/custody_policy.rs
  - services/Manifesto/application/src/usecase/project/protection.rs
summary: >-
  Follow a company's permanent key choice through messages, attachments, author-only drafts and local summaries. Track key versions across live data, history and backups.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
created: 2026-12-20
updated: 2026-12-21
---

# Organization setup, KMS references and project recovery

The owner chooses **who controls the key** once. The administrator can later select a newer version of that key. The operator controls which keys the service can use.

## Create the company and hand off the right ID

1. In **Paramètres du compte → Organisations et chiffrement**, give the organization a public name and slug, such as `Atelier Nord` and `atelier-nord`. Choose **Clé partagée** (shared platform key with separate organization contexts), **Clé dédiée** (one platform key for this organization) or **Clé de mon entreprise** (company-controlled KMS).
2. Review and confirm the permanent choice. Retry an uncertain creation from the same confirmation screen to reuse the intent. Keep the **organization UUID** from `/organizations/{organizationId}`. The creator becomes owner.
3. Give that UUID and mode to the operator. [[projects/hive/hive|Hive]] selects an approved `[[custody]]` entry. A shared entry omits `organization`; dedicated and enterprise entries bind it to the organization UUID. Credentials, trust roots and network destinations stay with the operator.
4. For enterprise mode, paste the separate **key reference UUID** into **Référence de clé**. For either platform mode, Hive selects the profile. Choose **Vérifier la clé** and check **Protection active**, version and latest operation result. Until a scoped round trip succeeds, protected writes are closed.

[Administrator walkthrough](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/organisation.md) · [Operator examples and application permissions](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/guides/enterprise-setup.md)

## What survives a lost response?

[[projects/manifesto/manifesto|Manifesto]] reserves an ID. Hive prepares the encrypted name and description of a non-public organization project. The project writer commits its opaque reference, revision, authorization events and confirmation decision together. Only the matching settlement makes the record readable and eligible for a backup. A committed decision survives a lost reply. After five minutes an uncommitted reservation can only be discarded.

Each revision gets a fresh AES-256-GCM data key. OpenBao Transit wraps it under a derived, non-exportable `aes256-gcm96` key. Authorized project search opens at most 256 candidates in memory. New use requires current authorization; decrypted keys are never cached.

## What happens to a private message?

For a protected project, Manifesto publishes a message, its index and embedding, attachment chunks and their authenticated manifest in one batch. Another authorized editor can read the message and attachment. The draft, deferred summary request and answer remain available only to their author. A saved reference confers no permission.

Search and extractive summarization operate on one authorized message. Execution rechecks the author's current access and the key, even for an earlier request. Withdrawing the key prevents new processing until explicit recovery succeeds. Text stays out of external inference services and shared vector indexes. The [editor contract](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/contracts/private-project-materials.md) specifies payload and record limits.

Application snapshot verification and a physical PostgreSQL restore answer different questions. See [[projects/aiforall/product-evidence/enterprise-access-and-protection|STORY-023 evidence]] for their boundaries. External mailboxes, generic file storage and external inference are outside the project integration.

## When can an old version be retired?

- **New writes:** publish a higher version on the same key, then **Vérifier et activer** the latest version. Ordinary verification keeps the pinned version.
- **Existing data:** repeat **Poursuivre la rotation** for live and historical records. Repeat the per-snapshot action separately. Each batch rewraps up to four recoverable dependencies.
- **Backups:** a snapshot contains 1–64 records and an encrypted manifest. Each organization can have 32 snapshots. Rewrapping clears the verification timestamp. Check each restore in isolated memory. A successful check leaves live data untouched.
- **Retirement:** verify zero dependencies on the old version across records, history, copies and manifests. Include every organization sharing the key and infrastructure backups outside the application. Unknown dependencies prevent safe retirement.

## Which recovery action applies?

- One employee leaves: [[projects/aiforall/concepts/enterprise-ldap-sign-in#What immediate revocation means|verify the person's withdrawal]]. Other members keep their access.
- The organization suspends protected access or the provider refuses it: repair permissions, then **Vérifier et rétablir**. Recovery administration remains accessible. Previously disclosed information cannot be recalled.
- A version is confirmed destroyed: dependent data is permanently lost. With a surviving active key, continue rotating recoverable records and copies. A missing manifest or record prevents complete snapshot restoration.
- An account cannot sign in with a password: use the independent [[projects/iamrusty/concepts/password-verification-and-rotation|IAM recovery path]].

Source: [project publication and recovery contract](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/contracts/organization-custody.md) · [[projects/aiforall/aiforall|oodhive]].
