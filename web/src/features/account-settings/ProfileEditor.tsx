import { Alert, Box, Button, Stack, TextField, Typography } from "@mui/material";
import { useId, useRef, useEffect, useState, type SyntheticEvent } from "react";

export interface ProfileChanges {
  username?: string;
  avatar_url?: string | null;
}

interface ProfileEditorProps {
  saved: { username: string; avatar_url: string | null };
  saving: boolean;
  error: string | undefined;
  onSave: (changes: ProfileChanges) => Promise<boolean>;
  onCancel: () => void;
  onSaved: () => void;
}

function errorMessage(error: string): string {
  switch (error) {
    case "username_taken": return "Ce nom d’utilisateur est déjà utilisé. Choisissez-en un autre.";
    case "invalid_username": return "Le nom d’utilisateur doit contenir de 3 à 50 caractères, une lettre et uniquement des lettres, chiffres, tirets ou traits de soulignement.";
    case "invalid_avatar_url": return "L’avatar doit être une URL HTTPS valide, sans identifiant ni mot de passe, de 2048 caractères maximum.";
    case "validation": return "Vérifiez le nom d’utilisateur et l’URL de l’avatar avant de réessayer.";
    case "forbidden": return "Cette modification n’est pas autorisée. Le profil enregistré reste inchangé.";
    default: return "L’enregistrement n’a pas pu être confirmé. Vos modifications sont conservées ; réessayez ou annulez.";
  }
}

/** Draft-only state: never load an unsaved avatar, and never mutate the email. */
export function ProfileEditor({ saved, saving, error, onSave, onCancel, onSaved }: Readonly<ProfileEditorProps>) {
  const [username, setUsername] = useState(saved.username);
  const [avatar, setAvatar] = useState(saved.avatar_url ?? "");
  const id = useId();
  const alert = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (error) alert.current?.focus();
  }, [error]);

  async function submit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (saving) return;
    const avatarValue = avatar === "" ? null : avatar;
    const changes: ProfileChanges = {
      ...(username !== saved.username ? { username } : {}),
      ...(avatarValue !== saved.avatar_url ? { avatar_url: avatarValue } : {}),
    };
    if (await onSave(changes)) onSaved();
  }

  return (
    <Box component="form" onSubmit={event => { void submit(event); }}
      aria-labelledby={`${id}-title`} aria-busy={saving}
      aria-describedby={error ? `${id}-error` : undefined}>
      <Stack spacing={2}>
        <Typography id={`${id}-title`} component="h3" variant="h6">Modifier le profil</Typography>
        {error && <Alert ref={alert} id={`${id}-error`} severity="error" tabIndex={-1}>{errorMessage(error)}</Alert>}
        <TextField name="username" label="Nom d’utilisateur" value={username}
          onChange={event => { setUsername(event.target.value); }} autoComplete="username"
          required fullWidth autoFocus disabled={saving}
          error={error === "username_taken" || error === "invalid_username"}
          slotProps={{ htmlInput: { "aria-describedby": error ? `${id}-error` : undefined } }} />
        <TextField name="avatar_url" label="URL de l’avatar" type="url" value={avatar}
          onChange={event => { setAvatar(event.target.value); }} fullWidth disabled={saving}
          error={error === "invalid_avatar_url"} helperText="URL HTTPS. Laissez vide pour supprimer l’avatar."
          slotProps={{ htmlInput: { "aria-describedby": error ? `${id}-error` : undefined } }} />
        <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
          <Button type="submit" variant="contained" disabled={saving}>Enregistrer</Button>
          <Button type="button" onClick={onCancel} disabled={saving}>Annuler</Button>
        </Stack>
        {saving && <Typography role="status">Enregistrement en cours…</Typography>}
      </Stack>
    </Box>
  );
}
