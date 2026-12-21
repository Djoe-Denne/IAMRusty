# Create an organization and protect its projects

Use an organization to run projects on behalf of your company. You become
its owner. Before you create it, decide **who controls the encryption key**.
You can change the key version later. The protection mode is permanent.

The steps below use the French labels shown in the browser. If you already
have an organization, [open its protection page](#open-an-existing-organization).

## Choose who controls the key

- **Clé partagée** (`shared`): oodhive manages a common key. Each organization
  has its own encryption context and each write uses a fresh data key.
  Choose this if a platform-managed shared key meets your requirements.
- **Clé dédiée** (`dedicated`): oodhive manages a key reserved for your
  organization. Give the platform operator your organization ID after creation
  so they can provision it.
- **Clé de mon entreprise** (`enterprise`): your company controls the key in
  its key management service (KMS). Arrange an approved OpenBao Transit
  connection with the platform operator first. Your company must keep the
  service, permissions and required key versions available.

**What depends on this choice?** Non-public project names and descriptions,
history, private project messages, small attachments, drafts, search indexes,
local summary requests and results, and their application backups.
Authorized services can read the data in memory for permitted processing.
The [project editor API](../contracts/private-project-materials.md) describes
the limits. The organization screen manages the key and its backups.
Public labels and recovery information remain available to administrators
during an outage. Personal accounts, [passwords](identite.md#your-oodhive-password)
and personal projects are independent. This coverage excludes the company
directory, external mailboxes and third-party inference.

## Create the organization

1. Sign in to your oodhive account. Open **Paramètres du compte →
   Organisations et chiffrement** (`/organizations`).
2. Under **Créer une organisation**, enter **Nom public** (for example,
   `Atelier Nord`) and **Identifiant public** (`atelier-nord`). Keep sensitive
   information out of both fields. The name allows up to 255 UTF-8 bytes
   without surrounding spaces or control characters. Use up to 100 lowercase
   ASCII letters and digits, with single hyphens between words, for the ID.
3. Select a key mode and choose **Vérifier mes choix**. Review the name, ID,
   key owner and consequences of losing the key. Use **Modifier mes choix**
   to correct anything **before** choosing **Créer l’organisation**.
4. Save the administration link `/organizations/{organizationId}`. The UUID
   at the end is your **organization ID**. The organization starts private.
   **Configuration à terminer** means creation succeeded and protected
   writes are waiting for key verification.

If creation is unconfirmed, retry **Créer l’organisation** on the same
confirmation screen without editing your choices. This reuses the original
request. If you see a conflict, check the public ID and whether the
organization already exists before submitting a different request.

## Open an existing organization

Follow the saved link, or expand **Administrer une organisation existante**
on `/organizations`. Enter the organization UUID in **Identifiant de
l’organisation** and choose **Consulter la protection**. Use an account with
owner or administrator access. The public ID `atelier-nord` cannot open this page.

## Register and verify the key

1. Give the operator the organization UUID and selected mode. For example,
   Atelier Nord's organization ID might be
   `58bb65f0-e24f-47b4-a59d-4c1f62c9a771`. The operator
   [registers the KMS connection](../guides/enterprise-setup.md#register-a-hive-key)
   and checks its permissions.
2. Under **Vérification de la clé**, follow the branch for your mode:
   - **Shared or dedicated:** oodhive selects the assigned key automatically.
   - **Enterprise:** enter the operator's approved **Référence de clé**,
     for example `e340ed91-2c40-47ef-a6ce-d39592dec616`. This second UUID
     identifies the registered key. **Never paste a server address, access
     token, certificate, password or key material here.**
3. Choose **Vérifier la clé**. oodhive tests encryption and decryption for
   this organization. Check **Protection active**, the registered reference,
   version and **Dernière vérification réussie**. Check the latest operation
   result too: an incorrect replacement reference can leave the original key
   active. Repeating verification does not switch versions.
4. Ask an authorized project creator to save a [private organization
   project](projet.md#protected-organization-projects) through the project
   API and read it back. The protection page only manages keys and backups.
   Check the name and description. Under **Versions encore nécessaires**, the
   active version should now list current content. If the save response was
   lost, check whether the project exists before trying to create it again.

To let employees sign in, [configure a work connection](work-sign-in.md#manage-a-connection).
To grant access, use [membership or invitations](../services/hive.md#membership-and-invitations)
or [reviewed group rules](work-sign-in.md#grant-access-from-groups). A successful
key test gives nobody new project permissions.

**When someone loses access**, first check the scope. If one person can
sign in but cannot open the project, check their [group rules and withdrawal
status](work-sign-in.md#check-a-departure-or-return). If authorized editors
can no longer open protected content, check the key status and the required
versions before attempting recovery. Replacing a work connection cannot
restore an unavailable key.

## Back up and check recovery

Under **Sauvegardes applicatives**, choose **Créer une sauvegarde**. Record
the snapshot ID and time. Choose **Vérifier la restauration** on that snapshot
and check the verification date. This test opens the saved copy in isolated
memory; it leaves the live database untouched.

The button requires active protection and 1–64 current and historical records
in total, with no lost content. The limit is 32 snapshots per organization.
A previous successful test cannot guarantee that tomorrow's keys will work.
Ask the operator about separate infrastructure backups.

## Rotate a key

For example, to move from version 1 to 2:

1. Ask the key operator to create version 2 on the **same key**. Keep
   version 1 available. For shared keys, coordinate with the platform operator
   across all dependent organizations.
2. Under **Changer de version**, enter the latest published number (`2`)
   in **Nouvelle version**. Choose **Vérifier et activer** and confirm that
   version 2 is marked **nouvelles écritures**.
3. Under **Versions encore nécessaires**, repeat **Poursuivre la rotation**
   to move current and historical records. Each action protects up to four
   existing data keys with the new version. You can resume from the counts.
4. For **each** affected snapshot, repeat **Poursuivre la rotation de cette
   sauvegarde** until no recoverable copies or manifests remain to move.
   Run **Vérifier la restauration** again after the last batch.
5. Before retiring version 1, check its current, historical and backup counts.
   **Keep it while any dependency remains.** Ask the operator to check other
   organizations and infrastructure backups separately. A stopped rotation
   or a missing button alone cannot establish that retirement is safe.

## Suspend access or recover from a problem

- **Wrong reference or setup incomplete:** check the organization ID, mode
  and approved key reference with the operator. Run **Vérifier la clé** again.
- **Unexpected result or conflicting change:** choose **Actualiser**, read
  **Activité récente** and review the current version before acting again.
- **Clé indisponible:** ask the operator to check the KMS, certificate and
  permissions. After repair, choose **Vérifier et rétablir** and check for
  **Protection active**. An outage alone does not establish key loss.
- **Intentional suspension:** **Retirer l’accès → Confirmer le retrait**
  blocks new protected reads, writes, searches and restores for the whole
  organization. It cannot recall data already disclosed. To reverse **Accès
  retiré**, restore the provider permissions and use **Vérifier et rétablir**.
  For one departing employee, use [individual withdrawal](work-sign-in.md#check-a-departure-or-return).
- **Version de clé détruite:** data that still depends on that version is
  permanently lost. A new key with the same name cannot recover it. If only
  an older version was lost and the active key works, continue rotating
  surviving records and copies. A missing record or manifest prevents a
  complete restore of the affected snapshot.
