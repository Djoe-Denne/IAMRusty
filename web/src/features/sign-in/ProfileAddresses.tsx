import { Alert, Button, Chip, Divider, Paper, Stack, Typography } from "@mui/material";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link } from "react-router";
import {
  BrowserSignInError, confirmAddressLink, requestAddressLink, savedAddresses,
  type SavedAddress, type VerifiedBrowserAccount,
} from "./browserClient";

const resumeKey = "oodhive-pending-address";
const valid = /^[A-Za-z0-9_-]{43}$/;
const settings = "/account/settings";
const signIn = "/login?return_to=%2Faccount%2Fsettings";
const sendLabel = (sent: boolean) => sent ? "Renvoyer le lien" : "Envoyer un lien de vérification";

// Strip the fragment before the router starts. Only an explicit sign-in
// handoff needs to survive a full document navigation in this tab.
function takeAddressFragment(): string | null {
  if (typeof window === "undefined") return null;
  if (location.pathname !== settings || !location.hash || location.hash === "#double-authentification"
    || location.hash.startsWith("#work=")) return null;
  const token = location.hash.slice(1);
  history.replaceState(history.state, "", settings);
  return valid.test(token) ? token : "";
}

let initialFragment = takeAddressFragment();

function resumedLink(): string | null {
  try {
    const raw = sessionStorage.getItem(resumeKey);
    if (!raw) return null;
    const [when, token] = raw.split(":");
    const age = Date.now() - Number(when);
    if (token && valid.test(token) && age >= 0 && age < 86_400_000) return token;
  } catch { /* Storage is optional; the original email still works. */ }
  return null;
}

export function useAddressLink() {
  const [link, setLink] = useState(() => ({ token: initialFragment ?? resumedLink(), revision: 0 }));
  useLayoutEffect(() => {
    initialFragment = null;
    try { sessionStorage.removeItem(resumeKey); } catch { /* Optional sign-in handoff. */ }
    // Pasting another mail link into an open settings tab is a same-document
    // navigation. A new entry unmounts and cancels any previous confirmation.
    function receive() {
      const token = takeAddressFragment();
      if (token !== null) setLink(previous => ({ token, revision: previous.revision + 1 }));
    }
    window.addEventListener("hashchange", receive);
    return () => { window.removeEventListener("hashchange", receive); };
  }, []);
  return { link, dismiss: () => { setLink(previous => ({ ...previous, token: null })); } };
}

export function AddressConfirmation({ token, account, onVerified, onDismiss }: Readonly<{
  token: string | null; account?: VerifiedBrowserAccount | undefined;
  onVerified: () => void; onDismiss: () => void;
}>) {
  const [state, setState] = useState<"ready" | "saving" | "invalid" | "unavailable" | "verified">("ready");
  const active = useRef<AbortController | null>(null);
  useEffect(() => () => active.current?.abort(), []);

  async function confirm() {
    if (!account || !token || active.current) return;
    const request = new AbortController();
    active.current = request;
    setState("saving");
    try {
      await confirmAddressLink(account.bindingKeyId, token, request.signal);
      if (request.signal.aborted) return;
      onDismiss();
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
      <Button disabled={busy} onClick={onDismiss}>Fermer</Button>
    </Stack>
  </Paper>;
}

export function ProfileAddresses({ bindingKeyId }: Readonly<{ bindingKeyId: string }>) {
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
        if (!request.signal.aborted) {
          setRows(addresses);
          setSent(previous => new Set(addresses.filter(row => !row.verified && previous.has(row.id)).map(row => row.id)));
        }
      }
    } catch (error_) {
      if (!request.signal.aborted) setError(error_ instanceof BrowserSignInError && error_.code === "too_many_attempts"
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
            aria-label={`${sendLabel(sent.has(row.id))} : ${row.email}`}>
            {sendLabel(sent.has(row.id))}
          </Button>
        </>}
      </Stack>)}
      {error && <Alert severity="warning">{error}</Alert>}
      <Button disabled={busy} onClick={() => { void perform(); }}>{rows ? "Actualiser mes adresses" : "Afficher mes adresses"}</Button>
    </Stack>
  </Paper>;
}
