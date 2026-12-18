import { useEffect, useRef, useState } from "react";
import {
  redirect,
  useLoaderData,
  useLocation,
  useNavigate,
  type LoaderFunctionArgs,
} from "react-router";
import { useUiAppearance } from "../../shared/ui/UiAppearanceProvider";
import { SignInView, type SignInState } from "./SignInView";
import { LostApp } from "./AuthenticatorChange";
import {
  BrowserSignInError,
  browserAccount,
  browserSignIn,
  browserWorkConnections,
  normalizeReturnTo,
  signInError,
  type SignInResult,
  type WorkConnectionChoice,
} from "./browserClient";

type FinalizedSignIn = Extract<SignInResult, { kind: "authenticated" }>;
type WorkEntry = { entry: string; connections: readonly WorkConnectionChoice[] };
type InitialState = { state: SignInState; finalized?: FinalizedSignIn; work?: WorkEntry };
type ProviderMethod = "github" | "enterprise";

function displayError(error: unknown, provider?: ProviderMethod): NonNullable<SignInState["error"]> {
  if (error instanceof BrowserSignInError) {
    if (error.code === "too_many_attempts") return "throttled";
    if (error.code === "registration_incomplete" || error.code === "email_not_verified") return error.code;
    if (error.code === "flow_unavailable" || error.code === "session_unavailable") return "expired";
  }
  const reason = signInError(error);
  if (reason !== "rejected" || !provider) return reason;
  return provider === "enterprise" ? "work-provider-rejected" : "provider-rejected";
}

async function verifyAccount(userId: string, signal: AbortSignal) {
  const account = await browserAccount(signal);
  if (account.id !== userId) throw new BrowserSignInError("session_unavailable");
}

export async function signInLoader({ request }: LoaderFunctionArgs): Promise<InitialState | Response> {
  const url = new URL(request.url);
  if (url.pathname !== "/login/complete") {
    const entries = url.searchParams.getAll("entry");
    const initial: InitialState = { state: { kind: "credentials" } };
    if (entries.length !== 1) return initial;
    const [entry] = entries;
    if (!entry) return initial;
    try {
      const connections = await browserWorkConnections(entry, request.signal);
      return connections.length ? { ...initial, work: { entry, connections } } : initial;
    } catch {
      request.signal.throwIfAborted();
      return initial;
    }
  }
  const method: ProviderMethod = url.searchParams.get("method") === "work" ? "enterprise" : "github";
  let finalized: FinalizedSignIn | undefined;
  try {
    const result = await browserSignIn("complete", {}, request.signal);
    if (result.kind === "authenticated") {
      finalized = result;
      await verifyAccount(result.userId, request.signal);
      request.signal.throwIfAborted();
      return redirect(result.returnTo);
    }
    if (result.kind !== "verification") throw new Error("invalid_response");
    return { state: { kind: "verification", source: method } };
  } catch (error) {
    request.signal.throwIfAborted();
    if (finalized) {
      return { finalized, state: { kind: "confirmation", error: displayError(error) } };
    }
    return { state: { kind: "credentials", error: displayError(error, method) } };
  }
}

export function SignInPage() {
  const initial = useLoaderData<InitialState>();
  const work = initial.work;
  const [state, setState] = useState(initial.state);
  const [unconfirmedEmail, setUnconfirmedEmail] = useState<string>();
  const [finalized, setFinalized] = useState(initial.finalized);
  const [attempt, setAttempt] = useState(0);
  const [recovering, setRecovering] = useState(false);
  const active = useRef<AbortController | null>(null);
  const navigate = useNavigate();
  const location = useLocation();
  const { appearance, selectAppearance } = useUiAppearance();
  const parameters = new URLSearchParams(location.search);
  const returnTo = normalizeReturnTo(parameters.get("return_to"));
  const guidedExisting = returnTo === "/account/settings" && parameters.get("guided_existing") === "1";

  useEffect(() => () => { active.current?.abort(); }, []);

  async function perform(
    operation: "password" | "github_start" | "enterprise_start" | "mfa" | "account",
    body: Record<string, string>,
    source: "password" | ProviderMethod,
  ) {
    active.current?.abort();
    const controller = new AbortController();
    active.current = controller;
    setUnconfirmedEmail(undefined);
    setState(operation === "account"
      ? { kind: "confirmation", pending: true }
      : operation === "mfa"
        ? { kind: "verification", source, pending: true }
        : { kind: "credentials", pending: true });
    try {
      const result = operation === "account"
        ? finalized
        : await browserSignIn(operation, body, controller.signal, guidedExisting);
      if (controller.signal.aborted || active.current !== controller) return;
      if (!result) throw new BrowserSignInError("session_unavailable");
      if (result.kind === "authenticated") {
        setFinalized(result);
        setState({ kind: "confirmation", pending: true });
        await verifyAccount(result.userId, controller.signal);
        controller.signal.throwIfAborted();
        if (active.current !== controller) return;
        setState({ kind: "confirmation", pending: true, navigating: true });
        await navigate(result.returnTo, { replace: true });
      } else if (result.kind === "provider") {
        window.location.assign(result.authorizationUrl);
      } else {
        setState({ kind: "verification", source });
      }
    } catch (error) {
      if (controller.signal.aborted || active.current !== controller) return;
      const startingProvider = operation === "github_start" || operation === "enterprise_start";
      const feedback = displayError(error, startingProvider && source !== "password" ? source : undefined);
      if (operation === "password" && feedback === "email_not_verified") {
        setUnconfirmedEmail(body.email);
      }
      setState((previous) => ({
        ...previous,
        pending: false,
        error: feedback,
      }));
    } finally {
      if (!controller.signal.aborted && active.current === controller) {
        active.current = null;
        setState((previous) => ({ ...previous, pending: false, navigating: false }));
      }
    }
  }

  if (state.kind === "verification" && recovering) {
    return <LostApp onBack={() => { setRecovering(false); }} />;
  }
  return (
    <SignInView
      key={attempt}
      appearance={appearance}
      onAppearanceChange={selectAppearance}
      state={state}
      unconfirmedEmail={unconfirmedEmail}
      onCredentials={(credentials) => perform("password", { ...credentials, return_to: returnTo }, "password")}
      onGitHub={() => perform("github_start", { return_to: returnTo }, "github")}
      workConnections={work?.connections}
      onWorkConnection={work && ((connection_id) => perform(
        "enterprise_start", { entry: work.entry, connection_id, return_to: returnTo }, "enterprise",
      ))}
      onVerification={(code) => perform("mfa", { code }, state.kind === "verification" ? state.source : "password")}
      onRecoverApp={() => { setRecovering(true); }}
      onConfirmAccount={() => perform("account", {}, "password")}
      onRestart={() => {
        active.current?.abort();
        active.current = null;
        setFinalized(undefined);
        setUnconfirmedEmail(undefined);
        if (location.pathname === "/login/complete") {
          void navigate("/login", { replace: true });
          return;
        }
        setAttempt((previous) => previous + 1);
        setState({ kind: "credentials" });
      }}
    />
  );
}
