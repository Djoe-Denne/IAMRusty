import { Alert, Button, Container, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useState } from "react";
import { Link, useLocation, useParams } from "react-router";
import { OrganizationLifecyclePanel } from "../features/account-lifecycle/OrganizationLifecyclePanel";
import { browserLifecycleRequest, browserProtectionRequest } from "../features/sign-in/browserClient";
import { useBrowserAccount } from "../features/sign-in/useBrowserAccount";
import { uuid } from "../features/work-admin/contract";
import { CreateOrganization } from "../features/work-admin/protection/CreateOrganization";
import { ProtectionPanel } from "../features/work-admin/protection/ProtectionPanel";
import { UiAppearanceSurface, useUiAppearance } from "../shared/ui/UiAppearanceProvider";

export function ProtectionRoute() {
  const { appearance } = useUiAppearance();
  const { state, retry } = useBrowserAccount();
  const { organizationId } = useParams();
  const location = useLocation();
  const [leaving, setLeaving] = useState(false);
  useEffect(() => {
    function hide() { setLeaving(true); }
    function restore(event: PageTransitionEvent) {
      if (event.persisted) {
        retry();
        setLeaving(false);
      }
    }
    window.addEventListener("pagehide", hide);
    window.addEventListener("pageshow", restore);
    return () => {
      window.removeEventListener("pagehide", hide);
      window.removeEventListener("pageshow", restore);
    };
  }, [retry]);

  const account = state.account;
  const bindingKeyId = account?.bindingKeyId ?? null;
  const lifecycleTransport = useCallback(
    (path: string, method: "GET" | "POST", signal: AbortSignal, body?: unknown) =>
      bindingKeyId
        ? browserLifecycleRequest(bindingKeyId, path, method, signal, body)
        : Promise.resolve({ status: 0, value: undefined }),
    [bindingKeyId],
  );
  const pending = state.kind === "pending" || leaving;
  const key = account && `${location.key}:${account.id}:${account.bindingKeyId}`;
  return (
    <UiAppearanceSurface appearance={appearance}>
      <Container maxWidth="md" sx={{ py: { xs: 2, sm: 4 }, overflowWrap: "anywhere" }}>
        <Stack spacing={3}>
          <Stack component="nav" direction="row" sx={{ flexWrap: "wrap", justifyContent: "space-between" }}>
            <Button component={Link} to="/account/settings">Paramètres du compte</Button>
            {organizationId && <Button component={Link} to="/organizations">Autre organisation</Button>}
          </Stack>
          {pending && <Typography role="status">Vérification de la session…</Typography>}
          {!pending && !account && <>
            <Alert severity="warning">Session indisponible. Connectez-vous avec votre compte d’administration.</Alert>
            <Button component={Link} to="/login?return_to=%2Faccount%2Fsettings">Se connecter</Button>
            <Button onClick={retry}>Réessayer</Button>
          </>}
          {!pending && account && organizationId === undefined && (
            <CreateOrganization key={key} actor={account} request={browserProtectionRequest} />
          )}
          {!pending && account && organizationId !== undefined && (uuid(organizationId)
            ? <>
                <ProtectionPanel key={key} organization={organizationId} keyId={account.bindingKeyId}
                  request={browserProtectionRequest} />
                <OrganizationLifecyclePanel
                  key={`lifecycle:${key ?? ""}`}
                  organizationId={organizationId}
                  transport={lifecycleTransport}
                />
              </>
            : <Alert severity="error">Identifiant d’organisation invalide.</Alert>)}
        </Stack>
      </Container>
    </UiAppearanceSurface>
  );
}
