import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { calculateThumbprint } from "dpop";

export const MAX_SAFE_JS_INTEGER = Number.MAX_SAFE_INTEGER;
export const MAX_SAFE_JS_CAS_VERSION = MAX_SAFE_JS_INTEGER - 1;
export const NIL_UUID = "00000000-0000-0000-0000-000000000000";

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const BASE64URL_43_RE = /^[A-Za-z0-9_-]{43}$/;
const SESSION_ENVELOPE_98_RE = /^[A-Za-z0-9_-]{97}[AQgw]$/;
const RETURN_ROUTES = new Set(["/", "/status", "/status/", "/account/settings"]);
const PROJECT_RETURN_RE = /^\/projects\/[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

const currentDir = fileURLToPath(new URL(".", import.meta.url));
export const REPO_ROOT = resolve(currentDir, "../../..");
export const CONTRACT_FILE = resolve(REPO_ROOT, "contracts/web-backend-contract.json");

export interface ContractOperationSpec {
  id: string;
  service: string;
  method: string;
  path_template: string;
  requestSchema?: Record<string, unknown>;
  backendRequestSchema?: Record<string, unknown>;
  responseStatus?: number;
  backendResponseSchema?: Record<string, unknown>;
  frontendResponseSchema?: Record<string, unknown>;
  requiredResponseHeaders?: Record<string, string>;
}

export interface LoadedContract {
  raw: Record<string, unknown>;
  definitions: Record<string, Record<string, unknown>>;
  operations: Map<string, ContractOperationSpec>;
}

let cachedContract: LoadedContract | undefined;

function resolveSchemaNode(
  node: Record<string, unknown>,
  definitions: Record<string, Record<string, unknown>>,
): Record<string, unknown> {
  const ref = node.$ref;
  if (typeof ref === "string") {
    const prefix = "#/definitions/";
    if (!ref.startsWith(prefix)) {
      throw new Error(`Unsupported contract $ref: ${ref}`);
    }
    const def = definitions[ref.slice(prefix.length)];
    if (!def) {
      throw new Error(`Missing contract definition: ${ref}`);
    }
    return resolveSchemaNode(def, definitions);
  }
  const out: Record<string, unknown> = {};
  for (const [key, val] of Object.entries(node)) {
    if ((key === "oneOf" || key === "anyOf") && Array.isArray(val)) {
      out[key] = val.map((item: unknown) => {
        if (!isRecord(item)) throw new Error("Invalid union schema branch");
        return resolveSchemaNode(item, definitions);
      });
    } else if (key === "properties" && isRecord(val)) {
      const props: Record<string, unknown> = {};
      for (const [propKey, propVal] of Object.entries(val)) {
        if (!isRecord(propVal)) throw new Error(`Invalid property schema: ${propKey}`);
        props[propKey] = resolveSchemaNode(propVal, definitions);
      }
      out[key] = props;
    } else if (key === "items" && isRecord(val)) {
      out[key] = resolveSchemaNode(val, definitions);
    } else if (key === "additionalProperties" && isRecord(val)) {
      out[key] = resolveSchemaNode(val, definitions);
    } else {
      out[key] = val;
    }
  }
  return out;
}

export function loadWebBackendContract(): LoadedContract {
  if (cachedContract) return cachedContract;
  const parsed: unknown = JSON.parse(readFileSync(CONTRACT_FILE, "utf8"));
  if (!isRecord(parsed) || !isRecord(parsed.definitions) || !Array.isArray(parsed.operations)) {
    throw new Error("Malformed contracts/web-backend-contract.json");
  }
  const definitions: Record<string, Record<string, unknown>> = {};
  for (const [name, def] of Object.entries(parsed.definitions)) {
    if (!isRecord(def)) throw new Error(`Invalid definition ${name}`);
    definitions[name] = def;
  }
  const operations = new Map<string, ContractOperationSpec>();
  for (const entry of parsed.operations) {
    if (
      !isRecord(entry)
      || typeof entry.id !== "string"
      || typeof entry.service !== "string"
      || typeof entry.method !== "string"
      || typeof entry.path_template !== "string"
    ) {
      throw new Error("Invalid contract operation entry");
    }
    const spec: ContractOperationSpec = {
      id: entry.id,
      service: entry.service,
      method: entry.method,
      path_template: entry.path_template,
    };
    if (isRecord(entry.request)) {
      if (isRecord(entry.request.frontend_producer_schema)) {
        spec.requestSchema = resolveSchemaNode(entry.request.frontend_producer_schema, definitions);
      }
      if (isRecord(entry.request.backend_consumer_schema)) {
        spec.backendRequestSchema = resolveSchemaNode(entry.request.backend_consumer_schema, definitions);
      }
    }
    if (isRecord(entry.response)) {
      if (typeof entry.response.status === "number") {
        spec.responseStatus = entry.response.status;
      }
      if (isRecord(entry.response.backend_producer_schema)) {
        spec.backendResponseSchema = resolveSchemaNode(entry.response.backend_producer_schema, definitions);
      }
      if (isRecord(entry.response.frontend_consumer_schema)) {
        spec.frontendResponseSchema = resolveSchemaNode(entry.response.frontend_consumer_schema, definitions);
      }
      if (isRecord(entry.response.required_headers)) {
        const reqHeaders: Record<string, string> = {};
        for (const [hk, hv] of Object.entries(entry.response.required_headers)) {
          if (typeof hv === "string") reqHeaders[hk.toLowerCase()] = hv;
        }
        spec.requiredResponseHeaders = reqHeaders;
      }
    }
    operations.set(spec.id, spec);
  }
  cachedContract = { raw: parsed, definitions, operations };
  return cachedContract;
}

function validateStringFormat(value: string, format: string): boolean {
  switch (format) {
    case "uuid":
      return UUID_RE.test(value);
    case "non_nil_uuid":
      return UUID_RE.test(value) && value.toLowerCase() !== NIL_UUID;
    case "base64url-43":
      return BASE64URL_43_RE.test(value);
    case "session-envelope-98":
      return SESSION_ENVELOPE_98_RE.test(value);
    case "date-time":
      return !Number.isNaN(Date.parse(value)) && value.includes("T");
    case "https-url": {
      try {
        const url = new URL(value);
        return url.protocol === "https:" && !url.username && !url.password && !url.hash;
      } catch {
        return false;
      }
    }
    case "return-route":
      return RETURN_ROUTES.has(value) || PROJECT_RETURN_RE.test(value);
    case "trimmed-noncontrol":
      return value.trim() === value && !/\p{Cc}/u.test(value);
    case "otpauth-totp": {
      if (/\s/.test(value)) return false;
      try {
        const uri = new URL(value);
        const secret = uri.searchParams.get("secret");
        const issuer = uri.searchParams.get("issuer");
        return (
          uri.protocol === "otpauth:"
          && uri.host === "totp"
          && !uri.username
          && !uri.password
          && !uri.hash
          && /^\/[^/]+$/.test(uri.pathname)
          && uri.searchParams.size === 5
          && secret !== null
          && /^[A-Z2-7]{32}$/.test(secret)
          && issuer !== null
          && /^[A-Za-z0-9 ._-]{1,64}$/.test(issuer)
          && uri.searchParams.get("algorithm") === "SHA1"
          && uri.searchParams.get("digits") === "6"
          && uri.searchParams.get("period") === "30"
        );
      } catch {
        return false;
      }
    }
    default:
      return false;
  }
}

export function validateSchemaValue(
  value: unknown,
  schema: Record<string, unknown>,
  path = "$",
): string | null {
  for (const unionKey of ["oneOf", "anyOf"] as const) {
    const branches = schema[unionKey];
    if (Array.isArray(branches)) {
      const errors: string[] = [];
      for (const branch of branches) {
        if (!isRecord(branch)) continue;
        const err = validateSchemaValue(value, branch, path);
        if (err === null) return null;
        errors.push(err);
      }
      return `${path}: matched no union branch (${errors.slice(0, 2).join("; ")})`;
    }
  }
  if ("const" in schema) {
    return Object.is(value, schema.const) ? null : `${path}: expected const ${JSON.stringify(schema.const)}`;
  }
  if (Array.isArray(schema.enum)) {
    return schema.enum.some((item) => Object.is(value, item))
      ? null
      : `${path}: value ${JSON.stringify(value)} not in enum`;
  }
  const type = schema.type;
  if (type === "null") {
    return value === null ? null : `${path}: expected null`;
  }
  if (type === "boolean") {
    return typeof value === "boolean" ? null : `${path}: expected boolean`;
  }
  if (type === "integer") {
    if (typeof value !== "number" || !Number.isInteger(value) || !Number.isSafeInteger(value)) {
      return `${path}: expected safe integer, got ${String(value)}`;
    }
    if (typeof schema.minimum === "number" && value < schema.minimum) {
      return `${path}: ${String(value)} < minimum ${String(schema.minimum)}`;
    }
    if (typeof schema.maximum === "number" && value > schema.maximum) {
      return `${path}: ${String(value)} > maximum ${String(schema.maximum)}`;
    }
    return null;
  }
  if (type === "string") {
    if (typeof value !== "string") return `${path}: expected string`;
    if (typeof schema.minLength === "number" && value.length < schema.minLength) {
      return `${path}: string shorter than ${String(schema.minLength)}`;
    }
    if (typeof schema.maxLength === "number" && value.length > schema.maxLength) {
      return `${path}: string longer than ${String(schema.maxLength)}`;
    }
    if (
      typeof schema.maxUtf8Bytes === "number"
      && new TextEncoder().encode(value).byteLength > schema.maxUtf8Bytes
    ) {
      return `${path}: string exceeds ${String(schema.maxUtf8Bytes)} UTF-8 bytes`;
    }
    if (typeof schema.format === "string" && !validateStringFormat(value, schema.format)) {
      return `${path}: string failed format ${schema.format}`;
    }
    return null;
  }
  if (type === "array") {
    if (!Array.isArray(value)) return `${path}: expected array`;
    if (typeof schema.minItems === "number" && value.length < schema.minItems) {
      return `${path}: array shorter than minItems ${String(schema.minItems)}`;
    }
    if (schema.uniqueItems === true) {
      const serialized = value.map((item) => JSON.stringify(item));
      if (new Set(serialized).size !== serialized.length) {
        return `${path}: duplicate items in uniqueItems array`;
      }
    }
    if (isRecord(schema.items)) {
      for (let idx = 0; idx < value.length; idx += 1) {
        const err = validateSchemaValue(value[idx], schema.items, `${path}[${String(idx)}]`);
        if (err !== null) return err;
      }
    }
    return null;
  }
  if (type === "object") {
    if (!isRecord(value)) return `${path}: expected object`;
    const required = Array.isArray(schema.required) ? schema.required : [];
    for (const reqKey of required) {
      if (typeof reqKey === "string" && !(reqKey in value)) {
        return `${path}: missing required property ${reqKey}`;
      }
    }
    const props = isRecord(schema.properties) ? schema.properties : {};
    const additional = schema.additionalProperties;
    for (const [propKey, propVal] of Object.entries(value)) {
      const propSchema = props[propKey];
      if (isRecord(propSchema)) {
        const err = validateSchemaValue(propVal, propSchema, `${path}.${propKey}`);
        if (err !== null) return err;
      } else if (additional === false) {
        return `${path}: unexpected additional property ${propKey}`;
      } else if (isRecord(additional)) {
        const err = validateSchemaValue(propVal, additional, `${path}.${propKey}`);
        if (err !== null) return err;
      }
    }
    return null;
  }
  return null;
}

export function isPublicEcP256Jwk(value: unknown): value is JsonWebKey {
  return (
    isRecord(value)
    && value.kty === "EC"
    && value.crv === "P-256"
    && typeof value.x === "string"
    && typeof value.y === "string"
    && !("d" in value)
  );
}

export async function importPublicP256Jwk(
  jwk: unknown,
): Promise<{ publicKey: CryptoKey; keyId: string }> {
  if (!isPublicEcP256Jwk(jwk)) {
    throw new Error("Expected public-only EC P-256 JWK");
  }
  const publicKey = await crypto.subtle.importKey(
    "jwk",
    jwk,
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["verify"],
  );
  const keyId = await calculateThumbprint(publicKey);
  return { publicKey, keyId };
}

export async function verifyCompactDpopProof(options: {
  proofHeader: string | undefined;
  expectedKey: CryptoKey;
  expectedNonce: string;
  expectedMethod: string;
  expectedUrl: string;
  expectedPayloadHash?: string;
}): Promise<void> {
  const {
    proofHeader, expectedKey, expectedNonce, expectedMethod, expectedUrl, expectedPayloadHash,
  } = options;
  if (!proofHeader) throw new Error("Missing DPoP header");
  const parts = proofHeader.split(".");
  const [headerPart, claimsPart, signaturePart] = parts;
  if (parts.length !== 3 || !headerPart || !claimsPart || !signaturePart) {
    throw new Error("Malformed compact DPoP JWT");
  }
  const header: unknown = JSON.parse(Buffer.from(headerPart, "base64url").toString("utf8"));
  const claims: unknown = JSON.parse(Buffer.from(claimsPart, "base64url").toString("utf8"));
  if (!isRecord(header) || !isRecord(claims) || !isPublicEcP256Jwk(header.jwk)) {
    throw new Error("Invalid DPoP header or claims payload");
  }
  if (header.alg !== "ES256" || header.typ !== "dpop+jwt") {
    throw new Error("Unexpected DPoP alg/typ");
  }
  const headerKey = await crypto.subtle.importKey(
    "jwk",
    header.jwk,
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["verify"],
  );
  if ((await calculateThumbprint(headerKey)) !== (await calculateThumbprint(expectedKey))) {
    throw new Error("DPoP JWK thumbprint mismatch");
  }
  if (claims.nonce !== expectedNonce) {
    throw new Error("DPoP nonce mismatch");
  }
  if (claims.htm !== expectedMethod || claims.htu !== expectedUrl || "ath" in claims) {
    throw new Error("DPoP htm/htu/ath claim violation");
  }
  if (expectedPayloadHash !== undefined && claims.payload_hash !== expectedPayloadHash) {
    throw new Error("DPoP payload_hash mismatch");
  }
  const verified = await crypto.subtle.verify(
    { name: "ECDSA", hash: "SHA-256" },
    expectedKey,
    Buffer.from(signaturePart, "base64url"),
    new TextEncoder().encode(`${headerPart}.${claimsPart}`),
  );
  if (!verified) {
    throw new Error("DPoP ECDSA P-256 signature verification failed");
  }
}

export interface ContractProjectOverrides {
  id?: string;
  name?: string;
  description?: string | null;
  status?: "active" | "draft" | "archived" | "suspended";
  visibility?: "public" | "private";
  owner_type?: "personal" | "organization";
  owner_id?: string;
  created_by?: string;
  created_at?: string;
  updated_at?: string;
  published_at?: string | null;
}

export function makeContractProjectResponse(overrides: ContractProjectOverrides = {}) {
  return {
    id: overrides.id ?? "00fbda13-b49e-40f5-9447-db2fdff6517f",
    name: overrides.name ?? "Community Garden",
    description:
      overrides.description === undefined
        ? "A shared planting calendar and seed library."
        : overrides.description,
    status: overrides.status ?? "active",
    owner_type: overrides.owner_type ?? "organization",
    owner_id: overrides.owner_id ?? "7f078991-da14-4361-a6ee-aef89875b287",
    created_by: overrides.created_by ?? "61cf918a-419e-48dd-9b25-2c8321f06e90",
    visibility: overrides.visibility ?? "public",
    created_at: overrides.created_at ?? "2026-12-01T10:00:00Z",
    updated_at: overrides.updated_at ?? "2026-12-15T12:30:00Z",
    published_at:
      overrides.published_at === undefined ? "2026-12-02T09:00:00Z" : overrides.published_at,
  };
}

export function makeContractWorkReceipt(params: {
  connection_id: string;
  operation_id: string;
  version: number;
  revision?: number;
  generation?: number;
  at?: number;
  fact:
    | "created"
    | "drafted"
    | "enabled"
    | "suspended"
    | "revoked"
    | "rolled_back"
    | "test_started"
    | "test_finished";
  test_id?: string;
  expires_at?: number;
  outcome?: "Passed" | "Failed";
}) {
  const base = {
    connection_id: params.connection_id,
    operation_id: params.operation_id,
    version: params.version,
    revision: params.revision ?? 1,
    generation: params.generation ?? 0,
    at: params.at ?? 1_797_225_600,
    fact: params.fact,
    ...(params.test_id !== undefined ? { test_id: params.test_id } : {}),
    ...(params.expires_at !== undefined ? { expires_at: params.expires_at } : {}),
    ...(params.outcome !== undefined ? { outcome: params.outcome } : {}),
  };
  const contract = loadWebBackendContract();
  const receiptSchema = contract.operations.get("hive.work_connections.create")?.backendResponseSchema;
  if (receiptSchema) {
    const err = validateSchemaValue(base, receiptSchema, "HiveReceipt");
    if (err !== null) {
      throw new Error(`Contract violation in makeContractWorkReceipt: ${err}`);
    }
  }
  return base;
}
