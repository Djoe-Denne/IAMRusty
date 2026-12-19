import { Alert, Box, Button, Container, Paper, Stack, Typography } from "@mui/material";
import { Link } from "react-router";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { ProfileEditor, type ProfileChanges } from "./ProfileEditor";

interface SavedProfile {
  username: string;
  email: string | null;
  avatar_url: string | null;
}

type SettingsRead =
  | { kind: "pending" | "unavailable" | "signed-out"; account?: never }
  | { kind: "verified"; account: SavedProfile };

function safeAvatarUrl(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  try {
    const url = new URL(value);
    if (url.protocol === "https:" && !url.username && !url.password && !url.hash) return url.href;
  } catch { /* Invalid external URLs must not reach an image request. */ }
  return undefined;
}

interface AccountSettingsViewProps {
  state: SettingsRead;
  onRetry: () => void;
  saving: boolean;
  saved: boolean;
  saveError: string | undefined;
  onSave: (changes: ProfileChanges) => Promise<boolean>;
  onResetSave: () => void;
  logoutState: "idle" | "pending" | "failed";
  onSignOut: () => void;
  signInMethods?: ReactNode;
  notice?: ReactNode;
}

export function AccountSettingsView({
  state, onRetry, saving, saved, saveError, onSave, onResetSave, logoutState, onSignOut, signInMethods, notice,
}: Readonly<AccountSettingsViewProps>) {
  const [editing, setEditing] = useState(false);
  const editButton = useRef<HTMLButtonElement>(null);
  const returnFocus = useRef(false);
  const avatar = state.account ? safeAvatarUrl(state.account.avatar_url) : undefined;
  useEffect(() => {
    if (!editing && returnFocus.current) {
      returnFocus.current = false;
      editButton.current?.focus();
    }
  }, [editing]);

  function closeEditor() {
    returnFocus.current = true;
    setEditing(false);
  }
  return (
    <Container maxWidth="sm" sx={{ py: 4 }}>
      <Stack spacing={3}>
        <nav aria-label="Navigation principale">
          <Stack direction="row" sx={{ flexWrap: "wrap" }} spacing={1}>
            <Button component={Link} to="/">oodhive</Button>
            {state.kind === "verified" && (
              <Button type="button" onClick={onSignOut} disabled={saving} aria-disabled={logoutState === "pending"}>
                {logoutState === "pending" ? "Déconnexion en cours…" : "Se déconnecter"}
              </Button>
            )}
          </Stack>
        </nav>
        {logoutState === "failed" && (
          <Alert severity="warning">Impossible de confirmer ta déconnexion. Utilise « Se déconnecter » pour réessayer.</Alert>
        )}
        <Typography variant="h4" component="h1">Paramètres du compte</Typography>
        {notice}
        {state.kind === "pending" && <Typography role="status">Chargement du compte…</Typography>}
        {state.kind === "unavailable" && (
          <Alert severity="warning" action={<Button color="inherit" onClick={onRetry}>Réessayer</Button>}>
            Le compte est momentanément indisponible. Réessaie.
          </Alert>
        )}
        {state.kind === "signed-out" && (
          <Stack spacing={2}>
            <Typography>Connecte-toi pour consulter ton compte.</Typography>
            <Button component={Link} to="/login?return_to=%2Faccount%2Fsettings">Se connecter</Button>
          </Stack>
        )}
        {state.kind === "verified" && (
          <Paper variant="outlined" sx={{ p: 3 }}>
            <Stack spacing={2} sx={{ overflowWrap: "anywhere" }}>
              <Typography variant="h5" component="h2">Profil enregistré</Typography>
              {avatar
                ? <Box component="img" src={avatar} alt={`Avatar de ${state.account.username}`}
                    referrerPolicy="no-referrer" sx={{ width: 80, height: 80, objectFit: "cover", borderRadius: "50%" }} />
                : <Typography color="text.secondary">Aucun avatar</Typography>}
              <Box>
                <Typography component="h3" variant="subtitle2">Nom d’utilisateur</Typography>
                <Typography>{state.account.username}</Typography>
              </Box>
              <Box>
                <Typography component="h3" variant="subtitle2">Adresse e-mail</Typography>
                <Typography>{state.account.email ?? "Aucune adresse e-mail"}</Typography>
              </Box>
              {!editing && <Button ref={editButton} type="button" onClick={() => {
                onResetSave();
                setEditing(true);
              }}>Modifier le profil</Button>}
              {saved && !editing && <Typography role="status">Le profil a été enregistré.</Typography>}
              {editing && <ProfileEditor saved={state.account} saving={saving} error={saveError}
                onSave={onSave} onSaved={closeEditor} onCancel={() => {
                  onResetSave();
                  closeEditor();
                }} />}
            </Stack>
          </Paper>
        )}
        {state.kind === "verified" && signInMethods}
      </Stack>
    </Container>
  );
}
