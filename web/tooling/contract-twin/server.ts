import { createHash, randomBytes, randomUUID } from "node:crypto";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { TwinDirectory } from "./directory.ts";
import { SYNTHETIC_CHALLENGE_CODE, TwinLifecycle } from "./lifecycle.ts";
import { TwinProtection } from "./protection.ts";
import {
  importPublicP256Jwk,
  isRecord,
  loadWebBackendContract,
  makeContractProjectResponse,
  makeContractWorkReceipt,
  MAX_SAFE_JS_CAS_VERSION,
  MAX_SAFE_JS_INTEGER,
  NIL_UUID,
  validateSchemaValue,
  verifyCompactDpopProof,
  type ContractProjectOverrides,
} from "./validator.ts";

export interface TwinAccount {
  id: string;
  username: string;
  email: string;
  password: string;
  avatar_url: string | null;
  github_linked: boolean;
  mfaRequired: boolean;
  totpCode: string;
  recommendTotp: boolean;
}

export interface TwinWorkConnection {
  connection_id: string;
  registration_id: string;
  organization_id: string;
  label: string;
  state: "inactive" | "enabled" | "suspended" | "revoked";
  version: number;
  generation: number;
  revision: number;
  configuration_version: number;
  active_revision: number | null;
  test_status: "untested" | "pending" | "verified" | "failed" | "expired";
  configuration_versions: number[];
  history: Array<{
    state: "inactive" | "enabled" | "suspended" | "revoked";
    version: number;
    generation: number;
    revision: number;
    configuration_version: number;
    active_revision: number | null;
    test_status: "untested" | "pending" | "verified" | "failed" | "expired";
    at: number;
  }>;
}

export interface TwinTranscriptEntry {
  operationId: string;
  method: string;
  path: string;
  requestBody: unknown;
  responseStatus: number;
  responseHeaders: Record<string, string>;
  responseBody: unknown;
}

interface IssuedChallenge {
  keyId: string;
  publicKey: CryptoKey;
  established: boolean;
  operation: string;
  targetMethod?: string;
  targetPath?: string;
}

interface ActiveSession {
  sessionId: string;
  accountId: string;
  keyId: string;
  publicKey: CryptoKey;
  stepUpVerified: boolean;
}

interface PendingFlow {
  flowId: string;
  keyId: string;
  publicKey: CryptoKey;
  accountId?: string;
  returnTo?: string;
  work?: { id: string; outcome: WorkOutcome; returned: boolean };
  workFactor?: boolean;
}

type WorkOutcome = "linked" | "factor" | "cancelled" | "unlinked";
const WORK_ENTRY = "W".repeat(43);
const WORK_CONNECTION = "266e67f2-d27b-4ce8-92a5-b359f4976f54";
const WORK_ACCOUNT = "61cf918a-419e-48dd-9b25-2c8321f06e90";

interface TwinState {
  workLogin?: WorkOutcome;
  directory: TwinDirectory;
  lifecycle: TwinLifecycle;
  protection: TwinProtection;
  passwordAvailable: boolean;
  requireStepUp: boolean;
  accounts: Map<string, TwinAccount>;
  projects: Map<string, ReturnType<typeof makeContractProjectResponse>>;
  registrationsByOrg: Map<
    string,
    Array<{
      registration_id: string;
      protocol: "ldap" | "ad" | "saml" | "oidc";
      default_version: number;
      configuration_versions: number[];
    }>
  >;
  connectionsById: Map<string, TwinWorkConnection>;
  receiptsByOpId: Map<string, ReturnType<typeof makeContractWorkReceipt>>;
  referencesById: Map<string, { reference_id: string; revoked: boolean }>;
  pendingTestsById: Map<string, { connection_id: string; outcome: "Passed" | "Failed" }>;
  keysById: Map<string, CryptoKey>;
  challenges: Map<string, IssuedChallenge>;
  pendingFlows: Map<string, PendingFlow>;
  sessions: Map<string, ActiveSession>;
  transcripts: TwinTranscriptEntry[];
  violations: string[];
}

const DEFAULT_ORG = "7f078991-da14-4361-a6ee-aef89875b287";
const DEFAULT_REGISTRATION = "ba6366fb-2cf1-4bfc-94e3-7ae5caf21e1e";

function createDefaultState(): TwinState {
  const accounts = new Map<string, TwinAccount>();
  const defaultAccount: TwinAccount = {
    id: WORK_ACCOUNT,
    username: "Camille",
    email: "camille@example.invalid",
    password: "Synthetic-Twin-Password-42!",
    avatar_url: null,
    github_linked: false,
    mfaRequired: false,
    totpCode: "123456",
    recommendTotp: false,
  };
  accounts.set(defaultAccount.id, defaultAccount);

  const projects = new Map<string, ReturnType<typeof makeContractProjectResponse>>();
  const defaultProject = makeContractProjectResponse();
  projects.set(defaultProject.id, defaultProject);

  const registrationsByOrg = new Map<
    string,
    Array<{
      registration_id: string;
      protocol: "ldap" | "ad" | "saml" | "oidc";
      default_version: number;
      configuration_versions: number[];
    }>
  >();
  registrationsByOrg.set(DEFAULT_ORG, [
    {
      registration_id: DEFAULT_REGISTRATION,
      protocol: "ldap",
      default_version: 1,
      configuration_versions: [1, 2],
    },
  ]);

  return {
    directory: new TwinDirectory(),
    lifecycle: new TwinLifecycle(),
    protection: new TwinProtection(),
    passwordAvailable: true,
    requireStepUp: false,
    accounts,
    projects,
    registrationsByOrg,
    connectionsById: new Map(),
    receiptsByOpId: new Map(),
    referencesById: new Map(),
    pendingTestsById: new Map(),
    keysById: new Map(),
    challenges: new Map(),
    pendingFlows: new Map(),
    sessions: new Map(),
    transcripts: [],
    violations: [],
  };
}

function parseCookies(header: string | undefined): Map<string, string> {
  const map = new Map<string, string>();
  if (!header) return map;
  for (const part of header.split(";")) {
    const eq = part.indexOf("=");
    if (eq > 0) {
      map.set(part.slice(0, eq).trim(), part.slice(eq + 1).trim());
    }
  }
  return map;
}

async function readJsonBody(req: IncomingMessage): Promise<{ empty: boolean; raw: string; value: unknown }> {
  const chunks: Buffer[] = [];
  let total = 0;
  for await (const chunk of req) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk));
    total += buf.byteLength;
    if (total > 16_384) throw new Error("Request body too large");
    chunks.push(buf);
  }
  if (total === 0) return { empty: true, raw: "", value: {} };
  const raw = Buffer.concat(chunks).toString("utf8");
  return { empty: false, raw, value: JSON.parse(raw) as unknown };
}

function sha256Base64Url(raw: string): string {
  return createHash("sha256").update(raw, "utf8").digest("base64url");
}

function generateSessionEnvelopeNonce(): string {
  for (;;) {
    const candidate = randomBytes(73).toString("base64url");
    if (/^[A-Za-z0-9_-]{97}[AQgw]$/.test(candidate)) return candidate;
  }
}

function parseCasVersion(headerVal: string | undefined): number | null {
  if (!headerVal || !headerVal.startsWith('"') || !headerVal.endsWith('"')) return null;
  const inner = headerVal.slice(1, -1);
  if (!/^[1-9][0-9]*$/.test(inner)) return null;
  const parsed = Number(inner);
  if (!Number.isSafeInteger(parsed) || parsed < 1 || parsed > MAX_SAFE_JS_CAS_VERSION) return null;
  return parsed;
}

export interface ContractTwinHandle {
  server: Server;
  port: number;
  baseUrl: string;
  reset: () => void;
  close: () => Promise<void>;
}

export async function startContractTwinServer(port = 0): Promise<ContractTwinHandle> {
  const contract = loadWebBackendContract();
  let state = createDefaultState();

  function recordAndSend(
    res: ServerResponse,
    options: {
      operationId?: string;
      method: string;
      path: string;
      requestBody?: unknown;
      status: number;
      headers?: Record<string, string>;
      setCookies?: string[];
      body?: unknown;
    },
  ) {
    const headers: Record<string, string> = {
      "cache-control": "no-store",
      ...(options.body !== undefined ? { "content-type": "application/json" } : {}),
      ...options.headers,
    };
    if (options.operationId) {
      const spec = contract.operations.get(options.operationId);
      if (spec) {
        if (options.requestBody !== undefined && spec.requestSchema) {
          const reqErr = validateSchemaValue(
            options.requestBody,
            spec.requestSchema,
            `${spec.id}.request.fe`,
          );
          if (reqErr) state.violations.push(reqErr);
        }
        if (options.requestBody !== undefined && spec.backendRequestSchema) {
          const beReqErr = validateSchemaValue(
            options.requestBody,
            spec.backendRequestSchema,
            `${spec.id}.request.be`,
          );
          if (beReqErr) state.violations.push(beReqErr);
        }
        if (options.status === spec.responseStatus && options.body !== undefined) {
          if (spec.backendResponseSchema) {
            const respErr = validateSchemaValue(
              options.body,
              spec.backendResponseSchema,
              `${spec.id}.response.be`,
            );
            if (respErr) state.violations.push(respErr);
          }
          if (spec.frontendResponseSchema) {
            const feRespErr = validateSchemaValue(
              options.body,
              spec.frontendResponseSchema,
              `${spec.id}.response.fe`,
            );
            if (feRespErr) state.violations.push(feRespErr);
          }
        }
      }
      state.transcripts.push({
        operationId: options.operationId,
        method: options.method,
        path: options.path,
        requestBody: options.operationId === "iam.browser.password" || options.operationId.startsWith("iam.browser.work_")
          ? undefined : options.requestBody,
        responseStatus: options.status,
        responseHeaders: headers,
        responseBody: options.operationId === "iam.browser.work_start" ? undefined : options.body,
      });
    }
    for (const [hk, hv] of Object.entries(headers)) {
      res.setHeader(hk, hv);
    }
    if (options.setCookies && options.setCookies.length > 0) {
      res.setHeader("set-cookie", options.setCookies);
    }
    res.statusCode = options.status;
    res.end(options.body === undefined ? "" : JSON.stringify(options.body));
  }

  async function verifyOperationProof(
    req: IncomingMessage,
    pathname: string,
    requireSession: boolean,
    expectedPayloadHash?: string,
  ): Promise<{ challenge: IssuedChallenge; session?: ActiveSession } | null> {
    if ("authorization" in req.headers) {
      state.violations.push(`Forbidden Authorization header on ${pathname}`);
      return null;
    }
    const proof = typeof req.headers.dpop === "string" ? req.headers.dpop : undefined;
    if (!proof) return null;
    const parts = proof.split(".");
    if (parts.length !== 3 || !parts[1]) return null;
    let nonce: string | undefined;
    try {
      const claims: unknown = JSON.parse(Buffer.from(parts[1], "base64url").toString("utf8"));
      if (isRecord(claims) && typeof claims.nonce === "string") nonce = claims.nonce;
    } catch {
      return null;
    }
    if (!nonce) return null;
    const challenge = state.challenges.get(nonce);
    if (!challenge) return null;
    state.challenges.delete(nonce);
    if (challenge.established !== requireSession) return null;
    if (
      challenge.targetMethod
      && (challenge.targetMethod !== req.method || challenge.targetPath !== pathname)
    ) {
      return null;
    }
    let forwardedOrigin = `http://${req.headers.host ?? "127.0.0.1"}`;
    if (typeof req.headers.origin === "string" && req.headers.origin.startsWith("http")) {
      forwardedOrigin = req.headers.origin;
    } else if (typeof req.headers.referer === "string" && req.headers.referer.startsWith("http")) {
      forwardedOrigin = new URL(req.headers.referer).origin;
    }
    const expectedUrl = `${forwardedOrigin}${req.url ?? pathname}`;
    try {
      await verifyCompactDpopProof({
        proofHeader: proof,
        expectedKey: challenge.publicKey,
        expectedNonce: nonce,
        expectedMethod: req.method ?? "GET",
        expectedUrl,
        ...(expectedPayloadHash !== undefined ? { expectedPayloadHash } : {}),
      });
    } catch {
      return null;
    }
    if (!requireSession) return { challenge };
    const cookies = parseCookies(req.headers.cookie);
    const sid = cookies.get("oodhive_twin_session") ?? "";
    const session = state.sessions.get(sid);
    if (!session || session.keyId !== challenge.keyId) return null;
    if (state.lifecycle.getAccountState(session.accountId).status !== "active") return null;
    return { challenge, session };
  }

  async function handleControl(
    req: IncomingMessage,
    res: ServerResponse,
    pathname: string,
  ): Promise<boolean> {
    if (pathname === "/__twin/state" && req.method === "GET") {
      res.setHeader("content-type", "application/json");
      res.end(
        JSON.stringify({
          transcriptCount: state.transcripts.length,
          transcripts: state.transcripts,
          violations: state.violations,
        }),
      );
      return true;
    }
    if (pathname === "/__twin/reset" && req.method === "POST") {
      state = createDefaultState();
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify({ reset: true }));
      return true;
    }
    if (pathname === "/__twin/work-return" && req.method === "POST") {
      const { value } = await readJsonBody(req);
      const pending = state.pendingFlows.get(parseCookies(req.headers.cookie).get("oodhive_twin_pending") ?? "");
      const work = pending?.work;
      if (work && !work.returned && isRecord(value) && value.id === work.id) {
        work.returned = true;
        res.writeHead(204).end();
      } else {
        res.writeHead(409).end();
      }
      return true;
    }
    if (pathname === "/__twin/erase-account" && req.method === "POST") {
      const { value } = await readJsonBody(req);
      if (isRecord(value) && typeof value.accountId === "string") {
        state.lifecycle.applyDefinitiveErasure(value.accountId);
        for (const [sid, sess] of state.sessions.entries()) {
          if (sess.accountId === value.accountId) state.sessions.delete(sid);
        }
        const acc = state.accounts.get(value.accountId);
        if (acc) {
          acc.email = "";
          acc.password = "";
          acc.avatar_url = null;
        }
      }
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify({ erased: true }));
      return true;
    }
    if (pathname === "/__twin/seed" && req.method === "POST") {
      const { value } = await readJsonBody(req);
      if (isRecord(value)) {
        if (isRecord(value.lifecycle)) {
          state.lifecycle.seed(value.lifecycle);
        }
        if (value.workLogin === "linked" || value.workLogin === "factor"
          || value.workLogin === "cancelled" || value.workLogin === "unlinked") {
          state.workLogin = value.workLogin;
        }
        if (typeof value.passwordAvailable === "boolean") state.passwordAvailable = value.passwordAvailable;
        if (typeof value.requireStepUp === "boolean") {
          state.requireStepUp = value.requireStepUp;
          for (const session of state.sessions.values()) {
            session.stepUpVerified = !value.requireStepUp;
          }
        }
        if (value.interruptDirectory === "enroll" || value.interruptDirectory === "check_withdrawal") {
          state.directory.interruptNext = value.interruptDirectory;
        }
        const acc = value.account;
        if (isRecord(acc) && typeof acc.id === "string") {
          const accId = acc.id;
          state.accounts.set(accId, {
            id: accId,
            username: typeof acc.username === "string" ? acc.username : "FixtureUser",
            email: typeof acc.email === "string" ? acc.email : "fixture@example.invalid",
            password: typeof acc.password === "string" ? acc.password : "Synthetic-Twin-Password-42!",
            avatar_url: typeof acc.avatar_url === "string" ? acc.avatar_url : null,
            github_linked: acc.github_linked === true,
            mfaRequired: acc.mfaRequired === true,
            totpCode: typeof acc.totpCode === "string" ? acc.totpCode : "123456",
            recommendTotp: acc.recommendTotp === true,
          });
        }
        if (isRecord(value.project)) {
          const overrides: ContractProjectOverrides = {};
          if (typeof value.project.id === "string") overrides.id = value.project.id;
          if (typeof value.project.name === "string") overrides.name = value.project.name;
          if (value.project.description === null || typeof value.project.description === "string") {
            overrides.description = value.project.description;
          }
          if (value.project.visibility === "public" || value.project.visibility === "private") {
            overrides.visibility = value.project.visibility;
          }
          if (
            value.project.status === "active"
            || value.project.status === "draft"
            || value.project.status === "archived"
            || value.project.status === "suspended"
          ) {
            overrides.status = value.project.status;
          }
          const built = makeContractProjectResponse(overrides);
          state.projects.set(built.id, built);
        }
        if (typeof value.testOutcome === "string" && typeof value.testId === "string") {
          const existing = state.pendingTestsById.get(value.testId);
          if (existing && (value.testOutcome === "Passed" || value.testOutcome === "Failed")) {
            existing.outcome = value.testOutcome;
          }
        }
      }
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify({ seeded: true }));
      return true;
    }
    return false;
  }

  async function handleIamChallenge(
    req: IncomingMessage,
    res: ServerResponse,
    pathname: string,
  ): Promise<void> {
    const established = pathname === "/iam/api/browser/session-challenge";
    const { value } = await readJsonBody(req);
    if (!isRecord(value) || typeof value.operation !== "string") {
      recordAndSend(res, {
        method: "POST",
        path: pathname,
        status: 400,
        body: { error: { code: "invalid_request", message: "Missing challenge operation" } },
      });
      return;
    }
    const cookies = parseCookies(req.headers.cookie);
    if (established) {
      const sid = cookies.get("oodhive_twin_session") ?? "";
      const session = state.sessions.get(sid);
      if (!session) {
        recordAndSend(res, { method: "POST", path: pathname, status: 403 });
        return;
      }
      const nonce = generateSessionEnvelopeNonce();
      const challengeEntry: IssuedChallenge = {
        keyId: session.keyId,
        publicKey: session.publicKey,
        established: true,
        operation: value.operation,
      };
      if (
        value.operation === "request"
        && typeof value.method === "string"
        && typeof value.target === "string"
      ) {
        challengeEntry.targetMethod = value.method;
        challengeEntry.targetPath = value.target;
      } else if (value.operation === "enterprise_test_start") {
        challengeEntry.targetMethod = "POST";
        challengeEntry.targetPath = "/iam/api/browser/enterprise/test/start";
      } else if (value.operation === "step_up") {
        challengeEntry.targetMethod = "POST";
        challengeEntry.targetPath = "/iam/api/browser/step-up";
      }
      state.challenges.set(nonce, challengeEntry);
      recordAndSend(res, {
        operationId: "iam.browser.session_challenge",
        method: "POST",
        path: pathname,
        requestBody: value,
        status: 200,
        body: {
          nonce,
          key_id: session.keyId,
          server_time: Math.floor(Date.now() / 1000),
          expires_in: 60,
        },
      });
      return;
    }

    let keyId: string;
    let publicKey: CryptoKey;
    let setCookies: string[] | undefined;
    if (value.public_jwk !== undefined) {
      const imported = await importPublicP256Jwk(value.public_jwk);
      keyId = imported.keyId;
      publicKey = imported.publicKey;
      state.keysById.set(keyId, publicKey);
      const flowId = randomUUID();
      state.pendingFlows.set(flowId, { flowId, keyId, publicKey });
      setCookies = [`oodhive_twin_pending=${flowId}; Path=/; HttpOnly; SameSite=Lax`];
    } else {
      const flowId = cookies.get("oodhive_twin_pending") ?? "";
      const flow = state.pendingFlows.get(flowId);
      if (!flow) {
        recordAndSend(res, {
          method: "POST",
          path: pathname,
          status: 409,
          body: { error: { code: "flow_unavailable", message: "Pending flow unavailable" } },
        });
        return;
      }
      keyId = flow.keyId;
      publicKey = flow.publicKey;
    }
    const nonce = randomBytes(32).toString("base64url");
    state.challenges.set(nonce, {
      keyId,
      publicKey,
      established: false,
      operation: value.operation,
    });
    recordAndSend(res, {
      operationId: "iam.browser.challenge",
      method: "POST",
      path: pathname,
      requestBody: value,
      status: 200,
      ...(setCookies ? { setCookies } : {}),
      body: {
        nonce,
        key_id: keyId,
        server_time: Math.floor(Date.now() / 1000),
        expires_in: 60,
      },
    });
  }

  // Model only the observable password outcome. The Twin has no cryptographic authority.
  async function changePassword(req: IncomingMessage, res: ServerResponse, path: string) {
    const { raw, value } = await readJsonBody(req);
    const verified = await verifyOperationProof(req, path, true, sha256Base64Url(raw));
    const account = verified?.session && state.accounts.get(verified.session.accountId);
    const reply = (status: number, body?: unknown) => {
      recordAndSend(res, { method: "POST", path, status, body });
    };
    if (!account || !verified.session || verified.challenge.operation !== "request"
      || verified.challenge.targetPath !== path || verified.challenge.targetMethod !== "POST") {
      reply(403);
    } else if (state.requireStepUp && !verified.session.stepUpVerified) {
      reply(403, {
        error_code: "step_up_required",
        action: "change_primary_email_or_password",
        max_age_secs: 300,
      });
    } else if (!state.passwordAvailable) {
      reply(503);
    } else if (!isRecord(value) || typeof value.new_password !== "string" || !value.new_password
      || typeof value.current_password !== "string" || Object.keys(value).length !== 2) {
      reply(400);
    } else if (value.current_password !== account.password) {
      reply(400, { error: { error_code: "incorrect_current_password", message: "Incorrect current password", status: 400 } });
    } else {
      account.password = value.new_password;
      reply(200, { message: "Password has been successfully changed" });
    }
  }

  async function handleBrowserStepUp(req: IncomingMessage, res: ServerResponse, path: string) {
    const { raw, value } = await readJsonBody(req);
    const verified = await verifyOperationProof(req, path, true, sha256Base64Url(raw));
    const account = verified?.session && state.accounts.get(verified.session.accountId);
    const reply = (status: number, body?: unknown) => {
      recordAndSend(res, { method: "POST", path, status, body });
    };
    if (!account || !verified.session || verified.challenge.operation !== "step_up" || !isRecord(value)) {
      reply(403);
      return;
    }
    const keys = Object.keys(value);
    if (keys.length === 1 && typeof value.code === "string" && /^\d{6}$/.test(value.code)) {
      if (!account.mfaRequired || value.code !== account.totpCode) {
        reply(400, { error: { code: "invalid_code", message: "The authenticator code is invalid." } });
        return;
      }
      verified.session.stepUpVerified = true;
      reply(200, { step_up_verified_at: new Date().toISOString(), max_age_secs: 300 });
      return;
    }
    if (
      keys.length === 2
      && typeof value.email === "string"
      && typeof value.password === "string"
    ) {
      if (
        account.mfaRequired
        || value.email.trim().toLowerCase() !== account.email.toLowerCase()
        || value.password !== account.password
      ) {
        reply(401, { error: { code: "invalid_credentials", message: "The email address or password is incorrect." } });
        return;
      }
      verified.session.stepUpVerified = true;
      reply(200, { step_up_verified_at: new Date().toISOString(), max_age_secs: 300 });
      return;
    }
    reply(400, { error: { code: "invalid_request", message: "The browser request is invalid." } });
  }

  // The provider outcome is seeded on the loopback test server. An automatic
  // redirect alone cannot create a session or authorize a later flow.
  async function workSignIn(req: IncomingMessage, res: ServerResponse, path: string, outcome: WorkOutcome) {
    const { value } = await readJsonBody(req);
    const reply = (status: number, body: unknown, setCookies?: string[]) => {
      const operationId = path.endsWith("/connections") ? "iam.browser.work_choices"
        : path.endsWith("/start") ? "iam.browser.work_start" : undefined;
      recordAndSend(res, { method: "POST", path, status, body,
        ...(operationId ? { operationId, requestBody: value } : {}), ...(setCookies ? { setCookies } : {}) });
    };
    const reject = (code = "flow_unavailable") => {
      reply(code === "flow_unavailable" ? 409 : 400, { error: { code, message: "Synthetic work sign-in refused" } });
    };
    if (!isRecord(value)) {
      reject();
      return;
    }
    if (path.endsWith("/connections")) {
      if (Object.keys(value).length !== 1 || value.entry !== WORK_ENTRY) reject();
      else reply(200, { connections: [{ connection_id: WORK_CONNECTION, label: "Connexion de l’entreprise", signup_available: false }] });
      return;
    }
    const flow = state.pendingFlows.get(parseCookies(req.headers.cookie).get("oodhive_twin_pending") ?? "");
    const verified = await verifyOperationProof(req, path, false);
    if (!flow || !verified || verified.challenge.keyId !== flow.keyId
      || req.headers["x-oodhive-login-key"] !== flow.keyId) {
      reject();
      return;
    }
    if (path.endsWith("/start")) {
      if (flow.work || flow.accountId || verified.challenge.operation !== "enterprise_start"
        || Object.keys(value).length !== 3 || value.entry !== WORK_ENTRY
        || value.connection_id !== WORK_CONNECTION || value.return_to !== "/status") {
        reject();
        return;
      }
      flow.returnTo = value.return_to;
      flow.work = { id: randomUUID(), outcome, returned: false };
      reply(200, { authorization_url: `https://provider.example.invalid/work/${flow.work.id}` });
      return;
    }
    if (!flow.work?.returned || verified.challenge.operation !== "complete" || Object.keys(value).length) {
      reject();
      return;
    }
    const result = flow.work.outcome;
    delete flow.work;
    const account = state.accounts.get(WORK_ACCOUNT);
    if (account && result === "factor") {
      flow.accountId = account.id;
      flow.workFactor = true;
      reply(202, { state: "mfa_required", method: "totp" });
      return;
    }
    state.pendingFlows.delete(flow.flowId);
    if (!account || result !== "linked") {
      reject(result === "cancelled" ? "provider_cancelled" : "provider_authentication_failed");
      return;
    }
    const sessionId = randomUUID();
    state.sessions.set(sessionId, {
      sessionId,
      accountId: account.id,
      keyId: flow.keyId,
      publicKey: flow.publicKey,
      stepUpVerified: !state.requireStepUp,
    });
    const { id, username, email, avatar_url } = account;
    reply(200, { state: "authenticated", user: { id, username, email, avatar_url }, return_to: flow.returnTo },
      [`oodhive_twin_session=${sessionId}; Path=/; HttpOnly; SameSite=Lax`]);
  }

  async function handleIamRoutes(
    req: IncomingMessage,
    res: ServerResponse,
    pathname: string,
  ): Promise<boolean> {
    if (pathname === "/iam/.well-known/jwks.json" && req.method === "GET") {
      recordAndSend(res, {
        operationId: "iam.jwks.get",
        method: "GET",
        path: pathname,
        status: 200,
        body: { keys: [] },
      });
      return true;
    }
    if (
      (pathname === "/iam/api/browser/challenge" || pathname === "/iam/api/browser/session-challenge")
      && req.method === "POST"
    ) {
      await handleIamChallenge(req, res, pathname);
      return true;
    }
    if (pathname === "/iam/api/auth/password/reset-authenticated" && req.method === "POST") {
      await changePassword(req, res, pathname);
      return true;
    }
    if (pathname === "/iam/api/browser/step-up" && req.method === "POST") {
      await handleBrowserStepUp(req, res, pathname);
      return true;
    }
    if (state.workLogin && req.method === "POST" && [
      "/iam/api/browser/enterprise/connections", "/iam/api/browser/enterprise/start", "/iam/api/browser/complete",
    ].includes(pathname)) {
      await workSignIn(req, res, pathname, state.workLogin);
      return true;
    }
    if (pathname === "/iam/api/browser/password" && req.method === "POST") {
      const verified = await verifyOperationProof(req, pathname, false);
      const { value } = await readJsonBody(req);
      if (!verified || !isRecord(value) || typeof value.email !== "string" || typeof value.password !== "string") {
        recordAndSend(res, {
          method: "POST",
          path: pathname,
          status: 401,
          body: { error: { code: "invalid_credentials", message: "Invalid credentials" } },
        });
        return true;
      }
      if (!state.passwordAvailable) {
        recordAndSend(res, {
          operationId: "iam.browser.password", method: "POST", path: pathname, requestBody: value, status: 503,
          body: { error: { code: "authentication_unavailable", message: "Authentication unavailable" } },
        });
        return true;
      }
      const submittedEmail = value.email;
      const submittedPassword = value.password;
      const account = [...state.accounts.values()].find(
        (acc) => acc.email.toLowerCase() === submittedEmail.toLowerCase()
          && acc.password === submittedPassword
          && state.lifecycle.getAccountState(acc.id).status === "active",
      );
      if (!account) {
        recordAndSend(res, {
          method: "POST",
          path: pathname,
          status: 401,
          body: { error: { code: "invalid_credentials", message: "Invalid credentials" } },
        });
        return true;
      }
      const returnTo = typeof value.return_to === "string" && value.return_to.startsWith("/") ? value.return_to : "/";
      const cookies = parseCookies(req.headers.cookie);
      const pendingId = cookies.get("oodhive_twin_pending") ?? "";
      const pending = state.pendingFlows.get(pendingId);
      if (account.mfaRequired) {
        if (pending) {
          pending.accountId = account.id;
          pending.returnTo = returnTo;
        }
        recordAndSend(res, {
          method: "POST",
          path: pathname,
          status: 202,
          body: { state: "mfa_required", method: "totp" },
        });
        return true;
      }
      const sessionId = randomUUID();
      state.sessions.set(sessionId, {
        sessionId,
        accountId: account.id,
        keyId: verified.challenge.keyId,
        publicKey: verified.challenge.publicKey,
        stepUpVerified: !state.requireStepUp,
      });
      recordAndSend(res, {
        operationId: "iam.browser.password",
        method: "POST",
        path: pathname,
        requestBody: value,
        status: 200,
        setCookies: [`oodhive_twin_session=${sessionId}; Path=/; HttpOnly; SameSite=Lax`],
        body: {
          state: "authenticated",
          user: {
            id: account.id,
            username: account.username,
            email: account.email,
            avatar_url: account.avatar_url,
          },
          return_to: returnTo,
          ...(account.recommendTotp ? { recommend_totp: true } : {}),
        },
      });
      return true;
    }
    if (pathname === "/iam/api/browser/mfa" && req.method === "POST") {
      const verified = await verifyOperationProof(req, pathname, false);
      const { value } = await readJsonBody(req);
      const cookies = parseCookies(req.headers.cookie);
      const pending = state.pendingFlows.get(cookies.get("oodhive_twin_pending") ?? "");
      const account = pending?.accountId ? state.accounts.get(pending.accountId) : undefined;
      if (!verified || !account || !pending || verified.challenge.keyId !== pending.keyId
        || verified.challenge.operation !== "mfa" || (pending.workFactor && req.headers["x-oodhive-login-key"] !== pending.keyId)
        || !isRecord(value) || value.code !== account.totpCode) {
        recordAndSend(res, {
          method: "POST",
          path: pathname,
          status: 400,
          body: { error: { code: "invalid_code", message: "Invalid code" } },
        });
        return true;
      }
      state.pendingFlows.delete(pending.flowId);
      const sessionId = randomUUID();
      state.sessions.set(sessionId, {
        sessionId,
        accountId: account.id,
        keyId: verified.challenge.keyId,
        publicKey: verified.challenge.publicKey,
        stepUpVerified: !state.requireStepUp,
      });
      recordAndSend(res, {
        method: "POST",
        path: pathname,
        status: 200,
        setCookies: [`oodhive_twin_session=${sessionId}; Path=/; HttpOnly; SameSite=Lax`],
        body: {
          state: "authenticated",
          user: {
            id: account.id,
            username: account.username,
            email: account.email,
            avatar_url: account.avatar_url,
          },
          return_to: pending.returnTo ?? "/",
        },
      });
      return true;
    }
    if (pathname === "/iam/api/browser/account" && req.method === "GET") {
      const verified = await verifyOperationProof(req, pathname, true);
      const account = verified?.session ? state.accounts.get(verified.session.accountId) : undefined;
      if (!account) {
        recordAndSend(res, { method: "GET", path: pathname, status: 403 });
        return true;
      }
      recordAndSend(res, {
        operationId: "iam.browser.account",
        method: "GET",
        path: pathname,
        status: 200,
        body: {
          id: account.id,
          username: account.username,
          email: account.email,
          avatar_url: account.avatar_url,
          github_linked: account.github_linked,
        },
      });
      return true;
    }
    if (pathname === "/iam/api/browser/renew" && req.method === "POST") {
      const verified = await verifyOperationProof(req, pathname, true);
      recordAndSend(res, { method: "POST", path: pathname, status: verified ? 204 : 403 });
      return true;
    }
    if (pathname === "/iam/api/browser/logout" && req.method === "POST") {
      const verified = await verifyOperationProof(req, pathname, true);
      if (!verified?.session) {
        recordAndSend(res, { method: "POST", path: pathname, status: 403 });
        return true;
      }
      state.sessions.delete(verified.session.sessionId);
      recordAndSend(res, {
        method: "POST",
        path: pathname,
        status: 204,
        setCookies: ["oodhive_twin_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"],
      });
      return true;
    }
    if (pathname === "/iam/api/browser/enterprise/test/start" && req.method === "POST") {
      const verified = await verifyOperationProof(req, pathname, true);
      const { value } = await readJsonBody(req);
      if (!verified || !isRecord(value) || typeof value.test_id !== "string") {
        recordAndSend(res, { method: "POST", path: pathname, status: 403 });
        return true;
      }
      recordAndSend(res, {
        method: "POST",
        path: pathname,
        status: 200,
        body: { authorization_url: "https://directory.example.invalid/authorize" },
      });
      return true;
    }
    if (pathname === "/iam/api/me" && req.method === "PATCH") {
      const verified = await verifyOperationProof(req, pathname, true);
      const account = verified?.session ? state.accounts.get(verified.session.accountId) : undefined;
      const { value } = await readJsonBody(req);
      if (!account || !isRecord(value)) {
        recordAndSend(res, { method: "PATCH", path: pathname, status: 403 });
        return true;
      }
      if (typeof value.username === "string" && value.username.trim().length > 0) {
        account.username = value.username.trim();
      }
      if (value.avatar_url === null || typeof value.avatar_url === "string") {
        account.avatar_url = value.avatar_url;
      }
      recordAndSend(res, {
        method: "PATCH",
        path: pathname,
        status: 200,
        body: {
          id: account.id,
          username: account.username,
          email: account.email,
          avatar_url: account.avatar_url,
        },
      });
      return true;
    }
    if (pathname === "/iam/api/me/totp" && req.method === "GET") {
      const verified = await verifyOperationProof(req, pathname, true);
      const account = verified?.session ? state.accounts.get(verified.session.accountId) : undefined;
      if (!account) {
        recordAndSend(res, { method: "GET", path: pathname, status: 403 });
        return true;
      }
      recordAndSend(res, {
        operationId: "iam.me.totp_status",
        method: "GET",
        path: pathname,
        status: 200,
        body: { enabled: account.mfaRequired, enrollment_available: !account.mfaRequired },
      });
      return true;
    }
    if (pathname === "/iam/api/me/email-addresses" && req.method === "GET") {
      const verified = await verifyOperationProof(req, pathname, true);
      const account = verified?.session ? state.accounts.get(verified.session.accountId) : undefined;
      if (!account) {
        recordAndSend(res, { method: "GET", path: pathname, status: 403 });
        return true;
      }
      recordAndSend(res, {
        method: "GET",
        path: pathname,
        status: 200,
        body: [{ id: account.id, email: account.email, is_primary: true, is_verified: true }],
      });
      return true;
    }
    return false;
  }

  async function handleHiveRoutes(
    req: IncomingMessage,
    res: ServerResponse,
    pathname: string,
  ): Promise<boolean> {
    const create = pathname === "/hive/api/organizations" && req.method === "POST";
    const protectedId = /^\/hive\/api\/organizations\/([0-9a-f-]{36})\/protection$/.exec(pathname)?.[1];
    if (create || protectedId) {
      const method = req.method ?? "GET";
      const verified = await verifyOperationProof(req, pathname, true);
      if (!verified?.session || verified.challenge.operation !== "request" || verified.challenge.targetPath !== pathname
        || verified.challenge.targetMethod !== method || req.url !== pathname || !["POST", "GET"].includes(method)) {
        recordAndSend(res, { method, path: pathname, status: 403 });
        return true;
      }
      const requestBody = method === "POST" ? (await readJsonBody(req)).value : undefined;
      if (protectedId && method === "POST" && state.requireStepUp && !verified.session.stepUpVerified) {
        recordAndSend(res, {
          method,
          path: pathname,
          status: 403,
          body: {
            error_code: "step_up_required",
            action: "organization_custody_change",
            max_age_secs: 300,
          },
        });
        return true;
      }
      const actor = verified.session.accountId;
      const result = protectedId
        ? state.protection.dispatch(actor, protectedId, method, requestBody)
        : state.protection.create(actor, requestBody);
      const operationId = create ? "hive.organizations.create" : method === "GET" ? "hive.protection.status" : "hive.protection.change";
      recordAndSend(res, { method, path: pathname, requestBody, operationId, ...result });
      return true;
    }
    const directory = /^\/hive\/api\/organizations\/([0-9a-f-]{36})\/directory-provisioning$/.exec(pathname);
    if (directory) {
      const method = req.method ?? "GET";
      const verified = await verifyOperationProof(req, pathname, true);
      if (directory[1] !== DEFAULT_ORG || verified?.session?.accountId !== "61cf918a-419e-48dd-9b25-2c8321f06e90"
        || verified.challenge.targetPath !== pathname || (method !== "GET" && method !== "POST")) {
        recordAndSend(res, { method, path: pathname, status: 403 });
        return true;
      }
      const write = method === "POST";
      const requestBody = write ? (await readJsonBody(req)).value : undefined;
      const reply = write ? state.directory.change(requestBody) : state.directory.report();
      recordAndSend(res, { method, path: pathname, requestBody,
        operationId: write ? "hive.directory.change" : "hive.directory.status", ...reply });
      return true;
    }
    const match = /^\/hive\/api\/organizations\/([0-9a-f-]{36})\/work-connections(\/.*)?$/i.exec(pathname);
    if (!match) return false;
    const orgId = match[1];
    const suffix = match[2] ?? "";
    if (!orgId || orgId.toLowerCase() === NIL_UUID) {
      recordAndSend(res, { method: req.method ?? "GET", path: pathname, status: 400 });
      return true;
    }
    const verified = await verifyOperationProof(req, pathname, true);
    if (!verified?.session) {
      recordAndSend(res, { method: req.method ?? "GET", path: pathname, status: 403 });
      return true;
    }

    if (req.method === "GET" && suffix === "") {
      const registrations = state.registrationsByOrg.get(orgId) ?? [];
      const connections = [...state.connectionsById.values()]
        .filter((conn) => conn.organization_id === orgId)
        .map(({ connection_id, registration_id, label, state: st, version, generation, revision, configuration_version, active_revision, test_status }) => ({
          connection_id,
          registration_id,
          label,
          state: st,
          version,
          generation,
          revision,
          configuration_version,
          active_revision,
          test_status,
        }));
      recordAndSend(res, {
        operationId: "hive.work_connections.list",
        method: "GET",
        path: pathname,
        status: 200,
        body: { registrations, connections },
      });
      return true;
    }

    const opMatch = /^\/operations\/([0-9a-f-]{36})$/i.exec(suffix);
    if (req.method === "GET" && opMatch?.[1]) {
      const receipt = state.receiptsByOpId.get(opMatch[1]);
      if (!receipt) {
        recordAndSend(res, { method: "GET", path: pathname, status: 404 });
        return true;
      }
      recordAndSend(res, {
        method: "GET",
        path: pathname,
        status: 200,
        headers: { etag: `"${String(receipt.version)}"` },
        body: receipt,
      });
      return true;
    }

    const detailMatch = /^\/([0-9a-f-]{36})$/i.exec(suffix);
    if (req.method === "GET" && detailMatch?.[1]) {
      const conn = state.connectionsById.get(detailMatch[1]);
      if (!conn || conn.organization_id !== orgId) {
        recordAndSend(res, { method: "GET", path: pathname, status: 404 });
        return true;
      }
      const detailBody = {
        connection_id: conn.connection_id,
        registration_id: conn.registration_id,
        label: conn.label,
        state: conn.state,
        version: conn.version,
        generation: conn.generation,
        revision: conn.revision,
        configuration_version: conn.configuration_version,
        active_revision: conn.active_revision,
        test_status: conn.test_status,
        configuration_versions: conn.configuration_versions,
        history: conn.history,
      };
      recordAndSend(res, {
        operationId: "hive.work_connections.detail",
        method: "GET",
        path: pathname,
        status: 200,
        headers: { etag: `"${String(conn.version)}"` },
        body: detailBody,
      });
      return true;
    }

    if (req.method !== "POST") {
      recordAndSend(res, { method: req.method ?? "GET", path: pathname, status: 400 });
      return true;
    }

    const opId = typeof req.headers["idempotency-key"] === "string" ? req.headers["idempotency-key"] : "";
    if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(opId) || opId === NIL_UUID) {
      recordAndSend(res, { method: "POST", path: pathname, status: 400 });
      return true;
    }
    const { value } = await readJsonBody(req);
    return handleHivePostMutation(req, res, pathname, orgId, suffix, opId, value);
  }

  function handleHivePostMutation(
    req: IncomingMessage,
    res: ServerResponse,
    pathname: string,
    orgId: string,
    suffix: string,
    opId: string,
    value: unknown,
  ): boolean {
    const timestamp = Math.floor(Date.now() / 1000);
    if (suffix === "") {
      if (!isRecord(value) || typeof value.registration_id !== "string" || typeof value.label !== "string") {
        recordAndSend(res, { method: "POST", path: pathname, status: 400 });
        return true;
      }
      const regs = state.registrationsByOrg.get(orgId) ?? [];
      const reg = regs.find((r) => r.registration_id === value.registration_id);
      if (!reg) {
        recordAndSend(res, { method: "POST", path: pathname, status: 404 });
        return true;
      }
      const connId = randomUUID();
      const entry = {
        state: "inactive" as const,
        version: 1,
        generation: 0,
        revision: 1,
        configuration_version: reg.default_version,
        active_revision: null,
        test_status: "untested" as const,
        at: timestamp,
      };
      state.connectionsById.set(connId, {
        connection_id: connId,
        registration_id: reg.registration_id,
        organization_id: orgId,
        label: value.label,
        ...entry,
        configuration_versions: [...reg.configuration_versions],
        history: [entry],
      });
      const receipt = makeContractWorkReceipt({
        connection_id: connId,
        operation_id: opId,
        version: 1,
        revision: 1,
        generation: 0,
        at: timestamp,
        fact: "created",
      });
      state.receiptsByOpId.set(opId, receipt);
      recordAndSend(res, {
        operationId: "hive.work_connections.create",
        method: "POST",
        path: pathname,
        requestBody: value,
        status: 201,
        headers: { etag: '"1"' },
        body: receipt,
      });
      return true;
    }

    if (suffix === "/references") {
      if (
        !isRecord(value)
        || typeof value.expires_at !== "number"
        || !Number.isSafeInteger(value.expires_at)
        || value.expires_at <= 0
        || value.expires_at > MAX_SAFE_JS_INTEGER
      ) {
        recordAndSend(res, { method: "POST", path: pathname, status: 400 });
        return true;
      }
      const existing = state.referencesById.get(opId);
      if (existing && !existing.revoked) {
        recordAndSend(res, {
          operationId: "hive.work_connections.reference_issue",
          method: "POST",
          path: pathname,
          requestBody: value,
          status: 200,
          body: { reference_id: opId, status: "already_issued" },
        });
        return true;
      }
      state.referencesById.set(opId, { reference_id: opId, revoked: false });
      recordAndSend(res, {
        operationId: "hive.work_connections.reference_issue",
        method: "POST",
        path: pathname,
        requestBody: value,
        status: 201,
        body: { reference_id: opId, status: "issued", entry: randomBytes(32).toString("base64url") },
      });
      return true;
    }

    const withdrawMatch = /^\/references\/([0-9a-f-]{36})\/revoke$/i.exec(suffix);
    if (withdrawMatch?.[1]) {
      if (withdrawMatch[1] !== opId) {
        recordAndSend(res, { method: "POST", path: pathname, status: 400 });
        return true;
      }
      state.referencesById.set(opId, { reference_id: opId, revoked: true });
      recordAndSend(res, {
        method: "POST",
        path: pathname,
        status: 200,
        body: { reference_id: opId, status: "revoked" },
      });
      return true;
    }

    const expectedVersion = parseCasVersion(
      typeof req.headers["if-match"] === "string" ? req.headers["if-match"] : undefined,
    );
    if (expectedVersion === null) {
      recordAndSend(res, { method: "POST", path: pathname, status: 400 });
      return true;
    }

    const finishMatch = /^\/([0-9a-f-]{36})\/tests\/([0-9a-f-]{36})\/finish$/i.exec(suffix);
    if (finishMatch?.[1] && finishMatch[2]) {
      const conn = state.connectionsById.get(finishMatch[1]);
      const pending = state.pendingTestsById.get(finishMatch[2]);
      if (!conn || conn.organization_id !== orgId || !pending || pending.connection_id !== conn.connection_id) {
        recordAndSend(res, { method: "POST", path: pathname, status: 404 });
        return true;
      }
      if (conn.version !== expectedVersion) {
        recordAndSend(res, { method: "POST", path: pathname, status: 409 });
        return true;
      }
      conn.version += 1;
      conn.test_status = pending.outcome === "Passed" ? "verified" : "failed";
      conn.history.push({
        state: conn.state,
        version: conn.version,
        generation: conn.generation,
        revision: conn.revision,
        configuration_version: conn.configuration_version,
        active_revision: conn.active_revision,
        test_status: conn.test_status,
        at: timestamp,
      });
      state.pendingTestsById.delete(finishMatch[2]);
      const receipt = makeContractWorkReceipt({
        connection_id: conn.connection_id,
        operation_id: opId,
        version: conn.version,
        revision: conn.revision,
        generation: conn.generation,
        at: timestamp,
        fact: "test_finished",
        outcome: pending.outcome,
      });
      state.receiptsByOpId.set(opId, receipt);
      recordAndSend(res, {
        operationId: "hive.work_connections.test_finish",
        method: "POST",
        path: pathname,
        requestBody: value,
        status: 200,
        headers: { etag: `"${String(conn.version)}"` },
        body:
          pending.outcome === "Passed"
            ? { status: "verified" }
            : { status: "failed", reason: "verification_failed" },
      });
      return true;
    }

    const actionMatch = /^\/([0-9a-f-]{36})\/(revisions|test|enable|suspend|revoke|rollback)$/i.exec(suffix);
    if (!actionMatch?.[1] || !actionMatch[2]) {
      recordAndSend(res, { method: "POST", path: pathname, status: 404 });
      return true;
    }
    const conn = state.connectionsById.get(actionMatch[1]);
    if (!conn || conn.organization_id !== orgId) {
      recordAndSend(res, { method: "POST", path: pathname, status: 404 });
      return true;
    }
    if (conn.version !== expectedVersion || conn.state === "revoked") {
      recordAndSend(res, { method: "POST", path: pathname, status: 409 });
      return true;
    }
    return applyConnectionAction(res, pathname, conn, actionMatch[2], opId, value, timestamp);
  }

  function applyConnectionAction(
    res: ServerResponse,
    pathname: string,
    conn: TwinWorkConnection,
    action: string,
    opId: string,
    value: unknown,
    timestamp: number,
  ): boolean {
    if (action === "revisions") {
      if (
        !isRecord(value)
        || typeof value.label !== "string"
        || typeof value.configuration_version !== "number"
        || !Number.isSafeInteger(value.configuration_version)
        || value.configuration_version < 1
      ) {
        recordAndSend(res, { method: "POST", path: pathname, status: 400 });
        return true;
      }
      conn.version += 1;
      conn.revision += 1;
      conn.label = value.label;
      conn.configuration_version = value.configuration_version;
      conn.test_status = "untested";
      conn.history.push({
        state: conn.state,
        version: conn.version,
        generation: conn.generation,
        revision: conn.revision,
        configuration_version: conn.configuration_version,
        active_revision: conn.active_revision,
        test_status: conn.test_status,
        at: timestamp,
      });
      const receipt = makeContractWorkReceipt({
        connection_id: conn.connection_id,
        operation_id: opId,
        version: conn.version,
        revision: conn.revision,
        generation: conn.generation,
        at: timestamp,
        fact: "drafted",
      });
      state.receiptsByOpId.set(opId, receipt);
      recordAndSend(res, {
        operationId: "hive.work_connections.draft",
        method: "POST",
        path: pathname,
        requestBody: value,
        status: 201,
        headers: { etag: `"${String(conn.version)}"` },
        body: receipt,
      });
      return true;
    }

    if (action === "test") {
      if (!isRecord(value) || value.revision !== conn.revision) {
        recordAndSend(res, { method: "POST", path: pathname, status: 409 });
        return true;
      }
      conn.version += 1;
      conn.test_status = "pending";
      const testId = randomUUID();
      const expiresAt = timestamp + 900;
      state.pendingTestsById.set(testId, { connection_id: conn.connection_id, outcome: "Passed" });
      conn.history.push({
        state: conn.state,
        version: conn.version,
        generation: conn.generation,
        revision: conn.revision,
        configuration_version: conn.configuration_version,
        active_revision: conn.active_revision,
        test_status: conn.test_status,
        at: timestamp,
      });
      const receipt = makeContractWorkReceipt({
        connection_id: conn.connection_id,
        operation_id: opId,
        version: conn.version,
        revision: conn.revision,
        generation: conn.generation,
        at: timestamp,
        fact: "test_started",
        test_id: testId,
        expires_at: expiresAt,
      });
      state.receiptsByOpId.set(opId, receipt);
      recordAndSend(res, {
        operationId: "hive.work_connections.test_start",
        method: "POST",
        path: pathname,
        requestBody: value,
        status: 202,
        headers: { etag: `"${String(conn.version)}"` },
        body: receipt,
      });
      return true;
    }

    if (action === "enable") {
      if (!isRecord(value) || value.revision !== conn.revision || conn.test_status !== "verified") {
        recordAndSend(res, { method: "POST", path: pathname, status: 409 });
        return true;
      }
      conn.version += 1;
      conn.generation += 1;
      conn.state = "enabled";
      conn.active_revision = conn.revision;
      conn.history.push({
        state: conn.state,
        version: conn.version,
        generation: conn.generation,
        revision: conn.revision,
        configuration_version: conn.configuration_version,
        active_revision: conn.active_revision,
        test_status: conn.test_status,
        at: timestamp,
      });
      const receipt = makeContractWorkReceipt({
        connection_id: conn.connection_id,
        operation_id: opId,
        version: conn.version,
        revision: conn.revision,
        generation: conn.generation,
        at: timestamp,
        fact: "enabled",
      });
      state.receiptsByOpId.set(opId, receipt);
      recordAndSend(res, {
        operationId: "hive.work_connections.enable",
        method: "POST",
        path: pathname,
        requestBody: value,
        status: 200,
        headers: { etag: `"${String(conn.version)}"` },
        body: receipt,
      });
      return true;
    }

    if (action === "suspend" || action === "revoke") {
      conn.version += 1;
      conn.state = action === "suspend" ? "suspended" : "revoked";
      conn.active_revision = null;
      conn.history.push({
        state: conn.state,
        version: conn.version,
        generation: conn.generation,
        revision: conn.revision,
        configuration_version: conn.configuration_version,
        active_revision: null,
        test_status: conn.test_status,
        at: timestamp,
      });
      const receipt = makeContractWorkReceipt({
        connection_id: conn.connection_id,
        operation_id: opId,
        version: conn.version,
        revision: conn.revision,
        generation: conn.generation,
        at: timestamp,
        fact: action === "suspend" ? "suspended" : "revoked",
      });
      state.receiptsByOpId.set(opId, receipt);
      recordAndSend(res, {
        method: "POST",
        path: pathname,
        status: 200,
        headers: { etag: `"${String(conn.version)}"` },
        body: receipt,
      });
      return true;
    }

    // rollback
    if (!isRecord(value) || typeof value.revision !== "number") {
      recordAndSend(res, { method: "POST", path: pathname, status: 400 });
      return true;
    }
    conn.version += 1;
    conn.revision += 1;
    conn.test_status = "untested";
    conn.history.push({
      state: conn.state,
      version: conn.version,
      generation: conn.generation,
      revision: conn.revision,
      configuration_version: conn.configuration_version,
      active_revision: conn.active_revision,
      test_status: conn.test_status,
      at: timestamp,
    });
    const receipt = makeContractWorkReceipt({
      connection_id: conn.connection_id,
      operation_id: opId,
      version: conn.version,
      revision: conn.revision,
      generation: conn.generation,
      at: timestamp,
      fact: "rolled_back",
    });
    state.receiptsByOpId.set(opId, receipt);
    recordAndSend(res, {
      operationId: "hive.work_connections.rollback",
      method: "POST",
      path: pathname,
      requestBody: value,
      status: 201,
      headers: { etag: `"${String(conn.version)}"` },
      body: receipt,
    });
    return true;
  }

  function verifyLifecycleProof(
    value: unknown,
    expectedStatus: "suspended" | "pending_deletion",
    purpose: "reactivate" | "follow_up",
  ): TwinAccount | null {
    if (!isRecord(value) || typeof value.email !== "string") return null;
    const email = value.email.trim().toLowerCase();
    const account = [...state.accounts.values()].find((acc) => acc.email.toLowerCase() === email);
    if (!account) return null;
    if (state.lifecycle.getAccountState(account.id).status !== expectedStatus) return null;
    const hasPassword = typeof value.password === "string" && value.password.length > 0;
    const hasCode = typeof value.verification_code === "string" && /^\d{6}$/.test(value.verification_code);
    if (hasPassword === hasCode) return null;
    if (hasPassword && value.password !== account.password) return null;
    if (hasCode) {
      const key = `${email}:${purpose}`;
      const issued = state.lifecycle.challengeCodes.get(key);
      if (!issued || issued.code !== value.verification_code) return null;
      state.lifecycle.challengeCodes.delete(key);
    }
    if (account.mfaRequired && value.totp_code !== account.totpCode) return null;
    return account;
  }

  async function handleLifecycleRoutes(
    req: IncomingMessage,
    res: ServerResponse,
    pathname: string,
  ): Promise<boolean> {
    const method = req.method ?? "GET";
    // 1. Dedicated browser lifecycle follow-up & reactivation boundary (no session cookie / auth / dpop)
    if (pathname.startsWith("/iam/api/browser/account-lifecycle/")) {
      if ("cookie" in req.headers || "authorization" in req.headers || "dpop" in req.headers) {
        recordAndSend(res, {
          method, path: pathname, status: 400,
          body: { error: { code: "invalid_request", message: "Ordinary session credentials are forbidden." } },
        });
        return true;
      }
      if (pathname === "/iam/api/browser/account-lifecycle/challenge-code" && method === "POST") {
        const { value } = await readJsonBody(req);
        if (!isRecord(value) || typeof value.email !== "string"
          || (value.purpose !== "reactivate" && value.purpose !== "follow_up")) {
          recordAndSend(res, { method, path: pathname, status: 400 });
          return true;
        }
        state.lifecycle.challengeCodes.set(`${value.email.trim().toLowerCase()}:${value.purpose}`, {
          email: value.email.trim().toLowerCase(),
          purpose: value.purpose,
          code: SYNTHETIC_CHALLENGE_CODE,
        });
        recordAndSend(res, {
          operationId: "iam.browser.lifecycle.challenge_code",
          method, path: pathname, requestBody: value, status: 202, body: { accepted: true },
        });
        return true;
      }
      if (pathname === "/iam/api/browser/account-lifecycle/reactivate" && method === "POST") {
        const { value } = await readJsonBody(req);
        const account = verifyLifecycleProof(value, "suspended", "reactivate");
        if (!account) {
          recordAndSend(res, {
            method, path: pathname, status: 401,
            body: { error: { code: "invalid_credentials", message: "Invalid credentials or state." } },
          });
          return true;
        }
        const st = state.lifecycle.getAccountState(account.id);
        st.status = "active";
        delete st.suspended_at;
        recordAndSend(res, {
          operationId: "iam.browser.lifecycle.reactivate",
          method, path: pathname, requestBody: value, status: 200,
          body: { status: "active", organizations_unarchived: false, projects_unarchived: false },
        });
        return true;
      }
      if (pathname === "/iam/api/browser/account-lifecycle/follow-up/authenticate" && method === "POST") {
        const { value } = await readJsonBody(req);
        const account = verifyLifecycleProof(value, "pending_deletion", "follow_up");
        if (!account) {
          recordAndSend(res, {
            method, path: pathname, status: 401,
            body: { error: { code: "invalid_credentials", message: "Invalid credentials or state." } },
          });
          return true;
        }
        const st = state.lifecycle.getAccountState(account.id);
        const issued = state.lifecycle.issueFollowUpToken(account.id);
        const pending = state.lifecycle.pendingTransfersForInitiator(account.id);
        recordAndSend(res, {
          operationId: "iam.browser.lifecycle.followup_authenticate",
          method, path: pathname, requestBody: value, status: 200,
          body: {
            followup_token: issued.token,
            expires_at: issued.expiresAt,
            status: "pending_deletion",
            deletion_requested_at: st.deletion_requested_at ?? new Date().toISOString(),
            erasure_due_at: st.erasure_due_at ?? new Date().toISOString(),
            pending_transfers: pending.pending_transfers,
            transfers_complete: pending.transfers_complete,
          },
        });
        return true;
      }
      const tokenHeader = typeof req.headers["x-account-followup-token"] === "string"
        ? req.headers["x-account-followup-token"].trim() : undefined;
      const accountId = state.lifecycle.verifyFollowUpToken(tokenHeader);
      if (!accountId) {
        recordAndSend(res, {
          method, path: pathname, status: 401,
          body: { error: { code: "invalid_followup_token", message: "Invalid follow-up token." } },
        });
        return true;
      }
      if (pathname === "/iam/api/browser/account-lifecycle/follow-up/status" && method === "GET") {
        const st = state.lifecycle.getAccountState(accountId);
        const pending = state.lifecycle.pendingTransfersForInitiator(accountId);
        recordAndSend(res, {
          operationId: "iam.browser.lifecycle.followup_status",
          method, path: pathname, status: 200,
          body: {
            status: "pending_deletion",
            deletion_requested_at: st.deletion_requested_at ?? new Date().toISOString(),
            erasure_due_at: st.erasure_due_at ?? new Date().toISOString(),
            pending_transfers: pending.pending_transfers,
            transfers_complete: pending.transfers_complete,
          },
        });
        return true;
      }
      if (pathname === "/iam/api/browser/account-lifecycle/follow-up/close" && method === "POST") {
        if (tokenHeader) state.lifecycle.followupTokens.delete(tokenHeader);
        recordAndSend(res, {
          method, path: pathname, status: 204,
        });
        return true;
      }
      if (pathname === "/iam/api/browser/account-lifecycle/follow-up/cancel-deletion" && method === "POST") {
        const { value } = await readJsonBody(req);
        const st = state.lifecycle.getAccountState(accountId);
        st.status = "active";
        delete st.deletion_requested_at;
        delete st.erasure_due_at;
        if (tokenHeader) state.lifecycle.followupTokens.delete(tokenHeader);
        recordAndSend(res, {
          operationId: "iam.browser.lifecycle.followup_cancel_deletion",
          method, path: pathname, requestBody: value, status: 200,
          body: {
            status: "active",
            completed_transfers_undone: false,
            completed_archives_undone: false,
            pending_transfers_auto_cancelled: false,
          },
        });
        return true;
      }
      if (pathname === "/iam/api/browser/account-lifecycle/follow-up/cancel-transfer" && method === "POST") {
        const { value } = await readJsonBody(req);
        if (!isRecord(value) || typeof value.resource_id !== "string" || typeof value.transfer_id !== "string"
          || (value.scope !== "organization" && value.scope !== "project")) {
          recordAndSend(res, { method, path: pathname, status: 400 });
          return true;
        }
        const reply = value.scope === "organization"
          ? state.lifecycle.cancelOrgTransfer(value.resource_id, value.transfer_id, accountId)
          : state.lifecycle.cancelProjectTransfer(value.resource_id, value.transfer_id, accountId);
        if (reply.status !== 200) {
          recordAndSend(res, { method, path: pathname, status: reply.status, body: reply.body });
          return true;
        }
        recordAndSend(res, {
          operationId: "iam.browser.lifecycle.followup_cancel_transfer",
          method, path: pathname, requestBody: value, status: 200,
          body: { cancelled: true, resource_unarchived: false },
        });
        return true;
      }
      return false;
    }

    // 2. Authenticated DPoP-bound lifecycle routes across IAM, Hive, and Manifesto
    const isLifecyclePath = pathname.startsWith("/iam/api/me/lifecycle")
      || pathname === "/hive/api/me/responsibilities"
      || pathname === "/hive/api/me/succession-transfers"
      || /^\/hive\/api\/organizations\/[0-9a-f-]{36}\/(archive|unarchive|succession-transfers(\/[0-9a-f-]{36}\/cancel)?)$/i.test(pathname)
      || /^\/hive\/api\/succession-transfers\/[0-9a-f-]{36}\/(accept|decline)$/i.test(pathname)
      || pathname === "/manifesto/api/me/responsibilities"
      || pathname === "/manifesto/api/me/succession-transfers"
      || pathname === "/manifesto/api/projects/succession-transfers/bulk"
      || /^\/manifesto\/api\/projects\/[0-9a-f-]{36}\/(archive|unarchive|succession-transfers(\/[0-9a-f-]{36}\/cancel)?|contributions(\/[0-9a-f-]{36}\/incorporate)?)$/i.test(pathname)
      || /^\/manifesto\/api\/organizations\/[0-9a-f-]{36}\/(archived-projects|projects\/unarchive)$/i.test(pathname)
      || /^\/manifesto\/api\/succession-transfers\/[0-9a-f-]{36}\/(accept|decline)$/i.test(pathname);
    if (!isLifecyclePath) return false;

    const bodyRead = method === "POST" ? await readJsonBody(req) : { empty: true, raw: "", value: undefined };
    const verified = await verifyOperationProof(
      req,
      pathname,
      true,
      method === "POST" ? sha256Base64Url(bodyRead.raw) : undefined,
    );
    const account = verified?.session ? state.accounts.get(verified.session.accountId) : undefined;
    if (!account || !verified?.session) {
      recordAndSend(res, { method, path: pathname, status: 403 });
      return true;
    }
    const actorId = account.id;
    const stepUpOk = verified.session.stepUpVerified;
    const requireStepUp = (action: string): boolean => {
      if (state.requireStepUp && !stepUpOk) {
        recordAndSend(res, {
          method, path: pathname, status: 403,
          body: { error_code: "step_up_required", action, max_age_secs: 300 },
        });
        return false;
      }
      return true;
    };

    if (pathname === "/iam/api/me/lifecycle" && method === "GET") {
      recordAndSend(res, {
        operationId: "iam.me.lifecycle.get", method, path: pathname, status: 200,
        body: state.lifecycle.summary(actorId),
      });
      return true;
    }
    if (pathname === "/iam/api/me/lifecycle/responsibilities" && method === "GET") {
      recordAndSend(res, {
        method, path: pathname, status: 200, body: state.lifecycle.combinedResponsibilities(actorId),
      });
      return true;
    }
    if (pathname === "/iam/api/me/lifecycle/suspend" && method === "POST") {
      if (!requireStepUp("suspend_or_delete_account")) return true;
      const report = state.lifecycle.combinedResponsibilities(actorId);
      if (report.hive.status === "unavailable" || report.manifesto.status === "unavailable") {
        recordAndSend(res, {
          method, path: pathname, status: 503,
          body: { error: { code: "responsibility_check_unavailable", message: "Service unavailable" }, responsibilities: report },
        });
        return true;
      }
      if (!report.all_clear) {
        recordAndSend(res, {
          method, path: pathname, status: 409,
          body: { error: { code: "unresolved_responsibilities", message: "Resolve blocking responsibilities first" }, responsibilities: report },
        });
        return true;
      }
      const st = state.lifecycle.getAccountState(actorId);
      st.status = "suspended";
      st.suspended_at = new Date().toISOString();
      for (const [sid, sess] of state.sessions.entries()) {
        if (sess.accountId === actorId) state.sessions.delete(sid);
      }
      recordAndSend(res, {
        operationId: "iam.me.lifecycle.suspend", method, path: pathname, requestBody: bodyRead.value, status: 200,
        setCookies: ["oodhive_twin_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"],
        body: state.lifecycle.summary(actorId),
      });
      return true;
    }
    if (pathname === "/iam/api/me/lifecycle/deletion" && method === "POST") {
      if (!requireStepUp("suspend_or_delete_account")) return true;
      if (!isRecord(bodyRead.value) || bodyRead.value.acknowledge_irreversible_effects !== true) {
        recordAndSend(res, {
          method, path: pathname, status: 400,
          body: { error: { code: "acknowledgement_required", message: "Acknowledge irreversible effects" } },
        });
        return true;
      }
      const report = state.lifecycle.combinedResponsibilities(actorId);
      if (report.hive.status === "unavailable" || report.manifesto.status === "unavailable") {
        recordAndSend(res, {
          method, path: pathname, status: 503,
          body: { error: { code: "responsibility_check_unavailable", message: "Service unavailable" }, responsibilities: report },
        });
        return true;
      }
      if (!report.all_clear) {
        recordAndSend(res, {
          method, path: pathname, status: 409,
          body: { error: { code: "unresolved_responsibilities", message: "Resolve blocking responsibilities first" }, responsibilities: report },
        });
        return true;
      }
      const st = state.lifecycle.getAccountState(actorId);
      const now = new Date();
      st.status = "pending_deletion";
      st.deletion_requested_at = now.toISOString();
      st.erasure_due_at = new Date(now.getTime() + st.deletion_grace_days * 24 * 60 * 60 * 1000).toISOString();
      for (const [sid, sess] of state.sessions.entries()) {
        if (sess.accountId === actorId) state.sessions.delete(sid);
      }
      recordAndSend(res, {
        operationId: "iam.me.lifecycle.deletion", method, path: pathname, requestBody: bodyRead.value, status: 200,
        setCookies: ["oodhive_twin_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"],
        body: state.lifecycle.summary(actorId),
      });
      return true;
    }

    if (pathname === "/hive/api/me/responsibilities" && method === "GET") {
      if (!state.lifecycle.hiveAvailable) {
        recordAndSend(res, { method, path: pathname, status: 503 });
        return true;
      }
      recordAndSend(res, {
        operationId: "hive.me.responsibilities", method, path: pathname, status: 200,
        body: state.lifecycle.hiveResponsibilities(actorId),
      });
      return true;
    }
    if (pathname === "/hive/api/me/succession-transfers" && method === "GET") {
      const transfers = [...state.lifecycle.orgTransfers.values()]
        .filter((t) => t.nominee_user_id === actorId && t.status === "pending")
        .map((t) => state.lifecycle.toOrgTransferDto(t));
      recordAndSend(res, {
        operationId: "hive.me.succession_transfers", method, path: pathname, status: 200, body: { transfers },
      });
      return true;
    }
    const hiveOrgAction = /^\/hive\/api\/organizations\/([0-9a-f-]{36})\/(archive|unarchive|succession-transfers)$/i.exec(pathname);
    if (hiveOrgAction?.[1] && hiveOrgAction[2] && method === "POST") {
      const action = hiveOrgAction[2];
      if (!requireStepUp(action === "succession-transfers" ? "elevate_organization_role" : "delete_or_archive_organization")) return true;
      const reply = action === "archive"
        ? state.lifecycle.archiveOrganization(hiveOrgAction[1], actorId)
        : action === "unarchive"
          ? state.lifecycle.unarchiveOrganization(hiveOrgAction[1], actorId)
          : state.lifecycle.createOrgTransfer(hiveOrgAction[1], actorId, bodyRead.value);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }
    const hiveOrgCancel = /^\/hive\/api\/organizations\/([0-9a-f-]{36})\/succession-transfers\/([0-9a-f-]{36})\/cancel$/i.exec(pathname);
    if (hiveOrgCancel?.[1] && hiveOrgCancel[2] && method === "POST") {
      const reply = state.lifecycle.cancelOrgTransfer(hiveOrgCancel[1], hiveOrgCancel[2], actorId);
      recordAndSend(res, { method, path: pathname, status: reply.status, body: reply.body });
      return true;
    }
    const hiveTransferResp = /^\/hive\/api\/succession-transfers\/([0-9a-f-]{36})\/(accept|decline)$/i.exec(pathname);
    if (hiveTransferResp?.[1] && hiveTransferResp[2] && method === "POST") {
      const reply = hiveTransferResp[2] === "accept"
        ? state.lifecycle.acceptOrgTransfer(hiveTransferResp[1], actorId)
        : state.lifecycle.declineOrgTransfer(hiveTransferResp[1], actorId);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }

    if (pathname === "/manifesto/api/me/responsibilities" && method === "GET") {
      if (!state.lifecycle.manifestoAvailable) {
        recordAndSend(res, { method, path: pathname, status: 503 });
        return true;
      }
      recordAndSend(res, {
        operationId: "manifesto.me.responsibilities", method, path: pathname, status: 200,
        body: state.lifecycle.manifestoResponsibilities(actorId),
      });
      return true;
    }
    if (pathname === "/manifesto/api/me/succession-transfers" && method === "GET") {
      const transfers = [...state.lifecycle.projectTransfers.values()]
        .filter((t) => t.nominee_user_id === actorId && t.status === "pending")
        .map((t) => state.lifecycle.toProjectTransferDto(t));
      recordAndSend(res, {
        operationId: "manifesto.me.succession_transfers", method, path: pathname, status: 200, body: { transfers },
      });
      return true;
    }
    if (pathname === "/manifesto/api/projects/succession-transfers/bulk" && method === "POST") {
      if (!requireStepUp("transfer_project_ownership")) return true;
      const reply = state.lifecycle.bulkProjectTransfers(actorId, bodyRead.value);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }
    const manProjTransfer = /^\/manifesto\/api\/projects\/([0-9a-f-]{36})\/succession-transfers$/i.exec(pathname);
    if (manProjTransfer?.[1] && method === "POST") {
      if (!requireStepUp("transfer_project_ownership")) return true;
      const reply = state.lifecycle.createProjectTransfer(manProjTransfer[1], actorId, bodyRead.value);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }
    const manProjCancel = /^\/manifesto\/api\/projects\/([0-9a-f-]{36})\/succession-transfers\/([0-9a-f-]{36})\/cancel$/i.exec(pathname);
    if (manProjCancel?.[1] && manProjCancel[2] && method === "POST") {
      const reply = state.lifecycle.cancelProjectTransfer(manProjCancel[1], manProjCancel[2], actorId);
      recordAndSend(res, { method, path: pathname, status: reply.status, body: reply.body });
      return true;
    }
    const manTransferResp = /^\/manifesto\/api\/succession-transfers\/([0-9a-f-]{36})\/(accept|decline)$/i.exec(pathname);
    if (manTransferResp?.[1] && manTransferResp[2] && method === "POST") {
      const reply = manTransferResp[2] === "accept"
        ? state.lifecycle.acceptProjectTransfer(manTransferResp[1], actorId)
        : state.lifecycle.declineProjectTransfer(manTransferResp[1], actorId);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }
    const manArchivedOrg = /^\/manifesto\/api\/organizations\/([0-9a-f-]{36})\/archived-projects$/i.exec(pathname);
    if (manArchivedOrg?.[1] && method === "GET") {
      const reply = state.lifecycle.listArchivedOrgProjects(manArchivedOrg[1]);
      recordAndSend(res, {
        method, path: pathname, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }
    const manArchiveProj = /^\/manifesto\/api\/projects\/([0-9a-f-]{36})\/archive$/i.exec(pathname);
    if (manArchiveProj?.[1] && method === "POST") {
      const reply = state.lifecycle.archiveProject(manArchiveProj[1], actorId);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status, body: reply.body,
      });
      return true;
    }
    const manUnarchiveProj = /^\/manifesto\/api\/projects\/([0-9a-f-]{36})\/unarchive$/i.exec(pathname);
    if (manUnarchiveProj?.[1] && method === "POST") {
      const reply = state.lifecycle.unarchiveProject(manUnarchiveProj[1], stepUpOk, state.requireStepUp);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }
    const manBulkUnarchive = /^\/manifesto\/api\/organizations\/([0-9a-f-]{36})\/projects\/unarchive$/i.exec(pathname);
    if (manBulkUnarchive?.[1] && method === "POST") {
      const reply = state.lifecycle.bulkUnarchiveOrgProjects(manBulkUnarchive[1], bodyRead.value, stepUpOk, state.requireStepUp);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }
    const manContribIncorp = /^\/manifesto\/api\/projects\/([0-9a-f-]{36})\/contributions\/([0-9a-f-]{36})\/incorporate$/i.exec(pathname);
    if (manContribIncorp?.[1] && manContribIncorp[2] && method === "POST") {
      const reply = state.lifecycle.incorporateContribution(manContribIncorp[1], manContribIncorp[2]);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }
    const manContribs = /^\/manifesto\/api\/projects\/([0-9a-f-]{36})\/contributions$/i.exec(pathname);
    if (manContribs?.[1]) {
      const reply = method === "GET"
        ? state.lifecycle.listContributions(manContribs[1])
        : state.lifecycle.createContribution(manContribs[1], actorId, account.username, bodyRead.value);
      recordAndSend(res, {
        method, path: pathname, requestBody: bodyRead.value, status: reply.status,
        ...(reply.operationId ? { operationId: reply.operationId } : {}), body: reply.body,
      });
      return true;
    }
    return false;
  }

  const server = createServer((req, res) => {
    void (async () => {
      try {
        const url = new URL(req.url ?? "/", "http://127.0.0.1");
        const pathname = url.pathname;
        if (await handleControl(req, res, pathname)) return;

        const projectMatch = /^\/manifesto\/api\/projects\/([0-9a-f-]{36})$/i.exec(pathname);
        if (projectMatch?.[1] && req.method === "GET") {
          const project = state.projects.get(projectMatch[1]);
          if (!project || project.visibility !== "public" || project.status !== "active") {
            recordAndSend(res, {
              method: "GET",
              path: pathname,
              status: 404,
              body: { error: { error_code: "project_not_found", message: "Not found", status: 404 } },
            });
            return;
          }
          recordAndSend(res, {
            operationId: "manifesto.public_project.get",
            method: "GET",
            path: pathname,
            status: 200,
            body: project,
          });
          return;
        }

        if (await handleLifecycleRoutes(req, res, pathname)) return;
        if (await handleIamRoutes(req, res, pathname)) return;
        if (await handleHiveRoutes(req, res, pathname)) return;

        recordAndSend(res, {
          method: req.method ?? "GET",
          path: pathname,
          status: 404,
          body: { error: "twin_route_not_found" },
        });
      } catch (error) {
        state.violations.push(error instanceof Error ? error.message : String(error));
        res.statusCode = 500;
        res.setHeader("content-type", "application/json");
        res.end(JSON.stringify({ error: "twin_internal_error" }));
      }
    })();
  });

  await new Promise<void>((resolveListen, rejectListen) => {
    server.once("error", rejectListen);
    server.listen(port, "127.0.0.1", () => {
      resolveListen();
    });
  });

  const address = server.address();
  if (!address || typeof address === "string") {
    throw new Error("Contract twin failed to bind a TCP port");
  }

  return {
    server,
    port: address.port,
    baseUrl: `http://127.0.0.1:${String(address.port)}`,
    reset() {
      state = createDefaultState();
    },
    async close() {
      await new Promise<void>((resolveClose, rejectClose) => {
        server.close((err) => {
          if (err) rejectClose(err);
          else resolveClose();
        });
      });
    },
  };
}
