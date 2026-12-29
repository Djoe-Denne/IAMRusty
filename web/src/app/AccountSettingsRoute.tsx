import { Button } from "@mui/material";
import { useCallback, useState } from "react";
import { Link, useNavigate } from "react-router";
import { AccountLifecyclePanel } from "../features/account-lifecycle/AccountLifecyclePanel";
import { AccountSettingsView } from "../features/account-settings/AccountSettingsView";
import { PasswordChangeSettings } from "../features/account-settings/PasswordChangeSettings";
import { browserChangePassword, browserLifecycleRequest, passwordChangeError } from "../features/sign-in/browserClient";
import { GithubLinkSettings } from "../features/sign-in/GithubLinkSettings";
import { AddressConfirmation, ProfileAddresses, useAddressLink } from "../features/sign-in/ProfileAddresses";
import { ProtectionNotice } from "../features/sign-in/ProtectionNotice";
import { TotpSettings } from "../features/sign-in/TotpSettings";
import { useBrowserAccount } from "../features/sign-in/useBrowserAccount";
import { WorkLinkSettings } from "../features/sign-in/WorkLinkSettings";
import { UiAppearanceSurface, useUiAppearance } from "../shared/ui/UiAppearanceProvider";

export function AccountSettingsRoute() {
  const { appearance } = useUiAppearance();
  const navigate = useNavigate();
  const { link, dismiss } = useAddressLink();
  const [revision, setRevision] = useState(0);
  const { state, retry, saveState, saveProfile, resetSave, logoutState, signOut } = useBrowserAccount();
  const bindingKeyId = state.kind === "verified" ? state.account.bindingKeyId : null;
  const lifecycleTransport = useCallback(
    (path: string, method: "GET" | "POST", signal: AbortSignal, body?: unknown) =>
      bindingKeyId
        ? browserLifecycleRequest(bindingKeyId, path, method, signal, body)
        : Promise.resolve({ status: 0, value: undefined }),
    [bindingKeyId],
  );
  const handleLifecycleSessionEnded = useCallback(
    (mode: "suspended" | "pending_deletion") => {
      void navigate(`/account/lifecycle-followup?mode=${mode}`, { replace: true });
    },
    [navigate],
  );

  async function endSession() {
    if (await signOut()) await navigate("/", { replace: true, state: "confirmed-settings-logout" });
  }
  return (
    <UiAppearanceSurface appearance={appearance}>
      <AccountSettingsView
        key={state.account ? `${state.account.id}:${state.account.bindingKeyId}` : state.kind}
        state={state}
        onRetry={retry}
        saving={saveState.kind === "pending"}
        saved={saveState.kind === "saved"}
        saveError={saveState.kind === "failed" ? saveState.error : undefined}
        onSave={saveProfile}
        onResetSave={resetSave}
        logoutState={logoutState}
        onSignOut={() => { void endSession(); }}
        notice={<>
          {state.account && <ProtectionNotice bindingKeyId={state.account.bindingKeyId} />}
          {(state.kind === "signed-out" || state.kind === "verified") && (
            <AddressConfirmation key={link.revision} token={link.token} account={state.account}
              onVerified={() => { setRevision(previous => previous + 1); }}
              onDismiss={dismiss} />
          )}
        </>}
        signInMethods={state.kind === "verified" ? <>
          <ProfileAddresses key={revision} bindingKeyId={state.account.bindingKeyId} />
          <GithubLinkSettings bindingKeyId={state.account.bindingKeyId} githubLinked={state.account.github_linked} />
          <WorkLinkSettings bindingKeyId={state.account.bindingKeyId}
            onLinked={() => { setRevision(previous => previous + 1); }} />
          <Button component={Link} to="/work-connections">Administrer les connexions professionnelles</Button>
          <Button component={Link} to="/organizations">Organisations et chiffrement</Button>
          <PasswordChangeSettings showError={passwordChangeError}
            onChangePassword={(current, next, signal) =>
              browserChangePassword(state.account.bindingKeyId, current, next, signal)}
          />
          <TotpSettings bindingKeyId={state.account.bindingKeyId} username={state.account.username} owner={state.account.id} />
          <AccountLifecyclePanel
            transport={lifecycleTransport}
            onSessionEnded={handleLifecycleSessionEnded}
            defaultExpanded={typeof window !== "undefined" && window.location.hash === "#lifecycle"}
          />
        </> : null}
      />
    </UiAppearanceSurface>
  );
}
