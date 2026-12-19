import { useLayoutEffect, useRef, useState } from "react";
import {
  redirect,
  useLoaderData,
  useLocation,
  useNavigate,
  useNavigation,
  type LoaderFunctionArgs,
} from "react-router";
import { useUiAppearance } from "../../shared/ui/UiAppearanceProvider";
import { SignInView, type SignInState } from "./SignInView";
import { LostApp } from "./AuthenticatorChange";
import { forgetWork, readWork, rememberWork, useWorkChoices, workContext, type WorkContext } from "./workIntent";
import { clearWorkLogin, selectedWorkLogin } from "./browserKey";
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
type InitialState = {
  state: SignInState; finalized?: FinalizedSignIn; work?: WorkEntry; retryWork?: WorkContext; workKeyId?: string;
};
type ProviderMethod = "github" | "enterprise";

function displayError(error: unknown, provider?: ProviderMethod): NonNullable<SignInState["error"]> {
  if (error instanceof BrowserSignInError) {
    if (error.code === "too_many_attempts") return "throttled";
    if (error.code === "registration_incomplete" || error.code === "email_not_verified") return error.code;
    if (provider === "enterprise" && error.code === "provider_authentication_failed") return "work-unlinked";
    if (error.code === "flow_unavailable" || error.code === "session_unavailable") return "expired";
  }
  const reason = signInError(error);
  if (reason !== "rejected" || !provider) return reason;
  return provider === "enterprise" ? "work-provider-rejected" : "provider-rejected";
}

async function verifyAccount({ userId, returnTo }: FinalizedSignIn, signal: AbortSignal) {
  const account = await browserAccount(signal);
  signal.throwIfAborted();
  if (account.id !== userId) throw new BrowserSignInError("session_unavailable");
  const pending = readWork("pending-link");
  if (pending && returnTo === "/account/settings") rememberWork("link", pending, account.bindingKeyId);
  forgetWork("pending-link");
}

type CompletionContext = {
  finalized?: FinalizedSignIn | undefined;
  retryWork?: WorkContext | undefined;
  workKeyId?: string | undefined;
};

async function loadInitialSignIn(url: URL, signal: AbortSignal): Promise<InitialState> {
  const entries = url.searchParams.getAll("entry");
  const initial: InitialState = { state: { kind: "credentials" } };
  if (entries.length !== 1) return initial;
  const [entry] = entries;
  if (!entry) return initial;
  try {
    const connections = await browserWorkConnections(entry, signal);
    return connections.length ? { ...initial, work: { entry, connections } } : initial;
  } catch {
    signal.throwIfAborted();
    return initial;
  }
}

async function completeProviderSignIn(
  method: ProviderMethod, signal: AbortSignal, context: CompletionContext,
): Promise<InitialState | Response> {
  if (method === "enterprise") {
    const previous = readWork("login");
    context.workKeyId = selectedWorkLogin();
    if (!context.workKeyId) throw new BrowserSignInError("flow_unavailable");
    if (previous?.keyId === context.workKeyId) context.retryWork = previous;
  }
  const result = await browserSignIn("complete", {}, signal, false, method);
  if (context.workKeyId) forgetWork("login", context.workKeyId);
  if (result.kind === "authenticated") {
    context.finalized = result;
    await verifyAccount(result, signal);
    signal.throwIfAborted();
    return redirect(result.returnTo);
  }
  if (result.kind !== "verification") throw new Error("invalid_response");
  return { state: { kind: "verification", source: method }, ...(context.workKeyId ? { workKeyId: context.workKeyId } : {}) };
}

function providerCompletionError(
  error: unknown, method: ProviderMethod, context: CompletionContext, signal: AbortSignal,
): InitialState {
  signal.throwIfAborted();
  if (context.finalized) {
    return { finalized: context.finalized, state: { kind: "confirmation", error: displayError(error) } };
  }
  const feedback = displayError(error, method);
  if (context.workKeyId && ["work-unlinked", "work-provider-rejected", "expired"].includes(feedback)) {
    clearWorkLogin(context.workKeyId);
    forgetWork("login", context.workKeyId);
  }
  return { state: { kind: "credentials", error: feedback },
    ...(context.retryWork && feedback === "work-unlinked" ? { retryWork: context.retryWork } : {}) };
}

async function completeSignIn(url: URL, signal: AbortSignal): Promise<InitialState | Response> {
  const method: ProviderMethod = url.searchParams.get("method") === "work" ? "enterprise" : "github";
  const context: CompletionContext = {};
  try {
    return await completeProviderSignIn(method, signal, context);
  } catch (error) {
    return providerCompletionError(error, method, context, signal);
  }
}

export async function signInLoader({ request }: LoaderFunctionArgs): Promise<InitialState | Response> {
  const url = new URL(request.url);
  if (url.pathname !== "/login/complete") return loadInitialSignIn(url, request.signal);
  return completeSignIn(url, request.signal);
}

export function SignInPage() {
  const location = useLocation();
  return <SignInAttempt key={location.key} />;
}

type AttemptOperation = "password" | "github_start" | "enterprise_start" | "mfa" | "account";

function selectWork(
  linkEntry: WorkContext | undefined,
  initial: InitialState,
  context: WorkContext | undefined,
  choices: readonly WorkConnectionChoice[] | undefined,
): WorkEntry | undefined {
  if (linkEntry) return undefined;
  if (initial.work) return initial.work;
  if (context && choices?.length) return { entry: context.entry, connections: choices };
  return undefined;
}

function pendingSignInState(operation: AttemptOperation, source: "password" | ProviderMethod): SignInState {
  if (operation === "account") return { kind: "confirmation", pending: true };
  if (operation === "mfa") return { kind: "verification", source, pending: true };
  return { kind: "credentials", pending: true };
}

function SignInAttempt() {
  const initial = useLoaderData<InitialState>();
  const [workKeyId] = useState(initial.workKeyId);
  const [state, setState] = useState(initial.state);
  const [unconfirmedEmail, setUnconfirmedEmail] = useState<string>();
  const [finalized, setFinalized] = useState(initial.finalized);
  const [attempt, setAttempt] = useState(0);
  const [recovering, setRecovering] = useState(false);
  const active = useRef<AbortController | null>(null);
  const navigate = useNavigate();
  const navigation = useNavigation();
  const location = useLocation();
  const { appearance, selectAppearance } = useUiAppearance();
  const parameters = new URLSearchParams(location.search);
  const context = initial.retryWork ?? workContext(location.state);
  const returnTo = normalizeReturnTo(parameters.get("return_to") ?? context?.returnTo);
  const guidedExisting = returnTo === "/account/settings" && parameters.get("guided_existing") === "1";
  const linkEntry = returnTo === "/account/settings" && parameters.has("return_to") ? context : undefined;
  const choices = useWorkChoices(linkEntry ? undefined : context?.entry);
  const work = selectWork(linkEntry, initial, context, choices);

  // During a data-router navigation the old screen can remain mounted until
  // discovery resolves. Invalidate it before a late fetch can redirect it.
  useLayoutEffect(() => {
    if (navigation.location) active.current?.abort();
    return () => { active.current?.abort(); };
  }, [navigation.location]);

  function updatePendingLink(operation: AttemptOperation) {
    if (operation === "password" || operation === "github_start" || operation === "enterprise_start") {
      if (linkEntry) rememberWork("pending-link", { ...linkEntry, guided: guidedExisting });
      else forgetWork("pending-link");
    }
  }

  async function completeAuthenticated(result: FinalizedSignIn, controller: AbortController) {
    setFinalized(result);
    setState({ kind: "confirmation", pending: true });
    await verifyAccount(result, controller.signal);
    controller.signal.throwIfAborted();
    if (active.current !== controller) return;
    setState({ kind: "confirmation", pending: true, navigating: true });
    await navigate(result.returnTo, { replace: true });
  }

  function completeProvider(result: Extract<SignInResult, { kind: "provider" }>, operation: AttemptOperation) {
    if (operation === "enterprise_start" && work) {
      rememberWork("login", { entry: work.entry, returnTo }, selectedWorkLogin());
    }
    window.location.assign(result.authorizationUrl);
  }

  function failPerform(
    error: unknown,
    operation: AttemptOperation,
    body: Record<string, string>,
    controller: AbortController,
    source: "password" | ProviderMethod,
  ) {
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
  }

  async function perform(
    operation: AttemptOperation,
    body: Record<string, string>,
    source: "password" | ProviderMethod,
  ) {
    if (navigation.location) return;
    active.current?.abort();
    const controller = new AbortController();
    active.current = controller;
    setUnconfirmedEmail(undefined);
    setState(pendingSignInState(operation, source));
    try {
      updatePendingLink(operation);
      const result = operation === "account"
        ? finalized
        : await browserSignIn(operation, body, controller.signal, guidedExisting, source, workKeyId);
      if (controller.signal.aborted || active.current !== controller) return;
      if (!result) throw new BrowserSignInError("session_unavailable");
      if (result.kind === "authenticated") await completeAuthenticated(result, controller);
      else if (result.kind === "provider") completeProvider(result, operation);
      else setState({ kind: "verification", source });
    } catch (error) {
      failPerform(error, operation, body, controller, source);
    } finally {
      if (!controller.signal.aborted && active.current === controller) {
        active.current = null;
        setState((previous) => ({ ...previous, pending: false, navigating: false }));
      }
    }
  }

  if (state.kind === "verification" && recovering) {
    return <LostApp source={state.source} workKeyId={workKeyId} onBack={() => { setRecovering(false); }} />;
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
      workContext={work && { entry: work.entry, returnTo }}
      onWorkConnection={work && ((connection_id) => perform(
        "enterprise_start", { entry: work.entry, connection_id, return_to: returnTo }, "enterprise",
      ))}
      onVerification={(code) => perform("mfa", { code }, state.kind === "verification" ? state.source : "password")}
      onRecoverApp={() => { setRecovering(true); }}
      onConfirmAccount={() => perform("account", {}, "password")}
      onRestart={() => {
        active.current?.abort();
        active.current = null;
        if (workKeyId) clearWorkLogin(workKeyId);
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
