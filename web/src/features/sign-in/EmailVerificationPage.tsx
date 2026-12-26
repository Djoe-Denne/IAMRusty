import { Alert, Button, Container, Paper, Stack, Typography } from "@mui/material";
import { useEffect } from "react";
import { Link, useLoaderData, type LoaderFunctionArgs } from "react-router";
import { UiAppearanceSurface, useUiAppearance } from "../../shared/ui/UiAppearanceProvider";
import { VerificationResend } from "./VerificationResend";

type VerificationState =
  | { kind: "confirmed" | "invalid" | "unavailable"; email?: never }
  | { kind: "expired"; email: string };

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function extractVerificationParams(rawUrl: string): { email: string; token: string } | null {
  const parsed = new URL(rawUrl);
  let hashRaw = "";
  if (parsed.hash.startsWith("#") && parsed.hash.length > 1) {
    hashRaw = parsed.hash.slice(1);
  } else if (typeof window !== "undefined" && window.location.hash.length > 1) {
    hashRaw = window.location.hash.slice(1);
  }
  const source = hashRaw ? new URLSearchParams(hashRaw) : parsed.searchParams;
  const [email, ...otherEmails] = source.getAll("email");
  const [token, ...otherTokens] = source.getAll("token");
  if (!email || !token || otherEmails.length || otherTokens.length) return null;
  return { email, token };
}

export async function emailVerificationLoader({ request }: LoaderFunctionArgs): Promise<VerificationState> {
  const params = extractVerificationParams(request.url);
  if (!params) return { kind: "invalid" };
  const { email, token } = params;

  try {
    const response = await fetch("/iam/api/auth/verify", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ email, token }),
      cache: "no-store",
      credentials: "omit",
      redirect: "error",
      referrerPolicy: "no-referrer",
      signal: AbortSignal.any([request.signal, AbortSignal.timeout(8_000)]),
    });
    const body: unknown = await response.json();
    if (response.status === 200 && isRecord(body) && typeof body.message === "string") {
      return { kind: "confirmed" };
    }
    if (response.status === 400 && isRecord(body) && isRecord(body.error)) {
      if (body.error.error_code === "verification_token_expired") return { kind: "expired", email };
      return { kind: "invalid" };
    }
  } catch {
    request.signal.throwIfAborted();
  }
  return { kind: "unavailable" };
}

export function EmailVerificationPage() {
  const state = useLoaderData<typeof emailVerificationLoader>();
  const { appearance } = useUiAppearance();
  useEffect(() => {
    if (typeof window !== "undefined" && (window.location.search || window.location.hash)) {
      window.history.replaceState(window.history.state, "", window.location.pathname);
    }
  }, []);
  return (
    <UiAppearanceSurface appearance={appearance}>
      <Container maxWidth="sm" sx={{ py: 4 }}>
        <Paper variant="outlined" sx={{ p: 3 }}>
          <Stack spacing={2} sx={{ alignItems: "flex-start" }}>
            <Typography variant="h4" component="h1">Confirmation de l’adresse e-mail</Typography>
            {state.kind === "confirmed" && <>
              <Typography role="status">L’adresse e-mail est confirmée. Connecte-toi avec ton mot de passe.</Typography>
              <Button component={Link} to="/login" variant="contained" replace>Se connecter</Button>
            </>}
            {state.kind === "expired" && <>
              <Alert severity="warning">Ce lien de confirmation a expiré.</Alert>
              <VerificationResend key={state.email} email={state.email} primary />
            </>}
            {state.kind === "invalid" && <Alert severity="warning">Ce lien de confirmation n’est pas valide.</Alert>}
            {state.kind === "unavailable" && <Alert severity="warning">La confirmation est momentanément indisponible.</Alert>}
          </Stack>
        </Paper>
      </Container>
    </UiAppearanceSurface>
  );
}
