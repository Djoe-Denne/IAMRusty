import { Alert, Box, Stack, TextField, Typography } from "@mui/material";
import { useRef, useState } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";
import { now, type Change, type Outcome } from "./administration";
import { uuid } from "./contract";

type Issued = NonNullable<Outcome["reference"]>;

function PrivateLinks({ issued }: Readonly<{ issued: Issued }>) {
  const [notice, setNotice] = useState("");
  async function copy(destination: "login" | "settings") {
    if (!issued.entry || now() >= issued.expires) return;
    const path = destination === "login" ? `/login?entry=${issued.entry}` : `/account/settings#work=${issued.entry}`;
    try {
      await navigator.clipboard.writeText(new URL(path, window.location.origin).href);
      setNotice(destination === "login" ? "Lien de connexion copié." : "Lien d’association copié.");
    } catch {
      setNotice("Copie impossible. Autorisez l’accès au presse-papiers puis réessayez.");
    }
  }
  return (
    <Stack spacing={1}>
      <Typography>Référence : {issued.id}</Typography>
      <Typography>Expiration : {new Date(issued.expires * 1000).toLocaleString("fr-FR")}</Typography>
      {issued.entry && <>
        <Typography>
          Partagez le lien uniquement par canal privé. Après avoir quitté cette page, vous ne pourrez plus le copier.
          Conservez l’identifiant pour révoquer le lien.
        </Typography>
        <Box sx={{ display: "flex", flexWrap: "wrap", gap: 1 }}>
          <ActionButton emphasis="secondary" onClick={() => { void copy("login"); }}>Copier le lien de connexion</ActionButton>
          <ActionButton emphasis="secondary" onClick={() => { void copy("settings"); }}>Copier le lien d’association</ActionButton>
        </Box>
        <Typography role="status">{notice}</Typography>
      </>}
    </Stack>
  );
}

export function References({ issued, enabled, submit, forget }: Readonly<{
  issued: Issued | undefined; enabled: boolean; submit: (change: Change) => void; forget: () => void;
}>) {
  const [id, setId] = useState(issued?.id ?? "");
  const [confirm, setConfirm] = useState(false);
  const revoke = useRef<HTMLButtonElement>(null);
  return (
    <Stack component="section" spacing={2}>
      <Typography variant="h5" component="h2" tabIndex={-1} data-reference-focus>Liens de l’organisation</Typography>
      <Typography>Un lien permet de choisir une connexion active de cette organisation. Il ne donne aucun droit.</Typography>
      {issued ? <>
        <PrivateLinks issued={issued} />
        <Box><ActionButton emphasis="quiet" onClick={forget}>Masquer et oublier les liens</ActionButton></Box>
      </> : <Box>
        <ActionButton disabled={!enabled} onClick={() => {
          submit({ fact: "issue", id: crypto.randomUUID(), expires: now() + 600 });
        }}>Créer une référence de 10 minutes</ActionButton>
      </Box>}
      {!enabled && <Typography>Activez une connexion pour partager un lien.</Typography>}
      <TextField fullWidth name="reference_id" label="ID de référence" value={id} autoComplete="off"
        onChange={event => { setConfirm(false); setId(event.target.value.trim().toLowerCase()); }}
        error={!!id && !uuid(id)} helperText="Utilisez l’identifiant, pas le lien privé." />
      <Box>
        <ActionButton color="error" emphasis="secondary" disabled={!uuid(id)} aria-expanded={confirm} ref={revoke}
          onClick={() => { setConfirm(!confirm); }}>Révoquer la référence</ActionButton>
      </Box>
      {confirm && <Alert severity="warning">
        Les deux liens de cette référence cesseront de fonctionner.
        <Box sx={{ display: "flex", gap: 1, flexWrap: "wrap", mt: 1 }}>
          <ActionButton autoFocus emphasis="secondary" onClick={() => {
            setConfirm(false);
            revoke.current?.focus();
          }}>Annuler</ActionButton>
          <ActionButton color="error" onClick={() => { submit({ fact: "withdraw", id, expires: 0 }); }}>
            Confirmer le retrait
          </ActionButton>
        </Box>
      </Alert>}
    </Stack>
  );
}
