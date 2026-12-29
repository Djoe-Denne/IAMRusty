import { Alert, Button, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { BrowserSignInError, browserAccount, browserLogout, hasSessionHint, sessionHintKey, type VerifiedBrowserAccount } from "./browserClient";
import { useActivityRenewal } from "./useActivityRenewal";
import { ProtectionNotice } from "./ProtectionNotice";

export function AccountEntry({
  signInPath,
  onAccountChange,
}: Readonly<{
  signInPath: string;
  onAccountChange?: (account: VerifiedBrowserAccount | null) => void;
}>) {
  const [account, setAccount] = useState<VerifiedBrowserAccount | null>(null);
  useEffect(() => {
    onAccountChange?.(account);
  }, [account, onAccountChange]);
  const [logout, setLogout] = useState<"idle" | "pending" | "failed">("idle");
  const reading = useRef<AbortController | null>(null);
  const ending = useRef<AbortController | null>(null);
  const refreshAfterLogout = useRef(false);
  const signInLink = useRef<HTMLAnchorElement | null>(null);
  const focusSignIn = useRef(false);

  const forgetVerifiedAccount = useCallback((keyId: string) => {
    setAccount(current => current?.bindingKeyId === keyId ? null : current);
  }, []);
  useActivityRenewal(account?.bindingKeyId, ending, forgetVerifiedAccount);

  const restore = useCallback(() => {
    reading.current?.abort();
    reading.current = null;
    if (!hasSessionHint()) return;

    const request = new AbortController();
    reading.current = request;
    void browserAccount(request.signal).then((verified) => {
      if (reading.current === request) setAccount(verified);
    }).catch(() => {
      // An expired or unverifiable session leaves the public sign-in entry available.
    }).finally(() => {
      if (reading.current === request) reading.current = null;
    });
  }, []);

  useEffect(() => {
    function onStorage(event: StorageEvent) {
      if (event.storageArea !== window.localStorage
        || (event.key !== sessionHintKey && event.key !== null)
        || (event.key === sessionHintKey && event.oldValue === event.newValue)) return;
      if (ending.current) refreshAfterLogout.current = true;
      else {
        setLogout("idle");
        setAccount(null);
        restore();
      }
    }
    restore();
    window.addEventListener("storage", onStorage);
    return () => {
      window.removeEventListener("storage", onStorage);
      reading.current?.abort();
      reading.current = null;
      ending.current?.abort();
      ending.current = null;
    };
  }, [restore]);

  useEffect(() => {
    if (!account && focusSignIn.current) {
      focusSignIn.current = false;
      signInLink.current?.focus();
    }
  }, [account]);

  async function endSession() {
    if (ending.current || !account) return;
    const request = new AbortController();
    ending.current = request;
    setLogout("pending");
    try {
      await browserLogout(account.bindingKeyId, request.signal);
      if (ending.current !== request) return;
      focusSignIn.current = true;
      setAccount(null);
      setLogout("idle");
    } catch (error) {
      if (ending.current !== request) return;
      setLogout("failed");
      if (error instanceof BrowserSignInError && error.code === "session_changed") {
        refreshAfterLogout.current = true;
      }
    } finally {
      if (ending.current === request) {
        ending.current = null;
        if (refreshAfterLogout.current) {
          refreshAfterLogout.current = false;
          setLogout("idle");
          setAccount(null);
          restore();
        }
      }
    }
  }

  if (!account) {
    return <Button ref={signInLink} component={Link} to={signInPath} lang="fr">Se connecter</Button>;
  }
  return <Stack lang="fr" spacing={1} sx={{ alignItems: "center" }}>
      <ProtectionNotice key={account.bindingKeyId} bindingKeyId={account.bindingKeyId} />
      <Typography variant="body2" role="status" sx={{ overflowWrap: "anywhere" }}>
        Connecté en tant que {account.username}
      </Typography>
      <Button component={Link} to="/account/settings">Paramètres du compte</Button>
      <Button onClick={() => { void endSession(); }} aria-disabled={logout === "pending"}>
        {logout === "pending" ? "Déconnexion en cours…" : "Se déconnecter"}
      </Button>
    {logout === "failed" && (
      <Alert severity="warning">Déconnexion non confirmée. Réessaie.</Alert>
    )}
  </Stack>;
}
