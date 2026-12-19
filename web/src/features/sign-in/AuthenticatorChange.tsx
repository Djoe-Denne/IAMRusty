import { Alert, Button, Container, Paper, Stack, TextField, Typography } from "@mui/material";
import { QRCodeSVG } from "qrcode.react";
import { useEffect, useRef, useState, type SyntheticEvent } from "react";
import { useNavigate } from "react-router";
import { UiAppearanceSurface, useUiAppearance } from "../../shared/ui/UiAppearanceProvider";
import {
  BrowserSignInError, cancelApp, confirmApp, prepareApp, requestReplacement,
  type AppChange, type BrowserTotpEnrollment, type SignInSource,
} from "./browserClient";

const pendingKey = "oodhive-app-replacement";

function CopyableValue({ label, value }: Readonly<{ label: string; value: string }>) {
  return <TextField fullWidth multiline label={label} value={value} autoComplete="off"
    onFocus={event => { event.target.select(); }}
    slotProps={{
      input: { readOnly: true, sx: { fontFamily: "monospace" } },
      htmlInput: { dir: "ltr", spellCheck: false },
    }} />;
}

export function ManualSetup({ setup, username }: Readonly<{ setup: BrowserTotpEnrollment; username?: string }>) {
  return <>
    <Typography>
      Pour une saisie manuelle, utilise le nom {setup.issuer}{username && ` — ${username}`} et choisis un code
      basé sur le temps (6 chiffres, 30 secondes, SHA-1).
    </Typography>
    <CopyableValue label="Clé de configuration" value={setup.key} />
  </>;
}

export function RecoveryCode({ value, onDone }: Readonly<{ value: string; onDone: () => void }>) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => { heading.current?.focus(); }, []);
  return <Stack spacing={1.5} sx={{ width: "100%", alignItems: "flex-start" }}>
    <Typography ref={heading} component="h3" variant="subtitle1" tabIndex={-1}>Garde ton code de secours</Typography>
    <Typography variant="body2">Ce code à usage unique ne sera plus affiché. Garde-le dans un endroit sûr, séparé du téléphone qui contient ton application.</Typography>
    <CopyableValue label="Nouveau code de secours" value={value} />
    <Button variant="contained" onClick={onDone}>J’ai enregistré mon code</Button>
  </Stack>;
}

function submitLabel(busy: boolean, setup: BrowserTotpEnrollment | undefined, lost: boolean): string {
  if (busy) return "Vérification…";
  if (setup) return "Confirmer la nouvelle application";
  if (lost) return "Vérifier le code de secours";
  return "Configurer la nouvelle application";
}

function ChangeForm({ change, onBack }: Readonly<{ change: AppChange; onBack: () => void }>) {
  const lost = change.kind === "recover";
  const [setup, setSetup] = useState<BrowserTotpEnrollment>();
  const [proof, setProof] = useState("");
  const [result, setResult] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);

  async function cancelChange(signal: AbortSignal) {
    if (setup) await cancelApp(change, setup.id, signal);
    if (!signal.aborted) onBack();
  }

  async function confirmChange(current: BrowserTotpEnrollment, signal: AbortSignal) {
    const code = await confirmApp(change, current.id, proof, signal);
    if (signal.aborted) return;
    setSetup(undefined);
    setResult(code);
    if (!lost) clearIntent();
  }

  async function prepareChange(signal: AbortSignal) {
    const next = await prepareApp(change, proof.trim(), signal);
    if (!signal.aborted) setSetup(next);
  }

  function failChange(error: unknown, cancel: boolean, signal: AbortSignal) {
    if (signal.aborted) return;
    const code = error instanceof BrowserSignInError ? error.code : "";
    if (cancel) {
      onBack();
      return;
    }
    if (code === "too_many_attempts") {
      setError("Trop de tentatives. Patiente avant de réessayer.");
      return;
    }
    if (code === "invalid_code" || code === "invalid_credentials") {
      setError(setup ? "Vérifie le code de ta nouvelle application." : "Code de secours non valide ou déjà utilisé.");
      return;
    }
    setError("Opération non confirmée. Recommence la connexion pour vérifier l’état de ton compte.");
  }

  async function run(cancel: boolean) {
    if (request.current) return;
    const controller = new AbortController();
    const { signal } = controller;
    request.current = controller;
    setBusy(true);
    setError("");
    setProof("");
    try {
      if (cancel) await cancelChange(signal);
      else if (setup) await confirmChange(setup, signal);
      else await prepareChange(signal);
    } catch (error_) {
      failChange(error_, cancel, signal);
    } finally {
      request.current = null;
      if (!signal.aborted) setBusy(false);
    }
  }

  function submit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (setup ? /^\d{6}$/.test(proof) : !lost || proof.trim()) void run(false);
  }

  function content() {
    if (setup) return <>
      <Typography>Scanne ce QR code avec ta nouvelle application. L’ancienne reste active jusqu’à la confirmation.</Typography>
      <QRCodeSVG value={setup.uri} size={192} marginSize={4} level="M" role="img"
        aria-label="QR code pour la nouvelle application" style={{ maxWidth: "100%", height: "auto" }} />
      <ManualSetup setup={setup} />
      <TextField name="new-app-code" label="Code de la nouvelle application" value={proof} required autoFocus
        onChange={event => { setProof(event.target.value); }} disabled={busy} autoComplete="one-time-code"
        slotProps={{ htmlInput: { inputMode: "numeric", pattern: "[0-9]{6}", maxLength: 6 } }} />
      <Typography variant="body2" color="text.secondary">
        {lost ? "Toutes tes sessions seront fermées." : "Seule cette session restera ouverte."} Un nouveau code de secours remplacera le précédent.
      </Typography>
    </>;
    if (lost) return <>
      <Typography>Utilise le dernier code de secours que tu as enregistré et qui n’a pas encore servi.</Typography>
      <TextField name="recovery-code" label="Code de secours" type="password" autoComplete="off" autoFocus
        required value={proof} disabled={busy} onChange={event => { setProof(event.target.value); }}
        slotProps={{ htmlInput: { maxLength: 64, autoCapitalize: "none", spellCheck: false } }} />
      <Typography variant="body2" color="text.secondary">Le lien de réinitialisation du mot de passe ne remplace pas ce code.</Typography>
    </>;
    return <Typography>Configure une nouvelle application pour ce compte. La double authentification restera activée.</Typography>;
  }

  if (result) return <Stack spacing={2}>
    <Alert severity="success" role="status">{lost
      ? "Nouvelle application confirmée. Toutes les sessions ont pris fin. Reconnecte-toi avec ta nouvelle application."
      : "Application remplacée. Tes autres sessions ont pris fin."}</Alert>
    <RecoveryCode value={result} onDone={() => {
      setResult("");
      if (lost) window.location.replace("/login");
      else onBack();
    }} />
  </Stack>;

  return <Stack component="form" onSubmit={submit} spacing={2} sx={{ width: "100%" }}>
    {content()}
    {error && <Alert severity="warning">{error}</Alert>}
    <Stack direction="row" useFlexGap sx={{ gap: 1, flexWrap: "wrap" }}>
      <Button variant="contained" type="submit" disabled={busy}>
        {submitLabel(busy, setup, lost)}
      </Button>
      <Button type="button" disabled={busy} onClick={() => { void run(true); }}>Annuler</Button>
    </Stack>
  </Stack>;
}

function clearIntent() {
  try { sessionStorage.removeItem(pendingKey); } catch { /* No retained intent. */ }
}

function readIntent(owner: string, bindingKeyId: string): string | null {
  try {
    const [account, request, timestamp, originalKey] = (sessionStorage.getItem(pendingKey) ?? "").split(":");
    const age = Date.now() - Number(timestamp);
    if (account === owner && originalKey && originalKey !== bindingKeyId
      && request && /^[a-f0-9-]{36}$/i.test(request) && age >= 0 && age < 600_000) return request;
  } catch { /* A fresh attempt can be started. */ }
  return null;
}

export function ReplaceApp({ bindingKeyId, owner }: Readonly<{ bindingKeyId: string; owner: string }>) {
  const [intent, setIntent] = useState(() => readIntent(owner, bindingKeyId));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const active = useRef<AbortController | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const navigate = useNavigate();
  useEffect(() => () => active.current?.abort(), []);
  useEffect(() => {
    if (intent) heading.current?.focus();
    else clearIntent();
  }, [intent]);

  async function start() {
    if (active.current) return;
    const controller = new AbortController();
    active.current = controller;
    setBusy(true);
    setError(false);
    try {
      const id = await requestReplacement(bindingKeyId, controller.signal);
      if (controller.signal.aborted) return;
      sessionStorage.setItem(pendingKey, `${owner}:${id}:${String(Date.now())}:${bindingKeyId}`);
      await navigate("/login?return_to=%2Faccount%2Fsettings");
    } catch {
      if (!controller.signal.aborted) setError(true);
    } finally {
      active.current = null;
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  return <Stack spacing={1.5} sx={{ width: "100%", alignItems: "flex-start" }}>
    <Typography ref={heading} component="h3" variant="subtitle1" tabIndex={-1}>Changer d’application</Typography>
    {intent ? <ChangeForm change={{ kind: "replace", keyId: bindingKeyId, requestId: intent }}
      onBack={() => { clearIntent(); setIntent(null); }} /> : <>
      <Typography variant="body2">Garde ton ancienne application à portée de main. Reconnecte-toi et saisis son code avant de configurer la nouvelle.</Typography>
      {error && <Alert severity="warning">Impossible de préparer le changement. Réessaie.</Alert>}
      <Button variant="outlined" disabled={busy} onClick={() => { void start(); }}>Me reconnecter pour changer d’application</Button>
    </>}
  </Stack>;
}

export function LostApp({ onBack, source = "password", workKeyId }: Readonly<{
  onBack: () => void; source?: SignInSource; workKeyId?: string | undefined;
}>) {
  const { appearance } = useUiAppearance();
  return <UiAppearanceSurface appearance={appearance}>
    <Container component="main" maxWidth="sm" sx={{ py: 6 }}>
      <Paper variant="outlined" sx={{ p: { xs: 2, sm: 4 } }}>
        <Stack spacing={3}>
          <Typography component="h1" variant="h4">Récupérer l’accès à mon compte</Typography>
          <ChangeForm change={{ kind: "recover", source, keyId: workKeyId }} onBack={onBack} />
        </Stack>
      </Paper>
    </Container>
  </UiAppearanceSurface>;
}
