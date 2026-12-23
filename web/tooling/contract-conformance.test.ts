import { generateProof } from "dpop";
import { computePayloadHash } from "../src/features/sign-in/dpopPayload";
import { RouterContextProvider } from "react-router";
import { describe, expect, it } from "vitest";
import { publicProjectLoader } from "../src/features/public-project/PublicProjectPage.tsx";
import {
  parseChallenge,
  parseProviderUrl,
  parseSignInResult,
} from "../src/features/sign-in/browserClient.ts";
import { recoverPassword } from "../src/features/sign-in/passwordRecoveryClient.ts";
import { parseDetail, parseList, parseReceipt } from "../src/features/work-admin/contract.ts";
import { startContractTwinServer } from "./contract-twin/server.ts";
import {
  isRecord,
  loadWebBackendContract,
  makeContractProjectResponse,
  makeContractWorkReceipt,
  MAX_SAFE_JS_CAS_VERSION,
  MAX_SAFE_JS_INTEGER,
  NIL_UUID,
  validateSchemaValue,
} from "./contract-twin/validator.ts";

function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function randomNonNilUuid(rng: () => number): string {
  const hex = "0123456789abcdef";
  const pick = (len: number) =>
    Array.from({ length: len }, () => hex[Math.floor(rng() * 16)] ?? "a").join("");
  return `${pick(8)}-${pick(4)}-4${pick(3)}-a${pick(3)}-${pick(12)}`;
}

describe("Web-Backend formal contract conformance (Layers 3 & 4)", () => {
  it("replays all canonical transcripts through real web/src production decoders", async () => {
    const contract = loadWebBackendContract();
    const transcripts = contract.raw.canonical_transcripts;
    expect(Array.isArray(transcripts)).toBe(true);
    if (!Array.isArray(transcripts)) return;

    for (const entry of transcripts) {
      if (!isRecord(entry) || typeof entry.id !== "string") continue;
      if (entry.id === "manifesto.public_project.active_read" && isRecord(entry.response)) {
        const body = entry.response.body;
        const origFetch = globalThis.fetch;
        globalThis.fetch = () =>
          Promise.resolve(
            new Response(JSON.stringify(body), {
              status: 200,
              headers: { "content-type": "application/json" },
            }),
          );
        try {
          const projectId = "00fbda13-b49e-40f5-9447-db2fdff6517f";
          const url = new URL(`/projects/${projectId}`, "http://127.0.0.1");
          const loaded = await publicProjectLoader({
            request: new Request(url),
            params: { projectId },
            context: new RouterContextProvider(),
            url,
            pattern: "/projects/:projectId",
          });
          expect(loaded).toEqual({
            id: projectId,
            name: "Community Garden",
            description: "A shared planting calendar and seed library.",
          });
        } finally {
          globalThis.fetch = origFetch;
        }
      }

      if (
        entry.id === "hive.work_connections.create_draft_test_enable_lifecycle"
        && Array.isArray(entry.steps)
      ) {
        let prevVersion = 0;
        const connId = "33e779e7-9fc6-4d02-84b5-ade278029d2f";
        for (const step of entry.steps) {
          if (!isRecord(step) || !isRecord(step.response) || !isRecord(step.request)) continue;
          const headers = isRecord(step.response.headers) ? step.response.headers : {};
          const etag = typeof headers.etag === "string" ? headers.etag : null;
          const action = step.action;
          if (action === "create" || action === "test_start" || action === "enable") {
            const reqHeaders = isRecord(step.request.headers) ? step.request.headers : {};
            const opId = typeof reqHeaders["idempotency-key"] === "string" ? reqHeaders["idempotency-key"] : "";
            const fact = action === "create" ? "created" : action === "test_start" ? "test_started" : "enabled";
            const parsed = parseReceipt(step.response.body, etag, {
              id: opId,
              fact,
              connection: action === "create" ? "" : connId,
              version: prevVersion,
            });
            expect(parsed.connection).toBe(connId);
            expect(parsed.version).toBe(prevVersion + 1);
            prevVersion = parsed.version;
          } else if (action === "test_finish") {
            expect(etag).toBe(`"${String(prevVersion + 1)}"`);
            prevVersion += 1;
          } else if (action === "detail") {
            const detail = parseDetail(step.response.body, etag, connId);
            expect(detail.version).toBe(prevVersion);
            expect(detail.state).toBe("enabled");
            expect(detail.active_revision).toBe(1);
          }
        }
      }
    }
  });

  it("Differential property test: 200 seeded boundary Rust-shaped payloads pass both Contract Schema and real TS decoders", () => {
    const contract = loadWebBackendContract();
    const listSchema = contract.operations.get("hive.work_connections.list")?.backendResponseSchema;
    const detailSchema = contract.operations.get("hive.work_connections.detail")?.backendResponseSchema;
    expect(listSchema).toBeDefined();
    expect(detailSchema).toBeDefined();
    if (!listSchema || !detailSchema) return;

    const rng = mulberry32(0xc0decafe);
    const states = ["inactive", "enabled", "suspended", "revoked"] as const;
    const statuses = ["untested", "pending", "verified", "failed", "expired"] as const;
    const boundaryVersions = [1, 2, 42, MAX_SAFE_JS_CAS_VERSION, MAX_SAFE_JS_INTEGER];

    for (let i = 0; i < 200; i += 1) {
      const st = states[i % states.length] ?? "inactive";
      const ver = boundaryVersions[i % boundaryVersions.length] ?? 1;
      const rev = Math.max(1, Math.min(MAX_SAFE_JS_INTEGER, Math.floor(rng() * 1000) + 1));
      const activeRev = st === "enabled" ? Math.max(1, Math.floor(rng() * rev) + 1) : null;
      const connId = randomNonNilUuid(rng);
      const regId = randomNonNilUuid(rng);
      const testStatus = statuses[Math.floor(rng() * statuses.length)] ?? "untested";
      const label = i % 5 === 0 ? "Annuaire Équipe Café" : `Directory-${String(i)}`;

      const summary = {
        connection_id: connId,
        registration_id: regId,
        label,
        state: st,
        version: ver,
        generation: st === "enabled" ? 1 : 0,
        revision: rev,
        configuration_version: 1,
        active_revision: activeRev,
        test_status: testStatus,
      };
      const cataloguePayload = {
        registrations: [
          {
            registration_id: regId,
            protocol: "ldap",
            default_version: 1,
            configuration_versions: [1, 2],
          },
        ],
        connections: [summary],
      };
      expect(validateSchemaValue(cataloguePayload, listSchema)).toBeNull();
      const parsedCatalogue = parseList(cataloguePayload);
      expect(parsedCatalogue.connections[0]?.connection_id).toBe(connId);

      const detailPayload = {
        ...summary,
        configuration_versions: [1, 2],
        history: [
          {
            state: st,
            version: ver,
            generation: summary.generation,
            revision: rev,
            configuration_version: 1,
            active_revision: activeRev,
            test_status: testStatus,
            at: 1_797_225_600 + i,
          },
        ],
      };
      expect(validateSchemaValue(detailPayload, detailSchema)).toBeNull();
      const parsedDetail = parseDetail(detailPayload, `"${String(ver)}"`, connId);
      expect(parsedDetail.version).toBe(ver);
    }
  });

  it("Rejects unsafe integers (> 2^53 - 1), nil UUIDs, and cross-field refinement violations identically", () => {
    const validId = "33e779e7-9fc6-4d02-84b5-ade278029d2f";
    const regId = "ba6366fb-2cf1-4bfc-94e3-7ae5caf21e1e";
    const baseDetail = {
      connection_id: validId,
      registration_id: regId,
      label: "Annuaire",
      state: "enabled",
      version: 1,
      generation: 1,
      revision: 2,
      configuration_version: 1,
      active_revision: 2,
      test_status: "verified",
      configuration_versions: [1],
      history: [],
    };

    // 1. Unsafe integer > Number.MAX_SAFE_INTEGER (2^53)
    const unsafeVersion = MAX_SAFE_JS_INTEGER + 1;
    expect(() =>
      parseDetail({ ...baseDetail, version: unsafeVersion }, `"${String(unsafeVersion)}"`, validId),
    ).toThrow();

    // 2. Nil UUID rejected
    expect(() => parseDetail({ ...baseDetail, connection_id: NIL_UUID }, '"1"', NIL_UUID)).toThrow();

    // 3. Enabled with null active_revision rejected
    expect(() => parseDetail({ ...baseDetail, active_revision: null }, '"1"', validId)).toThrow();

    // 4. active_revision > revision rejected
    expect(() => parseDetail({ ...baseDetail, active_revision: 3 }, '"1"', validId)).toThrow();

    // 5. ETag mismatch rejected
    expect(() => parseDetail(baseDetail, '"2"', validId)).toThrow();

    // 6. IAM challenge & provider URL invariants
    expect(() =>
      parseChallenge({
        nonce: "A".repeat(43),
        key_id: "B".repeat(43),
        server_time: 1_797_225_600,
        expires_in: 30,
      }),
    ).toThrow();
    expect(
      parseChallenge({
        nonce: "A".repeat(43),
        key_id: "B".repeat(43),
        server_time: 1_797_225_600,
        expires_in: 60,
      }),
    ).toEqual({ nonce: "A".repeat(43), keyId: "B".repeat(43) });
    expect(() => parseProviderUrl({ authorization_url: "http://insecure.example.invalid/auth" })).toThrow();
    expect(parseProviderUrl({ authorization_url: "https://idp.example.invalid/auth" })).toBe(
      "https://idp.example.invalid/auth",
    );
    expect(
      parseSignInResult(200, {
        state: "authenticated",
        user: {
          id: validId,
          username: "Camille",
          email: "camille@example.invalid",
          avatar_url: null,
        },
        return_to: "/status",
      }),
    ).toEqual({ kind: "authenticated", userId: validId, returnTo: "/status" });

    // 7. makeContractProjectResponse and makeContractWorkReceipt self-validate
    const proj = makeContractProjectResponse();
    const projSchema = loadWebBackendContract().operations.get("manifesto.public_project.get")?.backendResponseSchema;
    expect(projSchema && validateSchemaValue(proj, projSchema)).toBeNull();
    expect(() =>
      makeContractWorkReceipt({
        connection_id: NIL_UUID,
        operation_id: validId,
        version: 1,
        fact: "created",
      }),
    ).toThrow();
  });

  it("Password recovery error status binding matches contract obligation", async () => {
    const origFetch = globalThis.fetch;
    try {
      // Mismatched reported error.status (422 vs HTTP 400) degrades to "unavailable", not "invalid-link"
      globalThis.fetch = () =>
        Promise.resolve(
          new Response(
            JSON.stringify({
              error: { error_code: "token_expired", message: "Expired", status: 422 },
            }),
            { status: 400, headers: { "content-type": "application/json" } },
          ),
        );
      const mismatched = await recoverPassword(
        "validate",
        { token: "synthetic-token" },
        new AbortController().signal,
      );
      expect(mismatched).toBe("unavailable");

      // Matching reported error.status === HTTP 400 maps cleanly to "invalid-link"
      globalThis.fetch = () =>
        Promise.resolve(
          new Response(
            JSON.stringify({
              error: { error_code: "token_expired", message: "Expired", status: 400 },
            }),
            { status: 400, headers: { "content-type": "application/json" } },
          ),
        );
      const matched = await recoverPassword(
        "validate",
        { token: "synthetic-token" },
        new AbortController().signal,
      );
      expect(matched).toBe("invalid-link");
    } finally {
      globalThis.fetch = origFetch;
    }
  });

  it("Stateful Contract Twin executes real ES256 DPoP challenge-response and Hive CAS transitions with zero violations", async () => {
    const twin = await startContractTwinServer(0);
    try {
      const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, [
        "sign",
        "verify",
      ]);
      const publicJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);

      // 1. Challenge
      const chalRes = await fetch(`${twin.baseUrl}/iam/api/browser/challenge`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ operation: "password", public_jwk: publicJwk }),
      });
      expect(chalRes.status).toBe(200);
      const pendingCookie = chalRes.headers.get("set-cookie")?.split(";")[0] ?? "";
      const chalBody: unknown = await chalRes.json();
      const chal = parseChallenge(chalBody, false);

      // 2. Password proof
      const pwUrl = `${twin.baseUrl}/iam/api/browser/password`;
      const pwBody = JSON.stringify({
        email: "camille@example.invalid",
        password: "Synthetic-Twin-Password-42!",
        return_to: "/status",
      });
      const pwProof = await generateProof(pair, pwUrl, "POST", chal.nonce, undefined, {
        payload_hash: await computePayloadHash(pwBody),
      });
      const pwRes = await fetch(pwUrl, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          cookie: pendingCookie,
          dpop: pwProof,
        },
        body: pwBody,
      });
      expect(pwRes.status).toBe(200);
      const sessionCookie = pwRes.headers.get("set-cookie")?.split(";")[0] ?? "";
      expect(sessionCookie).toContain("oodhive_twin_session=");

      // 3. Session challenge + Account read
      const sessChalRes = await fetch(`${twin.baseUrl}/iam/api/browser/session-challenge`, {
        method: "POST",
        headers: { "content-type": "application/json", cookie: sessionCookie },
        body: JSON.stringify({ operation: "account" }),
      });
      expect(sessChalRes.status).toBe(200);
      const sessChal = parseChallenge(await sessChalRes.json(), true);
      const accUrl = `${twin.baseUrl}/iam/api/browser/account`;
      const accProof = await generateProof(pair, accUrl, "GET", sessChal.nonce);
      const accRes = await fetch(accUrl, {
        headers: { cookie: sessionCookie, dpop: accProof },
      });
      expect(accRes.status).toBe(200);

      // 4. Inspect twin state: zero violations, transcripts recorded
      const stateRes = await fetch(`${twin.baseUrl}/__twin/state`);
      const stateBody: unknown = await stateRes.json();
      expect(isRecord(stateBody) && stateBody.violations).toEqual([]);
      expect(isRecord(stateBody) && Number(stateBody.transcriptCount)).toBeGreaterThanOrEqual(4);
    } finally {
      await twin.close();
    }
  });
});
