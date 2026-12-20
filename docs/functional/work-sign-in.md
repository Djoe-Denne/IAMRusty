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

For SAML or OpenID Connect, choose the named connection and complete sign-in
on your organization's site. On a managed computer your provider may recognize
your existing Windows sign-in. If it asks you to sign in again, follow its
instructions or choose another available method. Complete any local oodhive
verification. A matching email or Windows username cannot link an account.

## When sign-in stops

- **No connection listed:** check that you have the right organization's
  current link. Ask the administrator whether the connection is active.
- **Expired or cancelled attempt:** start again from the organization link.
  If you used two tabs, check whether you are already signed in. The first
  successful completion wins; a later attempt cannot replace that session.
- **Directory unavailable:** use another method already set up for your
  account if available. Local MFA still applies. This does not restore
  permissions that the organization has withdrawn.

## Manage a connection

1. With administrative permission, open `/work-connections/{organization}`
   using the organization's ID. Choose an operator-approved registration,
   name the connection and save a draft. If the desired directory is
   absent, ask the deployment operator to register it.
2. Start **Test** and authenticate with the intended directory. Return
   in the same browser and account, check the candidate, then **Finish**
   the test. This verifies the candidate without creating a personal link,
   a new session or an access grant. A failed replacement leaves the
   working version in place.
3. **Enable** the verified version separately. Create an entry link and
   share it privately with the intended recipients. The full link appears
   only when issued. If lost, revoke the reference and issue another.
4. If a save times out, recover its result from the operation receipt before
   starting over. If someone else changed the version, reload and review
   their changes. Use history to restore a previous configuration as a
   candidate, then verify it before activation.
5. **Suspend** to stop new sign-ins temporarily. Run a fresh Test and
   Finish before re-enabling. **Revoke** permanently retires the connection.
   Neither action is a substitute for removing someone's organization
   access across existing sessions and other sign-in methods.

## Synchronization and provider limits

This page does not provide self-service directory synchronization or effective
access withdrawal. Directory sign-in does not import users, groups or
memberships, and it does not remove existing organization access. An
administrator must complete any separate enrollment, synchronization and access
review through the organization's authorized process.

OpenLDAP qualification does not qualify Microsoft AD DS or SAML. Provider
availability and behavior can differ; follow the current instructions for the
organization's offered connection rather than assuming another provider has the
same proof or behavior.

The deployed journey was verified with OpenLDAP. For directory setup,
AD DS limitations and credential rotation, see the
[operator guide](../services/work-connect.md#directory-profiles-and-recovery).
