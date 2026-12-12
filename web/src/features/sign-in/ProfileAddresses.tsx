import { Alert, Button, Chip, Divider, Paper, Stack, Typography } from "@mui/material";
import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import {
  BrowserSignInError, confirmAddressLink, requestAddressLink, savedAddresses,
  type SavedAddress, type VerifiedBrowserAccount,
} from "./browserClient";

const resumeKey = "oodhive-pending-address";
const valid = /^[A-Za-z0-9_-]{43}$/;
const settings = "/account/settings";
const signIn = "/login?return_to=%2Faccount%2Fsettings";

// Strip the fragment before the router starts. Only an explicit sign-in
// handoff needs to survive a full document navigation in this tab.
export function takeAddressFragment(): string | null {
  if (typeof window === "undefined") return null;
  if (location.pathname !== settings || !location.hash || location.hash === "#double-authentification") return null;
  const token = location.hash.slice(1);
  history.replaceState(history.state, "", settings);
  try { sessionStorage.removeItem(resumeKey); } catch { /* No cross-document continuation. */ }
  return valid.test(token) ? token : "";
}

function resumedLink(): string | null {
  try {
    const raw = sessionStorage.getItem(resumeKey);
    if (!raw) return null;
    const [when, token] = raw.split(":");
    const age = Date.now() - Number(when);
    if (token && valid.test(token) && age >= 0 && age < 86_400_000) return token;
    sessionStorage.removeItem(resumeKey);
  } catch { /* Storage is optional; the original email still works. */ }
  return null;
}

export function AddressConfirmation({ initial, account, onVerified, onDismiss }: {
  initial: string | null; account?: VerifiedBrowserAccount | undefined;
  onVerified: () => void; onDismiss: () => void;
}) {
  const [token, setToken] = useState(() => initial ?? resumedLink());
  const [state, setState] = useState<"ready" | "saving" | "invalid" | "unavailable" | "verified">("ready");
  const active = useRef<AbortController | null>(null);
  useEffect(() => () => active.current?.abort(), []);

  function clear() {
    setToken(null);
    onDismiss();
    try { sessionStorage.removeItem(resumeKey); } catch { /* Nothing else to clear. */ }
  }

  async function confirm() {
    if (!account || !token || active.current) return;
    const request = new AbortController();
    active.current = request;
    setState("saving");
    try {
      await confirmAddressLink(account.bindingKeyId, token, request.signal);
      if (request.signal.aborted) return;
      clear();
      setState("verified");
      onVerified();
    } catch (error) {
      if (!request.signal.aborted) {
        setState(error instanceof BrowserSignInError && error.code === "address_unavailable" ? "invalid" : "unavailable");
      }
    } finally { active.current = null; }
  }

  if (state === "verified") return <Alert severity="success" role="status">Adresse e-mail vérifiée.</Alert>;
  if (token === null) return null;
  const busy = state === "saving";
  return <Paper variant="outlined" sx={{ p: 3 }}>
    <Stack spacing={2} sx={{ alignItems: "flex-start" }}>
      <Typography variant="h5" component="h2">Confirmer une adresse e-mail</Typography>
      {(!token || state === "invalid")
        ? <Alert severity="warning">Ce lien ne peut pas être utilisé avec ce compte. Connecte-toi au bon compte ou demande un nouveau lien dans tes adresses.</Alert>
        : <Typography>{account
          ? `Compte actuel : ${account.username}. Confirme uniquement si tu as demandé ce lien.`
          : "Connecte-toi au compte qui a demandé le lien, puis confirme l’adresse."}</Typography>}
      {state === "unavailable" && <Alert severity="warning">Confirmation indisponible. Réessaie plus tard.</Alert>}
      {account && token && state !== "invalid" && <Button variant="contained" disabled={busy}
        onClick={() => { void confirm(); }}>{busy ? "Confirmation…" : "Confirmer l’adresse"}</Button>}
      {token && <Button component={Link} to={signIn} disabled={busy} onClick={() => {
        try { sessionStorage.setItem(resumeKey, `${String(Date.now())}:${token}`); } catch { /* Reopen the email after sign-in. */ }
      }}>{account ? "Utiliser un autre compte" : "Se connecter et reprendre"}</Button>}
      <Button disabled={busy} onClick={clear}>Fermer</Button>
    </Stack>
  </Paper>;
}

export function ProfileAddresses({ bindingKeyId }: { bindingKeyId: string }) {
  const [rows, setRows] = useState<SavedAddress[]>();
  const [sent, setSent] = useState<Set<string>>(() => new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const active = useRef<AbortController | null>(null);
  useEffect(() => () => active.current?.abort(), []);

  async function perform(id?: string) {
    if (active.current) return;
    const request = new AbortController();
    active.current = request;
    setBusy(true);
    setError("");
    try {
      if (id) {
        await requestAddressLink(bindingKeyId, id, request.signal);
        if (!request.signal.aborted) setSent(previous => new Set(previous).add(id));
      } else {
        const addresses = await savedAddresses(bindingKeyId, request.signal);
        if (!request.signal.aborted) setRows(addresses);
      }
    } catch (failure) {
      if (!request.signal.aborted) setError(failure instanceof BrowserSignInError && failure.code === "too_many_attempts"
        ? "Un lien a déjà été demandé. Patiente une minute avant de réessayer."
        : "Impossible de terminer cette action. Actualise tes adresses et réessaie.");
    } finally {
      active.current = null;
      if (!request.signal.aborted) setBusy(false);
    }
  }

  return <Paper component="section" variant="outlined" sx={{ p: 3 }}>
    <Stack spacing={2} sx={{ alignItems: "flex-start" }}>
      <Typography component="h2" variant="h5">Adresses e-mail</Typography>
      {rows?.length === 0 && <Typography>Aucune adresse enregistrée.</Typography>}
      {rows?.map(row => <Stack key={row.id} spacing={1} sx={{ width: "100%", alignItems: "flex-start" }}>
        <Divider flexItem />
        <Typography sx={{ overflowWrap: "anywhere", maxWidth: "100%" }}>{row.email}</Typography>
        <Stack direction="row" spacing={1}>
          <Chip size="small" label={row.isPrimary ? "Principale" : "Secondaire"} />
          <Chip size="small" color={row.verified ? "success" : "default"} label={row.verified ? "Vérifiée" : "Non vérifiée"} />
        </Stack>
        {!row.verified && <>
          {sent.has(row.id) && <Typography role="status" variant="body2">Demande enregistrée. Consulte ta boîte de réception.</Typography>}
          <Button variant="outlined" disabled={busy} onClick={() => { void perform(row.id); }}
            aria-label={`${sent.has(row.id) ? "Renvoyer le lien" : "Vérifier"} : ${row.email}`}>
            {sent.has(row.id) ? "Renvoyer le lien" : "Envoyer un lien de vérification"}
          </Button>
        </>}
      </Stack>)}
      {error && <Alert severity="warning">{error}</Alert>}
      <Button disabled={busy} onClick={() => { void perform(); }}>{rows ? "Actualiser mes adresses" : "Afficher mes adresses"}</Button>
    </Stack>
  </Paper>;
}
