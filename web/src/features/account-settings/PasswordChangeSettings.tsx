import { Alert, Button, Paper, Stack, TextField, Typography } from "@mui/material";
import { useEffect, useId, useRef, useState, type SyntheticEvent } from "react";

type Props = {
  onChangePassword: (current: string, next: string, signal: AbortSignal) => Promise<void>;
  showError: (error: unknown) => { message: string; field?: "current" | "next"; preserveInputs?: boolean };
};

function PasswordChangeForm({ onChangePassword, showError, onCancel, onChanged }: Props & {
  onCancel: () => void;
  onChanged: () => void;
}) {
  const active = useRef<AbortController | null>(null);
  const currentPassword = useRef<HTMLInputElement>(null);
  const newPassword = useRef<HTMLInputElement>(null);
  const errorId = useId();
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<ReturnType<Props["showError"]>>();
  useEffect(() => () => active.current?.abort(), []);
  useEffect(() => {
    if (pending || !error?.field) return;
    (error.field === "current" ? currentPassword : newPassword).current?.focus();
  }, [error, pending]);

  function handleSubmitError(error_: unknown) {
    const detail = showError(error_);
    if (!detail.preserveInputs) {
      if (detail.field !== "next") setCurrent("");
      if (detail.field !== "current") setNext("");
    }
    setError(detail);
  }

  async function submit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (active.current) return;
    const controller = new AbortController();
    active.current = controller;
    setPending(true);
    setError(undefined);
    try {
      await onChangePassword(current, next, controller.signal);
      if (!controller.signal.aborted) onChanged();
    } catch (error_) {
      if (!controller.signal.aborted) handleSubmitError(error_);
    } finally {
      if (!controller.signal.aborted) {
        active.current = null;
        setPending(false);
      }
    }
  }

  return (
    <Stack component="form" spacing={2} onSubmit={(event) => { void submit(event); }} aria-busy={pending}>
      {error && <Alert id={errorId} severity="warning">{error.message}</Alert>}
      <TextField name="current-password" label="Mot de passe actuel" type="password"
        inputRef={currentPassword} autoFocus autoComplete="current-password" required disabled={pending}
        value={current} onChange={(event) => { setCurrent(event.target.value); }}
        error={error?.field === "current"} slotProps={{
          inputLabel: { required: false },
          htmlInput: { "aria-describedby": error?.field === "current" ? errorId : undefined },
        }} />
      <TextField name="new-password" label="Nouveau mot de passe" type="password"
        inputRef={newPassword} autoComplete="new-password" required disabled={pending}
        value={next} onChange={(event) => { setNext(event.target.value); }}
        error={error?.field === "next"}
        helperText="Au moins 8 caractères, avec des lettres et des chiffres."
        slotProps={{
          inputLabel: { required: false },
          htmlInput: error?.field === "next" ? { minLength: 8, "aria-describedby": errorId } : { minLength: 8 },
        }} />
      {pending && <Typography role="status">Modification en cours…</Typography>}
      <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
        <Button type="submit" variant="contained" disabled={pending}>Enregistrer le mot de passe</Button>
        <Button type="button" disabled={pending} onClick={onCancel}>Annuler</Button>
      </Stack>
    </Stack>
  );
}

export function PasswordChangeSettings(props: Readonly<Props>) {
  const [editing, setEditing] = useState(false);
  const [changed, setChanged] = useState(false);
  const action = useRef<HTMLButtonElement>(null);
  const restoreFocus = useRef(false);
  useEffect(() => {
    if (!editing && restoreFocus.current) {
      restoreFocus.current = false;
      action.current?.focus();
    }
  }, [editing]);

  function close(wasChanged: boolean) {
    restoreFocus.current = true;
    setChanged(wasChanged);
    setEditing(false);
  }

  return (
    <Paper variant="outlined" sx={{ p: 3 }}>
      <Stack spacing={2}>
        <Typography variant="h5" component="h2">Mot de passe</Typography>
        {editing ? <PasswordChangeForm {...props} onCancel={() => { close(false); }} onChanged={() => { close(true); }} /> : (
          <Button ref={action} onClick={() => { setChanged(false); setEditing(true); }}>Changer le mot de passe</Button>
        )}
        {changed && <Typography role="status">Le mot de passe a été modifié.</Typography>}
      </Stack>
    </Paper>
  );
}
