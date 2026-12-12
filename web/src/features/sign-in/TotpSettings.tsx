import { Alert, Button, Paper, Stack, TextField, Typography } from "@mui/material";
import { QRCodeSVG } from "qrcode.react";
import { RecoveryCode, ReplaceApp } from "./AuthenticatorChange";
import { useLocation } from "react-router";
import { useCallback, useEffect, useId, useRef, useState, type SyntheticEvent } from "react";
import {
  BrowserSignInError, browserBeginTotp, browserCancelTotp, browserConfirmTotp, browserTotpStatus,
  type BrowserTotpEnrollment, type BrowserTotpStatus,
} from "./browserClient";

type Status =
  | { kind: "loading" | "unavailable" }
  | { kind: "ready"; factor: BrowserTotpStatus };

function errorCode(error: unknown) {
  return error instanceof BrowserSignInError ? error.code : undefined;
}

export function TotpSettings({ bindingKeyId, username, owner }: { bindingKeyId: string; username: string; owner: string }) {
  const heading = useId();
  const messageId = useId();
  const active = useRef<AbortController | null>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const setupInstructions = useRef<HTMLParagraphElement>(null);
  const activationStatus = useRef<HTMLDivElement>(null);
  const passwordInput = useRef<HTMLInputElement>(null);
  const startButton = useRef<HTMLButtonElement>(null);
  const retryButton = useRef<HTMLButtonElement>(null);
  const focusAfterAction = useRef<"setup" | "result" | null>(null);
  const [status, setStatus] = useState<Status>({ kind: "loading" });
  const [enrollment, setEnrollment] = useState<BrowserTotpEnrollment>();
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState("");
  const [recovery, setRecovery] = useState("");
  const { hash } = useLocation();

  useEffect(() => {
    if (hash === "#double-authentification" && status.kind === "ready") headingRef.current?.focus();
  }, [hash, status.kind]);

  const readStatus = useCallback((signal: AbortSignal) =>
    browserTotpStatus(bindingKeyId, signal).then(
      factor => { if (!signal.aborted) setStatus({ kind: "ready", factor }); },
      () => { if (!signal.aborted) setStatus({ kind: "unavailable" }); },
    ), [bindingKeyId]);

  const refresh = useCallback(() => {
    active.current?.abort();
    const request = new AbortController();
    active.current = request;
    void readStatus(request.signal).finally(() => {
      if (active.current === request) active.current = null;
    });
  }, [readStatus]);

  useEffect(() => {
    refresh();
    return () => active.current?.abort();
  }, [refresh]);

  useEffect(() => {
    if (pending || status.kind === "loading" || !focusAfterAction.current) return;
    const formTarget = focusAfterAction.current === "setup" ? setupInstructions.current : passwordInput.current;
    focusAfterAction.current = null;
    (formTarget ?? activationStatus.current ?? startButton.current ?? retryButton.current ?? headingRef.current)?.focus();
  }, [enrollment, pending, status]);

  async function run(action: "begin" | "confirm" | "cancel") {
    if (active.current) return;
    const request = new AbortController();
    active.current = request;
    const { signal } = request;
    focusAfterAction.current = action === "begin" ? "setup" : "result";
    setMessage("");
    setPending(true);
    setPassword("");
    setCode("");
    try {
      if (action === "begin") {
        const setup = await browserBeginTotp(bindingKeyId, signal);
        if (!signal.aborted) setEnrollment(setup);
      } else if (enrollment && action === "confirm") {
        const recoveryCode = await browserConfirmTotp(bindingKeyId, enrollment, password, code, signal);
        if (!signal.aborted) {
          setRecovery(recoveryCode);
          setEnrollment(undefined);
          setStatus({ kind: "ready", factor: { enabled: true, enrollmentAvailable: false } });
        }
      } else if (enrollment) {
        setEnrollment(undefined);
        await browserCancelTotp(bindingKeyId, enrollment.id, signal);
        if (!signal.aborted) {
          setStatus({ kind: "loading" });
          await readStatus(signal);
        }
      }
    } catch (error) {
      if (signal.aborted) return;
      const reason = errorCode(error);
      if (action === "confirm" && (reason === "invalid_credentials" || reason === "invalid_totp_confirmation")) {
        setMessage("Le mot de passe ou le code est incorrect. Saisis à nouveau ton mot de passe actuel et le code à 6 chiffres affiché dans ton application.");
      } else if (action === "confirm" && reason === "totp_throttled") {
        setMessage("Trop de tentatives. Patiente un instant avant de réessayer.");
      } else {
        setEnrollment(undefined);
        setMessage(reason === "enrollment_not_found" ? "Cette configuration n’est plus disponible."
          : action === "cancel" ? "Annulation non confirmée."
          : action === "confirm" ? "Activation non confirmée."
          : "Impossible de démarrer la configuration.");
        setStatus({ kind: "loading" });
        await readStatus(signal);
      }
    } finally {
      if (!signal.aborted) {
        active.current = null;
        setPending(false);
      }
    }
  }

  function confirm(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (password.trim() && /^[0-9]{6}$/.test(code)) void run("confirm");
  }

  return (
    <Paper component="section" id="double-authentification" aria-labelledby={heading} variant="outlined" sx={{ p: 3 }}>
      <Stack spacing={2} sx={{ alignItems: "flex-start" }}>
        <Typography id={heading} ref={headingRef} tabIndex={-1} variant="h6" component="h2">Double authentification</Typography>
        {message && <Alert id={messageId} severity="warning">{message}</Alert>}
        {status.kind === "loading" && <Typography role="status">Vérification de la double authentification…</Typography>}
        {status.kind === "unavailable" && <>
          <Typography role="status">L’état de la double authentification n’a pas pu être vérifié.</Typography>
          <Button ref={retryButton} type="button" disabled={pending} onClick={() => {
            focusAfterAction.current = "result";
            setStatus({ kind: "loading" });
            refresh();
          }}>Réessayer</Button>
        </>}
        {status.kind === "ready" && status.factor.enabled && (
          <Alert ref={activationStatus} tabIndex={-1} severity="success" role="status">
            La double authentification est activée.
          </Alert>
        )}
        {recovery && <RecoveryCode value={recovery} onDone={() => { setRecovery(""); }} />}
        {status.kind === "ready" && status.factor.enabled && !recovery && <ReplaceApp bindingKeyId={bindingKeyId} owner={owner} />}
        {status.kind === "ready" && !status.factor.enabled && !status.factor.enrollmentAvailable && (
          <Typography>La configuration n’est pas disponible pour ce compte.</Typography>
        )}
        {status.kind === "ready" && status.factor.enrollmentAvailable && !enrollment && <>
          <Typography>Ajoute un code temporaire à tes prochaines connexions par mot de passe.</Typography>
          <Button ref={startButton} variant="outlined" type="button" disabled={pending} onClick={() => { void run("begin"); }}>
            Activer la double authentification
          </Button>
        </>}
        {enrollment && (
          <Stack component="form" onSubmit={confirm} spacing={2} aria-describedby={message ? messageId : undefined}>
            <Typography ref={setupInstructions} tabIndex={-1}>
              Dans ton application d’authentification, scanne ce QR code pour ajouter ton compte.
            </Typography>
            <QRCodeSVG value={enrollment.uri} size={208} level="M" marginSize={4}
              role="img" aria-label="QR code pour l’application d’authentification"
              style={{ display: "block", maxWidth: "100%", height: "auto" }} />
            <Typography>
              Pour une saisie manuelle, utilise le nom {enrollment.issuer} — {username} et choisis un code
              basé sur le temps (6 chiffres, 30 secondes, SHA-1).
            </Typography>
            <Typography sx={{ overflowWrap: "anywhere" }}>Clé de configuration : <code>{enrollment.key}</code></Typography>
            <Typography>Saisis ton mot de passe actuel et le code affiché pour terminer l’activation.</Typography>
            <TextField inputRef={passwordInput} name="current-password" label="Mot de passe actuel"
              type="password" autoComplete="current-password" value={password} disabled={pending}
              onChange={event => { setPassword(event.target.value); }} slotProps={{ htmlInput: { required: true } }} />
            <TextField name="totp-code" label="Code de l’application" autoComplete="one-time-code" value={code}
              disabled={pending} onChange={event => { setCode(event.target.value); }}
              slotProps={{ htmlInput: { required: true, inputMode: "numeric", maxLength: 6, pattern: "[0-9]{6}" } }} />
            <Stack direction="row" spacing={1}>
              <Button variant="contained" type="submit" disabled={pending}>Activer</Button>
              <Button type="button" disabled={pending} onClick={() => { void run("cancel"); }}>Annuler</Button>
            </Stack>
          </Stack>
        )}
      </Stack>
    </Paper>
  );
}
