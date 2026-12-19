import { useEffect, useRef, useState } from "react";
import { useLocation } from "react-router";
import { useUiAppearance } from "../../shared/ui/UiAppearanceProvider";
import { BrowserSignInError, browserSignup, normalizeReturnTo, resendVerification, signInError, startGithubSignup, startWorkSignup } from "./browserClient";
import { rememberWork, useWorkChoices, workContext } from "./workIntent";
import { SignUpView, type SignUpState } from "./SignUpView";

function signupError(error: unknown): NonNullable<SignUpState["error"]> {
  if (error instanceof BrowserSignInError) {
    if (error.code === "too_many_attempts") return "throttled";
    if (error.code === "flow_unavailable" || error.code === "session_changed"
      || error.code === "session_unavailable") return "expired";
    if (error.code === "invalid_request") return "invalid";
    if (error.code === "username_taken") return "username-taken";
  }
  return signInError(error) === "secure-session-unavailable" ? "secure-session-unavailable" : "unavailable";
}

export function SignUpPage() {
  const [state, setState] = useState<SignUpState>({ kind: "choice" });
  const [email, setEmail] = useState("");
  const bindingKeyId = useRef<string | undefined>(undefined);
  const active = useRef<AbortController | null>(null);
  const { appearance, selectAppearance } = useUiAppearance();
  const location = useLocation();
  const work = workContext(location.state);
  const choices = useWorkChoices(work?.entry);
  const returnTo = normalizeReturnTo(new URLSearchParams(location.search).get("return_to"));
  const signInPath = `/login?return_to=${encodeURIComponent(returnTo)}`;

  useEffect(() => () => {
    active.current?.abort();
    active.current = null;
  }, []);

  async function performWork(body: Record<string, string>, request: AbortController) {
    const choice = choices?.find(item => item.connection_id === body.connection_id && item.signup_available);
    if (!work || !choice) throw new BrowserSignInError("flow_unavailable");
    const result = await startWorkSignup(work.entry, choice.connection_id, work.returnTo, request.signal);
    if (active.current !== request || request.signal.aborted) return;
    rememberWork("signup", work, result.bindingKeyId);
    window.location.assign(result.authorizationUrl);
  }

  async function performGithub(request: AbortController) {
    const destination = await startGithubSignup(request.signal);
    if (active.current === request && !request.signal.aborted) window.location.assign(destination);
  }

  async function performResend(request: AbortController) {
    await resendVerification(email, request.signal);
    if (active.current !== request || request.signal.aborted) return;
    setState({ kind: "inbox", resent: true });
  }

  async function performCredentials(
    operation: "signup" | "signup_complete", body: Record<string, string>, request: AbortController,
  ) {
    const result = await browserSignup(operation, body, request.signal, bindingKeyId.current);
    if (active.current !== request || request.signal.aborted) return;
    bindingKeyId.current = result.bindingKeyId;
    if (result.kind === "username_required") {
      setEmail(body.email ?? "");
      setState({ kind: "username" });
    } else {
      setState({ kind: "inbox" });
    }
  }

  async function perform(
    operation: "signup" | "signup_complete" | "resend" | "github" | "work",
    body: Record<string, string>,
  ) {
    if (active.current) return;
    const request = new AbortController();
    active.current = request;
    setState(previous => ({ kind: previous.kind, pending: true }));
    try {
      if (operation === "work") await performWork(body, request);
      else if (operation === "github") await performGithub(request);
      else if (operation === "resend") await performResend(request);
      else await performCredentials(operation, body, request);
    } catch (error) {
      if (active.current !== request || request.signal.aborted) return;
      setState(previous => ({ kind: previous.kind, error: signupError(error) }));
    } finally {
      if (active.current === request) active.current = null;
    }
  }

  return (
    <SignUpView
      appearance={appearance}
      onAppearanceChange={selectAppearance}
      state={state}
      email={email}
      signInPath={signInPath}
      onEmailChoice={() => { setState({ kind: "email" }); }}
      onGithubChoice={() => perform("github", {})}
      workContext={work}
      workChoices={choices?.filter(choice => choice.signup_available)}
      onWorkChoice={connection_id => perform("work", { connection_id })}
      onCredentials={credentials => perform("signup", credentials)}
      onUsername={username => perform("signup_complete", { username })}
      onResend={() => perform("resend", {})}
      onRestart={() => {
        active.current?.abort();
        active.current = null;
        bindingKeyId.current = undefined;
        setEmail("");
        // The shared entry choice has already been made for this attempt.
        setState({ kind: "email" });
      }}
    />
  );
}
