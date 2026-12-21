# Sign in with an organization directory

Use the work sign-in link your organization gave you. It selects an
organization, not an account or a role. A successful directory sign-in
does not make you a member. If you can sign in but cannot open a resource,
ask the organization administrator to check your membership and permissions.

## Choose the right action

- **Already linked?** Open the link, choose the expected organization
  connection, and sign in on the directory page. Complete the oodhive
  authenticator challenge if asked. You return to your original destination.
- **Already have an oodhive account but no link?** Sign in using an
  established method. Open the organization's linking URL for account
  settings (`/account/settings#work=…`), authenticate with the directory, review
  the proposed association and confirm it. If prompted, verify your address
  or sign in again first. A matching name or email never links accounts.
- **New to oodhive?** Choose work signup if the organization offers it.
  Directory authentication prepares a preview. Review the username and
  supply an address if required. A manually entered address still needs
  verification. Confirm to create the account, link and first session
  together, or cancel before confirmation. If the address belongs to an
  existing account, use that account's sign-in method and link instead.

Login does not start signup. If the directory identity is already linked
elsewhere, stop and ask for help rather than creating another account.
Do not send passwords, authenticator codes or private entry links to support.

## Using an organization identity provider

Your organization may offer both a directory connection and a sign-in
provider. Choose the option your administrator named in the invitation:

- **Directory:** enter your work credentials on the directory form. With
  Samba AD, use your short login or the full sign-in name supplied by IT.
  If IT renames the same directory account, use the new login. If IT
  recreates it, ask the administrator to check your link before proceeding.
- **Managed browser:** open the work link in your organization's approved
  browser profile. Choose the provider even if you have already signed in
  to the computer. You may return directly to oodhive. On first use, follow
  the [linking or signup steps](#choose-the-right-action).

For SAML or OpenID Connect, complete any provider prompts on your
organization's site. When you return, complete any local verification
oodhive requests. A matching email or username cannot link an account.

## When sign-in stops

- **No connection listed:** check that you have the right organization's
  current link. Ask the administrator whether the connection is active.
- **Expired or cancelled attempt:** start again from the organization link.
  If you used two tabs, check whether you are already signed in. The first
  successful completion wins; a later attempt cannot replace that session.
- **The provider asks for work sign-in and you cannot continue:** reopen
  the oodhive sign-in page and choose another method already linked to your
  account. Enter your oodhive password only on the oodhive sign-in page.
- **Directory unavailable:** use another method already set up for your
  account if available. Local MFA still applies. This does not restore
  permissions that the organization has withdrawn.
- **Signed in but access is denied:** check which organization you opened.
  Ask its administrator to verify your account link, published directory
  revision and group rule. Changing your password or creating a second
  account will not restore a withdrawn grant.

## Manage a connection

Finish setting up and testing sign-in **before enrolling a managed directory**.
Enrollment locks local connection administration. If you only need work
sign-in, you can stop after sharing the links.

1. As an owner or administrator, open **Paramètres du compte → Administrer
   les connexions professionnelles**. Enter the [organization UUID](organisation.md#open-an-existing-organization)
   and choose **Ouvrir l’organisation** (`/work-connections/{organizationId}`).
2. Under **Nouvelle connexion**, choose **Annuaire approuvé**, enter a
   **Nom affiché** that employees will recognize and choose **Créer le
   brouillon**. If the directory is missing, ask the operator to
   [register the provider](../services/work-connect.md#client-and-gateway).
3. Choose **Tester la connexion** and authenticate with the intended provider.
   Return in the same tab and account, check the connection and choose
   **Terminer le test**. This verifies the draft without creating a personal
   link, a new session or an access grant. A failed replacement leaves the
   working revision in place.
4. Choose **Retour à l’organisation**, then **Activer la révision** for the
   verified revision. Under **Liens de l’organisation**, choose **Créer une
   référence de 10 minutes**. Use **Copier le lien de connexion** for login
   or signup and **Copier le lien d’association** for existing accounts.
   Share the appropriate link privately. The full links appear only at issue.
   Keep the reference ID: **Révoquer la référence** invalidates both links.

If a save times out, use **Vérifier le reçu** before starting over. If asked,
confirm with the same operation ID. After a concurrent change, refresh and
review the current revision. Restoring a revision from **Historique des
versions** creates a draft that needs a fresh test and activation.

While local administration is available, **Suspendre la connexion** stops
new sign-ins temporarily. Retest and finish before reactivating.
**Révoquer la connexion** permanently retires it. Employees may still have
sessions or other sign-in methods. [Check organization access separately](#check-a-departure-or-return).

## Synchronization and provider limits

Synchronization is optional. Ask your operator whether it is enabled and
which source owns the people, groups and memberships. The directory
profiles include OpenLDAP and Samba AD. SCIM supports provisioning.
SAML and OpenID Connect are sign-in options. Microsoft AD DS and managed
Windows sign-in remain unverified.
See the [operator guide](../services/work-connect.md#directory-profiles-and-recovery).

1. On the organization's work connections page, select **Annuaire et accès**.
   Under **Choisir la source de l’annuaire**, enter the two UUIDs supplied by
   IT: **Profil de la source** and **Population**. Neither is the KMS reference.
2. Check the organization, source and population carefully. Starting
   enrollment locks local changes to work connections, even if the response
   is lost. Select **Je confirme cette source pour cette population**, then
   **Activer la synchronisation**. If pending, the initiating administrator
   should use **Reprendre l’activation** with the same identifiers.
3. For an approved directory export, choose **Synchroniser**. For SCIM,
   your company's provisioning service pushes changes. Use **Actualiser
   l’annuaire** to see the last published revision and counts. An incomplete
   import keeps the previous publication; absence from a partial read
   cannot establish a departure.
4. If a previously populated export is now empty, choose **Examiner l’import
   vide**. Check the source, revision and affected count with IT. Choose
   **Confirmer l’import vide** only if the entire population really has gone.
   If a confirmation is uncertain, use **Résoudre la demande en attente**
   and check which revision was applied.

An import creates no personal accounts, invitations or access grants. For
people without a confirmed link, check their [account association](#choose-the-right-action)
and ask IT to verify the identity match. An email address alone is insufficient.

**Example:** if the Research group disappears during an interrupted import,
check the last complete revision. Keep the existing rules while IT restores
the source, then synchronize again. After the new revision is complete,
verify the member's actual access. Removal from Research and deactivation
of the person's directory account have different consequences.

## Grant access from groups

Under **Règles de groupe**, choose **Groupe**, **Périmètre** (organization or
project) and **Droit** (**Lecture** or **Écriture**). For a project, supply
its UUID and check that it belongs to this organization. For example, grant
the design group read access to a single project by selecting **Projet** and
**Lecture**. Check the group ID when names look alike.

Choose **Prévisualiser la règle**, review the group, scope and right, then
**Confirmer la règle** within five minutes. If the revision changes, preview
again. The rule applies only to active, unblocked members with a confirmed
account link. **Retirer la règle** removes this source of access. Another
group rule or a direct grant may still apply.

## Check a departure or return

1. Ask IT to publish the departure through the authoritative source. Removing
   someone from one group only removes that group's contribution. A confirmed
   person withdrawal also blocks direct grants in this organization, including
   through an existing session or another login method.
2. Under **Retrait d’accès**, enter the account's exact **Émetteur du compte**
   and **Identifiant du compte** (oodhive account UUID), then **Vérifier le
   retrait**. Look for **Retrait effectif**. An unlinked account, unavailable
   result or successful import alone cannot confirm enforcement. Check with
   IT before closing the departure. The person's other organizations and
   personal account remain independent.
3. For a return, have IT publish a newer active observation for the same
   person. A confirmed live link is required. Check the withdrawal again,
   choose **Examiner le rétablissement** when offered, review the account and
   revision, then **Confirmer le rétablissement**. Refresh and verify the
   actual access. Current rules and grants determine what the person can do.
