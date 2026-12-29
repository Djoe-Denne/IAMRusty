import {
  Alert,
  Box,
  Button,
  Container,
  Divider,
  Link,
  Paper,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { useEffect, useId, useRef, useState, type SyntheticEvent } from "react";
import { Link as RouterLink, useSearchParams } from "react-router";
import { ActionButton } from "../../shared/ui/ActionButton";
import { uiAppearances } from "../../shared/ui/appearance";
import { ChoiceField } from "../../shared/ui/choices";
import { UiAppearanceSurface, useUiAppearance } from "../../shared/ui/UiAppearanceProvider";
import {
  authenticateFollowUp,
  cancelFollowUpTransfer,
  cancelPendingDeletion,
  closeFollowUp,
  fetchFollowUpStatus,
  reactivateSuspendedAccount,
  requestChallengeCode,
  type CredentialProof,
} from "./client";
import type { FollowUpSession, PendingTransferSummary } from "./contract";

type Mode = "reactivate" | "follow_up";
type ProofKind = "password" | "code";

const appearanceOptions = uiAppearances.map(({ id, name }) => ({ value: id, label: name }));

function formatDate(iso: string): string {
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return iso;
  return new Date(parsed).toLocaleString("fr-FR", {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

function isAborted(signal: AbortSignal): boolean {
  return signal.aborted;
}

export function AccountLifecycleFollowUpPage() {
  const { appearance, selectAppearance } = useUiAppearance();
  const [searchParams] = useSearchParams();
  const initialMode: Mode = searchParams.get("mode") === "pending_deletion" ? "follow_up" : "reactivate";

  const id = useId();
  const [mode, setMode] = useState<Mode>(initialMode);
  const [proofKind, setProofKind] = useState<ProofKind>("password");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [verificationCode, setVerificationCode] = useState("");
  const [totpCode, setTotpCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(
    searchParams.get("mode") === "suspended"
      ? "Votre compte a été suspendu. Toutes vos sessions ont été fermées."
      : searchParams.get("mode") === "pending_deletion"
        ? "Votre demande de suppression a été enregistrée. Votre compte est maintenant masqué pendant le délai de grâce."
        : null,
  );
  const [error, setError] = useState<string | null>(null);
  const [reactivated, setReactivated] = useState(false);
  const [deletionCancelled, setDeletionCancelled] = useState(false);
  const [session, setSession] = useState<FollowUpSession | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const busyRef = useRef(false);

  useEffect(() => () => {
    abortRef.current?.abort();
  }, []);

  function buildProof(): CredentialProof | null {
    const trimmedEmail = email.trim();
    if (!trimmedEmail) return null;
    const totp = totpCode.trim() || undefined;
    if (proofKind === "password") {
      if (!password) return null;
      return { kind: "password", email: trimmedEmail, password, ...(totp ? { totpCode: totp } : {}) };
    }
    const code = verificationCode.trim();
    if (!/^\d{6}$/.test(code)) return null;
    return { kind: "code", email: trimmedEmail, code, ...(totp ? { totpCode: totp } : {}) };
  }

  async function runRequest(task: (signal: AbortSignal) => Promise<void>) {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    try {
      await task(controller.signal);
    } finally {
      if (abortRef.current === controller) abortRef.current = null;
      busyRef.current = false;
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  function handleSendCode() {
    if (!email.trim() || busyRef.current) return;
    setError(null);
    setNotice(null);
    void runRequest(async (signal) => {
      try {
        const ok = await requestChallengeCode(email, mode, signal);
        if (signal.aborted) return;
        if (ok) {
          setNotice("Si un compte éligible correspond à cette adresse e-mail vérifiée, un code à usage unique à 6 chiffres a été envoyé.");
        } else {
          setError("Impossible d’envoyer le code pour le moment. Réessayez dans un instant.");
        }
      } catch {
        if (!signal.aborted) setError("Impossible d’envoyer le code pour le moment.");
      }
    });
  }

  function handleSubmit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busyRef.current) return;
    const proof = buildProof();
    if (!proof) {
      setError("Renseignez une adresse e-mail valide et votre justificatif d’identité.");
      return;
    }
    setPassword("");
    setError(null);
    setNotice(null);
    void runRequest(async (signal) => {
      try {
        if (mode === "reactivate") {
          const res = await reactivateSuspendedAccount(proof, signal);
          if (signal.aborted) return;
          if (res.ok) {
            setReactivated(true);
            setNotice(
              "Votre compte a été réactivé. Les organisations et projets archivés restent archivés jusqu’à réouverture explicite.",
            );
          } else {
            setError("Vérification refusée. Contrôlez vos identifiants, votre code ou l’état du compte.");
          }
        } else {
          const res = await authenticateFollowUp(proof, signal);
          if (signal.aborted) return;
          if (res.ok) {
            setSession(res.data);
            setNotice("Accès de suivi limité ouvert.");
          } else {
            setError("Accès au suivi refusé. Contrôlez vos identifiants, votre code ou l’état du compte.");
          }
        }
      } catch {
        if (!signal.aborted) setError("Le service de cycle de vie est momentanément indisponible.");
      }
    });
  }

  function handleRefreshStatus() {
    if (!session || busyRef.current) return;
    const active = session;
    setError(null);
    void runRequest(async (signal) => {
      try {
        const res = await fetchFollowUpStatus(active.followup_token, signal);
        if (signal.aborted) return;
        if (res.ok) {
          setSession({ ...active, ...res.data });
        } else {
          setError("Le jeton de suivi a expiré ou n’est plus valide. Réauthentifiez-vous.");
          setSession(null);
        }
      } catch {
        if (!signal.aborted) setError("Impossible d’actualiser le suivi.");
      }
    });
  }

  function handleCancelTransfer(transfer: PendingTransferSummary) {
    if (!session || busyRef.current) return;
    const active = session;
    setError(null);
    setNotice(null);
    void runRequest(async (signal) => {
      try {
        const res = await cancelFollowUpTransfer(
          active.followup_token,
          transfer.scope,
          transfer.resource_id,
          transfer.transfer_id,
          signal,
        );
        if (signal.aborted) return;
        if (res.ok) {
          setNotice(
            `Transfert en attente annulé pour ${transfer.resource_name}. La ressource reste dans son état actuel (aucun désarchivage automatique).`,
          );
          const refreshed = await fetchFollowUpStatus(active.followup_token, signal);
          if (!isAborted(signal) && refreshed.ok) setSession({ ...active, ...refreshed.data });
        } else if (res.status === 409) {
          setError("Ce transfert a déjà été accepté et ne peut plus être annulé.");
        } else {
          setError("Impossible d’annuler ce transfert.");
        }
      } catch {
        if (!signal.aborted) setError("Erreur lors de l’annulation du transfert.");
      }
    });
  }

  function handleCloseFollowUp() {
    if (!session || busyRef.current) return;
    const active = session;
    setError(null);
    setNotice(null);
    void runRequest(async (signal) => {
      try {
        await closeFollowUp(active.followup_token, signal);
      } catch {
        // Best-effort server-side revocation; always clear local in-memory token.
      } finally {
        if (!signal.aborted) setSession(null);
      }
    });
  }

  function handleCancelDeletion() {
    if (!session || busyRef.current) return;
    const active = session;
    setError(null);
    setNotice(null);
    void runRequest(async (signal) => {
      try {
        const res = await cancelPendingDeletion(active.followup_token, signal);
        if (signal.aborted) return;
        if (res.ok) {
          setSession(null);
          setDeletionCancelled(true);
          setNotice(
            "Suppression annulée : votre compte est de nouveau actif. Les transferts déjà effectués, les archives existantes et les transferts encore en attente ne sont pas modifiés automatiquement.",
          );
        } else {
          setError("Impossible d’annuler la suppression. Réessayez après réauthentification.");
        }
      } catch {
        if (!signal.aborted) setError("Le service de cycle de vie est momentanément indisponible.");
      }
    });
  }

  return (
    <UiAppearanceSurface appearance={appearance}>
      <Container maxWidth="sm" sx={{ py: { xs: 3, sm: 6 }, px: { xs: 2, sm: 3 } }}>
        <Stack spacing={3}>
          <Box>
            <Link component={RouterLink} to="/login" color="text.secondary" underline="hover" sx={{ fontSize: "0.875rem" }}>
              ← Retour à la connexion
            </Link>
            <Stack
              direction={{ xs: "column", sm: "row" }}
              spacing={2}
              sx={{ mt: 2, alignItems: { xs: "stretch", sm: "center" }, justifyContent: "space-between" }}
            >
              <Typography sx={{ fontWeight: 700, letterSpacing: "-0.04em" }} variant="h5" component="span">
                oodhive
              </Typography>
              <Box sx={{ width: { xs: "100%", sm: "12rem" } }}>
                <ChoiceField
                  label="Apparence"
                  options={appearanceOptions}
                  value={appearance.id}
                  onChange={selectAppearance}
                />
              </Box>
            </Stack>
          </Box>

          <Paper
            variant="outlined"
            sx={{
              p: { xs: 2.5, sm: 4 },
              borderColor: "divider",
              borderTop: 4,
              borderTopColor: "primary.main",
              bgcolor: "background.paper",
            }}
          >
            <Stack spacing={2.5} sx={{ overflowWrap: "anywhere" }}>
              <Box>
                <Typography variant="overline" color="text.secondary">
                  Gestion de compte restreinte
                </Typography>
                <Typography id={`${id}-title`} component="h1" variant="h2" sx={{ fontSize: { xs: "1.75rem", sm: "2.25rem" } }}>
                  Réactivation et suivi de suppression
                </Typography>
              </Box>

              {notice && <Alert severity="info" role="status">{notice}</Alert>}
              {error && <Alert severity="error" role="alert">{error}</Alert>}

              {(reactivated || deletionCancelled) ? (
                <Stack spacing={2}>
                  <Button variant="contained" component={RouterLink} to="/login" fullWidth>
                    Se connecter à oodhive
                  </Button>
                </Stack>
              ) : session ? (
                <Stack spacing={2.5} data-testid="followup-status-panel">
                  <Typography variant="h6" component="h2">Suppression en cours (compte masqué)</Typography>
                  <Typography variant="body2" color="text.secondary">
                    Demande enregistrée le {formatDate(session.deletion_requested_at)}. Effacement définitif prévu le{" "}
                    <strong>{formatDate(session.erasure_due_at)}</strong>.
                  </Typography>
                  <Typography variant="body2" color="text.secondary">
                    Cet espace de suivi limité n’ouvre aucune session ordinaire sur oodhive.
                  </Typography>

                  <Divider />

                  <Stack spacing={1.5}>
                    <Stack direction={{ xs: "column", sm: "row" }} spacing={1} sx={{ justifyContent: "space-between", alignItems: { sm: "center" } }}>
                      <Typography variant="subtitle1" component="h3" sx={{ fontWeight: 700 }}>
                        Transferts en attente ({String(session.pending_transfers.length)})
                      </Typography>
                      <ActionButton emphasis="secondary" size="small" disabled={busy} onClick={handleRefreshStatus}>
                        Actualiser le suivi
                      </ActionButton>
                    </Stack>
                    {!session.transfers_complete && (
                      <Alert severity="warning">
                        Certains services sont momentanément indisponibles ; la liste des transferts peut être incomplète.
                      </Alert>
                    )}
                    {session.pending_transfers.length === 0 ? (
                      <Typography variant="body2" color="text.secondary">
                        Aucun transfert en attente.
                      </Typography>
                    ) : (
                      session.pending_transfers.map((tr) => (
                        <Paper key={tr.transfer_id} variant="outlined" sx={{ p: 2, bgcolor: "background.default" }}>
                          <Stack spacing={1}>
                            <Typography variant="subtitle2" component="h4">
                              {tr.scope === "organization" ? "Organisation" : "Projet"} : {tr.resource_name}
                            </Typography>
                            <Typography variant="body2" color="text.secondary">
                              Expire le {formatDate(tr.expires_at)}
                            </Typography>
                            <Box>
                              <ActionButton
                                emphasis="secondary"
                                size="small"
                                disabled={busy}
                                onClick={() => { handleCancelTransfer(tr); }}
                              >
                                Annuler ce transfert ({tr.resource_name})
                              </ActionButton>
                            </Box>
                          </Stack>
                        </Paper>
                      ))
                    )}
                  </Stack>

                  <Divider />

                  <Stack direction={{ xs: "column", sm: "row" }} spacing={1.5}>
                    <ActionButton disabled={busy} onClick={handleCancelDeletion}>
                      Annuler la suppression
                    </ActionButton>
                    <ActionButton emphasis="quiet" disabled={busy} onClick={handleCloseFollowUp}>
                      Fermer le suivi
                    </ActionButton>
                  </Stack>
                </Stack>
              ) : (
                <Stack component="form" spacing={2.5} onSubmit={handleSubmit} aria-busy={busy}>
                  <Stack
                    direction={{ xs: "column", sm: "row" }}
                    spacing={1}
                    role="group"
                    aria-label="Objectif de la démarche"
                  >
                    <ActionButton
                      emphasis={mode === "reactivate" ? "primary" : "secondary"}
                      aria-pressed={mode === "reactivate"}
                      onClick={() => { setMode("reactivate"); setError(null); }}
                    >
                      Réactiver un compte suspendu
                    </ActionButton>
                    <ActionButton
                      emphasis={mode === "follow_up" ? "primary" : "secondary"}
                      aria-pressed={mode === "follow_up"}
                      onClick={() => { setMode("follow_up"); setError(null); }}
                    >
                      Suivre une suppression en cours
                    </ActionButton>
                  </Stack>

                  <ChoiceField
                    label="Méthode de vérification"
                    value={proofKind}
                    onChange={(value) => {
                      const next = value === "code" ? "code" : "password";
                      if (next === "code") setPassword("");
                      setProofKind(next);
                    }}
                    options={[
                      { value: "password", label: "Mot de passe" },
                      { value: "code", label: "Code à 6 chiffres par e-mail (compte sans mot de passe)" },
                    ]}
                  />

                  <TextField
                    id={`${id}-email`}
                    name="email"
                    type="email"
                    autoComplete="email"
                    label="Adresse e-mail du compte"
                    value={email}
                    onChange={(e) => { setEmail(e.target.value); }}
                    required
                    fullWidth
                    disabled={busy}
                  />

                  {proofKind === "password" ? (
                    <TextField
                      id={`${id}-password`}
                      name="password"
                      type="password"
                      autoComplete="current-password"
                      label="Mot de passe"
                      value={password}
                      onChange={(e) => { setPassword(e.target.value); }}
                      required
                      fullWidth
                      disabled={busy}
                    />
                  ) : (
                    <Stack spacing={1.5}>
                      <Box>
                        <ActionButton
                          emphasis="secondary"
                          disabled={busy || !email.trim()}
                          onClick={handleSendCode}
                        >
                          Envoyer un code à 6 chiffres par e-mail
                        </ActionButton>
                      </Box>
                      <TextField
                        id={`${id}-email-code`}
                        name="verification_code"
                        autoComplete="one-time-code"
                        label="Code reçu par e-mail (6 chiffres)"
                        value={verificationCode}
                        onChange={(e) => { setVerificationCode(e.target.value); }}
                        required
                        fullWidth
                        disabled={busy}
                        slotProps={{ htmlInput: { inputMode: "numeric", maxLength: 6 } }}
                      />
                    </Stack>
                  )}

                  <TextField
                    id={`${id}-totp`}
                    name="totp_code"
                    autoComplete="one-time-code"
                    label="Code TOTP (si la double authentification est active)"
                    value={totpCode}
                    onChange={(e) => { setTotpCode(e.target.value); }}
                    fullWidth
                    disabled={busy}
                    slotProps={{ htmlInput: { inputMode: "numeric", maxLength: 6 } }}
                  />

                  <ActionButton type="submit" fullWidth size="large" disabled={busy}>
                    {mode === "reactivate" ? "Réactiver mon compte" : "Accéder au suivi limité"}
                  </ActionButton>
                </Stack>
              )}
            </Stack>
          </Paper>
        </Stack>
      </Container>
    </UiAppearanceSurface>
  );
}
