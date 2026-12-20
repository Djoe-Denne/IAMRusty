import { Alert, Button, Container, Stack, Typography } from "@mui/material";
import { useEffect } from "react";
import { Link, replace, useLocation, useParams } from "react-router";
import { browserDirectoryRequest, browserWorkRequest, browserWorkTest } from "../features/sign-in/browserClient";
import { useBrowserAccount } from "../features/sign-in/useBrowserAccount";
import { WorkAdminPage } from "../features/work-admin/WorkAdminPage";
import { testKey } from "../features/work-admin/administration";
import { record, uuid } from "../features/work-admin/contract";
import { UiAppearanceSurface, useUiAppearance } from "../shared/ui/UiAppearanceProvider";

const transport = { request: browserWorkRequest, start: browserWorkTest, directory: browserDirectoryRequest };

export function testReturnLoader() {
  try {
    if (sessionStorage.getItem(testKey) === null) return replace("/account/settings");
  } catch {
    // Let the page explain blocked storage rather than treating it as an unmatched return.
  }
  return null;
}

export function WorkAdminRoute({ callback = false }: Readonly<{ callback?: boolean }>) {
  const { appearance } = useUiAppearance();
  const { state, retry } = useBrowserAccount();
  const { organizationId } = useParams();
  const location = useLocation();
  const previous: unknown = location.state;
  const selection = record(previous) && previous.organization === organizationId && uuid(previous.testedConnection)
    ? previous.testedConnection : undefined;

  useEffect(() => {
    function restore(event: PageTransitionEvent) {
      if (event.persisted) retry();
    }
    window.addEventListener("pageshow", restore);
    return () => { window.removeEventListener("pageshow", restore); };
  }, [retry]);

  return (
    <UiAppearanceSurface appearance={appearance}>
      {state.kind === "verified" ? (
        <WorkAdminPage key={`${location.key}:${state.account.id}:${state.account.bindingKeyId}`}
          actor={state.account} transport={transport} organization={organizationId} callback={callback} selection={selection} />
      ) : <Container maxWidth="sm" sx={{ py: 4 }}>
        <Stack spacing={2}>
          <Typography variant="h4" component="h1">Connexions professionnelles</Typography>
          {state.kind === "pending" ? <Typography role="status">Vérification de la session…</Typography> : <>
            <Alert severity="warning">Session indisponible. Connectez-vous avec votre compte d’administration.</Alert>
            <Button component={Link} to="/login?return_to=%2Faccount%2Fsettings">Se connecter</Button>
            <Button onClick={retry}>Réessayer</Button>
          </>}
        </Stack>
      </Container>}
    </UiAppearanceSurface>
  );
}
