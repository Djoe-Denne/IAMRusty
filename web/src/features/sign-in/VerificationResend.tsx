import { Alert, Typography } from "@mui/material";
import { useEffect, useRef, useState } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";
import { resendVerification } from "./browserClient";

export function VerificationResend({ email, disabled = false, primary = false }: Readonly<{
  email: string;
  disabled?: boolean;
  primary?: boolean;
}>) {
  const [state, setState] = useState<"idle" | "sending" | "sent" | "unavailable">("idle");
  const active = useRef<AbortController | null>(null);

  useEffect(() => () => {
    active.current?.abort();
    active.current = null;
  }, []);

  async function sendAgain() {
    if (active.current || disabled) return;
    const request = new AbortController();
    active.current = request;
    setState("sending");
    try {
      await resendVerification(email, request.signal);
      if (active.current === request) setState("sent");
    } catch {
      if (active.current === request) setState("unavailable");
    } finally {
      if (active.current === request) active.current = null;
    }
  }

  return <>
    <ActionButton emphasis={primary ? "primary" : "quiet"} disabled={disabled || state === "sending"}
      onClick={() => { void sendAgain(); }}>Renvoyer l’e-mail</ActionButton>
    {state === "sent" && (
      <Typography role="status">Si cette adresse est enregistrée, un e-mail de confirmation a été envoyé.</Typography>
    )}
    {state === "unavailable" && <Alert severity="warning">L’envoi est momentanément indisponible.</Alert>}
  </>;
}
