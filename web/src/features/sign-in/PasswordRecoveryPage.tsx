import { Alert, Button, Container, Paper, Stack, TextField, Typography } from "@mui/material";
import { useEffect, useId, useRef, useState, type SyntheticEvent } from "react";
import { Link, useLocation } from "react-router";
import { UiAppearanceSurface, useUiAppearance } from "../../shared/ui/UiAppearanceProvider";
import { formValue } from "../../shared/forms/formValue";
import { recoverPassword, type RecoveryResult } from "./passwordRecoveryClient";

type RecoveryEntry =
  | { kind: "request" }
  | { kind: "checking" | "invalid-link" | "throttled" | "unavailable" }
  | { kind: "confirm"; token: string };

const feedback = {
  "invalid-input": "Vérifie les informations saisies puis réessaie.",
  throttled: "Trop de tentatives. Patiente un instant avant de réessayer.",
  unavailable: "Le service est momentanément indisponible. Réessaie dans quelques instants.",
};

function RecoveryForm({ entry, onRetry }: Readonly<{ entry: RecoveryEntry; onRetry: () => void }>) {
  const active = useRef<AbortController | null>(null);
  const resultHeading = useRef<HTMLHeadingElement>(null);
  const checkingStatus = useRef<HTMLParagraphElement>(null);
  const newPassword = useRef<HTMLInputElement>(null);
  const errorId = useId();
  const [result, setResult] = useState<RecoveryResult>();
  const [pending, setPending] = useState(false);
  const changed = result === "ok" && entry.kind === "confirm";
  useEffect(() => () => active.current?.abort(), []);

  useEffect(() => {
    if (!changed) return;
    resultHeading.current?.focus();
  }, [changed]);
  useEffect(() => {
    if (entry.kind === "checking") checkingStatus.current?.focus();
    if (entry.kind === "confirm" && !pending && result === "invalid-input") newPassword.current?.focus();
  }, [entry.kind, pending, result]);

  async function submit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (active.current || (entry.kind !== "request" && entry.kind !== "confirm")) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const controller = new AbortController();
    active.current = controller;
    setResult(undefined);
    setPending(true);
    try {
      const request = entry.kind === "request"
        ? recoverPassword("request", { email: formValue(data, "email") }, controller.signal)
        : recoverPassword("confirm", {
            token: entry.token, new_password: formValue(data, "new-password"),
          }, controller.signal);
      const next = await request;
      if (!controller.signal.aborted) {
        if (entry.kind === "confirm") form.reset();
        setResult(next);
      }
    } catch {
      if (!controller.signal.aborted) setResult("unavailable");
    } finally {
      if (!controller.signal.aborted) {
        active.current = null;
        setPending(false);
      }
    }
  }

  if (changed) return <>
    <Typography ref={resultHeading} tabIndex={-1} component="h2" variant="h6">
      Mot de passe réinitialisé
    </Typography>
    <Typography role="status">Le mot de passe a été réinitialisé. Connecte-toi avec ton nouveau mot de passe.</Typography>
    <Button component={Link} to="/login" replace variant="contained">Se connecter</Button>
  </>;

  if (entry.kind === "invalid-link" || result === "invalid-link") return <>
    <Alert severity="warning">Ce lien est invalide, a expiré ou a déjà été utilisé.</Alert>
    <Button component={Link} to="/reset-password" replace variant="contained">Demander un nouveau lien</Button>
  </>;

  if (entry.kind === "unavailable" || entry.kind === "throttled") return <>
    <Alert severity="warning">{feedback[entry.kind]}</Alert>
    <Button onClick={onRetry}>Réessayer</Button>
  </>;

  if (entry.kind === "checking") return (
    <Typography component="p" ref={checkingStatus} tabIndex={-1} role="status">Vérification du lien…</Typography>
  );

  return (
    <Stack component="form" spacing={2} sx={{ width: "100%" }}
      onSubmit={(event) => { void submit(event); }} aria-busy={pending}>
      {result === "ok" && (
        <Typography role="status">Si cette adresse est associée à un compte, un lien de réinitialisation lui sera envoyé.</Typography>
      )}
      {result && result !== "ok" && <Alert id={errorId} severity="warning">
        {result === "invalid-input" && entry.kind === "confirm"
          ? "Le nouveau mot de passe ne respecte pas les critères indiqués." : feedback[result]}
      </Alert>}
      {entry.kind === "request" ? (
        <TextField name="email" label="Adresse e-mail" type="email" autoComplete="email" autoFocus required disabled={pending} />
      ) : (
        <TextField name="new-password" label="Nouveau mot de passe" type="password" autoComplete="new-password"
          inputRef={newPassword} autoFocus error={result === "invalid-input"}
          helperText="Au moins 8 caractères, avec des lettres et des chiffres."
          slotProps={{ inputLabel: { required: false },
            htmlInput: result === "invalid-input" ? { minLength: 8, "aria-describedby": errorId } : { minLength: 8 },
          }} required disabled={pending} />
      )}
      {pending && <Typography role="status">Demande en cours…</Typography>}
      <Button type="submit" variant="contained" disabled={pending}>
        {entry.kind === "request" ? "Envoyer le lien" : "Réinitialiser le mot de passe"}
      </Button>
    </Stack>
  );
}

function initialRecoveryEntry(hash: string, token: string | undefined): RecoveryEntry {
  if (!hash) return { kind: "request" };
  if (token) return { kind: "checking" };
  return { kind: "invalid-link" };
}

function RecoveryJourney({ hash }: Readonly<{ hash: string }>) {
  const tokens = new URLSearchParams(hash.slice(1)).getAll("token");
  const token = tokens.length === 1 ? tokens[0] : undefined;
  const [entry, setEntry] = useState<RecoveryEntry>(initialRecoveryEntry(hash, token));
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (hash && window.location.hash === hash) {
      window.history.replaceState(window.history.state, "", "/reset-password");
    }
    if (!token) return;
    const controller = new AbortController();
    void recoverPassword("validate", { token }, controller.signal).then(result => {
      if (controller.signal.aborted) return;
      if (result === "ok") setEntry({ kind: "confirm", token });
      else if (result === "invalid-input") setEntry({ kind: "invalid-link" });
      else setEntry({ kind: result });
    }).catch(() => {
      if (!controller.signal.aborted) setEntry({ kind: "unavailable" });
    });
    return () => { controller.abort(); };
  }, [attempt, hash, token]);

  return <RecoveryForm entry={entry} onRetry={() => {
    setEntry({ kind: "checking" });
    setAttempt(value => value + 1);
  }} />;
}

export function PasswordRecoveryPage() {
  const { appearance } = useUiAppearance();
  const location = useLocation();
  return (
    <UiAppearanceSurface appearance={appearance}>
      <Container maxWidth="sm" sx={{ py: 4 }}>
        <Paper variant="outlined" sx={{ p: 3 }}>
          <Stack spacing={2} sx={{ alignItems: "flex-start" }}>
            <Typography variant="h4" component="h1">Réinitialisation du mot de passe</Typography>
            <RecoveryJourney key={location.key} hash={location.hash} />
            <Button component={Link} to="/" replace>Retour à l’accueil</Button>
          </Stack>
        </Paper>
      </Container>
    </UiAppearanceSurface>
  );
}
