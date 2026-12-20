# Your account and password

[Work sign-in](work-sign-in.md) explains when to sign in, link an existing
account or explicitly create one through an organization directory.

IAMRusty owns your platform account. To set up your company, start with
[Create an organization](organisation.md).

## Your oodhive password

- **Change it:** in **Paramètres du compte → Mot de passe**, choose
  **Changer le mot de passe**. Enter your current password and a unique
  new password (at least eight characters with letters and digits). Choose
  **Enregistrer le mot de passe**. You stay signed in after a successful
  change. Change a company directory password through your employer's
  identity service.
- **Forgot it:** choose **Mot de passe oublié ?** on the sign-in page,
  enter your address and select **Envoyer le lien**. The response is
  deliberately generic. Use the private email link to set a new password
  and sign in again. A reset invalidates earlier sessions. Keep using your
  authenticator if prompted. Never forward a reset link or a sign-in code.
- **How it is protected:** oodhive stores a verification record tied to
  your account. It uses a fresh random salt, Argon2id and a separate
  verification key. Your company's project key cannot change your password.
  During a planned key rotation, a successful password check can update the
  record automatically. If your old record is no longer accepted, use
  password recovery. A temporary verification outage calls for a later retry.

Developers: see the [email and password guide](../../services/IAMRusty/docs/EMAIL_PASSWORD_AUTH_GUIDE.md)
and [key rotation procedure](../contracts/password-verifier.md#rotation-and-retirement).

## Session

The browser holds an opaque session reference in a cookie and supplies a
fresh proof for each protected operation. IAM checks current session
authority during use and renewal. See the [browser session contract](../contracts/iam-browser-session.md)
and the [public access decision](../adr/0417-browser-only-platform-user-access.md).

## QA scenario index

The numbered entries refer to [historical IAM scenarios](../../services/IAMRusty/qa/scenarii/README.md).
For current behavior, see the [signed-in password change](../../services/IAMRusty/qa/scenarii/17_password_reset_authenticated_success.md)
and [browser and recovery contract](../contracts/platform-user-auth-retirement.md).

### Account scenarios

| # | Parcours | Fichier |
|---|---|---|
| 01–02 | Création via GitHub OAuth (succès / échec) | `01_…` / `02_…` |
| 03–04 | Création via GitLab OAuth | `03_…` / `04_…` |
| 05–06 | Création email + mot de passe | `05_…` / `06_…` |
| 18 | Disponibilité du username | `18_username_availability_check.md` |
| 19 | Vérification d’email | `19_email_verification_success.md` |
| 25 | Profil (`GET /api/me`) | `25_user_profile_management.md` |

Signup email : ne **rattache pas** un mot de passe à un compte déjà existant (contrat red-team P0). Vérification mail → événement `user_email_verified` → Telegraph (notification).

### Provider linking scenarios

| # | Parcours |
|---|---|
| 07–08 | Lier GitLab ↔ GitHub |
| 09 | Ajouter un mot de passe à un compte OAuth |
| 10 | Ajouter un OAuth à un compte password |
| 11 | Login OAuth sur user existant |
| 22–23 | Relink + conflits |

For a work identity, a matching email address is insufficient. Use the
[explicit account linking flow](work-sign-in.md#choose-the-right-action).

## Tokens provider (interne)

| # | Parcours |
|---|---|
| 20 | Récupération token IdP (route interne authentifiée) |
| 21 | Révocation |

Ces routes restent authentifiées (`/internal/{provider}/token`). Ne pas les exposer comme API publique.

## Résilience / sécurité

- `26_security_edge_cases.md`
- `27_complete_multi_provider_workflow.md`
- `28_api_resilience_testing.md`

## Événements émis vers Telegraph

`user_signed_up`, `password_reset_requested` → email ; `user_email_verified` → notification in-app. Voir [notifications.md](notifications.md).

## API (rappel)

Platform users on desktop and mobile use the browser. IAM HTTP endpoints
support browser signup, sign-in, provider callbacks, verification, recovery
and renewal. Protected operations require a bound browser session and proof.
Internal token routes retain their workload authorization. See
[ADR-0418](../adr/0418-retire-platform-user-bearer-authentication.md) for the
retired platform-user credential routes.
